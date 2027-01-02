//! Deterministic player stance and locomotion state machine shared by client prediction and
//! server authority: Standing, Crouching, Sliding, Prone, Supine, Diving, WallRunning, Mantling,
//! Leaning, Coyote Time, Jump Buffering, Air Jumps, Wall Jumps, and Universal Quick-Melee.

use std::f32::consts::PI;

use crate::{MovementConfig, Vec3, wrap_angle};

pub const STANCE_STANDING: u8 = 0;
pub const STANCE_CROUCHING: u8 = 1;
pub const STANCE_SLIDING: u8 = 2;
pub const STANCE_PRONE: u8 = 3;
pub const STANCE_SUPINE: u8 = 4;
pub const STANCE_DIVING: u8 = 5;
pub const STANCE_WALL_RUNNING: u8 = 6;
pub const STANCE_MANTLING: u8 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum StanceKind {
    #[default]
    Standing = STANCE_STANDING,
    Crouching = STANCE_CROUCHING,
    Sliding = STANCE_SLIDING,
    Prone = STANCE_PRONE,
    Supine = STANCE_SUPINE,
    Diving = STANCE_DIVING,
    WallRunning = STANCE_WALL_RUNNING,
    Mantling = STANCE_MANTLING,
}

impl StanceKind {
    pub const ALL: [Self; 8] = [
        Self::Standing,
        Self::Crouching,
        Self::Sliding,
        Self::Prone,
        Self::Supine,
        Self::Diving,
        Self::WallRunning,
        Self::Mantling,
    ];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn try_from_u8(raw: u8) -> Option<Self> {
        match raw {
            STANCE_STANDING => Some(Self::Standing),
            STANCE_CROUCHING => Some(Self::Crouching),
            STANCE_SLIDING => Some(Self::Sliding),
            STANCE_PRONE => Some(Self::Prone),
            STANCE_SUPINE => Some(Self::Supine),
            STANCE_DIVING => Some(Self::Diving),
            STANCE_WALL_RUNNING => Some(Self::WallRunning),
            STANCE_MANTLING => Some(Self::Mantling),
            _ => None,
        }
    }

    /// Authoritative collider capsule height (meters). Always satisfies `height >= 2 * radius`.
    #[inline]
    pub const fn capsule_height(self) -> f32 {
        match self {
            Self::Standing => 1.80,
            Self::WallRunning => 1.65,
            Self::Mantling => 1.45,
            Self::Crouching | Self::Sliding => 1.15,
            Self::Diving => 0.80,
            Self::Prone | Self::Supine => 0.72,
        }
    }

    /// Authoritative collider capsule radius (meters).
    #[inline]
    pub const fn capsule_radius(self) -> f32 {
        match self {
            Self::Standing | Self::Crouching | Self::Sliding | Self::WallRunning | Self::Mantling => {
                0.40
            }
            Self::Prone | Self::Supine | Self::Diving => 0.34,
        }
    }

    /// First-person camera and hitscan eye height above feet (meters).
    #[inline]
    pub const fn eye_height(self) -> f32 {
        match self {
            Self::Standing => 1.50,
            Self::WallRunning => 1.42,
            Self::Mantling => 1.28,
            Self::Crouching => 0.90,
            Self::Sliding => 0.84,
            Self::Diving => 0.62,
            Self::Prone => 0.42,
            Self::Supine => 0.40,
        }
    }

    /// Ground movement speed multiplier applied on top of weapon mobility (when not sliding).
    #[inline]
    pub const fn move_speed_scale(self) -> f32 {
        match self {
            Self::Standing | Self::Sliding | Self::WallRunning | Self::Diving | Self::Mantling => {
                1.0
            }
            Self::Crouching => 0.56,
            Self::Prone | Self::Supine => 0.28,
        }
    }

    /// Multiplier applied to hipfire weapon spread (crouching, proning, and supine stabilize hipfire).
    #[inline]
    pub const fn hip_spread_scale(self) -> f32 {
        match self {
            Self::Standing => 1.0,
            Self::Crouching => 0.72,
            Self::Sliding => 0.88,
            Self::Prone | Self::Supine => 0.55,
            Self::Diving => 1.25,
            Self::WallRunning => 1.15,
            Self::Mantling => 1.35,
        }
    }

    #[inline]
    pub const fn allows_sprint(self) -> bool {
        matches!(self, Self::Standing)
    }

    #[inline]
    pub const fn allows_combat(self) -> bool {
        !matches!(self, Self::Mantling)
    }

    #[inline]
    pub const fn allows_lean(self) -> bool {
        matches!(
            self,
            Self::Standing | Self::Crouching | Self::Prone | Self::Supine
        )
    }

    #[inline]
    pub const fn is_low_prone(self) -> bool {
        matches!(self, Self::Prone | Self::Supine)
    }

