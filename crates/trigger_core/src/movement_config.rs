//! Declarative, fork-friendly movement profile and configuration (`config/movement.toml`).
//!
//! Forks can toggle any locomotion feature (omni-sprint, slide, downhill slide, dive, prone,
//! supine, leaning, wall run, wall jump, mantle, coyote time, jump buffer, air jumps) or pick
//! a built-in preset (`sandbox`, `tactical`, `arena`, `classic`) simply by editing
//! `config/movement.toml`. On connect, the authoritative server transmits its active
//! `MovementConfig` inside `ServerMessage::Welcome` so every client predicts using the exact
//! same movement rules.

use std::fmt;

use crate::protocol::Cursor;
use crate::{DecodeError, StanceConfig};

pub const MAX_AIR_JUMPS_CAP: u8 = 3;
pub const MAX_WALL_JUMPS_CAP: u8 = 4;

const FEAT_SPRINT: u16 = 1 << 0;
const FEAT_OMNI_SPRINT: u16 = 1 << 1;
const FEAT_CROUCH: u16 = 1 << 2;
const FEAT_SLIDE: u16 = 1 << 3;
const FEAT_DOWNHILL_SLIDE: u16 = 1 << 4;
const FEAT_DIVE: u16 = 1 << 5;
const FEAT_PRONE: u16 = 1 << 6;
const FEAT_SUPINE: u16 = 1 << 7;
const FEAT_AUTO_SUPINE: u16 = 1 << 8;
const FEAT_LEAN: u16 = 1 << 9;
const FEAT_WALL_JUMP: u16 = 1 << 10;
const FEAT_WALL_RUN: u16 = 1 << 11;
const FEAT_MANTLE: u16 = 1 << 12;
const FEAT_COYOTE_TIME: u16 = 1 << 13;
const FEAT_JUMP_BUFFER: u16 = 1 << 14;
const FEAT_ALL_VALID: u16 = 0x7FFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MovementPreset {
    #[default]
    Sandbox = 0,
    Tactical = 1,
    Arena = 2,
    Classic = 3,
}

impl MovementPreset {
    pub const ALL: [Self; 4] = [Self::Sandbox, Self::Tactical, Self::Arena, Self::Classic];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn try_from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Sandbox),
            1 => Some(Self::Tactical),
            2 => Some(Self::Arena),
            3 => Some(Self::Classic),
            _ => None,
        }
    }

    pub const fn as_cfg_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Tactical => "tactical",
            Self::Arena => "arena",
            Self::Classic => "classic",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sandbox => "Sandbox (All Mechanics)",
            Self::Tactical => "Tactical",
            Self::Arena => "Arena Movement",
            Self::Classic => "Classic",
        }
    }

    pub fn from_cfg_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL
            .into_iter()
            .find(|p| p.as_cfg_str().eq_ignore_ascii_case(trimmed))
    }
}

impl fmt::Display for MovementPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_cfg_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovementFeatures {
    pub allow_sprint: bool,
    pub allow_omni_sprint: bool,
    pub allow_crouch: bool,
    pub allow_slide: bool,
    pub allow_downhill_slide: bool,
    pub allow_dive: bool,
    pub allow_prone: bool,
    pub allow_supine: bool,
    pub allow_auto_supine: bool,
    pub allow_lean: bool,
    pub allow_wall_jump: bool,
    pub allow_wall_run: bool,
    pub allow_mantle: bool,
    pub allow_coyote_time: bool,
    pub allow_jump_buffer: bool,
    pub max_air_jumps: u8,
}

impl MovementFeatures {
    pub const SANDBOX: Self = Self {
        allow_sprint: true,
        allow_omni_sprint: true,
        allow_crouch: true,
        allow_slide: true,
        allow_downhill_slide: true,
        allow_dive: true,
        allow_prone: true,
        allow_supine: true,
        allow_auto_supine: true,
        allow_lean: true,
        allow_wall_jump: true,
        allow_wall_run: true,
        allow_mantle: true,
        allow_coyote_time: true,
        allow_jump_buffer: true,
        max_air_jumps: 1,
    };

