use std::f32::consts::TAU;

use crate::{SimConfig, Vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    InvalidLength { expected: usize, actual: usize },
    InvalidCommandCount { count: u8 },
    UnknownMessageTag(u8),
    PacketTooLarge { max: usize, actual: usize },
    InvalidUtf8,
    StringTooLong { max: usize, actual: usize },
    NonFiniteFloat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputButtons(u8);

impl InputButtons {
    pub const NONE: Self = Self(0);
    pub const JUMP: Self = Self(1 << 0);
    pub const FIRE: Self = Self(1 << 1);
    const VALID_MASK: u8 = Self::JUMP.0 | Self::FIRE.0;

    #[inline]
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::VALID_MASK)
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) != 0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self((self.0 | other.0) & Self::VALID_MASK)
    }
}

/// Compact 25-byte per-tick input command sent from client to server and buffered for prediction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerInputCmd {
    pub tick: u32,
    pub client_view_tick: u32,
    pub move_right: f32,
    pub move_forward: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub buttons: InputButtons,
}

impl PlayerInputCmd {
    pub const WIRE_SIZE: usize = 25;

    pub fn to_bytes(self) -> [u8; Self::WIRE_SIZE] {
        let mut buf = [0u8; Self::WIRE_SIZE];
        buf[0..4].copy_from_slice(&self.tick.to_le_bytes());
        buf[4..8].copy_from_slice(&self.client_view_tick.to_le_bytes());
        buf[8..12].copy_from_slice(&self.move_right.to_le_bytes());
        buf[12..16].copy_from_slice(&self.move_forward.to_le_bytes());
        buf[16..20].copy_from_slice(&self.yaw.to_le_bytes());
        buf[20..24].copy_from_slice(&self.pitch.to_le_bytes());
        buf[24] = self.buttons.bits();
        buf
    }

    pub fn try_from_bytes(data: &[u8], config: &SimConfig) -> Result<Self, DecodeError> {
        if data.len() != Self::WIRE_SIZE {
            return Err(DecodeError::InvalidLength {
                expected: Self::WIRE_SIZE,
                actual: data.len(),
            });
        }

        let tick = read_u32(data, 0);
        let client_view_tick = read_u32(data, 4);
        let move_right = read_f32(data, 8);
        let move_forward = read_f32(data, 12);
        let yaw = read_f32(data, 16);
        let pitch = read_f32(data, 20);
        let buttons = InputButtons::from_bits_truncate(data[24]);

        if !move_right.is_finite()
            || !move_forward.is_finite()
            || !yaw.is_finite()
            || !pitch.is_finite()
        {
            return Err(DecodeError::NonFiniteFloat);
        }

        Ok(Self {
            tick,
            client_view_tick,
            move_right: move_right.clamp(-1.0, 1.0),
            move_forward: move_forward.clamp(-1.0, 1.0),
            yaw: wrap_angle(yaw),
            pitch: pitch.clamp(-config.max_pitch_rad, config.max_pitch_rad),
            buttons,
        })
    }
}

/// Redundant client input packet carrying up to `MAX_COMMANDS` recent commands plus a client timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct InputPacket {
    pub client_send_time_ms: u32,
    pub commands: Vec<PlayerInputCmd>,
}

pub struct InputPacketCodec;

impl InputPacketCodec {
    pub const HEADER_SIZE: usize = 5;
    pub const MAX_COMMANDS: usize = 4;

    pub fn encode(client_send_time_ms: u32, commands: &[PlayerInputCmd]) -> Vec<u8> {
        let count = commands.len().min(Self::MAX_COMMANDS);
        let mut out = Vec::with_capacity(Self::HEADER_SIZE + count * PlayerInputCmd::WIRE_SIZE);
        out.extend_from_slice(&client_send_time_ms.to_le_bytes());
        out.push(count as u8);
        for cmd in &commands[commands.len().saturating_sub(count)..] {
            out.extend_from_slice(&cmd.to_bytes());
        }
        out
    }

    pub fn try_decode(data: &[u8], config: &SimConfig) -> Result<InputPacket, DecodeError> {
        if data.len() < Self::HEADER_SIZE {
            return Err(DecodeError::InvalidLength {
                expected: Self::HEADER_SIZE,
                actual: data.len(),
            });
        }

        let client_send_time_ms = read_u32(data, 0);
        let count = data[4];
        if count == 0 || usize::from(count) > Self::MAX_COMMANDS {
            return Err(DecodeError::InvalidCommandCount { count });
        }

        let expected = Self::HEADER_SIZE + usize::from(count) * PlayerInputCmd::WIRE_SIZE;
        if data.len() != expected {
            return Err(DecodeError::InvalidLength {
                expected,
                actual: data.len(),
            });
        }

        let commands = data[Self::HEADER_SIZE..]
            .as_chunks::<{ PlayerInputCmd::WIRE_SIZE }>()
            .0
            .iter()
            .map(|chunk| PlayerInputCmd::try_from_bytes(chunk, config))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(InputPacket {
            client_send_time_ms,
            commands,
        })
    }
}