    #[inline]
    pub const fn hud_label(self) -> &'static str {
        match self {
            Self::Standing => "STAND",
            Self::Crouching => "CROUCH",
            Self::Sliding => "SLIDE",
            Self::Prone => "PRONE",
            Self::Supine => "SUPINE",
            Self::Diving => "DIVE",
            Self::WallRunning => "WALLRUN",
            Self::Mantling => "MANTLE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StanceConfig {
    /// Minimum horizontal ground speed (m/s) while sprinting to initiate a slide on crouch press.
    pub slide_min_speed: f32,
    /// Target initial burst speed (m/s) when starting a slide.
    pub slide_boost_speed: f32,
    /// Minimum additive speed boost (m/s) over current speed when already fast.
    pub slide_bonus_speed: f32,
    /// Hard upper bound (m/s) on slide-entry boost speed to prevent unbounded velocity chaining.
    pub slide_max_speed: f32,
    /// Maximum slide duration (seconds).
    pub slide_duration_sec: f32,
    /// Grounded cooldown after a slide finishes before another slide can trigger (seconds).
    pub slide_cooldown_sec: f32,
    /// Low friction applied during a slide so momentum tapers smoothly.
    pub slide_friction: f32,
    /// Gentle lateral steering acceleration during a slide.
    pub slide_steer_accel: f32,
    /// Speed threshold (m/s) below which a stalled slide (e.g., hitting a wall) ends early.
    pub slide_stall_speed: f32,
    /// Universal quick-melee hitscan reach (meters).
    pub melee_reach_m: f32,
    /// Universal quick-melee body hit damage.
    pub melee_damage: i32,
    /// Universal quick-melee headshot damage multiplier.
    pub melee_headshot_multiplier: f32,
    /// Cooldown between quick-melee strikes (seconds).
    pub melee_cooldown_sec: f32,
    /// Brief weapon-bash active window blocking gun fire/ADS (seconds).
    pub melee_active_sec: f32,
}

impl StanceConfig {
    pub const DEFAULT: Self = Self {
        slide_min_speed: 6.5,
        slide_boost_speed: 12.6,
        slide_bonus_speed: 1.8,
        slide_max_speed: 13.5,
        slide_duration_sec: 0.72,
        slide_cooldown_sec: 0.65,
        slide_friction: 2.1,
        slide_steer_accel: 4.5,
        slide_stall_speed: 3.2,
        melee_reach_m: 2.5,
        melee_damage: 55,
        melee_headshot_multiplier: 1.82,
        melee_cooldown_sec: 0.55,
        melee_active_sec: 0.24,
    };

    pub fn slide_duration_ticks(&self, tick_rate: u32) -> u16 {
        crate::movement_config::sec_to_u16_ticks(self.slide_duration_sec, tick_rate).max(1)
    }

    pub fn slide_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        crate::movement_config::sec_to_u16_ticks(self.slide_cooldown_sec, tick_rate).max(1)
    }

    pub fn melee_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        crate::movement_config::sec_to_u16_ticks(self.melee_cooldown_sec, tick_rate).max(1)
    }

    pub fn melee_active_ticks(&self, tick_rate: u32) -> u16 {
        crate::movement_config::sec_to_u16_ticks(self.melee_active_sec, tick_rate).max(1)
    }

    pub fn melee_damage_for_hit(&self, is_headshot: bool) -> i32 {
        if is_headshot {
            (self.melee_damage as f32 * self.melee_headshot_multiplier).round() as i32
        } else {
            self.melee_damage
        }
    }
}

impl Default for StanceConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Result of horizontal wall-surface detection around the player capsule.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WallContact {
    /// Outward horizontal unit normal pointing away from the wall into the arena.
    pub normal: Vec3,
    /// `-1` = wall on player's left, `0` = no wall contact, `+1` = wall on player's right.
    pub side: i8,
}

/// Result of deterministic chest-wall + clear-top ledge probe for mantling / vaulting.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LedgeProbe {
    pub can_mantle: bool,
    /// Target feet position on top of the ledge once mantle completes.
    pub target_feet: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StanceInput {
    pub crouch: bool,
    pub prone: bool,
    pub sprint: bool,
    pub jump: bool,
    pub melee: bool,
    pub dive: bool,
    pub lean_left: bool,
    pub lean_right: bool,
    pub is_grounded: bool,
    pub allow_combat: bool,
    /// True when overhead world geometry allows expanding to `StanceKind::Standing`.
    pub can_stand: bool,
    /// True when overhead world geometry allows expanding to `StanceKind::Crouching`.
    pub can_crouch: bool,
    pub horiz_speed: f32,
    pub vertical_vel: f32,
    pub move_forward: f32,
    pub yaw: f32,
    pub feet_pos: Vec3,
    pub horiz_velocity_dir: Vec3,
    pub wish_dir: Vec3,
    pub look_forward: Vec3,
    pub wall: WallContact,
    pub ledge: LedgeProbe,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StanceStepOutcome {
    pub started_slide: bool,
    pub slide_boost_velocity: Option<Vec3>,
    pub slide_cancel_jump: bool,
    /// Suppresses normal grounded jump launch when `Jump` was consumed (e.g., standing up from
    /// Prone/Supine, starting Mantle, or executing Wall Jump).
    pub suppress_jump: bool,
    pub started_dive: bool,
    pub dive_launch_velocity: Option<Vec3>,
    pub landed_from_dive: bool,
    pub started_wall_run: bool,
    pub triggered_wall_jump: bool,
    pub wall_jump_velocity: Option<Vec3>,
    pub started_mantle: bool,
    pub mantle_position: Option<Vec3>,
    pub triggered_air_jump: bool,
    pub triggered_buffered_or_coyote_jump: bool,
    pub triggered_melee: bool,
    pub interrupt_ads: bool,
    pub interrupt_reload: bool,
}

/// Compact 8-byte wire subset of `StanceState` carried in delta snapshots (`MASK_STANCE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StanceSnapshotState {
    pub stance: StanceKind,
    pub slide_ticks_left: u8,
    pub slide_cooldown_ticks: u8,
    pub melee_cooldown_ticks: u8,
    /// Quantized lean in `-100..=100` (`lean_i8 / 100.0`).
    pub lean_i8: i8,
    pub air_jumps_used: u8,
    pub wall_jumps_used: u8,
    /// `-1` = wall on left, `0` = none, `+1` = wall on right.
    pub wall_run_side: i8,
}

