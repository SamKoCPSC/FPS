use std::f32::consts::TAU;

use crate::protocol::Cursor;
use crate::{SimConfig, Vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    InvalidLength { expected: usize, actual: usize },
    InvalidCommandCount { count: u8 },
    UnknownMessageTag(u8),
    InvalidEnumValue(u8),
    PacketTooLarge { max: usize, actual: usize },
    InvalidUtf8,
    StringTooLong { max: usize, actual: usize },
    NonFiniteFloat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputButtons(u16);

impl InputButtons {
    pub const NONE: Self = Self(0);
    pub const JUMP: Self = Self(1 << 0);
    pub const FIRE: Self = Self(1 << 1);
    pub const ADS: Self = Self(1 << 2);
    pub const RELOAD: Self = Self(1 << 3);
    pub const SPRINT: Self = Self(1 << 4);
    pub const ABILITY_PRIMARY: Self = Self(1 << 5);
    pub const WEAPON_SWITCH: Self = Self(1 << 6);
    pub const CROUCH: Self = Self(1 << 7);
    pub const PRONE: Self = Self(1 << 8);
    pub const MELEE: Self = Self(1 << 9);
    pub const DIVE: Self = Self(1 << 10);
    pub const LEAN_LEFT: Self = Self(1 << 11);
    pub const LEAN_RIGHT: Self = Self(1 << 12);
    const VALID_MASK: u16 = Self::JUMP.0
        | Self::FIRE.0
        | Self::ADS.0
        | Self::RELOAD.0
        | Self::SPRINT.0
        | Self::ABILITY_PRIMARY.0
        | Self::WEAPON_SWITCH.0
        | Self::CROUCH.0
        | Self::PRONE.0
        | Self::MELEE.0
        | Self::DIVE.0
        | Self::LEAN_LEFT.0
        | Self::LEAN_RIGHT.0;

    #[inline]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits & Self::VALID_MASK)
    }

    #[inline]
    pub const fn bits(self) -> u16 {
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

/// Exact sub-tick snapshot captured at the instant `FIRE` was triggered within a 64 Hz tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubTickShot {
    /// Intra-tick fire offset (`0..=255` maps to `fire_frac / 256.0` in `[0.0, 1.0)`).
    pub fire_frac: u8,
    /// Fractional interpolation offset added to `client_view_tick` (`0..=255` -> `[0.0, 1.0)`).
    pub view_frac: u8,
    /// Exact player yaw (radians) captured at the moment of the click.
    pub aim_yaw: f32,
    /// Exact player pitch (radians) captured at the moment of the click.
    pub aim_pitch: f32,
}

impl SubTickShot {
    pub const WIRE_SIZE: usize = 10;

    /// Quantizes a `[0.0, 1.0)` fraction into a `0..=255` sub-tick byte.
    #[inline]
    pub fn quantize_frac(frac: f64) -> u8 {
        if !frac.is_finite() {
            return 0;
        }
        (frac.clamp(0.0, 255.0 / 256.0) * 256.0).floor() as u8
    }
}

/// Per-tick input command sent from client to server and buffered for prediction.
/// Encodes as 26 bytes plain, +10 bytes when `FIRE` is set, and +1 byte when `WEAPON_SWITCH` is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerInputCmd {
    pub tick: u32,
    pub client_view_tick: u32,
    pub move_right: f32,
    pub move_forward: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub buttons: InputButtons,
    pub subtick_shot: Option<SubTickShot>,
    pub weapon_switch_slot: Option<u8>,
}

impl PlayerInputCmd {
    pub const BASE_WIRE_SIZE: usize = 26;
    pub const FIRE_WIRE_SIZE: usize = Self::BASE_WIRE_SIZE + SubTickShot::WIRE_SIZE;