/// Authoritative 67-byte per-player state broadcast in server world snapshots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerSnapshot {
    pub peer_id: i64,
    pub server_tick: u32,
    pub last_processed_input_tick: u32,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub is_grounded: bool,
    pub health: i32,
    pub is_alive: bool,
    pub kills: i32,
    pub deaths: i32,
    pub server_input_buffer_depth: u8,
    pub echoed_client_time_ms: u32,
}

impl PlayerSnapshot {
    pub const WIRE_SIZE: usize = 67;

    fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.peer_id.to_le_bytes());
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.extend_from_slice(&self.last_processed_input_tick.to_le_bytes());
        out.extend_from_slice(&self.position.x.to_le_bytes());
        out.extend_from_slice(&self.position.y.to_le_bytes());
        out.extend_from_slice(&self.position.z.to_le_bytes());
        out.extend_from_slice(&self.velocity.x.to_le_bytes());
        out.extend_from_slice(&self.velocity.y.to_le_bytes());
        out.extend_from_slice(&self.velocity.z.to_le_bytes());
        out.extend_from_slice(&self.yaw.to_le_bytes());
        out.extend_from_slice(&self.pitch.to_le_bytes());
        out.push(u8::from(self.is_grounded));
        out.extend_from_slice(&self.health.to_le_bytes());
        out.push(u8::from(self.is_alive));
        out.extend_from_slice(&self.kills.to_le_bytes());
        out.extend_from_slice(&self.deaths.to_le_bytes());
        out.push(self.server_input_buffer_depth);
        out.extend_from_slice(&self.echoed_client_time_ms.to_le_bytes());
    }

    fn try_read_from(slice: &[u8]) -> Result<Self, DecodeError> {
        let peer_id = read_i64(slice, 0);
        let server_tick = read_u32(slice, 8);
        let last_processed_input_tick = read_u32(slice, 12);
        let position = Vec3::new(read_f32(slice, 16), read_f32(slice, 20), read_f32(slice, 24));
        let velocity = Vec3::new(read_f32(slice, 28), read_f32(slice, 32), read_f32(slice, 36));
        let yaw = read_f32(slice, 40);
        let pitch = read_f32(slice, 44);
        let is_grounded = slice[48] != 0;
        let health = read_i32(slice, 49);
        let is_alive = slice[53] != 0;
        let kills = read_i32(slice, 54);
        let deaths = read_i32(slice, 58);
        let server_input_buffer_depth = slice[62];
        let echoed_client_time_ms = read_u32(slice, 63);

        if !position.is_finite() || !velocity.is_finite() || !yaw.is_finite() || !pitch.is_finite() {
            return Err(DecodeError::NonFiniteFloat);
        }

        Ok(Self {
            peer_id,
            server_tick,
            last_processed_input_tick,
            position,
            velocity,
            yaw: wrap_angle(yaw),
            pitch,
            is_grounded,
            health,
            is_alive,
            kills,
            deaths,
            server_input_buffer_depth,
            echoed_client_time_ms,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldSnapshot {
    pub server_tick: u32,
    pub players: Vec<PlayerSnapshot>,
}

pub struct SnapshotCodec;

impl SnapshotCodec {
    const HEADER_SIZE: usize = 6;

    pub fn encode(server_tick: u32, players: &[PlayerSnapshot]) -> Vec<u8> {
        let count = u16::try_from(players.len()).expect("snapshot exceeds u16::MAX players");
        let mut out = Vec::with_capacity(Self::HEADER_SIZE + players.len() * PlayerSnapshot::WIRE_SIZE);
        out.extend_from_slice(&server_tick.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        for p in players {
            p.write_to(&mut out);
        }
        out
    }

    pub fn try_decode(data: &[u8]) -> Result<WorldSnapshot, DecodeError> {
        if data.len() < Self::HEADER_SIZE {
            return Err(DecodeError::InvalidLength {
                expected: Self::HEADER_SIZE,
                actual: data.len(),
            });
        }

        let server_tick = read_u32(data, 0);
        let count = u16::from_le_bytes([data[4], data[5]]) as usize;
        let expected = Self::HEADER_SIZE + count * PlayerSnapshot::WIRE_SIZE;
        if data.len() != expected {
            return Err(DecodeError::InvalidLength {
                expected,
                actual: data.len(),
            });
        }

        let players = data[Self::HEADER_SIZE..]
            .as_chunks::<{ PlayerSnapshot::WIRE_SIZE }>()
            .0
            .iter()
            .map(|chunk| PlayerSnapshot::try_read_from(chunk))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(WorldSnapshot {
            server_tick,
            players,
        })
    }
}

#[inline]
pub fn wrap_angle(angle: f32) -> f32 {
    let mut wrapped = angle % TAU;
    if wrapped > std::f32::consts::PI {
        wrapped -= TAU;
    } else if wrapped < -std::f32::consts::PI {
        wrapped += TAU;
    }
    wrapped
}

#[inline]
fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_i32(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_i64(buf: &[u8], off: usize) -> i64 {
    i64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

#[inline]
fn read_f32(buf: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}
