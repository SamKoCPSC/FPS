use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;
use trigger_core::{MovementConfig, MovementPreset};

use crate::ContentError;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MovementFile {
    profile: Option<ProfileSection>,
    features: Option<FeaturesSection>,
    jump: Option<JumpSection>,
    slide: Option<SlideSection>,
    dive: Option<DiveSection>,
    supine: Option<SupineSection>,
    wall: Option<WallSection>,
    mantle: Option<MantleSection>,
    lean: Option<LeanSection>,
    melee: Option<MeleeSection>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileSection {
    preset: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FeaturesSection {
    allow_sprint: Option<bool>,
    allow_omni_sprint: Option<bool>,
    allow_crouch: Option<bool>,
    allow_slide: Option<bool>,
    allow_downhill_slide: Option<bool>,
    allow_dive: Option<bool>,
    allow_prone: Option<bool>,
    allow_supine: Option<bool>,
    allow_auto_supine: Option<bool>,
    allow_lean: Option<bool>,
    allow_wall_jump: Option<bool>,
    allow_wall_run: Option<bool>,
    allow_mantle: Option<bool>,
    allow_coyote_time: Option<bool>,
    allow_jump_buffer: Option<bool>,
    max_air_jumps: Option<u8>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct JumpSection {
    coyote_time_sec: Option<f32>,
    jump_buffer_sec: Option<f32>,
    air_jump_velocity: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SlideSection {
    min_speed: Option<f32>,
    boost_speed: Option<f32>,
    bonus_speed: Option<f32>,
    max_speed: Option<f32>,
    duration_sec: Option<f32>,
    cooldown_sec: Option<f32>,
    friction: Option<f32>,
    steer_accel: Option<f32>,
    stall_speed: Option<f32>,
    downhill_accel: Option<f32>,
    downhill_max_speed: Option<f32>,
    downhill_min_slope_sin: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiveSection {
    min_speed: Option<f32>,
    horiz_speed: Option<f32>,
    up_velocity: Option<f32>,
    air_control: Option<f32>,
    cooldown_sec: Option<f32>,
    land_recovery_sec: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SupineSection {
    auto_supine_angle_deg: Option<f32>,
    prone_return_angle_deg: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WallSection {
    run_min_speed: Option<f32>,
    run_speed: Option<f32>,
    run_max_sec: Option<f32>,
    run_gravity_scale: Option<f32>,
    run_cooldown_sec: Option<f32>,
    run_roll_deg: Option<f32>,
    jump_normal_speed: Option<f32>,
    jump_up_speed: Option<f32>,
    jump_forward_boost: Option<f32>,
    max_wall_jumps: Option<u8>,
    same_normal_max_dot: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MantleSection {
    min_height: Option<f32>,
    max_height: Option<f32>,
    duration_sec: Option<f32>,
    forward_clearance: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LeanSection {
    max_offset_m: Option<f32>,
    max_roll_deg: Option<f32>,
    speed: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeleeSection {
    reach_m: Option<f32>,
    damage: Option<i32>,
    headshot_multiplier: Option<f32>,
    cooldown_sec: Option<f32>,
    active_sec: Option<f32>,
}

pub fn load_movement_from_str(raw: &str) -> Result<MovementConfig, ContentError> {
    parse_movement_with_path(raw, Path::new("<memory>"))
}

pub fn load_movement_from_file(path: &Path) -> Result<MovementConfig, ContentError> {
    let raw = std::fs::read_to_string(path).map_err(|source| ContentError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_movement_with_path(&raw, path)
}

fn parse_movement_with_path(raw: &str, path: &Path) -> Result<MovementConfig, ContentError> {
    let parsed: MovementFile = toml::from_str(raw).map_err(|err| ContentError::TomlParse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    let preset = match parsed.profile.and_then(|p| p.preset) {
        Some(raw_preset) => {
            MovementPreset::from_cfg_str(&raw_preset).ok_or_else(|| ContentError::Validation {
                path: path.to_path_buf(),
                message: format!(
                    "unknown movement preset '{raw_preset}' (expected sandbox, tactical, arena, or classic)"
                ),
            })?
        }
        None => MovementPreset::Sandbox,
    };

    let mut cfg = MovementConfig::from_preset(preset);

    if let Some(f) = parsed.features {
        apply_opt(&mut cfg.features.allow_sprint, f.allow_sprint);
        apply_opt(&mut cfg.features.allow_omni_sprint, f.allow_omni_sprint);
        apply_opt(&mut cfg.features.allow_crouch, f.allow_crouch);
        apply_opt(&mut cfg.features.allow_slide, f.allow_slide);
        apply_opt(&mut cfg.features.allow_downhill_slide, f.allow_downhill_slide);
        apply_opt(&mut cfg.features.allow_dive, f.allow_dive);
        apply_opt(&mut cfg.features.allow_prone, f.allow_prone);
        apply_opt(&mut cfg.features.allow_supine, f.allow_supine);
        apply_opt(&mut cfg.features.allow_auto_supine, f.allow_auto_supine);
        apply_opt(&mut cfg.features.allow_lean, f.allow_lean);
        apply_opt(&mut cfg.features.allow_wall_jump, f.allow_wall_jump);
        apply_opt(&mut cfg.features.allow_wall_run, f.allow_wall_run);
        apply_opt(&mut cfg.features.allow_mantle, f.allow_mantle);
        apply_opt(&mut cfg.features.allow_coyote_time, f.allow_coyote_time);
        apply_opt(&mut cfg.features.allow_jump_buffer, f.allow_jump_buffer);
        apply_opt(&mut cfg.features.max_air_jumps, f.max_air_jumps);
    }

    if let Some(j) = parsed.jump {
        apply_opt(&mut cfg.coyote_time_sec, j.coyote_time_sec);
        apply_opt(&mut cfg.jump_buffer_sec, j.jump_buffer_sec);
        apply_opt(&mut cfg.air_jump_velocity, j.air_jump_velocity);
    }

    if let Some(s) = parsed.slide {
        apply_opt(&mut cfg.stance.slide_min_speed, s.min_speed);
        apply_opt(&mut cfg.stance.slide_boost_speed, s.boost_speed);
        apply_opt(&mut cfg.stance.slide_bonus_speed, s.bonus_speed);
        apply_opt(&mut cfg.stance.slide_max_speed, s.max_speed);
        apply_opt(&mut cfg.stance.slide_duration_sec, s.duration_sec);
        apply_opt(&mut cfg.stance.slide_cooldown_sec, s.cooldown_sec);
        apply_opt(&mut cfg.stance.slide_friction, s.friction);
        apply_opt(&mut cfg.stance.slide_steer_accel, s.steer_accel);
        apply_opt(&mut cfg.stance.slide_stall_speed, s.stall_speed);
        apply_opt(&mut cfg.downhill_slide_accel, s.downhill_accel);
        apply_opt(&mut cfg.downhill_slide_max_speed, s.downhill_max_speed);
        apply_opt(&mut cfg.downhill_min_slope_sin, s.downhill_min_slope_sin);
    }

    if let Some(d) = parsed.dive {
        apply_opt(&mut cfg.dive_min_speed, d.min_speed);
        apply_opt(&mut cfg.dive_horiz_speed, d.horiz_speed);
        apply_opt(&mut cfg.dive_up_velocity, d.up_velocity);
        apply_opt(&mut cfg.dive_air_control, d.air_control);
        apply_opt(&mut cfg.dive_cooldown_sec, d.cooldown_sec);
        apply_opt(&mut cfg.dive_land_recovery_sec, d.land_recovery_sec);
    }

    if let Some(sup) = parsed.supine {
        apply_opt(&mut cfg.auto_supine_angle_deg, sup.auto_supine_angle_deg);
        apply_opt(&mut cfg.prone_return_angle_deg, sup.prone_return_angle_deg);
    }

    if let Some(w) = parsed.wall {
        apply_opt(&mut cfg.wall_run_min_speed, w.run_min_speed);
        apply_opt(&mut cfg.wall_run_speed, w.run_speed);
        apply_opt(&mut cfg.wall_run_max_sec, w.run_max_sec);
        apply_opt(&mut cfg.wall_run_gravity_scale, w.run_gravity_scale);
        apply_opt(&mut cfg.wall_run_cooldown_sec, w.run_cooldown_sec);
        apply_opt(&mut cfg.wall_run_roll_deg, w.run_roll_deg);
        apply_opt(&mut cfg.wall_jump_normal_speed, w.jump_normal_speed);
        apply_opt(&mut cfg.wall_jump_up_speed, w.jump_up_speed);
        apply_opt(&mut cfg.wall_jump_forward_boost, w.jump_forward_boost);
        apply_opt(&mut cfg.max_wall_jumps, w.max_wall_jumps);
        apply_opt(&mut cfg.wall_same_normal_max_dot, w.same_normal_max_dot);
    }

    if let Some(m) = parsed.mantle {
        apply_opt(&mut cfg.mantle_min_height, m.min_height);
        apply_opt(&mut cfg.mantle_max_height, m.max_height);
        apply_opt(&mut cfg.mantle_duration_sec, m.duration_sec);
        apply_opt(&mut cfg.mantle_forward_clearance, m.forward_clearance);
    }

    if let Some(l) = parsed.lean {
        apply_opt(&mut cfg.lean_max_offset_m, l.max_offset_m);
        apply_opt(&mut cfg.lean_max_roll_deg, l.max_roll_deg);
        apply_opt(&mut cfg.lean_speed, l.speed);
    }

    if let Some(m) = parsed.melee {
        apply_opt(&mut cfg.stance.melee_reach_m, m.reach_m);
        apply_opt(&mut cfg.stance.melee_damage, m.damage);
        apply_opt(
            &mut cfg.stance.melee_headshot_multiplier,
            m.headshot_multiplier,
        );
        apply_opt(&mut cfg.stance.melee_cooldown_sec, m.cooldown_sec);
        apply_opt(&mut cfg.stance.melee_active_sec, m.active_sec);
    }

    Ok(cfg.sanitized())
}

pub fn movement_to_toml_string(cfg: &MovementConfig) -> String {
    let c = cfg.sanitized();
    let f = c.features;
    let s = c.stance;
    let mut out = String::with_capacity(2048);
    let _ = writeln!(out, "# Trigger Movement Configuration (config/movement.toml)");
    let _ = writeln!(out, "[profile]");
    let _ = writeln!(out, "preset = \"{}\"", c.preset.as_cfg_str());
    let _ = writeln!(out);
    let _ = writeln!(out, "[features]");
    let _ = writeln!(out, "allow_sprint = {}", f.allow_sprint);
    let _ = writeln!(out, "allow_omni_sprint = {}", f.allow_omni_sprint);
    let _ = writeln!(out, "allow_crouch = {}", f.allow_crouch);
    let _ = writeln!(out, "allow_slide = {}", f.allow_slide);
    let _ = writeln!(out, "allow_downhill_slide = {}", f.allow_downhill_slide);
    let _ = writeln!(out, "allow_dive = {}", f.allow_dive);
    let _ = writeln!(out, "allow_prone = {}", f.allow_prone);
    let _ = writeln!(out, "allow_supine = {}", f.allow_supine);
    let _ = writeln!(out, "allow_auto_supine = {}", f.allow_auto_supine);
    let _ = writeln!(out, "allow_lean = {}", f.allow_lean);
    let _ = writeln!(out, "allow_wall_jump = {}", f.allow_wall_jump);
    let _ = writeln!(out, "allow_wall_run = {}", f.allow_wall_run);
    let _ = writeln!(out, "allow_mantle = {}", f.allow_mantle);
    let _ = writeln!(out, "allow_coyote_time = {}", f.allow_coyote_time);
    let _ = writeln!(out, "allow_jump_buffer = {}", f.allow_jump_buffer);
    let _ = writeln!(out, "max_air_jumps = {}", f.max_air_jumps);
    let _ = writeln!(out);
    let _ = writeln!(out, "[jump]");
    let _ = writeln!(out, "coyote_time_sec = {:.3}", c.coyote_time_sec);
    let _ = writeln!(out, "jump_buffer_sec = {:.3}", c.jump_buffer_sec);
    let _ = writeln!(out, "air_jump_velocity = {:.2}", c.air_jump_velocity);
    let _ = writeln!(out);
    let _ = writeln!(out, "[slide]");
    let _ = writeln!(out, "min_speed = {:.2}", s.slide_min_speed);
    let _ = writeln!(out, "boost_speed = {:.2}", s.slide_boost_speed);
    let _ = writeln!(out, "bonus_speed = {:.2}", s.slide_bonus_speed);
    let _ = writeln!(out, "max_speed = {:.2}", s.slide_max_speed);
    let _ = writeln!(out, "duration_sec = {:.2}", s.slide_duration_sec);
    let _ = writeln!(out, "cooldown_sec = {:.2}", s.slide_cooldown_sec);
    let _ = writeln!(out, "friction = {:.2}", s.slide_friction);
    let _ = writeln!(out, "steer_accel = {:.2}", s.slide_steer_accel);
    let _ = writeln!(out, "stall_speed = {:.2}", s.slide_stall_speed);
    let _ = writeln!(out, "downhill_accel = {:.2}", c.downhill_slide_accel);
    let _ = writeln!(out, "downhill_max_speed = {:.2}", c.downhill_slide_max_speed);
    let _ = writeln!(out, "downhill_min_slope_sin = {:.3}", c.downhill_min_slope_sin);
    let _ = writeln!(out);
    let _ = writeln!(out, "[dive]");
    let _ = writeln!(out, "min_speed = {:.2}", c.dive_min_speed);
    let _ = writeln!(out, "horiz_speed = {:.2}", c.dive_horiz_speed);
    let _ = writeln!(out, "up_velocity = {:.2}", c.dive_up_velocity);
    let _ = writeln!(out, "air_control = {:.2}", c.dive_air_control);
    let _ = writeln!(out, "cooldown_sec = {:.2}", c.dive_cooldown_sec);
    let _ = writeln!(out, "land_recovery_sec = {:.2}", c.dive_land_recovery_sec);
    let _ = writeln!(out);
    let _ = writeln!(out, "[supine]");
    let _ = writeln!(out, "auto_supine_angle_deg = {:.1}", c.auto_supine_angle_deg);
    let _ = writeln!(out, "prone_return_angle_deg = {:.1}", c.prone_return_angle_deg);
    let _ = writeln!(out);
    let _ = writeln!(out, "[wall]");
    let _ = writeln!(out, "run_min_speed = {:.2}", c.wall_run_min_speed);
    let _ = writeln!(out, "run_speed = {:.2}", c.wall_run_speed);
    let _ = writeln!(out, "run_max_sec = {:.2}", c.wall_run_max_sec);
    let _ = writeln!(out, "run_gravity_scale = {:.2}", c.wall_run_gravity_scale);
    let _ = writeln!(out, "run_cooldown_sec = {:.2}", c.wall_run_cooldown_sec);
    let _ = writeln!(out, "run_roll_deg = {:.1}", c.wall_run_roll_deg);
    let _ = writeln!(out, "jump_normal_speed = {:.2}", c.wall_jump_normal_speed);
    let _ = writeln!(out, "jump_up_speed = {:.2}", c.wall_jump_up_speed);
    let _ = writeln!(out, "jump_forward_boost = {:.2}", c.wall_jump_forward_boost);
    let _ = writeln!(out, "max_wall_jumps = {}", c.max_wall_jumps);
    let _ = writeln!(out, "same_normal_max_dot = {:.2}", c.wall_same_normal_max_dot);
    let _ = writeln!(out);
    let _ = writeln!(out, "[mantle]");
    let _ = writeln!(out, "min_height = {:.2}", c.mantle_min_height);
    let _ = writeln!(out, "max_height = {:.2}", c.mantle_max_height);
    let _ = writeln!(out, "duration_sec = {:.2}", c.mantle_duration_sec);
    let _ = writeln!(out, "forward_clearance = {:.2}", c.mantle_forward_clearance);
    let _ = writeln!(out);
    let _ = writeln!(out, "[lean]");
    let _ = writeln!(out, "max_offset_m = {:.2}", c.lean_max_offset_m);
    let _ = writeln!(out, "max_roll_deg = {:.1}", c.lean_max_roll_deg);
    let _ = writeln!(out, "speed = {:.2}", c.lean_speed);
    let _ = writeln!(out);
    let _ = writeln!(out, "[melee]");
    let _ = writeln!(out, "reach_m = {:.2}", s.melee_reach_m);
    let _ = writeln!(out, "damage = {}", s.melee_damage);
    let _ = writeln!(out, "headshot_multiplier = {:.2}", s.melee_headshot_multiplier);
    let _ = writeln!(out, "cooldown_sec = {:.2}", s.melee_cooldown_sec);
    let _ = writeln!(out, "active_sec = {:.2}", s.melee_active_sec);
    out
}

#[inline]
fn apply_opt<T>(dst: &mut T, src: Option<T>) {
    if let Some(v) = src {
        *dst = v;
    }
}