impl StanceSnapshotState {
    #[inline]
    pub fn lean_amount(self) -> f32 {
        (f32::from(self.lean_i8) / 100.0).clamp(-1.0, 1.0)
    }
}

/// Deterministic per-player stance, parkour, lean, and quick-melee state shared by client
/// prediction and server authority.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StanceState {
    pub stance: StanceKind,
    pub slide_ticks_left: u16,
    pub slide_cooldown_ticks: u16,
    pub melee_cooldown_ticks: u16,
    pub melee_active_ticks: u16,
    pub dive_cooldown_ticks: u16,
    pub dive_recovery_ticks: u16,
    pub dive_air_grace_ticks: u8,
    pub dive_is_backward: bool,
    pub prone_anchor_yaw: f32,
    pub lean_amount: f32,
    pub coyote_ticks_left: u8,
    pub jump_buffer_ticks_left: u8,
    pub air_jumps_used: u8,
    pub wall_jumps_used: u8,
    pub wall_run_ticks_left: u16,
    pub wall_run_cooldown_ticks: u16,
    pub wall_run_side: i8,
    pub wall_run_normal: Vec3,
    pub last_wall_jump_normal: Vec3,
    pub has_last_wall_jump_normal: bool,
    pub mantle_ticks_left: u16,
    pub mantle_total_ticks: u16,
    pub mantle_start_pos: Vec3,
    pub mantle_end_pos: Vec3,
    pub prev_crouch_held: bool,
    pub prev_prone_held: bool,
    pub prev_melee_held: bool,
    pub prev_jump_held: bool,
    pub prev_dive_held: bool,
}

impl Default for StanceState {
    fn default() -> Self {
        Self::new()
    }
}

impl StanceState {
    pub const fn new() -> Self {
        Self {
            stance: StanceKind::Standing,
            slide_ticks_left: 0,
            slide_cooldown_ticks: 0,
            melee_cooldown_ticks: 0,
            melee_active_ticks: 0,
            dive_cooldown_ticks: 0,
            dive_recovery_ticks: 0,
            dive_air_grace_ticks: 0,
            dive_is_backward: false,
            prone_anchor_yaw: 0.0,
            lean_amount: 0.0,
            coyote_ticks_left: 0,
            jump_buffer_ticks_left: 0,
            air_jumps_used: 0,
            wall_jumps_used: 0,
            wall_run_ticks_left: 0,
            wall_run_cooldown_ticks: 0,
            wall_run_side: 0,
            wall_run_normal: Vec3::ZERO,
            last_wall_jump_normal: Vec3::ZERO,
            has_last_wall_jump_normal: false,
            mantle_ticks_left: 0,
            mantle_total_ticks: 0,
            mantle_start_pos: Vec3::ZERO,
            mantle_end_pos: Vec3::ZERO,
            prev_crouch_held: false,
            prev_prone_held: false,
            prev_melee_held: false,
            prev_jump_held: false,
            prev_dive_held: false,
        }
    }

    pub fn reset_for_spawn(&mut self) {
        *self = Self::new();
    }

    #[inline]
    pub const fn stance(&self) -> StanceKind {
        self.stance
    }

    #[inline]
    pub const fn is_sliding(&self) -> bool {
        matches!(self.stance, StanceKind::Sliding)
    }

    #[inline]
    pub const fn is_wall_running(&self) -> bool {
        matches!(self.stance, StanceKind::WallRunning)
    }

    #[inline]
    pub const fn is_mantling(&self) -> bool {
        matches!(self.stance, StanceKind::Mantling)
    }

    #[inline]
    pub const fn is_diving(&self) -> bool {
        matches!(self.stance, StanceKind::Diving)
    }

    #[inline]
    pub const fn is_melee_active(&self) -> bool {
        self.melee_active_ticks > 0
    }

    #[inline]
    pub const fn capsule_height(&self) -> f32 {
        self.stance.capsule_height()
    }

    #[inline]
    pub const fn capsule_radius(&self) -> f32 {
        self.stance.capsule_radius()
    }

    #[inline]
    pub const fn eye_height(&self) -> f32 {
        self.stance.eye_height()
    }

    /// Computes horizontal lateral offset vector for the player's eye/camera from `lean_amount`.
    pub fn lean_offset_vec(&self, yaw: f32, movement: &MovementConfig) -> Vec3 {
        if !movement.features.allow_lean || self.lean_amount.abs() < 1e-4 {
            return Vec3::ZERO;
        }
        let (sin_y, cos_y) = yaw.sin_cos();
        let right = Vec3::new(cos_y, 0.0, -sin_y);
        right * (self.lean_amount * movement.lean_max_offset_m)
    }

    /// Backward-compatible single-tick step using the default `MovementConfig` with `config`
    /// overriding its `stance` fields.
    pub fn step_tick(
        &mut self,
        input: StanceInput,
        tick_rate: u32,
        config: &StanceConfig,
    ) -> StanceStepOutcome {
        let mut mv = MovementConfig::sandbox();
        mv.stance = *config;
        self.step_tick_with_movement(input, tick_rate, &mv)
    }

