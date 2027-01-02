use std::fmt;

use crate::protocol::ProtocolCodec;
use crate::weapon::{fnv1a_64, write_canon_f32, write_canon_f64};

/// Shared deterministic simulation, movement, and netcode constants.
/// Used identically by both the authoritative server and client-side prediction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimConfig {
    // Simulation tick
    pub tick_rate: u32,

    // Quake / Arena pmove parameters (meters / seconds)
    pub max_ground_speed: f32,
    pub ground_accelerate: f32,
    pub ground_friction: f32,
    pub stop_speed: f32,

    // Air-strafing parameters (Quake-style low wishspeed cap + high air accel)
    pub air_accelerate: f32,
    pub air_speed_cap: f32,

    pub gravity: f32,
    pub jump_velocity: f32,
    pub max_pitch_rad: f32,

    // Player baseline dimensions & combat defaults
    pub player_height: f32,
    pub headshot_height_threshold: f32,
    pub max_health: i32,
    pub respawn_delay_ticks: i32,

    // Netcode parameters
    pub interp_delay_ticks: u32,
    pub min_interp_delay_ticks: f64,
    pub max_interp_delay_ticks: f64,
    pub max_redundant_inputs: usize,
    pub min_input_buffer_ticks: u32,
    pub max_input_buffer_ticks: u32,
    pub clock_sync_max_scale_delta: f64,
    pub max_rewind_ticks: u32,
    pub reconcile_error_threshold: f32,
    pub reconcile_velocity_threshold: f32,
    pub max_input_history: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimConfigError {
    pub field: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for SimConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid sim config field `{}`: {}", self.field, self.reason)
    }
}

impl std::error::Error for SimConfigError {}

impl SimConfig {
    pub const MIN_TICK_RATE: u32 = 16;
    pub const MAX_TICK_RATE: u32 = 256;

    pub const DEFAULT: Self = Self {
        tick_rate: 64,
        max_ground_speed: 9.0,
        ground_accelerate: 12.0,
        ground_friction: 6.0,
        stop_speed: 2.5,
        air_accelerate: 35.0,
        air_speed_cap: 1.25,
        gravity: 20.0,
        jump_velocity: 8.2,
        max_pitch_rad: 1.54, // ~88.2 degrees
        player_height: 1.8,
        headshot_height_threshold: 1.35,
        max_health: 100,
        respawn_delay_ticks: 128, // 2.0s at 64 Hz
        interp_delay_ticks: 6,    // ~94ms default startup buffer at 64 Hz
        min_interp_delay_ticks: 2.0,
        max_interp_delay_ticks: 12.0,
        max_redundant_inputs: 4,
        min_input_buffer_ticks: 2,
        max_input_buffer_ticks: 6,
        clock_sync_max_scale_delta: 0.04,
        max_rewind_ticks: 16,     // 250ms max lag-comp rewind
        reconcile_error_threshold: 0.05,
        reconcile_velocity_threshold: 0.25,
        max_input_history: 128,
    };

    #[inline]
    pub fn tick_delta(&self) -> f32 {
        1.0 / (self.tick_rate.max(1) as f32)
    }

