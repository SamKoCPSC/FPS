use crate::{DecodeError, PlayerInputCmd, SimConfig, Vec3};

pub const PROTOCOL_VERSION: u16 = 2;
pub const MAX_PACKET_BYTES: usize = 4096;
pub const MAX_PLAYER_NAME_CHARS: usize = 16;
pub const MAX_PLAYER_NAME_BYTES: usize = MAX_PLAYER_NAME_CHARS * 4;
pub const MAX_TEXT_BYTES: usize = 160;
pub const MAX_ROSTER_ENTRIES: usize = 64;

const TAG_CLIENT_HELLO: u8 = 0x01;
const TAG_CLIENT_INPUT: u8 = 0x02;

const TAG_SERVER_WELCOME: u8 = 0x81;
const TAG_SERVER_KICK: u8 = 0x82;
const TAG_SERVER_SNAPSHOT: u8 = 0x83;
const TAG_SERVER_PLAYER_JOINED: u8 = 0x84;
const TAG_SERVER_PLAYER_LEFT: u8 = 0x85;
const TAG_SERVER_SHOT_FX: u8 = 0x86;
const TAG_SERVER_KILLFEED: u8 = 0x87;

#[derive(Debug, Clone, PartialEq)]
pub enum ClientMessage {
    Hello {
        protocol_version: u16,
        sim_tick_rate: u16,
        player_name: String,
    },
    Input {
        client_send_time_ms: u32,
        acked_server_tick: u32,
        commands: Vec<PlayerInputCmd>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Welcome {
        accepted: bool,
        protocol_version: u16,
        assigned_peer_id: i64,
        server_tick: u32,
        reason: String,
        roster: Vec<(i64, String)>,
    },
    Kick {
        reason: String,
    },
    /// Raw encoded delta-snapshot payload bytes (forwarded through client inbound simulator).
    Snapshot(Vec<u8>),
    PlayerJoined {
        peer_id: i64,
        name: String,
    },
    PlayerLeft {
        peer_id: i64,
    },
    ShotFx {
        start: Vec3,
        end: Vec3,
        hit_player: bool,
    },
    Killfeed {
        message: String,
    },
}

/// Strips control characters, trims whitespace, and caps length to `MAX_PLAYER_NAME_CHARS`,
/// preserving an empty string so the server can assign a per-peer fallback ID.
pub fn clean_player_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().chars().take(MAX_PLAYER_NAME_CHARS).collect()
}

/// Sanitizes an untrusted player display name: removes control chars, trims whitespace,
/// truncates safely to `MAX_PLAYER_NAME_CHARS`, and falls back to `Player_<short_id>` if empty.
pub fn sanitize_player_name(raw: &str, fallback_peer_id: i64) -> String {
    let truncated = clean_player_name(raw);
    if truncated.is_empty() {
        format!("Player_{}", fallback_peer_id.unsigned_abs() % 10_000)
    } else {
        truncated
    }
}

/// Extracts `--name=<value>` from CLI arguments, returning `None` if omitted or blank.
pub fn parse_player_name_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut found = None;
    for raw in args {
        if let Some(val) = raw.as_ref().strip_prefix("--name=") {
            let trimmed = clean_player_name(val);
            found = (!trimmed.is_empty()).then_some(trimmed);
        }
    }
    found
}

pub struct ProtocolCodec;

impl ProtocolCodec {
    pub const MAX_INPUT_COMMANDS: usize = 4;

    pub fn encode_client(msg: &ClientMessage) -> Vec<u8> {
        let mut out = Vec::new();
        match msg {
            ClientMessage::Hello {
                protocol_version,
                sim_tick_rate,
                player_name,
            } => {
                out.push(TAG_CLIENT_HELLO);
                out.extend_from_slice(&protocol_version.to_le_bytes());
                out.extend_from_slice(&sim_tick_rate.to_le_bytes());
                write_str(&mut out, player_name, MAX_PLAYER_NAME_BYTES);
            }
            ClientMessage::Input {
                client_send_time_ms,
                acked_server_tick,
                commands,
            } => {
                let count = commands.len().min(Self::MAX_INPUT_COMMANDS);
                out.reserve(10 + count * PlayerInputCmd::WIRE_SIZE);
                out.push(TAG_CLIENT_INPUT);
                out.extend_from_slice(&client_send_time_ms.to_le_bytes());
                out.extend_from_slice(&acked_server_tick.to_le_bytes());
                out.push(count as u8);
                for cmd in &commands[commands.len().saturating_sub(count)..] {
                    out.extend_from_slice(&cmd.to_bytes());
                }
            }
        }
        out
    }

