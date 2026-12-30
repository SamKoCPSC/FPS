use std::collections::{BTreeMap, VecDeque};
use std::f32::consts::PI;

use crate::{DecodeError, PlayerSnapshot, Vec3, WorldSnapshot, wrap_angle};

const POS_SCALE: f32 = 250.0; // 4 mm resolution, ±131.068 m range
const VEL_SCALE: f32 = 100.0; // 0.01 m/s resolution, ±327.67 m/s range
const YAW_SCALE: f32 = 32_767.0 / PI;
const PITCH_SCALE: f32 = 32_767.0 / (PI * 0.5);

const MASK_LAST_INPUT: u16 = 1 << 0;
const MASK_POS: u16 = 1 << 1;
const MASK_VEL: u16 = 1 << 2;
const MASK_LOOK: u16 = 1 << 3;
const MASK_FLAGS: u16 = 1 << 4;
const MASK_HEALTH: u16 = 1 << 5;
const MASK_KILLS_DEATHS: u16 = 1 << 6;
const MASK_BUF_DEPTH: u16 = 1 << 7;
const MASK_ECHO_TIME: u16 = 1 << 8;
const MASK_ALL: u16 = 0x01FF;

const FLAG_GROUNDED: u8 = 1 << 0;
const FLAG_ALIVE: u8 = 1 << 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct QuantizedPlayer {
    last_processed_input_tick: u32,
    pos: [i16; 3],
    vel: [i16; 3],
    yaw: i16,
    pitch: i16,
    flags: u8,
    health: i16,
    kills: u16,
    deaths: u16,
    server_input_buffer_depth: u8,
    echoed_client_time_ms: u32,
}

impl QuantizedPlayer {
    fn from_snapshot(s: &PlayerSnapshot) -> Option<Self> {
        if !s.position.is_finite()
            || !s.velocity.is_finite()
            || !s.yaw.is_finite()
            || !s.pitch.is_finite()
        {
            return None;
        }
        let flags = (u8::from(s.is_grounded) * FLAG_GROUNDED) | (u8::from(s.is_alive) * FLAG_ALIVE);
        Some(Self {
            last_processed_input_tick: s.last_processed_input_tick,
            pos: [
                quantize_i16(s.position.x, POS_SCALE),
                quantize_i16(s.position.y, POS_SCALE),
                quantize_i16(s.position.z, POS_SCALE),
            ],
            vel: [
                quantize_i16(s.velocity.x, VEL_SCALE),
                quantize_i16(s.velocity.y, VEL_SCALE),
                quantize_i16(s.velocity.z, VEL_SCALE),
            ],
            yaw: quantize_i16(wrap_angle(s.yaw), YAW_SCALE),
            pitch: quantize_i16(s.pitch.clamp(-PI * 0.5, PI * 0.5), PITCH_SCALE),
            flags,
            health: s.health.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            kills: s.kills.clamp(0, i32::from(u16::MAX)) as u16,
            deaths: s.deaths.clamp(0, i32::from(u16::MAX)) as u16,
            server_input_buffer_depth: s.server_input_buffer_depth,
            echoed_client_time_ms: s.echoed_client_time_ms,
        })
    }

    fn to_snapshot(self, peer_id: i64, server_tick: u32) -> PlayerSnapshot {
        PlayerSnapshot {
            peer_id,
            server_tick,
            last_processed_input_tick: self.last_processed_input_tick,
            position: Vec3::new(
                f32::from(self.pos[0]) / POS_SCALE,
                f32::from(self.pos[1]) / POS_SCALE,
                f32::from(self.pos[2]) / POS_SCALE,
            ),
            velocity: Vec3::new(
                f32::from(self.vel[0]) / VEL_SCALE,
                f32::from(self.vel[1]) / VEL_SCALE,
                f32::from(self.vel[2]) / VEL_SCALE,
            ),
            yaw: f32::from(self.yaw) / YAW_SCALE,
            pitch: f32::from(self.pitch) / PITCH_SCALE,
            is_grounded: (self.flags & FLAG_GROUNDED) != 0,
            health: i32::from(self.health),
            is_alive: (self.flags & FLAG_ALIVE) != 0,
            kills: i32::from(self.kills),
            deaths: i32::from(self.deaths),
            server_input_buffer_depth: self.server_input_buffer_depth,
            echoed_client_time_ms: self.echoed_client_time_ms,
        }
    }

    fn diff_mask(&self, base: &Self) -> u16 {
        let mut mask = 0u16;
        if self.last_processed_input_tick != base.last_processed_input_tick {
            mask |= MASK_LAST_INPUT;
        }
        if self.pos != base.pos {
            mask |= MASK_POS;
        }
        if self.vel != base.vel {
            mask |= MASK_VEL;
        }
        if self.yaw != base.yaw || self.pitch != base.pitch {
            mask |= MASK_LOOK;
        }
        if self.flags != base.flags {
            mask |= MASK_FLAGS;
        }
        if self.health != base.health {
            mask |= MASK_HEALTH;
        }
        if self.kills != base.kills || self.deaths != base.deaths {
            mask |= MASK_KILLS_DEATHS;
        }
        if self.server_input_buffer_depth != base.server_input_buffer_depth {
            mask |= MASK_BUF_DEPTH;
        }
        if self.echoed_client_time_ms != base.echoed_client_time_ms {
            mask |= MASK_ECHO_TIME;
        }
        mask
    }