    pub fn write_to(&self, out: &mut Vec<u8>) {
        let has_fire = self.buttons.contains(InputButtons::FIRE) || self.subtick_shot.is_some();
        let has_switch =
            self.buttons.contains(InputButtons::WEAPON_SWITCH) || self.weapon_switch_slot.is_some();
        let mut buttons = self.buttons;
        if has_fire {
            buttons = buttons.union(InputButtons::FIRE);
        }
        if has_switch {
            buttons = buttons.union(InputButtons::WEAPON_SWITCH);
        }

        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.client_view_tick.to_le_bytes());
        out.extend_from_slice(&self.move_right.to_le_bytes());
        out.extend_from_slice(&self.move_forward.to_le_bytes());
        out.extend_from_slice(&self.yaw.to_le_bytes());
        out.extend_from_slice(&self.pitch.to_le_bytes());
        out.extend_from_slice(&buttons.bits().to_le_bytes());

        if has_fire {
            let shot = self.subtick_shot.unwrap_or(SubTickShot {
                fire_frac: 0,
                view_frac: 0,
                aim_yaw: self.yaw,
                aim_pitch: self.pitch,
            });
            out.push(shot.fire_frac);
            out.push(shot.view_frac);
            out.extend_from_slice(&shot.aim_yaw.to_le_bytes());
            out.extend_from_slice(&shot.aim_pitch.to_le_bytes());
        }
        if has_switch {
            out.push(self.weapon_switch_slot.unwrap_or(0));
        }
    }

    pub(crate) fn try_read_from(
        cur: &mut Cursor<'_>,
        config: &SimConfig,
    ) -> Result<Self, DecodeError> {
        let tick = cur.read_u32()?;
        let client_view_tick = cur.read_u32()?;
        let move_right = cur.read_f32()?;
        let move_forward = cur.read_f32()?;
        let yaw = cur.read_f32()?;
        let pitch = cur.read_f32()?;
        let buttons = InputButtons::from_bits_truncate(cur.read_u16()?);

        if !move_right.is_finite()
            || !move_forward.is_finite()
            || !yaw.is_finite()
            || !pitch.is_finite()
        {
            return Err(DecodeError::NonFiniteFloat);
        }

        let subtick_shot = if buttons.contains(InputButtons::FIRE) {
            let fire_frac = cur.read_u8()?;
            let view_frac = cur.read_u8()?;
            let aim_yaw = cur.read_f32()?;
            let aim_pitch = cur.read_f32()?;
            if !aim_yaw.is_finite() || !aim_pitch.is_finite() {
                return Err(DecodeError::NonFiniteFloat);
            }
            Some(SubTickShot {
                fire_frac,
                view_frac,
                aim_yaw: wrap_angle(aim_yaw),
                aim_pitch: aim_pitch.clamp(-config.max_pitch_rad, config.max_pitch_rad),
            })
        } else {
            None
        };

        let weapon_switch_slot = if buttons.contains(InputButtons::WEAPON_SWITCH) {
            Some(cur.read_u8()?)
        } else {
            None
        };

        Ok(Self {
            tick,
            client_view_tick,
            move_right: move_right.clamp(-1.0, 1.0),
            move_forward: move_forward.clamp(-1.0, 1.0),
            yaw: wrap_angle(yaw),
            pitch: pitch.clamp(-config.max_pitch_rad, config.max_pitch_rad),
            buttons,
            subtick_shot,
            weapon_switch_slot,
        })
    }

    pub fn to_bytes(self) -> Vec<u8> {
        let has_fire = self.subtick_shot.is_some() || self.buttons.contains(InputButtons::FIRE);
        let has_switch =
            self.weapon_switch_slot.is_some() || self.buttons.contains(InputButtons::WEAPON_SWITCH);
        let cap = Self::BASE_WIRE_SIZE
            + if has_fire { SubTickShot::WIRE_SIZE } else { 0 }
            + usize::from(has_switch);
        let mut out = Vec::with_capacity(cap);
        self.write_to(&mut out);
        out
    }

    pub fn try_from_bytes(data: &[u8], config: &SimConfig) -> Result<Self, DecodeError> {
        let mut cur = Cursor::new(data);
        let cmd = Self::try_read_from(&mut cur, config)?;
        cur.finish()?;
        Ok(cmd)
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
    pub weapon: crate::WeaponSnapshotState,
    pub ability: crate::AbilitySnapshotState,
    pub stance: crate::StanceSnapshotState,
    pub character_id: crate::CharacterId,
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