    /// Advances all locomotion stances, parkour states, leaning, jump feel, and quick-melee
    /// by one deterministic tick under `movement`.
    pub fn step_tick_with_movement(
        &mut self,
        input: StanceInput,
        tick_rate: u32,
        movement: &MovementConfig,
    ) -> StanceStepOutcome {
        let mut outcome = StanceStepOutcome::default();
        let feat = movement.features;
        let scfg = &movement.stance;
        let dt = 1.0 / (tick_rate.max(1) as f32);

        // 1. Advance timers & grounded airborne counters
        if input.is_grounded && !matches!(self.stance, StanceKind::Diving | StanceKind::Mantling) {
            self.slide_cooldown_ticks = self.slide_cooldown_ticks.saturating_sub(1);
            self.dive_cooldown_ticks = self.dive_cooldown_ticks.saturating_sub(1);
            self.coyote_ticks_left = movement.coyote_ticks(tick_rate);
            self.air_jumps_used = 0;
            self.wall_jumps_used = 0;
            self.has_last_wall_jump_normal = false;
        } else {
            self.coyote_ticks_left = self.coyote_ticks_left.saturating_sub(1);
        }
        self.dive_recovery_ticks = self.dive_recovery_ticks.saturating_sub(1);
        self.dive_air_grace_ticks = self.dive_air_grace_ticks.saturating_sub(1);
        self.wall_run_cooldown_ticks = self.wall_run_cooldown_ticks.saturating_sub(1);
        self.melee_cooldown_ticks = self.melee_cooldown_ticks.saturating_sub(1);
        self.melee_active_ticks = self.melee_active_ticks.saturating_sub(1);
        self.jump_buffer_ticks_left = self.jump_buffer_ticks_left.saturating_sub(1);

        let crouch_edge = input.crouch && !self.prev_crouch_held;
        let prone_edge = input.prone && !self.prev_prone_held;
        let melee_edge = input.melee && !self.prev_melee_held;
        let jump_edge = input.jump && !self.prev_jump_held;
        let dive_edge = input.dive && !self.prev_dive_held;

        if jump_edge {
            self.jump_buffer_ticks_left = movement.jump_buffer_ticks(tick_rate).max(1);
        }

        // Helper: check whether wall normal differs enough from the last kicked wall to avoid
        // infinite vertical climbing on a single flat wall.
        let wall_allowed = |normal: Vec3, last: Vec3, has_last: bool| -> bool {
            if normal.length_squared() < 0.25 {
                return false;
            }
            if !has_last {
                return true;
            }
            let flat_n = Vec3::new(normal.x, 0.0, normal.z).normalized_or_zero();
            let flat_l = Vec3::new(last.x, 0.0, last.z).normalized_or_zero();
            flat_n.dot(flat_l) <= movement.wall_same_normal_max_dot
        };

        // 2. Stance state machine
        match self.stance {
            StanceKind::Mantling => {
                self.mantle_ticks_left = self.mantle_ticks_left.saturating_sub(1);
                if self.mantle_total_ticks > 0
                    && (self.mantle_end_pos - self.mantle_start_pos).length_squared() > 1e-4
                {
                    let total = f32::from(self.mantle_total_ticks);
                    let progress =
                        (1.0 - f32::from(self.mantle_ticks_left) / total).clamp(0.0, 1.0);
                    // Vertical lifts slightly ahead of horizontal so the capsule clears the ledge corner.
                    let ty = smoothstep((progress * 1.35).min(1.0));
                    let txz = smoothstep(((progress - 0.22) / 0.78).clamp(0.0, 1.0));
                    let pos = Vec3::new(
                        self.mantle_start_pos.x
                            + (self.mantle_end_pos.x - self.mantle_start_pos.x) * txz,
                        self.mantle_start_pos.y
                            + (self.mantle_end_pos.y - self.mantle_start_pos.y) * ty,
                        self.mantle_start_pos.z
                            + (self.mantle_end_pos.z - self.mantle_start_pos.z) * txz,
                    );
                    outcome.mantle_position = Some(pos);
                }
                outcome.suppress_jump = true;
                outcome.interrupt_ads = true;

                if self.mantle_ticks_left == 0 {
                    self.mantle_total_ticks = 0;
                    self.stance = if input.can_stand {
                        StanceKind::Standing
                    } else if feat.allow_crouch {
                        StanceKind::Crouching
                    } else {
                        StanceKind::Standing
                    };
                    self.air_jumps_used = 0;
                    self.wall_jumps_used = 0;
                    self.has_last_wall_jump_normal = false;
                }
            }
            StanceKind::Diving => {
                outcome.suppress_jump = true;
                if input.is_grounded && self.dive_air_grace_ticks == 0 {
                    let landing_stance = if self.dive_is_backward && feat.allow_supine {
                        Some(StanceKind::Supine)
                    } else if feat.allow_prone {
                        Some(StanceKind::Prone)
                    } else if feat.allow_crouch && input.can_crouch {
                        Some(StanceKind::Crouching)
                    } else if input.can_stand {
                        Some(StanceKind::Standing)
                    } else {
                        None
                    };
                    if let Some(next_stance) = landing_stance {
                        self.dive_cooldown_ticks = movement.dive_cooldown_ticks(tick_rate);
                        self.dive_recovery_ticks = movement.dive_land_recovery_ticks(tick_rate);
                        outcome.landed_from_dive = true;
                        self.stance = next_stance;
                        if next_stance == StanceKind::Supine {
                            self.prone_anchor_yaw = wrap_angle(input.yaw + PI);
                        } else if next_stance == StanceKind::Prone {
                            self.prone_anchor_yaw = wrap_angle(input.yaw);
                        }
                        self.air_jumps_used = 0;
                        self.wall_jumps_used = 0;
                        self.has_last_wall_jump_normal = false;
                    }
                }
            }
            StanceKind::WallRunning => {
                self.wall_run_ticks_left = self.wall_run_ticks_left.saturating_sub(1);
                if input.wall.side != 0 && input.wall.normal.length_squared() > 0.25 {
                    self.wall_run_normal =
                        Vec3::new(input.wall.normal.x, 0.0, input.wall.normal.z).normalized_or_zero();
                    self.wall_run_side = input.wall.side;
                }

                let exit_stance = if input.can_stand || !feat.allow_crouch {
                    StanceKind::Standing
                } else {
                    StanceKind::Crouching
                };
                let wants_wall_jump = jump_edge
                    && feat.allow_wall_jump
                    && self.wall_jumps_used < movement.max_wall_jumps
                    && self.wall_run_normal.length_squared() > 0.25;
                if wants_wall_jump {
                    let jump_vel = compute_wall_jump_velocity(
                        self.wall_run_normal,
                        input.wish_dir,
                        input.look_forward,
                        movement,
                    );
                    self.last_wall_jump_normal = self.wall_run_normal;
                    self.has_last_wall_jump_normal = true;
                    self.wall_jumps_used = self.wall_jumps_used.saturating_add(1);
                    self.wall_run_ticks_left = 0;
                    self.wall_run_cooldown_ticks = movement.wall_run_cooldown_ticks(tick_rate);
                    self.wall_run_side = 0;
                    self.stance = exit_stance;
                    self.jump_buffer_ticks_left = 0;
                    outcome.triggered_wall_jump = true;
                    outcome.wall_jump_velocity = Some(jump_vel);
                    outcome.suppress_jump = true;
                } else if feat.allow_mantle && input.ledge.can_mantle && input.jump {
                    self.begin_mantle(input.feet_pos, input.ledge.target_feet, tick_rate, movement, &mut outcome);
                } else if input.is_grounded
                    || input.wall.side == 0
                    || self.wall_run_ticks_left == 0
                    || input.crouch
                    || input.horiz_speed < movement.wall_run_min_speed * 0.55
                {
                    self.wall_run_ticks_left = 0;
                    self.wall_run_cooldown_ticks = movement.wall_run_cooldown_ticks(tick_rate);
                    self.wall_run_side = 0;
                    self.stance = exit_stance;
                }
            }
            StanceKind::Standing => {
                // 2a. Ledge mantle on jump press / buffer near climbable ledge
                if feat.allow_mantle
                    && input.ledge.can_mantle
                    && (jump_edge || self.jump_buffer_ticks_left > 0)
                {
                    self.begin_mantle(input.feet_pos, input.ledge.target_feet, tick_rate, movement, &mut outcome);
                }
                // 2b. 360° Sprint Dive (Alt) while grounded
                else if feat.allow_dive
                    && dive_edge
                    && input.is_grounded
                    && self.dive_cooldown_ticks == 0
                    && (input.sprint || input.horiz_speed >= movement.dive_min_speed)
                {
                    let dive_dir = resolve_slide_dir(
                        input.wish_dir,
                        input.horiz_velocity_dir,
                        input.look_forward,
                    );
                    let fwd_flat = Vec3::new(input.look_forward.x, 0.0, input.look_forward.z)
                        .normalized_or_zero();
                    let backward =
                        fwd_flat.length_squared() > 0.25 && dive_dir.dot(fwd_flat) < -0.25;
                    self.stance = StanceKind::Diving;
                    self.dive_is_backward = backward;
                    self.dive_air_grace_ticks = 4;
                    self.coyote_ticks_left = 0;
                    self.jump_buffer_ticks_left = 0;
                    outcome.started_dive = true;
                    outcome.dive_launch_velocity = Some(Vec3::new(
                        dive_dir.x * movement.dive_horiz_speed,
                        movement.dive_up_velocity,
                        dive_dir.z * movement.dive_horiz_speed,
                    ));
                    outcome.suppress_jump = true;
                }
                // 2c. Prone entry
                else if feat.allow_prone && prone_edge && input.is_grounded {
                    self.stance = StanceKind::Prone;
                    self.prone_anchor_yaw = wrap_angle(input.yaw);
                }
                // 2d. Slide or Crouch
                else if input.crouch && (feat.allow_crouch || feat.allow_slide) {
                    let can_slide = feat.allow_slide
                        && crouch_edge
                        && input.is_grounded
                        && input.sprint
                        && (feat.allow_omni_sprint || input.move_forward > 0.25)
                        && input.wish_dir.length_squared() > 1e-4
                        && input.horiz_speed >= scfg.slide_min_speed
                        && self.slide_cooldown_ticks == 0;
                    if can_slide {
                        let slide_dir = resolve_slide_dir(
                            input.horiz_velocity_dir,
                            input.wish_dir,
                            input.look_forward,
                        );
                        let boost_speed = scfg
                            .slide_boost_speed
                            .max(input.horiz_speed + scfg.slide_bonus_speed)
                            .min(scfg.slide_max_speed.max(scfg.slide_boost_speed));
                        self.stance = StanceKind::Sliding;
                        self.slide_ticks_left = scfg.slide_duration_ticks(tick_rate);
                        outcome.started_slide = true;
                        outcome.slide_boost_velocity = Some(slide_dir * boost_speed);
                    } else if feat.allow_crouch {
                        self.stance = StanceKind::Crouching;
                    }
                }
                // 2e. Airborne Wall Jump (wall-bounce without needing a wall run first)
                else if !input.is_grounded
                    && self.coyote_ticks_left == 0
                    && feat.allow_wall_jump
                    && (jump_edge || self.jump_buffer_ticks_left > 0)
                    && input.wall.side != 0
                    && self.wall_jumps_used < movement.max_wall_jumps
                    && wall_allowed(
                        input.wall.normal,
                        self.last_wall_jump_normal,
                        self.has_last_wall_jump_normal,
                    )
                {
                    let wn = Vec3::new(input.wall.normal.x, 0.0, input.wall.normal.z)
                        .normalized_or_zero();
                    let jump_vel =
                        compute_wall_jump_velocity(wn, input.wish_dir, input.look_forward, movement);
                    self.last_wall_jump_normal = wn;
                    self.has_last_wall_jump_normal = true;
                    self.wall_jumps_used = self.wall_jumps_used.saturating_add(1);
                    self.wall_run_cooldown_ticks = movement.wall_run_cooldown_ticks(tick_rate);
                    self.jump_buffer_ticks_left = 0;
                    outcome.triggered_wall_jump = true;
                    outcome.wall_jump_velocity = Some(jump_vel);
                    outcome.suppress_jump = true;
                }
                // 2f. Airborne Wall Run engagement
                else if !input.is_grounded
                    && feat.allow_wall_run
                    && self.wall_run_cooldown_ticks == 0
                    && input.wall.side != 0
                    && input.horiz_speed >= movement.wall_run_min_speed
                    && input.move_forward > 0.1
                    && input.vertical_vel > -8.0
                    && wall_allowed(
                        input.wall.normal,
                        self.last_wall_jump_normal,
                        self.has_last_wall_jump_normal,
                    )
                {
                    let wn = Vec3::new(input.wall.normal.x, 0.0, input.wall.normal.z)
                        .normalized_or_zero();
                    self.stance = StanceKind::WallRunning;
                    self.wall_run_ticks_left = movement.wall_run_max_ticks(tick_rate);
                    self.wall_run_side = input.wall.side;
                    self.wall_run_normal = wn;
                    outcome.started_wall_run = true;
                }
            }
            StanceKind::Sliding => {
                self.slide_ticks_left = self.slide_ticks_left.saturating_sub(1);

                let exit_stance = if input.jump && input.is_grounded {
                    outcome.slide_cancel_jump = true;
                    Some(if input.can_stand {
                        StanceKind::Standing
                    } else {
                        StanceKind::Crouching
                    })
                } else if feat.allow_prone && prone_edge && input.is_grounded {
                    self.prone_anchor_yaw = wrap_angle(input.yaw);
                    Some(StanceKind::Prone)
                } else if !input.is_grounded
                    || self.slide_ticks_left == 0
                    || input.horiz_speed < scfg.slide_stall_speed
                {
                    Some(if !input.crouch && input.can_stand {
                        StanceKind::Standing
                    } else if feat.allow_crouch {
                        StanceKind::Crouching
                    } else {
                        StanceKind::Standing
                    })
                } else {
                    None
                };

                if let Some(next_stance) = exit_stance {
                    self.slide_ticks_left = 0;
                    self.slide_cooldown_ticks = scfg.slide_cooldown_ticks(tick_rate);
                    self.stance = next_stance;
                }
            }
            StanceKind::Crouching => {
                if feat.allow_mantle
                    && input.ledge.can_mantle
                    && (jump_edge || self.jump_buffer_ticks_left > 0)
                {
                    self.begin_mantle(input.feet_pos, input.ledge.target_feet, tick_rate, movement, &mut outcome);
                } else if feat.allow_prone && prone_edge && input.is_grounded {
                    self.stance = StanceKind::Prone;
                    self.prone_anchor_yaw = wrap_angle(input.yaw);
                } else if !input.crouch && input.can_stand {
                    self.stance = StanceKind::Standing;
                }
            }
            StanceKind::Prone | StanceKind::Supine => {
                // Allow brief landing settle after a dive before sprint/jump forces an instant stand-up.
                let can_exit_low = self.dive_recovery_ticks == 0;
                let wants_rise_to_stand = can_exit_low
                    && (prone_edge
                        || input.jump
                        || (input.sprint && input.wish_dir.length_squared() > 1e-4));

                if wants_rise_to_stand {
                    if input.can_stand {
                        self.stance = StanceKind::Standing;
                    } else if feat.allow_crouch && input.can_crouch {
                        self.stance = StanceKind::Crouching;
                    }
                    if input.jump {
                        outcome.suppress_jump = true;
                        self.jump_buffer_ticks_left = 0;
                    }
                } else if can_exit_low && feat.allow_crouch && crouch_edge && input.can_crouch {
                    self.stance = StanceKind::Crouching;
                } else if feat.allow_supine && dive_edge {
                    // Explicit belly <-> back roll on Dive key while prone/supine.
                    if self.stance == StanceKind::Prone {
                        self.stance = StanceKind::Supine;
                        self.prone_anchor_yaw = wrap_angle(input.yaw + PI);
                    } else {
                        self.stance = StanceKind::Prone;
                        self.prone_anchor_yaw = wrap_angle(input.yaw);
                    }
                } else if feat.allow_supine && feat.allow_auto_supine {
                    // Omnimovement prone <-> supine hysteresis from camera yaw relative to body anchor.
                    let delta_rad = wrap_angle(input.yaw - self.prone_anchor_yaw).abs();
                    if self.stance == StanceKind::Prone
                        && delta_rad >= movement.auto_supine_angle_deg.to_radians()
                    {
                        self.stance = StanceKind::Supine;
                    } else if self.stance == StanceKind::Supine
                        && delta_rad <= movement.prone_return_angle_deg.to_radians()
                    {
                        self.stance = StanceKind::Prone;
                    }
                }
            }
        }

        // 3. Coyote jump, buffered landing jump, and mid-air double jumps
        if !outcome.suppress_jump && matches!(self.stance, StanceKind::Standing | StanceKind::Crouching) {
            if input.is_grounded && (input.jump || self.jump_buffer_ticks_left > 0) {
                // Consume coyote/buffer on both direct/held bunny-hop and pre-land buffered jump
                if !input.jump {
                    outcome.triggered_buffered_or_coyote_jump = true;
                }
                self.jump_buffer_ticks_left = 0;
                self.coyote_ticks_left = 0;
            } else if !input.is_grounded && self.coyote_ticks_left > 0 && jump_edge {
                // Coyote jump right after stepping off a ledge!
                outcome.triggered_buffered_or_coyote_jump = true;
                self.coyote_ticks_left = 0;
                self.jump_buffer_ticks_left = 0;
            } else if !input.is_grounded
                && self.coyote_ticks_left == 0
                && jump_edge
                && self.stance == StanceKind::Standing
                && self.air_jumps_used < feat.max_air_jumps
            {
                self.air_jumps_used = self.air_jumps_used.saturating_add(1);
                self.jump_buffer_ticks_left = 0;
                outcome.triggered_air_jump = true;
            }
        }

        // 4. Deterministic tactical leaning (`lean_amount` in [-1.0, +1.0])
        let target_lean = if feat.allow_lean && self.stance.allows_lean() {
            match (input.lean_left, input.lean_right) {
                (true, false) => -1.0_f32,
                (false, true) => 1.0_f32,
                _ => 0.0_f32,
            }
        } else {
            0.0_f32
        };
        let max_step = movement.lean_speed * dt;
        let diff = target_lean - self.lean_amount;
        if diff.abs() <= max_step {
            self.lean_amount = target_lean;
        } else {
            self.lean_amount = (self.lean_amount + diff.signum() * max_step).clamp(-1.0, 1.0);
        }

        // 5. Universal quick-melee (weapon bash) — rising-edge latched
        if melee_edge
            && input.allow_combat
            && self.stance.allows_combat()
            && self.melee_cooldown_ticks == 0
        {
            self.melee_cooldown_ticks = scfg.melee_cooldown_ticks(tick_rate);
            self.melee_active_ticks = scfg.melee_active_ticks(tick_rate);
            outcome.triggered_melee = true;
            outcome.interrupt_ads = true;
            outcome.interrupt_reload = true;
        }

        self.prev_crouch_held = input.crouch;
        self.prev_prone_held = input.prone;
        self.prev_melee_held = input.melee;
        self.prev_jump_held = input.jump;
        self.prev_dive_held = input.dive;
        outcome
    }