    pub fn validate(&self) -> Result<(), SimConfigError> {
        let err = |field: &'static str, reason: &'static str| SimConfigError { field, reason };
        let check_pos = |v: f32, field: &'static str| {
            if !v.is_finite() || v <= 0.0 {
                Err(err(field, "must be finite and > 0"))
            } else {
                Ok(())
            }
        };
        let check_non_neg = |v: f32, field: &'static str| {
            if !v.is_finite() || v < 0.0 {
                Err(err(field, "must be finite and >= 0"))
            } else {
                Ok(())
            }
        };

        if !(Self::MIN_TICK_RATE..=Self::MAX_TICK_RATE).contains(&self.tick_rate) {
            return Err(err("tick_rate", "must be in 16..=256"));
        }
        check_pos(self.max_ground_speed, "max_ground_speed")?;
        check_pos(self.ground_accelerate, "ground_accelerate")?;
        check_non_neg(self.ground_friction, "ground_friction")?;
        check_non_neg(self.stop_speed, "stop_speed")?;
        check_non_neg(self.air_accelerate, "air_accelerate")?;
        check_pos(self.air_speed_cap, "air_speed_cap")?;
        check_pos(self.gravity, "gravity")?;
        check_pos(self.jump_velocity, "jump_velocity")?;
        if !self.max_pitch_rad.is_finite()
            || self.max_pitch_rad <= 0.0
            || self.max_pitch_rad > std::f32::consts::FRAC_PI_2
        {
            return Err(err("max_pitch_rad", "must be in (0, PI/2]"));
        }
        check_pos(self.player_height, "player_height")?;
        if !self.headshot_height_threshold.is_finite()
            || self.headshot_height_threshold <= 0.0
            || self.headshot_height_threshold > self.player_height
        {
            return Err(err(
                "headshot_height_threshold",
                "must be in (0, player_height]",
            ));
        }
        if !(1..=10_000).contains(&self.max_health) {
            return Err(err("max_health", "must be in 1..=10000"));
        }
        if !(0..=60 * self.tick_rate as i32).contains(&self.respawn_delay_ticks) {
            return Err(err("respawn_delay_ticks", "must be >= 0 and <= 60s"));
        }
        if self.interp_delay_ticks == 0 || self.interp_delay_ticks > 64 {
            return Err(err("interp_delay_ticks", "must be in 1..=64"));
        }
        if !self.min_interp_delay_ticks.is_finite()
            || !self.max_interp_delay_ticks.is_finite()
            || self.min_interp_delay_ticks < 0.0
            || self.min_interp_delay_ticks > self.max_interp_delay_ticks
            || self.max_interp_delay_ticks > 64.0
        {
            return Err(err(
                "min_interp_delay_ticks",
                "must satisfy 0 <= min <= max <= 64",
            ));
        }
        if self.max_redundant_inputs == 0
            || self.max_redundant_inputs > ProtocolCodec::MAX_INPUT_COMMANDS
        {
            return Err(err("max_redundant_inputs", "must be in 1..=4"));
        }
        if self.min_input_buffer_ticks == 0
            || self.min_input_buffer_ticks > self.max_input_buffer_ticks
            || self.max_input_buffer_ticks > 32
        {
            return Err(err(
                "min_input_buffer_ticks",
                "must satisfy 1 <= min <= max <= 32",
            ));
        }
        if !self.clock_sync_max_scale_delta.is_finite()
            || self.clock_sync_max_scale_delta <= 0.0
            || self.clock_sync_max_scale_delta > 0.25
        {
            return Err(err("clock_sync_max_scale_delta", "must be in (0, 0.25]"));
        }
        if self.max_rewind_ticks == 0 || self.max_rewind_ticks > 128 {
            return Err(err("max_rewind_ticks", "must be in 1..=128"));
        }
        check_pos(self.reconcile_error_threshold, "reconcile_error_threshold")?;
        check_pos(
            self.reconcile_velocity_threshold,
            "reconcile_velocity_threshold",
        )?;
        if self.max_input_history < 8 || self.max_input_history > 1024 {
            return Err(err("max_input_history", "must be in 8..=1024"));
        }
        Ok(())
    }

    pub fn write_canonical_bytes(&self, out: &mut Vec<u8>) {
        const FORMAT_VERSION: u8 = 1;
        out.push(FORMAT_VERSION);
        out.extend_from_slice(&self.tick_rate.to_le_bytes());
        write_canon_f32(out, self.max_ground_speed);
        write_canon_f32(out, self.ground_accelerate);
        write_canon_f32(out, self.ground_friction);
        write_canon_f32(out, self.stop_speed);
        write_canon_f32(out, self.air_accelerate);
        write_canon_f32(out, self.air_speed_cap);
        write_canon_f32(out, self.gravity);
        write_canon_f32(out, self.jump_velocity);
        write_canon_f32(out, self.max_pitch_rad);
        write_canon_f32(out, self.player_height);
        write_canon_f32(out, self.headshot_height_threshold);
        out.extend_from_slice(&self.max_health.to_le_bytes());
        out.extend_from_slice(&self.respawn_delay_ticks.to_le_bytes());
        out.extend_from_slice(&self.interp_delay_ticks.to_le_bytes());
        write_canon_f64(out, self.min_interp_delay_ticks);
        write_canon_f64(out, self.max_interp_delay_ticks);
        out.extend_from_slice(&(self.max_redundant_inputs as u32).to_le_bytes());
        out.extend_from_slice(&self.min_input_buffer_ticks.to_le_bytes());
        out.extend_from_slice(&self.max_input_buffer_ticks.to_le_bytes());
        write_canon_f64(out, self.clock_sync_max_scale_delta);
        out.extend_from_slice(&self.max_rewind_ticks.to_le_bytes());
        write_canon_f32(out, self.reconcile_error_threshold);
        write_canon_f32(out, self.reconcile_velocity_threshold);
        out.extend_from_slice(&(self.max_input_history as u32).to_le_bytes());
    }

    pub fn content_hash(&self) -> u64 {
        let mut buf = Vec::with_capacity(128);
        self.write_canonical_bytes(&mut buf);
        fnv1a_64(&buf)
    }
}

impl Default for SimConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}
