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

/// Authoritative per-player simulation state (quantized and delta-encoded by `SnapshotHistory`).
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

#[derive(Debug, Clone, PartialEq)]
pub struct WorldSnapshot {
    pub server_tick: u32,
    pub players: Vec<PlayerSnapshot>,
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
fn read_f32(buf: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}
