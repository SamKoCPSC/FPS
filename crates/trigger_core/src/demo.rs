use std::borrow::Cow;

use crate::protocol::{Cursor, write_str};
use crate::{
    DecodeError, MAX_MAP_ID_BYTES, MAX_PLAYER_NAME_CHARS, MAX_ROSTER_ENTRIES, MatchConfig,
    MatchStateSnapshot, PROTOCOL_VERSION, ProtocolCodec, ScoreboardEntry, ServerMessage,
    SnapshotHistory, Vec3, WeaponId, WorldSnapshot, is_valid_map_id_token, sanitize_player_name,
};

pub const DEMO_MAGIC: [u8; 4] = *b"AFPS";
pub const DEMO_FORMAT_VERSION: u16 = 2;
pub const KEYFRAME_INTERVAL_TICKS: u32 = 64;
pub const MAX_DEMO_FRAME_BYTES: usize = 16_384;
pub const MAX_DEMO_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_DEMO_SERVER_NAME_BYTES: usize = 128;
pub const DEMO_PLAYBACK_SPEEDS: [f32; 4] = [0.25, 0.5, 1.0, 2.0];

const TAG_KEYFRAME_SNAPSHOT: u8 = 0x01;
const TAG_DELTA_SNAPSHOT: u8 = 0x02;
const TAG_ROSTER: u8 = 0x03;
const TAG_SHOT_FX: u8 = 0x04;
const TAG_KILLFEED: u8 = 0x05;
const TAG_MATCH_STATE: u8 = 0x06;
const TAG_SCOREBOARD: u8 = 0x07;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoError {
    FileTooLarge { max: usize, actual: usize },
    TruncatedHeader,
    InvalidMagic,
    UnsupportedVersion(u16),
    UnsupportedProtocolVersion { expected: u16, actual: u16 },
    WeaponConfigMismatch { expected: u64, actual: u64 },
    InvalidTickRate(u16),
    FrameTooLarge { max: usize, actual: usize },
    UnknownEventTag(u8),
    ProtocolDecode(DecodeError),
    NonMonotonicTick { prev: u32, tick: u32 },
    EmptyRecording,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoHeader {
    pub format_version: u16,
    pub protocol_version: u16,
    pub tick_rate: u16,
    pub weapon_content_hash: u64,
    pub server_name: String,
    pub map_id: String,
    pub match_config: MatchConfig,
}

impl DemoHeader {
    pub fn validate_weapon_hash(&self, expected: u64) -> Result<(), DemoError> {
        if self.weapon_content_hash != expected {
            return Err(DemoError::WeaponConfigMismatch {
                expected,
                actual: self.weapon_content_hash,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DemoShotFx {
    pub shooter_peer_id: i64,
    pub weapon_id: WeaponId,
    pub start: Vec3,
    pub end: Vec3,
    pub hit_player: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DemoEvent {
    KeyframeSnapshot(Vec<u8>),
    DeltaSnapshot(Vec<u8>),
    Roster(Vec<(i64, String)>),
    ShotFx(DemoShotFx),
    Killfeed(String),
    MatchState(MatchStateSnapshot),
    Scoreboard(Vec<ScoreboardEntry>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DemoFrame {
    pub tick: u32,
    pub event: DemoEvent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DemoSummary {
    pub header: DemoHeader,
    pub frame_count: usize,
    pub start_tick: u32,
    pub end_tick: u32,
    pub duration_sec: f32,
    pub truncated_tail: bool,
}

pub struct DemoEncoder;

impl DemoEncoder {
    pub fn encode_header(header: &DemoHeader) -> Vec<u8> {
        let mut out = Vec::with_capacity(88);
        out.extend_from_slice(&DEMO_MAGIC);
        out.extend_from_slice(&header.format_version.to_le_bytes());
        out.extend_from_slice(&header.protocol_version.to_le_bytes());
        out.extend_from_slice(&header.tick_rate.to_le_bytes());
        out.extend_from_slice(&header.weapon_content_hash.to_le_bytes());
        out.push(header.match_config.mode_id);
        out.extend_from_slice(&header.match_config.score_limit.to_le_bytes());
        out.extend_from_slice(&header.match_config.match_duration_sec.to_le_bytes());
        out.extend_from_slice(&header.match_config.warmup_duration_sec.to_le_bytes());
        out.extend_from_slice(&header.match_config.countdown_duration_sec.to_le_bytes());
        out.extend_from_slice(&header.match_config.post_match_duration_sec.to_le_bytes());
        out.push(header.match_config.min_players);
        write_str(&mut out, &header.server_name, MAX_DEMO_SERVER_NAME_BYTES);
        write_str(&mut out, &header.map_id, MAX_MAP_ID_BYTES);
        out
    }

    fn write_frame(frame: &DemoFrame, out: &mut Vec<u8>) {
        let (tag, payload) = encode_event_payload(&frame.event);
        out.reserve(9 + payload.len());
        out.extend_from_slice(&frame.tick.to_le_bytes());
        out.push(tag);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
    }

    pub fn encode_frame(frame: &DemoFrame) -> Vec<u8> {
        let mut out = Vec::new();
        Self::write_frame(frame, &mut out);
        out
    }

    pub fn encode_recording(header: &DemoHeader, frames: &[DemoFrame]) -> Vec<u8> {
        let mut out = Self::encode_header(header);
        for frame in frames {
            Self::write_frame(frame, &mut out);
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct DemoRecording {
    pub header: DemoHeader,
    pub frames: Vec<DemoFrame>,
    pub keyframe_indices: Vec<(u32, usize)>,
    pub start_tick: u32,
    pub end_tick: u32,
    pub truncated_tail: bool,
}

impl DemoRecording {
    pub fn decode_bytes(data: &[u8]) -> Result<Self, DemoError> {
        Self::decode_bytes_inner(data, None)
    }

    pub fn decode_bytes_with_weapon_hash(
        data: &[u8],
        expected_weapon_hash: u64,
    ) -> Result<Self, DemoError> {
        Self::decode_bytes_inner(data, Some(expected_weapon_hash))
    }

    fn decode_bytes_inner(
        data: &[u8],
        expected_weapon_hash: Option<u64>,
    ) -> Result<Self, DemoError> {
        if data.len() > MAX_DEMO_FILE_BYTES {
            return Err(DemoError::FileTooLarge {
                max: MAX_DEMO_FILE_BYTES,
                actual: data.len(),
            });
        }
        let mut cur = Cursor::new(data);
        let header = decode_header(&mut cur)?;
        if let Some(expected) = expected_weapon_hash {
            header.validate_weapon_hash(expected)?;
        }

        let mut frames = Vec::new();
        let mut keyframe_indices = Vec::new();
        let mut truncated_tail = false;
        let mut last_tick: Option<u32> = None;

        while cur.remaining() > 0 {
            if cur.remaining() < 9 {
                truncated_tail = true;
                break;
            }
            let tick = cur.read_u32().map_err(DemoError::ProtocolDecode)?;
            let tag = cur.read_u8().map_err(DemoError::ProtocolDecode)?;
            let payload_len = cur.read_u32().map_err(DemoError::ProtocolDecode)? as usize;
            if payload_len > MAX_DEMO_FRAME_BYTES {
                return Err(DemoError::FrameTooLarge {
                    max: MAX_DEMO_FRAME_BYTES,
                    actual: payload_len,
                });
            }
            if cur.remaining() < payload_len {
                truncated_tail = true;
                break;
            }
            let payload = cur
                .read_slice(payload_len)
                .map_err(DemoError::ProtocolDecode)?;
            let event = decode_event_payload(tag, payload)?;
            if let Some(prev) = last_tick
                && tick < prev
            {
                return Err(DemoError::NonMonotonicTick { prev, tick });
            }
            last_tick = Some(tick);
            if matches!(event, DemoEvent::KeyframeSnapshot(_)) {
                keyframe_indices.push((tick, frames.len()));
            }
            frames.push(DemoFrame { tick, event });
        }

        if frames.is_empty() {
            return Err(DemoError::EmptyRecording);
        }

        let start_tick = frames.first().map_or(0, |f| f.tick);
        let end_tick = frames.last().map_or(start_tick, |f| f.tick);

        Ok(Self {
            header,
            frames,
            keyframe_indices,
            start_tick,
            end_tick,
            truncated_tail,
        })
    }

    pub fn inspect_summary(data: &[u8]) -> Result<DemoSummary, DemoError> {
        let rec = Self::decode_bytes(data)?;
        Ok(rec.summary())
    }

    pub fn summary(&self) -> DemoSummary {
        let span = self.end_tick.saturating_sub(self.start_tick);
        let duration_sec = span as f32 / f32::from(self.header.tick_rate.max(1));
        DemoSummary {
            header: self.header.clone(),
            frame_count: self.frames.len(),
            start_tick: self.start_tick,
            end_tick: self.end_tick,
            duration_sec,
            truncated_tail: self.truncated_tail,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DemoPlaybackStep {
    pub snapshots: Vec<WorldSnapshot>,
    pub roster: Option<Vec<(i64, String)>>,
    pub shot_fx: Vec<DemoShotFx>,
    pub killfeed: Vec<String>,
    pub match_state: Option<MatchStateSnapshot>,
    pub scoreboard: Option<Vec<ScoreboardEntry>>,
    pub reset_world: bool,
}

pub struct DemoPlayer {
    recording: DemoRecording,
    decoder: SnapshotHistory,
    next_frame_idx: usize,
    render_tick: f64,
    playing: bool,
    speed: f32,
}

impl DemoPlayer {
    pub fn new(recording: DemoRecording) -> Self {
        let start = f64::from(recording.start_tick);
        Self {
            recording,
            decoder: SnapshotHistory::new(SnapshotHistory::DEFAULT_CAPACITY),
            next_frame_idx: 0,
            render_tick: start,
            playing: true,
            speed: 1.0,
        }
    }

    pub fn header(&self) -> &DemoHeader {
        &self.recording.header
    }

    pub fn start_tick(&self) -> u32 {
        self.recording.start_tick
    }

    pub fn end_tick(&self) -> u32 {
        self.recording.end_tick
    }

    pub fn total_ticks(&self) -> u32 {
        self.recording
            .end_tick
            .saturating_sub(self.recording.start_tick)
    }

    pub fn current_tick(&self) -> u32 {
        (self.render_tick.floor() as u32)
            .clamp(self.recording.start_tick, self.recording.end_tick)
    }

    pub fn current_render_tick(&self) -> f64 {
        self.render_tick
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    pub fn toggle_pause(&mut self) -> bool {
        self.playing = !self.playing;
        self.playing
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.speed = speed.clamp(0.1, 4.0);
        }
    }

    /// Seeks cleanly to `target_tick` using the nearest preceding keyframe + deltas,
    /// restoring exact world poses, roster, match phase, and scoreboard without replaying
    /// historical tracers or killfeed spam.
    pub fn seek_to_tick(&mut self, target_tick: u32) -> DemoPlaybackStep {
        let target = target_tick.clamp(self.recording.start_tick, self.recording.end_tick);
        let mut step = DemoPlaybackStep {
            reset_world: true,
            ..DemoPlaybackStep::default()
        };

        self.decoder.clear();

        // Find first frame strictly after `target`
        let end_exclusive = self
            .recording
            .frames
            .partition_point(|f| f.tick <= target);

        // Scan metadata in reverse up to `target` so each state is cloned at most once per seek.
        for frame in self.recording.frames[..end_exclusive].iter().rev() {
            match &frame.event {
                DemoEvent::Roster(r) if step.roster.is_none() => step.roster = Some(r.clone()),
                DemoEvent::MatchState(ms) if step.match_state.is_none() => {
                    step.match_state = Some(*ms);
                }
                DemoEvent::Scoreboard(sb) if step.scoreboard.is_none() => {
                    step.scoreboard = Some(sb.clone());
                }
                _ => {}
            }
            if step.roster.is_some() && step.match_state.is_some() && step.scoreboard.is_some() {
                break;
            }
        }

        // Jump to nearest keyframe <= target (or frame 0 if none) and decode snapshots forward
        let kf_pos = self
            .recording
            .keyframe_indices
            .partition_point(|&(t, _)| t <= target);
        let start_idx = if kf_pos > 0 {
            self.recording.keyframe_indices[kf_pos - 1].1
        } else {
            0
        };

        let mut latest_pair: Vec<WorldSnapshot> = Vec::with_capacity(2);
        for frame in &self.recording.frames[start_idx..end_exclusive] {
            match &frame.event {
                DemoEvent::KeyframeSnapshot(bytes) | DemoEvent::DeltaSnapshot(bytes) => {
                    if let Ok(Some(snap)) = self.decoder.decode_and_apply(bytes) {
                        if latest_pair.len() == 2 {
                            latest_pair.remove(0);
                        }
                        latest_pair.push(snap);
                    }
                }
                _ => {}
            }
        }
        step.snapshots = latest_pair;

        self.render_tick = f64::from(target);
        self.next_frame_idx = end_exclusive;
        if target >= self.recording.end_tick {
            self.playing = false;
        }
        step
    }

    pub fn advance(&mut self, dt_sec: f64) -> DemoPlaybackStep {
        let mut step = DemoPlaybackStep::default();
        if !self.playing || !dt_sec.is_finite() || dt_sec < 0.0 {
            return step;
        }

        let tick_rate = f64::from(self.recording.header.tick_rate.max(1));
        let end_tick_f = f64::from(self.recording.end_tick);
        self.render_tick =
            (self.render_tick + dt_sec * tick_rate * f64::from(self.speed)).min(end_tick_f);
        let target_tick = self.render_tick.floor() as u32;

        while self.next_frame_idx < self.recording.frames.len() {
            let frame = &self.recording.frames[self.next_frame_idx];
            if frame.tick > target_tick {
                break;
            }
            match &frame.event {
                DemoEvent::KeyframeSnapshot(bytes) | DemoEvent::DeltaSnapshot(bytes) => {
                    if let Ok(Some(snap)) = self.decoder.decode_and_apply(bytes) {
                        step.snapshots.push(snap);
                    }
                }
                DemoEvent::Roster(r) => step.roster = Some(r.clone()),
                DemoEvent::ShotFx(fx) => step.shot_fx.push(*fx),
                DemoEvent::Killfeed(msg) => step.killfeed.push(msg.clone()),
                DemoEvent::MatchState(ms) => step.match_state = Some(*ms),
                DemoEvent::Scoreboard(sb) => step.scoreboard = Some(sb.clone()),
            }
            self.next_frame_idx += 1;
        }

        if self.render_tick >= end_tick_f && self.next_frame_idx >= self.recording.frames.len() {
            self.playing = false;
        }
        step
    }
}

fn decode_header(cur: &mut Cursor<'_>) -> Result<DemoHeader, DemoError> {
    let magic = cur.read_slice(4).map_err(|_| DemoError::TruncatedHeader)?;
    if magic != DEMO_MAGIC {
        return Err(DemoError::InvalidMagic);
    }
    let format_version = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    if format_version != DEMO_FORMAT_VERSION {
        return Err(DemoError::UnsupportedVersion(format_version));
    }
    let protocol_version = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    if protocol_version != PROTOCOL_VERSION {
        return Err(DemoError::UnsupportedProtocolVersion {
            expected: PROTOCOL_VERSION,
            actual: protocol_version,
        });
    }
    let tick_rate = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    if tick_rate == 0 || tick_rate > 256 {
        return Err(DemoError::InvalidTickRate(tick_rate));
    }
    let weapon_content_hash = cur.read_u64().map_err(|_| DemoError::TruncatedHeader)?;
    let mode_id = cur.read_u8().map_err(|_| DemoError::TruncatedHeader)?;
    let score_limit = cur.read_i32().map_err(|_| DemoError::TruncatedHeader)?;
    let match_duration_sec = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    let warmup_duration_sec = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    let countdown_duration_sec = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    let post_match_duration_sec = cur.read_u16().map_err(|_| DemoError::TruncatedHeader)?;
    let min_players = cur.read_u8().map_err(|_| DemoError::TruncatedHeader)?;
    let server_name = cur
        .read_str(MAX_DEMO_SERVER_NAME_BYTES)
        .map_err(|_| DemoError::TruncatedHeader)?;
    let map_id = cur
        .read_str(MAX_MAP_ID_BYTES)
        .map_err(|_| DemoError::TruncatedHeader)?;
    if !is_valid_map_id_token(&map_id) {
        return Err(DemoError::ProtocolDecode(DecodeError::InvalidEnumValue(0)));
    }

    Ok(DemoHeader {
        format_version,
        protocol_version,
        tick_rate,
        weapon_content_hash,
        server_name,
        map_id,
        match_config: MatchConfig {
            mode_id,
            score_limit,
            match_duration_sec,
            warmup_duration_sec,
            countdown_duration_sec,
            post_match_duration_sec,
            min_players,
        },
    })
}

fn encode_event_payload(event: &DemoEvent) -> (u8, Cow<'_, [u8]>) {
    match event {
        DemoEvent::KeyframeSnapshot(bytes) => {
            (TAG_KEYFRAME_SNAPSHOT, Cow::Borrowed(bytes.as_slice()))
        }
        DemoEvent::DeltaSnapshot(bytes) => (TAG_DELTA_SNAPSHOT, Cow::Borrowed(bytes.as_slice())),
        DemoEvent::Roster(entries) => {
            let count = entries.len().min(MAX_ROSTER_ENTRIES);
            let mut out = Vec::with_capacity(2 + count * 18);
            out.extend_from_slice(&(count as u16).to_le_bytes());
            for (peer_id, name) in entries.iter().take(count) {
                out.extend_from_slice(&peer_id.to_le_bytes());
                write_str(&mut out, name, MAX_PLAYER_NAME_CHARS * 4);
            }
            (TAG_ROSTER, Cow::Owned(out))
        }
        DemoEvent::ShotFx(fx) => (
            TAG_SHOT_FX,
            Cow::Owned(ProtocolCodec::encode_server(&ServerMessage::ShotFx {
                shooter_peer_id: fx.shooter_peer_id,
                weapon_id: fx.weapon_id,
                start: fx.start,
                end: fx.end,
                hit_player: fx.hit_player,
            })),
        ),
        DemoEvent::Killfeed(message) => (
            TAG_KILLFEED,
            Cow::Owned(ProtocolCodec::encode_server(&ServerMessage::Killfeed {
                message: message.clone(),
            })),
        ),
        DemoEvent::MatchState(ms) => (
            TAG_MATCH_STATE,
            Cow::Owned(ProtocolCodec::encode_server(&ServerMessage::MatchState(
                *ms,
            ))),
        ),
        DemoEvent::Scoreboard(entries) => (
            TAG_SCOREBOARD,
            Cow::Owned(ProtocolCodec::encode_server(&ServerMessage::Scoreboard {
                entries: entries.clone(),
            })),
        ),
    }
}

fn decode_event_payload(tag: u8, payload: &[u8]) -> Result<DemoEvent, DemoError> {
    match tag {
        TAG_KEYFRAME_SNAPSHOT => Ok(DemoEvent::KeyframeSnapshot(payload.to_vec())),
        TAG_DELTA_SNAPSHOT => Ok(DemoEvent::DeltaSnapshot(payload.to_vec())),
        TAG_ROSTER => {
            let mut cur = Cursor::new(payload);
            let count = usize::from(cur.read_u16().map_err(DemoError::ProtocolDecode)?);
            if count > MAX_ROSTER_ENTRIES {
                return Err(DemoError::ProtocolDecode(DecodeError::InvalidLength {
                    expected: MAX_ROSTER_ENTRIES,
                    actual: count,
                }));
            }
            let mut roster = Vec::with_capacity(count);
            for _ in 0..count {
                let peer_id = cur.read_i64().map_err(DemoError::ProtocolDecode)?;
                let raw_name = cur
                    .read_str(MAX_PLAYER_NAME_CHARS * 4)
                    .map_err(DemoError::ProtocolDecode)?;
                roster.push((peer_id, sanitize_player_name(&raw_name, peer_id)));
            }
            cur.finish().map_err(DemoError::ProtocolDecode)?;
            Ok(DemoEvent::Roster(roster))
        }
        TAG_SHOT_FX | TAG_KILLFEED | TAG_MATCH_STATE | TAG_SCOREBOARD => {
            let msg = ProtocolCodec::try_decode_server(payload).map_err(DemoError::ProtocolDecode)?;
            match (tag, msg) {
                (
                    TAG_SHOT_FX,
                    ServerMessage::ShotFx {
                        shooter_peer_id,
                        weapon_id,
                        start,
                        end,
                        hit_player,
                    },
                ) => Ok(DemoEvent::ShotFx(DemoShotFx {
                    shooter_peer_id,
                    weapon_id,
                    start,
                    end,
                    hit_player,
                })),
                (TAG_KILLFEED, ServerMessage::Killfeed { message }) => {
                    Ok(DemoEvent::Killfeed(message))
                }
                (TAG_MATCH_STATE, ServerMessage::MatchState(ms)) => Ok(DemoEvent::MatchState(ms)),
                (TAG_SCOREBOARD, ServerMessage::Scoreboard { entries }) => {
                    Ok(DemoEvent::Scoreboard(entries))
                }
                _ => Err(DemoError::UnknownEventTag(tag)),
            }
        }
        _ => Err(DemoError::UnknownEventTag(tag)),
    }
}