    fn write_fields(&self, mask: u16, out: &mut Vec<u8>) {
        if (mask & MASK_LAST_INPUT) != 0 {
            out.extend_from_slice(&self.last_processed_input_tick.to_le_bytes());
        }
        if (mask & MASK_POS) != 0 {
            for axis in self.pos {
                out.extend_from_slice(&axis.to_le_bytes());
            }
        }
        if (mask & MASK_VEL) != 0 {
            for axis in self.vel {
                out.extend_from_slice(&axis.to_le_bytes());
            }
        }
        if (mask & MASK_LOOK) != 0 {
            out.extend_from_slice(&self.yaw.to_le_bytes());
            out.extend_from_slice(&self.pitch.to_le_bytes());
        }
        if (mask & MASK_FLAGS) != 0 {
            out.push(self.flags);
        }
        if (mask & MASK_HEALTH) != 0 {
            out.extend_from_slice(&self.health.to_le_bytes());
        }
        if (mask & MASK_KILLS_DEATHS) != 0 {
            out.extend_from_slice(&self.kills.to_le_bytes());
            out.extend_from_slice(&self.deaths.to_le_bytes());
        }
        if (mask & MASK_BUF_DEPTH) != 0 {
            out.push(self.server_input_buffer_depth);
        }
        if (mask & MASK_ECHO_TIME) != 0 {
            out.extend_from_slice(&self.echoed_client_time_ms.to_le_bytes());
        }
    }

    fn read_fields(&mut self, mask: u16, cur: &mut ByteReader<'_>) -> Result<(), DecodeError> {
        if (mask & MASK_LAST_INPUT) != 0 {
            self.last_processed_input_tick = cur.read_u32()?;
        }
        if (mask & MASK_POS) != 0 {
            self.pos = [cur.read_i16()?, cur.read_i16()?, cur.read_i16()?];
        }
        if (mask & MASK_VEL) != 0 {
            self.vel = [cur.read_i16()?, cur.read_i16()?, cur.read_i16()?];
        }
        if (mask & MASK_LOOK) != 0 {
            self.yaw = cur.read_i16()?;
            self.pitch = cur.read_i16()?;
        }
        if (mask & MASK_FLAGS) != 0 {
            self.flags = cur.read_u8()? & (FLAG_GROUNDED | FLAG_ALIVE);
        }
        if (mask & MASK_HEALTH) != 0 {
            self.health = cur.read_i16()?;
        }
        if (mask & MASK_KILLS_DEATHS) != 0 {
            self.kills = cur.read_u16()?;
            self.deaths = cur.read_u16()?;
        }
        if (mask & MASK_BUF_DEPTH) != 0 {
            self.server_input_buffer_depth = cur.read_u8()?;
        }
        if (mask & MASK_ECHO_TIME) != 0 {
            self.echoed_client_time_ms = cur.read_u32()?;
        }
        Ok(())
    }
}

/// Fixed-point quantized + per-peer baseline delta snapshot ring buffer.
/// Stores bit-for-bit identical quantized states on both server and client to prevent drift.
pub struct SnapshotHistory {
    entries: VecDeque<(u32, BTreeMap<i64, QuantizedPlayer>)>,
    max_entries: usize,
}

impl SnapshotHistory {
    pub const DEFAULT_CAPACITY: usize = 32;
    const HEADER_SIZE: usize = 11; // server_tick (4) + baseline_tick (4) + removed_count (1) + changed_count (2)

    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(2);
        Self {
            entries: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Quantizes and records a server snapshot so subsequent per-peer deltas match client baselines exactly.
    pub fn record_server_snapshot(&mut self, server_tick: u32, players: &[PlayerSnapshot]) {
        let mut map = BTreeMap::new();
        for snap in players {
            if let Some(q) = QuantizedPlayer::from_snapshot(snap) {
                map.insert(snap.peer_id, q);
            }
        }
        self.push_entry(server_tick, map);
    }

    /// Encodes `server_tick` for a peer whose latest acknowledged snapshot is `acked_server_tick`.
    /// Falls back automatically to a full baseline (`baseline_tick = 0`) when the ACK is missing or evicted.
    pub fn encode_for_peer(&self, server_tick: u32, acked_server_tick: u32) -> Vec<u8> {
        let Some(current) = self.find_tick(server_tick) else {
            return Vec::new();
        };

        let baseline = if acked_server_tick != 0 && acked_server_tick < server_tick {
            self.find_tick(acked_server_tick)
        } else {
            None
        };

        let (baseline_tick, removed, changed): (u32, Vec<i64>, Vec<(i64, u16, QuantizedPlayer)>) =
            match baseline {
                Some(base) => {
                    let removed = base
                        .keys()
                        .copied()
                        .filter(|id| !current.contains_key(id))
                        .collect();
                    let changed = current
                        .iter()
                        .filter_map(|(&id, &cur)| {
                            let mask = match base.get(&id) {
                                Some(prev) => cur.diff_mask(prev),
                                None => MASK_ALL,
                            };
                            (mask != 0).then_some((id, mask, cur))
                        })
                        .collect();
                    (acked_server_tick, removed, changed)
                }
                None => {
                    let all = current
                        .iter()
                        .map(|(&id, &cur)| (id, MASK_ALL, cur))
                        .collect();
                    (0, Vec::new(), all)
                }
            };

        let mut out = Vec::with_capacity(
            Self::HEADER_SIZE + removed.len() * 8 + changed.len() * 24,
        );
        out.extend_from_slice(&server_tick.to_le_bytes());
        out.extend_from_slice(&baseline_tick.to_le_bytes());
        out.push(removed.len().min(usize::from(u8::MAX)) as u8);
        out.extend_from_slice(&(changed.len().min(usize::from(u16::MAX)) as u16).to_le_bytes());

        for id in removed.into_iter().take(usize::from(u8::MAX)) {
            out.extend_from_slice(&id.to_le_bytes());
        }
        for (id, mask, q) in changed.into_iter().take(usize::from(u16::MAX)) {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&mask.to_le_bytes());
            q.write_fields(mask, &mut out);
        }
        out
    }