    fn begin_mantle(
        &mut self,
        start_pos: Vec3,
        end_pos: Vec3,
        tick_rate: u32,
        movement: &MovementConfig,
        outcome: &mut StanceStepOutcome,
    ) {
        let ticks = movement.mantle_duration_ticks(tick_rate);
        self.stance = StanceKind::Mantling;
        self.mantle_start_pos = start_pos;
        self.mantle_end_pos = end_pos;
        self.mantle_total_ticks = ticks;
        self.mantle_ticks_left = ticks;
        self.wall_run_ticks_left = 0;
        self.wall_run_side = 0;
        self.coyote_ticks_left = 0;
        self.jump_buffer_ticks_left = 0;
        outcome.started_mantle = true;
        outcome.mantle_position = Some(start_pos);
        outcome.suppress_jump = true;
        outcome.interrupt_ads = true;
        outcome.interrupt_reload = true;
    }

    /// Backward-compatible starved-tick step wrapper.
    pub fn step_starved_tick(
        &mut self,
        is_grounded: bool,
        can_stand: bool,
        can_crouch: bool,
        horiz_speed: f32,
        tick_rate: u32,
        config: &StanceConfig,
    ) -> StanceStepOutcome {
        let mut mv = MovementConfig::sandbox();
        mv.stance = *config;
        self.step_starved_tick_with_movement(
            is_grounded,
            can_stand,
            can_crouch,
            horiz_speed,
            tick_rate,
            &mv,
        )
    }