    pub const TACTICAL: Self = Self {
        allow_sprint: true,
        allow_omni_sprint: false,
        allow_crouch: true,
        allow_slide: false,
        allow_downhill_slide: false,
        allow_dive: false,
        allow_prone: true,
        allow_supine: true,
        allow_auto_supine: true,
        allow_lean: true,
        allow_wall_jump: false,
        allow_wall_run: false,
        allow_mantle: true,
        allow_coyote_time: true,
        allow_jump_buffer: true,
        max_air_jumps: 0,
    };

    pub const ARENA: Self = Self {
        allow_sprint: true,
        allow_omni_sprint: true,
        allow_crouch: true,
        allow_slide: true,
        allow_downhill_slide: true,
        allow_dive: true,
        allow_prone: false,
        allow_supine: false,
        allow_auto_supine: false,
        allow_lean: false,
        allow_wall_jump: true,
        allow_wall_run: true,
        allow_mantle: true,
        allow_coyote_time: true,
        allow_jump_buffer: true,
        max_air_jumps: 1,
    };

    pub const CLASSIC: Self = Self {
        allow_sprint: true,
        allow_omni_sprint: false,
        allow_crouch: true,
        allow_slide: false,
        allow_downhill_slide: false,
        allow_dive: false,
        allow_prone: false,
        allow_supine: false,
        allow_auto_supine: false,
        allow_lean: false,
        allow_wall_jump: false,
        allow_wall_run: false,
        allow_mantle: false,
        allow_coyote_time: true,
        allow_jump_buffer: true,
        max_air_jumps: 0,
    };

    pub const fn for_preset(preset: MovementPreset) -> Self {
        match preset {
            MovementPreset::Sandbox => Self::SANDBOX,
            MovementPreset::Tactical => Self::TACTICAL,
            MovementPreset::Arena => Self::ARENA,
            MovementPreset::Classic => Self::CLASSIC,
        }
    }

    pub const fn to_bitflags(self) -> u16 {
        (if self.allow_sprint { FEAT_SPRINT } else { 0 })
            | (if self.allow_omni_sprint { FEAT_OMNI_SPRINT } else { 0 })
            | (if self.allow_crouch { FEAT_CROUCH } else { 0 })
            | (if self.allow_slide { FEAT_SLIDE } else { 0 })
            | (if self.allow_downhill_slide { FEAT_DOWNHILL_SLIDE } else { 0 })
            | (if self.allow_dive { FEAT_DIVE } else { 0 })
            | (if self.allow_prone { FEAT_PRONE } else { 0 })
            | (if self.allow_supine { FEAT_SUPINE } else { 0 })
            | (if self.allow_auto_supine { FEAT_AUTO_SUPINE } else { 0 })
            | (if self.allow_lean { FEAT_LEAN } else { 0 })
            | (if self.allow_wall_jump { FEAT_WALL_JUMP } else { 0 })
            | (if self.allow_wall_run { FEAT_WALL_RUN } else { 0 })
            | (if self.allow_mantle { FEAT_MANTLE } else { 0 })
            | (if self.allow_coyote_time { FEAT_COYOTE_TIME } else { 0 })
            | (if self.allow_jump_buffer { FEAT_JUMP_BUFFER } else { 0 })
    }

    pub const fn from_bitflags(bits: u16, max_air_jumps: u8) -> Self {
        Self {
            allow_sprint: (bits & FEAT_SPRINT) != 0,
            allow_omni_sprint: (bits & FEAT_OMNI_SPRINT) != 0,
            allow_crouch: (bits & FEAT_CROUCH) != 0,
            allow_slide: (bits & FEAT_SLIDE) != 0,
            allow_downhill_slide: (bits & FEAT_DOWNHILL_SLIDE) != 0,
            allow_dive: (bits & FEAT_DIVE) != 0,
            allow_prone: (bits & FEAT_PRONE) != 0,
            allow_supine: (bits & FEAT_SUPINE) != 0,
            allow_auto_supine: (bits & FEAT_AUTO_SUPINE) != 0,
            allow_lean: (bits & FEAT_LEAN) != 0,
            allow_wall_jump: (bits & FEAT_WALL_JUMP) != 0,
            allow_wall_run: (bits & FEAT_WALL_RUN) != 0,
            allow_mantle: (bits & FEAT_MANTLE) != 0,
            allow_coyote_time: (bits & FEAT_COYOTE_TIME) != 0,
            allow_jump_buffer: (bits & FEAT_JUMP_BUFFER) != 0,
            max_air_jumps: if max_air_jumps > MAX_AIR_JUMPS_CAP {
                MAX_AIR_JUMPS_CAP
            } else {
                max_air_jumps
            },
        }
    }
}