    pub fn try_decode_client(data: &[u8], config: &SimConfig) -> Result<ClientMessage, DecodeError> {
        validate_packet_bounds(data)?;
        let mut cur = Cursor::new(data);
        let tag = cur.read_u8()?;
        let msg = match tag {
            TAG_CLIENT_HELLO => {
                let protocol_version = cur.read_u16()?;
                let sim_tick_rate = cur.read_u16()?;
                let player_name = cur.read_str(MAX_PLAYER_NAME_BYTES)?;
                ClientMessage::Hello {
                    protocol_version,
                    sim_tick_rate,
                    player_name,
                }
            }
            TAG_CLIENT_INPUT => {
                let client_send_time_ms = cur.read_u32()?;
                let acked_server_tick = cur.read_u32()?;
                let count = cur.read_u8()?;
                if count == 0 || usize::from(count) > Self::MAX_INPUT_COMMANDS {
                    return Err(DecodeError::InvalidCommandCount { count });
                }
                let cmd_bytes = cur.read_slice(usize::from(count) * PlayerInputCmd::WIRE_SIZE)?;
                let commands = cmd_bytes
                    .as_chunks::<{ PlayerInputCmd::WIRE_SIZE }>()
                    .0
                    .iter()
                    .map(|chunk| PlayerInputCmd::try_from_bytes(chunk, config))
                    .collect::<Result<Vec<_>, _>>()?;
                ClientMessage::Input {
                    client_send_time_ms,
                    acked_server_tick,
                    commands,
                }
            }
            other => return Err(DecodeError::UnknownMessageTag(other)),
        };
        cur.finish()?;
        Ok(msg)
    }

    pub fn encode_server(msg: &ServerMessage) -> Vec<u8> {
        let mut out = Vec::new();
        match msg {
            ServerMessage::Welcome {
                accepted,
                protocol_version,
                assigned_peer_id,
                server_tick,
                reason,
                roster,
            } => {
                out.push(TAG_SERVER_WELCOME);
                out.push(u8::from(*accepted));
                out.extend_from_slice(&protocol_version.to_le_bytes());
                out.extend_from_slice(&assigned_peer_id.to_le_bytes());
                out.extend_from_slice(&server_tick.to_le_bytes());
                write_str(&mut out, reason, MAX_TEXT_BYTES);
                let count = roster.len().min(MAX_ROSTER_ENTRIES);
                out.push(count as u8);
                for (peer_id, name) in roster.iter().take(count) {
                    out.extend_from_slice(&peer_id.to_le_bytes());
                    write_str(&mut out, name, MAX_PLAYER_NAME_BYTES);
                }
            }
            ServerMessage::Kick { reason } => {
                out.push(TAG_SERVER_KICK);
                write_str(&mut out, reason, MAX_TEXT_BYTES);
            }
            ServerMessage::Snapshot(payload) => {
                out.reserve(1 + payload.len());
                out.push(TAG_SERVER_SNAPSHOT);
                out.extend_from_slice(payload);
            }
            ServerMessage::PlayerJoined { peer_id, name } => {
                out.push(TAG_SERVER_PLAYER_JOINED);
                out.extend_from_slice(&peer_id.to_le_bytes());
                write_str(&mut out, name, MAX_PLAYER_NAME_BYTES);
            }
            ServerMessage::PlayerLeft { peer_id } => {
                out.push(TAG_SERVER_PLAYER_LEFT);
                out.extend_from_slice(&peer_id.to_le_bytes());
            }
            ServerMessage::ShotFx {
                start,
                end,
                hit_player,
            } => {
                out.reserve(26);
                out.push(TAG_SERVER_SHOT_FX);
                write_vec3(&mut out, *start);
                write_vec3(&mut out, *end);
                out.push(u8::from(*hit_player));
            }
            ServerMessage::Killfeed { message } => {
                out.push(TAG_SERVER_KILLFEED);
                write_str(&mut out, message, MAX_TEXT_BYTES);
            }
        }
        out
    }