    /// Advances stance and quick-melee timers on a starved server tick without injecting synthetic
    /// release edges or dropping held crouch, supine facing, active wall-run contact, or held lean
    /// on transient UDP jitter.
    pub fn step_starved_tick_with_movement(
        &mut self,
        is_grounded: bool,
        can_stand: bool,
        can_crouch: bool,
        horiz_speed: f32,
        tick_rate: u32,
        movement: &MovementConfig,
    ) -> StanceStepOutcome {
        let prev_crouch = self.prev_crouch_held;
        let prev_prone = self.prev_prone_held;
        let prev_melee = self.prev_melee_held;
        let prev_jump = self.prev_jump_held;
        let prev_dive = self.prev_dive_held;
        let prev_lean = self.lean_amount;
        let stable_yaw = if self.stance == StanceKind::Supine {
            wrap_angle(self.prone_anchor_yaw + PI)
        } else {
            self.prone_anchor_yaw
        };
        let preserved_wall = if self.stance == StanceKind::WallRunning {
            WallContact {
                normal: self.wall_run_normal,
                side: self.wall_run_side,
            }
        } else {
            WallContact::default()
        };
        let out = self.step_tick_with_movement(
            StanceInput {
                crouch: prev_crouch,
                is_grounded,
                can_stand,
                can_crouch,
                horiz_speed,
                yaw: stable_yaw,
                wall: preserved_wall,
                ..Default::default()
            },
            tick_rate,
            movement,
        );
        self.prev_crouch_held = prev_crouch;
        self.prev_prone_held = prev_prone;
        self.prev_melee_held = prev_melee;
        self.prev_jump_held = prev_jump;
        self.prev_dive_held = prev_dive;
        if self.stance.allows_lean() && movement.features.allow_lean {
            self.lean_amount = prev_lean;
        }
        out
    }