impl Default for MovementFeatures {
    fn default() -> Self {
        Self::SANDBOX
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovementConfig {
    pub preset: MovementPreset,
    pub features: MovementFeatures,
    pub stance: StanceConfig,

    // Jump feel & double-jump
    pub coyote_time_sec: f32,
    pub jump_buffer_sec: f32,
    pub air_jump_velocity: f32,

    // Downhill slide boost
    pub downhill_slide_accel: f32,
    pub downhill_slide_max_speed: f32,
    pub downhill_min_slope_sin: f32,

    // 360° sprint dive
    pub dive_min_speed: f32,
    pub dive_horiz_speed: f32,
    pub dive_up_velocity: f32,
    pub dive_air_control: f32,
    pub dive_cooldown_sec: f32,
    pub dive_land_recovery_sec: f32,

    // Omnimovement prone <-> supine transition hysteresis
    pub auto_supine_angle_deg: f32,
    pub prone_return_angle_deg: f32,

    // Wall run & wall jump
    pub wall_run_min_speed: f32,
    pub wall_run_speed: f32,
    pub wall_run_max_sec: f32,
    pub wall_run_gravity_scale: f32,
    pub wall_run_cooldown_sec: f32,
    pub wall_run_roll_deg: f32,
    pub wall_jump_normal_speed: f32,
    pub wall_jump_up_speed: f32,
    pub wall_jump_forward_boost: f32,
    pub max_wall_jumps: u8,
    pub wall_same_normal_max_dot: f32,

    // Ledge mantle / vault
    pub mantle_min_height: f32,
    pub mantle_max_height: f32,
    pub mantle_duration_sec: f32,
    pub mantle_forward_clearance: f32,

    // Tactical leaning / peeking
    pub lean_max_offset_m: f32,
    pub lean_max_roll_deg: f32,
    pub lean_speed: f32,
}

impl MovementConfig {
    pub const fn from_preset(preset: MovementPreset) -> Self {
        Self {
            preset,
            features: MovementFeatures::for_preset(preset),
            stance: StanceConfig::DEFAULT,
            coyote_time_sec: 0.10,
            jump_buffer_sec: 0.12,
            air_jump_velocity: 7.8,
            downhill_slide_accel: 16.0,
            downhill_slide_max_speed: 17.5,
            downhill_min_slope_sin: 0.10,
            dive_min_speed: 5.5,
            dive_horiz_speed: 9.8,
            dive_up_velocity: 4.4,
            dive_air_control: 0.20,
            dive_cooldown_sec: 1.05,
            dive_land_recovery_sec: 0.22,
            auto_supine_angle_deg: 100.0,
            prone_return_angle_deg: 75.0,
            wall_run_min_speed: 4.5,
            wall_run_speed: 9.2,
            wall_run_max_sec: 1.60,
            wall_run_gravity_scale: 0.22,
            wall_run_cooldown_sec: 0.45,
            wall_run_roll_deg: 11.0,
            wall_jump_normal_speed: 7.8,
            wall_jump_up_speed: 8.2,
            wall_jump_forward_boost: 2.4,
            max_wall_jumps: 2,
            wall_same_normal_max_dot: 0.75,
            mantle_min_height: 0.45,
            mantle_max_height: 1.65,
            mantle_duration_sec: 0.34,
            mantle_forward_clearance: 0.55,
            lean_max_offset_m: 0.32,
            lean_max_roll_deg: 11.0,
            lean_speed: 9.5,
        }
    }

    pub const fn sandbox() -> Self {
        Self::from_preset(MovementPreset::Sandbox)
    }

    pub const fn tactical() -> Self {
        Self::from_preset(MovementPreset::Tactical)
    }

    pub const fn arena() -> Self {
        Self::from_preset(MovementPreset::Arena)
    }

    pub const fn classic() -> Self {
        Self::from_preset(MovementPreset::Classic)
    }

    pub fn sanitized(mut self) -> Self {
        let d = Self::from_preset(self.preset);
        let cf = |v: f32, lo: f32, hi: f32, fb: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fb.clamp(lo, hi)
            }
        };

        self.features.max_air_jumps = self.features.max_air_jumps.min(MAX_AIR_JUMPS_CAP);
        self.max_wall_jumps = self.max_wall_jumps.min(MAX_WALL_JUMPS_CAP);

        self.stance.slide_min_speed =
            cf(self.stance.slide_min_speed, 1.0, 20.0, d.stance.slide_min_speed);
        self.stance.slide_boost_speed = cf(
            self.stance.slide_boost_speed,
            4.0,
            28.0,
            d.stance.slide_boost_speed,
        );
        self.stance.slide_bonus_speed = cf(
            self.stance.slide_bonus_speed,
            0.0,
            12.0,
            d.stance.slide_bonus_speed,
        );
        self.stance.slide_max_speed = cf(
            self.stance.slide_max_speed,
            self.stance.slide_boost_speed,
            32.0,
            d.stance.slide_max_speed,
        );
        self.stance.slide_duration_sec = cf(
            self.stance.slide_duration_sec,
            0.20,
            2.50,
            d.stance.slide_duration_sec,
        );
        self.stance.slide_cooldown_sec = cf(
            self.stance.slide_cooldown_sec,
            0.10,
            4.00,
            d.stance.slide_cooldown_sec,
        );
        self.stance.slide_friction =
            cf(self.stance.slide_friction, 0.2, 12.0, d.stance.slide_friction);
        self.stance.slide_steer_accel = cf(
            self.stance.slide_steer_accel,
            0.0,
            20.0,
            d.stance.slide_steer_accel,
        );
        self.stance.slide_stall_speed = cf(
            self.stance.slide_stall_speed,
            0.5,
            10.0,
            d.stance.slide_stall_speed,
        );
        self.stance.melee_reach_m =
            cf(self.stance.melee_reach_m, 1.0, 5.0, d.stance.melee_reach_m);
        self.stance.melee_damage = self.stance.melee_damage.clamp(1, 500);
        self.stance.melee_headshot_multiplier = cf(
            self.stance.melee_headshot_multiplier,
            1.0,
            4.0,
            d.stance.melee_headshot_multiplier,
        );
        self.stance.melee_cooldown_sec = cf(
            self.stance.melee_cooldown_sec,
            0.15,
            3.0,
            d.stance.melee_cooldown_sec,
        );
        self.stance.melee_active_sec = cf(
            self.stance.melee_active_sec,
            0.08,
            1.0,
            d.stance.melee_active_sec,
        );

        self.coyote_time_sec = cf(self.coyote_time_sec, 0.0, 0.40, d.coyote_time_sec);
        self.jump_buffer_sec = cf(self.jump_buffer_sec, 0.0, 0.40, d.jump_buffer_sec);
        self.air_jump_velocity = cf(self.air_jump_velocity, 3.0, 18.0, d.air_jump_velocity);

        self.downhill_slide_accel =
            cf(self.downhill_slide_accel, 0.0, 40.0, d.downhill_slide_accel);
        self.downhill_slide_max_speed = cf(
            self.downhill_slide_max_speed,
            self.stance.slide_max_speed,
            36.0,
            d.downhill_slide_max_speed,
        );
        self.downhill_min_slope_sin = cf(
            self.downhill_min_slope_sin,
            0.02,
            0.60,
            d.downhill_min_slope_sin,
        );

        self.dive_min_speed = cf(self.dive_min_speed, 1.0, 20.0, d.dive_min_speed);
        self.dive_horiz_speed = cf(self.dive_horiz_speed, 4.0, 24.0, d.dive_horiz_speed);
        self.dive_up_velocity = cf(self.dive_up_velocity, 1.0, 12.0, d.dive_up_velocity);
        self.dive_air_control = cf(self.dive_air_control, 0.0, 1.0, d.dive_air_control);
        self.dive_cooldown_sec = cf(self.dive_cooldown_sec, 0.20, 5.0, d.dive_cooldown_sec);
        self.dive_land_recovery_sec = cf(
            self.dive_land_recovery_sec,
            0.05,
            1.5,
            d.dive_land_recovery_sec,
        );

        self.auto_supine_angle_deg =
            cf(self.auto_supine_angle_deg, 75.0, 150.0, d.auto_supine_angle_deg);
        self.prone_return_angle_deg = cf(
            self.prone_return_angle_deg,
            35.0,
            self.auto_supine_angle_deg - 10.0,
            d.prone_return_angle_deg,
        );

        self.wall_run_min_speed = cf(self.wall_run_min_speed, 1.0, 16.0, d.wall_run_min_speed);
        self.wall_run_speed = cf(self.wall_run_speed, 4.0, 22.0, d.wall_run_speed);
        self.wall_run_max_sec = cf(self.wall_run_max_sec, 0.25, 5.0, d.wall_run_max_sec);
        self.wall_run_gravity_scale = cf(
            self.wall_run_gravity_scale,
            0.0,
            1.0,
            d.wall_run_gravity_scale,
        );
        self.wall_run_cooldown_sec =
            cf(self.wall_run_cooldown_sec, 0.05, 3.0, d.wall_run_cooldown_sec);
        self.wall_run_roll_deg = cf(self.wall_run_roll_deg, 0.0, 25.0, d.wall_run_roll_deg);
        self.wall_jump_normal_speed = cf(
            self.wall_jump_normal_speed,
            2.0,
            18.0,
            d.wall_jump_normal_speed,
        );
        self.wall_jump_up_speed = cf(self.wall_jump_up_speed, 3.0, 18.0, d.wall_jump_up_speed);
        self.wall_jump_forward_boost = cf(
            self.wall_jump_forward_boost,
            0.0,
            12.0,
            d.wall_jump_forward_boost,
        );
        self.wall_same_normal_max_dot = cf(
            self.wall_same_normal_max_dot,
            -0.5,
            0.98,
            d.wall_same_normal_max_dot,
        );

        self.mantle_min_height = cf(self.mantle_min_height, 0.25, 1.20, d.mantle_min_height);
        self.mantle_max_height = cf(
            self.mantle_max_height,
            self.mantle_min_height + 0.20,
            2.40,
            d.mantle_max_height,
        );
        self.mantle_duration_sec =
            cf(self.mantle_duration_sec, 0.12, 1.20, d.mantle_duration_sec);
        self.mantle_forward_clearance = cf(
            self.mantle_forward_clearance,
            0.25,
            1.40,
            d.mantle_forward_clearance,
        );

        self.lean_max_offset_m = cf(self.lean_max_offset_m, 0.05, 0.60, d.lean_max_offset_m);
        self.lean_max_roll_deg = cf(self.lean_max_roll_deg, 0.0, 25.0, d.lean_max_roll_deg);
        self.lean_speed = cf(self.lean_speed, 2.0, 30.0, d.lean_speed);

        self
    }

