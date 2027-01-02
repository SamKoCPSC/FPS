use std::fs;
use std::path::Path;

use serde::Deserialize;
use trigger_core::SimConfig;

use crate::ContentError;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SimFile {
    tick: Option<TickSection>,
    physics: Option<PhysicsSection>,
    player: Option<PlayerSection>,
    netcode: Option<NetcodeSection>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TickSection {
    tick_rate: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PhysicsSection {
    max_ground_speed: Option<f32>,
    ground_accelerate: Option<f32>,
    ground_friction: Option<f32>,
    stop_speed: Option<f32>,
    air_accelerate: Option<f32>,
    air_speed_cap: Option<f32>,
    gravity: Option<f32>,
    jump_velocity: Option<f32>,
    max_pitch_rad: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlayerSection {
    player_height: Option<f32>,
    headshot_height_threshold: Option<f32>,
    max_health: Option<i32>,
    respawn_delay_ticks: Option<i32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetcodeSection {
    interp_delay_ticks: Option<u32>,
    min_interp_delay_ticks: Option<f64>,
    max_interp_delay_ticks: Option<f64>,
    max_redundant_inputs: Option<usize>,
    min_input_buffer_ticks: Option<u32>,
    max_input_buffer_ticks: Option<u32>,
    clock_sync_max_scale_delta: Option<f64>,
    max_rewind_ticks: Option<u32>,
    reconcile_error_threshold: Option<f32>,
    reconcile_velocity_threshold: Option<f32>,
    max_input_history: Option<usize>,
}

pub fn load_sim_from_str(raw: &str) -> Result<SimConfig, ContentError> {
    parse_sim_with_path(raw, Path::new("<memory>"))
}

pub fn load_sim_from_file(path: &Path) -> Result<SimConfig, ContentError> {
    let raw = fs::read_to_string(path).map_err(|source| ContentError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_sim_with_path(&raw, path)
}

fn parse_sim_with_path(raw: &str, path: &Path) -> Result<SimConfig, ContentError> {
    let parsed: SimFile = toml::from_str(raw).map_err(|err| ContentError::TomlParse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    let mut cfg = SimConfig::DEFAULT;

    if let Some(t) = parsed.tick {
        apply_opt(&mut cfg.tick_rate, t.tick_rate);
    }

    if let Some(p) = parsed.physics {
        apply_opt(&mut cfg.max_ground_speed, p.max_ground_speed);
        apply_opt(&mut cfg.ground_accelerate, p.ground_accelerate);
        apply_opt(&mut cfg.ground_friction, p.ground_friction);
        apply_opt(&mut cfg.stop_speed, p.stop_speed);
        apply_opt(&mut cfg.air_accelerate, p.air_accelerate);
        apply_opt(&mut cfg.air_speed_cap, p.air_speed_cap);
        apply_opt(&mut cfg.gravity, p.gravity);
        apply_opt(&mut cfg.jump_velocity, p.jump_velocity);
        apply_opt(&mut cfg.max_pitch_rad, p.max_pitch_rad);
    }

    if let Some(pl) = parsed.player {
        apply_opt(&mut cfg.player_height, pl.player_height);
        apply_opt(
            &mut cfg.headshot_height_threshold,
            pl.headshot_height_threshold,
        );
        apply_opt(&mut cfg.max_health, pl.max_health);
        apply_opt(&mut cfg.respawn_delay_ticks, pl.respawn_delay_ticks);
    }

    if let Some(n) = parsed.netcode {
        apply_opt(&mut cfg.interp_delay_ticks, n.interp_delay_ticks);
        apply_opt(&mut cfg.min_interp_delay_ticks, n.min_interp_delay_ticks);
        apply_opt(&mut cfg.max_interp_delay_ticks, n.max_interp_delay_ticks);
        apply_opt(&mut cfg.max_redundant_inputs, n.max_redundant_inputs);
        apply_opt(&mut cfg.min_input_buffer_ticks, n.min_input_buffer_ticks);
        apply_opt(&mut cfg.max_input_buffer_ticks, n.max_input_buffer_ticks);
        apply_opt(
            &mut cfg.clock_sync_max_scale_delta,
            n.clock_sync_max_scale_delta,
        );
        apply_opt(&mut cfg.max_rewind_ticks, n.max_rewind_ticks);
        apply_opt(
            &mut cfg.reconcile_error_threshold,
            n.reconcile_error_threshold,
        );
        apply_opt(
            &mut cfg.reconcile_velocity_threshold,
            n.reconcile_velocity_threshold,
        );
        apply_opt(&mut cfg.max_input_history, n.max_input_history);
    }

    cfg.validate()?;
    Ok(cfg)
}

#[inline]
fn apply_opt<T>(slot: &mut T, opt: Option<T>) {
    if let Some(value) = opt {
        *slot = value;
    }
}