    /// Resets `prone_anchor_yaw` from the player's authoritative yaw when reconciling into
    /// `Prone` or `Supine` without a matching predicted stance frame.
    pub fn sync_prone_anchor_for_yaw(&mut self, yaw: f32) {
        match self.stance {
            StanceKind::Supine => self.prone_anchor_yaw = wrap_angle(yaw + PI),
            StanceKind::Prone => self.prone_anchor_yaw = wrap_angle(yaw),
            _ => {}
        }
    }

    pub fn to_snapshot_state(&self) -> StanceSnapshotState {
        let active_ticks = match self.stance {
            StanceKind::Sliding => self.slide_ticks_left,
            StanceKind::WallRunning => self.wall_run_ticks_left,
            StanceKind::Mantling => self.mantle_ticks_left,
            StanceKind::Prone | StanceKind::Supine => self.dive_recovery_ticks,
            _ => 0,
        };
        let lean_i8 = (self.lean_amount.clamp(-1.0, 1.0) * 100.0).round() as i8;
        StanceSnapshotState {
            stance: self.stance,
            slide_ticks_left: active_ticks.min(u16::from(u8::MAX)) as u8,
            slide_cooldown_ticks: self.slide_cooldown_ticks.min(u16::from(u8::MAX)) as u8,
            melee_cooldown_ticks: self.melee_cooldown_ticks.min(u16::from(u8::MAX)) as u8,
            lean_i8,
            air_jumps_used: self.air_jumps_used,
            wall_jumps_used: self.wall_jumps_used,
            wall_run_side: self.wall_run_side.clamp(-1, 1),
        }
    }