    pub fn try_decode_server(data: &[u8]) -> Result<ServerMessage, DecodeError> {
        validate_packet_bounds(data)?;
        let mut cur = Cursor::new(data);
        let tag = cur.read_u8()?;
        let msg = match tag {
            TAG_SERVER_WELCOME => {
                let accepted = cur.read_u8()? != 0;
                let protocol_version = cur.read_u16()?;
                let assigned_peer_id = cur.read_i64()?;
                let server_tick = cur.read_u32()?;
                let reason = cur.read_str(MAX_TEXT_BYTES)?;
                let roster_count = usize::from(cur.read_u8()?);
                if roster_count > MAX_ROSTER_ENTRIES {
                    return Err(DecodeError::InvalidCommandCount {
                        count: roster_count as u8,
                    });
                }
                let mut roster = Vec::with_capacity(roster_count);
                for _ in 0..roster_count {
                    let peer_id = cur.read_i64()?;
                    let name = cur.read_str(MAX_PLAYER_NAME_BYTES)?;
                    roster.push((peer_id, name));
                }
                ServerMessage::Welcome {
                    accepted,
                    protocol_version,
                    assigned_peer_id,
                    server_tick,
                    reason,
                    roster,
                }
            }
            TAG_SERVER_KICK => {
                let reason = cur.read_str(MAX_TEXT_BYTES)?;
                ServerMessage::Kick { reason }
            }
            TAG_SERVER_SNAPSHOT => {
                let rest = cur.read_rest().to_vec();
                ServerMessage::Snapshot(rest)
            }
            TAG_SERVER_PLAYER_JOINED => {
                let peer_id = cur.read_i64()?;
                let name = cur.read_str(MAX_PLAYER_NAME_BYTES)?;
                ServerMessage::PlayerJoined { peer_id, name }
            }
            TAG_SERVER_PLAYER_LEFT => {
                let peer_id = cur.read_i64()?;
                ServerMessage::PlayerLeft { peer_id }
            }
            TAG_SERVER_SHOT_FX => {
                let start = cur.read_vec3()?;
                let end = cur.read_vec3()?;
                let hit_player = cur.read_u8()? != 0;
                if !start.is_finite() || !end.is_finite() {
                    return Err(DecodeError::NonFiniteFloat);
                }
                ServerMessage::ShotFx {
                    start,
                    end,
                    hit_player,
                }
            }
            TAG_SERVER_KILLFEED => {
                let message = cur.read_str(MAX_TEXT_BYTES)?;
                ServerMessage::Killfeed { message }
            }
            other => return Err(DecodeError::UnknownMessageTag(other)),
        };
        cur.finish()?;
        Ok(msg)
    }
}

fn validate_packet_bounds(data: &[u8]) -> Result<(), DecodeError> {
    if data.is_empty() {
        return Err(DecodeError::InvalidLength {
            expected: 1,
            actual: 0,
        });
    }
    if data.len() > MAX_PACKET_BYTES {
        return Err(DecodeError::PacketTooLarge {
            max: MAX_PACKET_BYTES,
            actual: data.len(),
        });
    }
    Ok(())
}

fn write_str(out: &mut Vec<u8>, s: &str, max_bytes: usize) {
    let mut end = s.len().min(max_bytes);
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &s.as_bytes()[..end];
    out.extend_from_slice(&(slice.len() as u16).to_le_bytes());
    out.extend_from_slice(slice);
}

fn write_vec3(out: &mut Vec<u8>, v: Vec3) {
    out.extend_from_slice(&v.x.to_le_bytes());
    out.extend_from_slice(&v.y.to_le_bytes());
    out.extend_from_slice(&v.z.to_le_bytes());
}

pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(crate) fn read_slice(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.saturating_add(len);
        if end > self.data.len() {
            return Err(DecodeError::InvalidLength {
                expected: end,
                actual: self.data.len(),
            });
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn read_rest(&mut self) -> &'a [u8] {
        let slice = &self.data[self.pos..];
        self.pos = self.data.len();
        slice
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.read_slice(1)?[0])
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, DecodeError> {
        let s = self.read_slice(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    pub(crate) fn read_i16(&mut self) -> Result<i16, DecodeError> {
        let s = self.read_slice(2)?;
        Ok(i16::from_le_bytes([s[0], s[1]]))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, DecodeError> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_i64(&mut self) -> Result<i64, DecodeError> {
        let s = self.read_slice(8)?;
        Ok(i64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32, DecodeError> {
        let s = self.read_slice(4)?;
        Ok(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_vec3(&mut self) -> Result<Vec3, DecodeError> {
        Ok(Vec3::new(self.read_f32()?, self.read_f32()?, self.read_f32()?))
    }

    fn read_str(&mut self, max_bytes: usize) -> Result<String, DecodeError> {
        let len = usize::from(self.read_u16()?);
        if len > max_bytes {
            return Err(DecodeError::StringTooLong {
                max: max_bytes,
                actual: len,
            });
        }
        let bytes = self.read_slice(len)?;
        std::str::from_utf8(bytes)
            .map(ToString::to_string)
            .map_err(|_| DecodeError::InvalidUtf8)
    }

    pub(crate) fn finish(&self) -> Result<(), DecodeError> {
        if self.pos != self.data.len() {
            return Err(DecodeError::InvalidLength {
                expected: self.pos,
                actual: self.data.len(),
            });
        }
        Ok(())
    }
}