    pub fn coyote_ticks(&self, tick_rate: u32) -> u8 {
        if !self.features.allow_coyote_time {
            return 0;
        }
        sec_to_u8_ticks(self.coyote_time_sec, tick_rate)
    }

    pub fn jump_buffer_ticks(&self, tick_rate: u32) -> u8 {
        if !self.features.allow_jump_buffer {
            return 0;
        }
        sec_to_u8_ticks(self.jump_buffer_sec, tick_rate)
    }

    pub fn dive_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_u16_ticks(self.dive_cooldown_sec, tick_rate).max(1)
    }

    pub fn dive_land_recovery_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_u16_ticks(self.dive_land_recovery_sec, tick_rate).max(1)
    }

    pub fn wall_run_max_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_u16_ticks(self.wall_run_max_sec, tick_rate).max(1)
    }

    pub fn wall_run_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_u16_ticks(self.wall_run_cooldown_sec, tick_rate).max(1)
    }

    pub fn mantle_duration_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_u16_ticks(self.mantle_duration_sec, tick_rate).max(1)
    }

    /// Compact binary wire encoding sent once per peer inside `ServerMessage::Welcome`.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        let c = self.sanitized();
        out.push(c.preset.as_u8());
        out.extend_from_slice(&c.features.to_bitflags().to_le_bytes());
        out.push(c.features.max_air_jumps);
        out.push(c.max_wall_jumps);
        out.extend_from_slice(&c.stance.melee_damage.to_le_bytes());

        let floats: [f32; 44] = [
            c.stance.slide_min_speed,
            c.stance.slide_boost_speed,
            c.stance.slide_bonus_speed,
            c.stance.slide_max_speed,
            c.stance.slide_duration_sec,
            c.stance.slide_cooldown_sec,
            c.stance.slide_friction,
            c.stance.slide_steer_accel,
            c.stance.slide_stall_speed,
            c.stance.melee_reach_m,
            c.stance.melee_headshot_multiplier,
            c.stance.melee_cooldown_sec,
            c.stance.melee_active_sec,
            c.coyote_time_sec,
            c.jump_buffer_sec,
            c.air_jump_velocity,
            c.downhill_slide_accel,
            c.downhill_slide_max_speed,
            c.downhill_min_slope_sin,
            c.dive_min_speed,
            c.dive_horiz_speed,
            c.dive_up_velocity,
            c.dive_air_control,
            c.dive_cooldown_sec,
            c.dive_land_recovery_sec,
            c.auto_supine_angle_deg,
            c.prone_return_angle_deg,
            c.wall_run_min_speed,
            c.wall_run_speed,
            c.wall_run_max_sec,
            c.wall_run_gravity_scale,
            c.wall_run_cooldown_sec,
            c.wall_run_roll_deg,
            c.wall_jump_normal_speed,
            c.wall_jump_up_speed,
            c.wall_jump_forward_boost,
            c.wall_same_normal_max_dot,
            c.mantle_min_height,
            c.mantle_max_height,
            c.mantle_duration_sec,
            c.mantle_forward_clearance,
            c.lean_max_offset_m,
            c.lean_max_roll_deg,
            c.lean_speed,
        ];
        for v in floats {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    pub(crate) fn try_read_from(cur: &mut Cursor<'_>) -> Result<Self, DecodeError> {
        let raw_preset = cur.read_u8()?;
        let preset =
            MovementPreset::try_from_u8(raw_preset).ok_or(DecodeError::InvalidEnumValue(raw_preset))?;
        let feat_bits = cur.read_u16()?;
        if (feat_bits & !FEAT_ALL_VALID) != 0 {
            return Err(DecodeError::InvalidEnumValue((feat_bits >> 8) as u8));
        }
        let max_air_jumps = cur.read_u8()?;
        if max_air_jumps > MAX_AIR_JUMPS_CAP {
            return Err(DecodeError::InvalidEnumValue(max_air_jumps));
        }
        let max_wall_jumps = cur.read_u8()?;
        if max_wall_jumps > MAX_WALL_JUMPS_CAP {
            return Err(DecodeError::InvalidEnumValue(max_wall_jumps));
        }
        let melee_damage = cur.read_i32()?;

        let mut floats = [0.0f32; 44];
        for slot in &mut floats {
            let v = cur.read_f32()?;
            if !v.is_finite() {
                return Err(DecodeError::NonFiniteFloat);
            }
            *slot = v;
        }

        let cfg = Self {
            preset,
            features: MovementFeatures::from_bitflags(feat_bits, max_air_jumps),
            stance: StanceConfig {
                slide_min_speed: floats[0],
                slide_boost_speed: floats[1],
                slide_bonus_speed: floats[2],
                slide_max_speed: floats[3],
                slide_duration_sec: floats[4],
                slide_cooldown_sec: floats[5],
                slide_friction: floats[6],
                slide_steer_accel: floats[7],
                slide_stall_speed: floats[8],
                melee_reach_m: floats[9],
                melee_damage,
                melee_headshot_multiplier: floats[10],
                melee_cooldown_sec: floats[11],
                melee_active_sec: floats[12],
            },
            coyote_time_sec: floats[13],
            jump_buffer_sec: floats[14],
            air_jump_velocity: floats[15],
            downhill_slide_accel: floats[16],
            downhill_slide_max_speed: floats[17],
            downhill_min_slope_sin: floats[18],
            dive_min_speed: floats[19],
            dive_horiz_speed: floats[20],
            dive_up_velocity: floats[21],
            dive_air_control: floats[22],
            dive_cooldown_sec: floats[23],
            dive_land_recovery_sec: floats[24],
            auto_supine_angle_deg: floats[25],
            prone_return_angle_deg: floats[26],
            wall_run_min_speed: floats[27],
            wall_run_speed: floats[28],
            wall_run_max_sec: floats[29],
            wall_run_gravity_scale: floats[30],
            wall_run_cooldown_sec: floats[31],
            wall_run_roll_deg: floats[32],
            wall_jump_normal_speed: floats[33],
            wall_jump_up_speed: floats[34],
            wall_jump_forward_boost: floats[35],
            max_wall_jumps,
            wall_same_normal_max_dot: floats[36],
            mantle_min_height: floats[37],
            mantle_max_height: floats[38],
            mantle_duration_sec: floats[39],
            mantle_forward_clearance: floats[40],
            lean_max_offset_m: floats[41],
            lean_max_roll_deg: floats[42],
            lean_speed: floats[43],
        };
        Ok(cfg.sanitized())
    }
}