    pub fn apply_snapshot_state(
        &mut self,
        snap: StanceSnapshotState,
        tick_rate: u32,
        config: &StanceConfig,
    ) {
        let prev_stance = self.stance;
        self.stance = snap.stance;
        self.slide_ticks_left = if matches!(snap.stance, StanceKind::Sliding) {
            u16::from(snap.slide_ticks_left)
        } else {
            0
        };
        if matches!(snap.stance, StanceKind::WallRunning) {
            self.wall_run_ticks_left = u16::from(snap.slide_ticks_left);
            if prev_stance != StanceKind::WallRunning {
                self.wall_run_normal = Vec3::ZERO;
            }
        } else {
            self.wall_run_ticks_left = 0;
            self.wall_run_normal = Vec3::ZERO;
        }
        if matches!(snap.stance, StanceKind::Mantling) {
            self.mantle_ticks_left = u16::from(snap.slide_ticks_left);
            // If local prediction was not already mantling, invalidate local mantle endpoints so
            // replay never interpolates `(0, 0, 0)` or stale coordinates from an earlier mantle.
            if prev_stance != StanceKind::Mantling {
                self.mantle_total_ticks = 0;
                self.mantle_start_pos = Vec3::ZERO;
                self.mantle_end_pos = Vec3::ZERO;
            }
        } else {
            self.mantle_ticks_left = 0;
            self.mantle_total_ticks = 0;
        }
        self.dive_recovery_ticks = if matches!(snap.stance, StanceKind::Prone | StanceKind::Supine) {
            u16::from(snap.slide_ticks_left)
        } else {
            0
        };
        self.slide_cooldown_ticks = u16::from(snap.slide_cooldown_ticks);
        self.melee_cooldown_ticks = u16::from(snap.melee_cooldown_ticks);
        self.lean_amount = snap.lean_amount();
        self.air_jumps_used = snap.air_jumps_used;
        self.wall_jumps_used = snap.wall_jumps_used;
        self.wall_run_side = snap.wall_run_side.clamp(-1, 1);

        let cd_total = config.melee_cooldown_ticks(tick_rate);
        let active_total = config.melee_active_ticks(tick_rate);
        self.melee_active_ticks = if self.melee_cooldown_ticks == 0 {
            0
        } else {
            let elapsed = cd_total.saturating_sub(self.melee_cooldown_ticks);
            active_total.saturating_sub(elapsed)
        };
    }
}

fn compute_wall_jump_velocity(
    wall_normal: Vec3,
    wish_dir: Vec3,
    look_forward: Vec3,
    movement: &MovementConfig,
) -> Vec3 {
    let wn = Vec3::new(wall_normal.x, 0.0, wall_normal.z).normalized_or_zero();
    let fwd_raw = if wish_dir.length_squared() > 1e-4 {
        wish_dir
    } else {
        look_forward
    };
    let fwd_flat = Vec3::new(fwd_raw.x, 0.0, fwd_raw.z);
    // Remove inward component so forward boost glides along or away from the wall, never into it.
    let into_wall = fwd_flat.dot(wn).min(0.0);
    let tangent = (fwd_flat - wn * into_wall).normalized_or_zero();
    Vec3::new(
        wn.x * movement.wall_jump_normal_speed + tangent.x * movement.wall_jump_forward_boost,
        movement.wall_jump_up_speed,
        wn.z * movement.wall_jump_normal_speed + tangent.z * movement.wall_jump_forward_boost,
    )
}

fn resolve_slide_dir(primary: Vec3, secondary: Vec3, tertiary: Vec3) -> Vec3 {
    for v in [primary, secondary, tertiary] {
        let flat = Vec3::new(v.x, 0.0, v.z);
        if flat.length_squared() > 1e-4 {
            return flat.normalized_or_zero();
        }
    }
    Vec3::new(0.0, 0.0, -1.0)
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