    /// Decodes a baseline or delta snapshot against client history.
    /// Returns `Ok(None)` when a delta references an unknown/evicted `baseline_tick` (caller ignores
    /// it and awaits automatic server full-baseline fallback).
    pub fn decode_and_apply(&mut self, bytes: &[u8]) -> Result<Option<WorldSnapshot>, DecodeError> {
        if bytes.len() < Self::HEADER_SIZE {
            return Err(DecodeError::InvalidLength {
                expected: Self::HEADER_SIZE,
                actual: bytes.len(),
            });
        }

        let mut cur = ByteReader::new(bytes);
        let server_tick = cur.read_u32()?;
        let baseline_tick = cur.read_u32()?;
        let removed_count = usize::from(cur.read_u8()?);
        let changed_count = usize::from(cur.read_u16()?);

        let mut state = if baseline_tick == 0 {
            BTreeMap::new()
        } else {
            let Some(base) = self.find_tick(baseline_tick) else {
                return Ok(None);
            };
            base.clone()
        };

        for _ in 0..removed_count {
            let peer_id = cur.read_i64()?;
            state.remove(&peer_id);
        }

        for _ in 0..changed_count {
            let peer_id = cur.read_i64()?;
            let mask = cur.read_u16()?;
            if (mask & !MASK_ALL) != 0 {
                return Err(DecodeError::InvalidLength {
                    expected: usize::from(MASK_ALL),
                    actual: usize::from(mask),
                });
            }
            let entry = match state.get_mut(&peer_id) {
                Some(existing) => existing,
                None => {
                    if mask != MASK_ALL {
                        return Err(DecodeError::InvalidLength {
                            expected: usize::from(MASK_ALL),
                            actual: usize::from(mask),
                        });
                    }
                    state.entry(peer_id).or_default()
                }
            };
            entry.read_fields(mask, &mut cur)?;
        }

        cur.finish()?;

        let players: Vec<PlayerSnapshot> = state
            .iter()
            .map(|(&peer_id, &q)| q.to_snapshot(peer_id, server_tick))
            .collect();
        self.push_entry(server_tick, state);

        Ok(Some(WorldSnapshot {
            server_tick,
            players,
        }))
    }

    fn find_tick(&self, tick: u32) -> Option<&BTreeMap<i64, QuantizedPlayer>> {
        self.entries
            .iter()
            .rev()
            .find(|(t, _)| *t == tick)
            .map(|(_, map)| map)
    }

    fn push_entry(&mut self, server_tick: u32, map: BTreeMap<i64, QuantizedPlayer>) {
        if let Some((last_tick, last_map)) = self.entries.back_mut()
            && *last_tick == server_tick
        {
            *last_map = map;
            return;
        }
        self.entries.push_back((server_tick, map));
        while self.entries.len() > self.max_entries {
            self.entries.pop_front();
        }
    }
}

#[inline]
fn quantize_i16(val: f32, scale: f32) -> i16 {
    (val * scale)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.saturating_add(len);
        if end > self.data.len() {
            return Err(DecodeError::InvalidLength {
                expected: end,
                actual: self.data.len(),
            });
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, DecodeError> {
        let s = self.read_slice(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, DecodeError> {
        let s = self.read_slice(2)?;
        Ok(i16::from_le_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, DecodeError> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i64(&mut self) -> Result<i64, DecodeError> {
        let s = self.read_slice(8)?;
        Ok(i64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn finish(&self) -> Result<(), DecodeError> {
        if self.pos != self.data.len() {
            return Err(DecodeError::InvalidLength {
                expected: self.pos,
                actual: self.data.len(),
            });
        }
        Ok(())
    }
}