impl Default for MovementConfig {
    fn default() -> Self {
        Self::sandbox()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovementCliOverrides {
    pub config_path: Option<String>,
    pub preset: Option<MovementPreset>,
}

/// Parses optional `--movement-config=<path>` (or `--movement-cfg=<path>` alias) and
/// `--movement-preset=<sandbox|tactical|arena|classic>` CLI flags.
pub fn parse_movement_cli_args(args: &[String]) -> (MovementCliOverrides, Vec<String>) {
    let mut out = MovementCliOverrides::default();
    let mut warnings = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(val) = arg
            .strip_prefix("--movement-config=")
            .or_else(|| arg.strip_prefix("--movement-cfg="))
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                out.config_path = Some(trimmed.to_string());
            }
        } else if (arg == "--movement-config" || arg == "--movement-cfg") && i + 1 < args.len() {
            i += 1;
            let trimmed = args[i].trim();
            if !trimmed.is_empty() {
                out.config_path = Some(trimmed.to_string());
            }
        } else if let Some(val) = arg.strip_prefix("--movement-preset=") {
            if let Some(p) = MovementPreset::from_cfg_str(val) {
                out.preset = Some(p);
            } else {
                warnings.push(format!("Unknown --movement-preset value '{}'", val.trim()));
            }
        } else if arg == "--movement-preset" && i + 1 < args.len() {
            i += 1;
            if let Some(p) = MovementPreset::from_cfg_str(&args[i]) {
                out.preset = Some(p);
            } else {
                warnings.push(format!(
                    "Unknown --movement-preset value '{}'",
                    args[i].trim()
                ));
            }
        }
        i += 1;
    }
    (out, warnings)
}

#[inline]
fn sec_to_u8_ticks(sec: f32, tick_rate: u32) -> u8 {
    sec_to_u16_ticks(sec, tick_rate).min(u16::from(u8::MAX)) as u8
}

#[inline]
pub(crate) fn sec_to_u16_ticks(sec: f32, tick_rate: u32) -> u16 {
    if !sec.is_finite() || sec <= 0.0 {
        return 0;
    }
    (sec * (tick_rate.max(1) as f32))
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16
}
