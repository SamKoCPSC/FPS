//! Deterministic player stance (Standing / Crouching / Sliding / Prone) and universal quick-melee
//! state machine shared by client prediction and server authority.

use crate::Vec3;

pub const STANCE_STANDING: u8 = 0;
pub const STANCE_CROUCHING: u8 = 1;
pub const STANCE_SLIDING: u8 = 2;
pub const STANCE_PRONE: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum StanceKind {
    #[default]
    Standing = STANCE_STANDING,
    Crouching = STANCE_CROUCHING,
    Sliding = STANCE_SLIDING,
    Prone = STANCE_PRONE,
}

impl StanceKind {
    pub const ALL: [Self; 4] = [Self::Standing, Self::Crouching, Self::Sliding, Self::Prone];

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
            _ => None,
        }
    }

    /// Authoritative collider capsule height (meters). Always satisfies `height >= 2 * radius`.
    #[inline]
    pub const fn capsule_height(self) -> f32 {
        match self {
            Self::Standing => 1.80,
            Self::Crouching | Self::Sliding => 1.15,
            Self::Prone => 0.72,
        }
    }

    /// Authoritative collider capsule radius (meters).
    #[inline]
    pub const fn capsule_radius(self) -> f32 {
        match self {
            Self::Standing | Self::Crouching | Self::Sliding => 0.40,
            Self::Prone => 0.34,
        }
    }

    /// First-person camera and hitscan eye height above feet (meters).
    #[inline]
    pub const fn eye_height(self) -> f32 {
        match self {
            Self::Standing => 1.50,
            Self::Crouching => 0.90,
            Self::Sliding => 0.84,
            Self::Prone => 0.42,
        }
    }

    /// Ground movement speed multiplier applied on top of weapon mobility (when not sliding).
    #[inline]
    pub const fn move_speed_scale(self) -> f32 {
        match self {
            Self::Standing | Self::Sliding => 1.0,
            Self::Crouching => 0.56,
            Self::Prone => 0.28,
        }
    }

    /// Multiplier applied to hipfire weapon spread (crouching and proning stabilize hipfire).
    #[inline]
    pub const fn hip_spread_scale(self) -> f32 {
        match self {
            Self::Standing => 1.0,
            Self::Crouching => 0.72,
            Self::Sliding => 0.88,
            Self::Prone => 0.55,
        }
    }

    #[inline]
    pub const fn allows_sprint(self) -> bool {
        matches!(self, Self::Standing)
    }

    #[inline]
    pub const fn hud_label(self) -> &'static str {
        match self {
            Self::Standing => "STAND",
            Self::Crouching => "CROUCH",
            Self::Sliding => "SLIDE",
            Self::Prone => "PRONE",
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
        sec_to_ticks(self.slide_duration_sec, tick_rate).max(1)
    }

    pub fn slide_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.slide_cooldown_sec, tick_rate).max(1)
    }

    pub fn melee_cooldown_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.melee_cooldown_sec, tick_rate).max(1)
    }

    pub fn melee_active_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.melee_active_sec, tick_rate).max(1)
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

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StanceInput {
    pub crouch: bool,
    pub prone: bool,
    pub sprint: bool,
    pub jump: bool,
    pub melee: bool,
    pub is_grounded: bool,
    pub allow_combat: bool,
    /// True when overhead world geometry allows expanding to `StanceKind::Standing`.
    pub can_stand: bool,
    /// True when overhead world geometry allows expanding to `StanceKind::Crouching`.
    pub can_crouch: bool,
    pub horiz_speed: f32,
    pub horiz_velocity_dir: Vec3,
    pub wish_dir: Vec3,
    pub look_forward: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StanceStepOutcome {
    pub started_slide: bool,
    pub slide_boost_velocity: Option<Vec3>,
    pub slide_cancel_jump: bool,
    /// Suppresses vertical jump launch when `Jump` was consumed to stand up from Prone.
    pub suppress_jump: bool,
    pub triggered_melee: bool,
    pub interrupt_ads: bool,
    pub interrupt_reload: bool,
}

/// Compact 4-byte wire subset of `StanceState` carried in delta snapshots (`MASK_STANCE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StanceSnapshotState {
    pub stance: StanceKind,
    pub slide_ticks_left: u8,
    pub slide_cooldown_ticks: u8,
    pub melee_cooldown_ticks: u8,
}

/// Deterministic per-player stance and quick-melee state shared by client prediction and server authority.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StanceState {
    pub stance: StanceKind,
    pub slide_ticks_left: u16,
    pub slide_cooldown_ticks: u16,
    pub melee_cooldown_ticks: u16,
    pub melee_active_ticks: u16,
    pub prev_crouch_held: bool,
    pub prev_prone_held: bool,
    pub prev_melee_held: bool,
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
            prev_crouch_held: false,
            prev_prone_held: false,
            prev_melee_held: false,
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

    pub fn step_tick(
        &mut self,
        input: StanceInput,
        tick_rate: u32,
        config: &StanceConfig,
    ) -> StanceStepOutcome {
        let mut outcome = StanceStepOutcome::default();

        // 1. Advance cooldown and active timers (slide cooldown only ticks down while grounded so
        // airborne jump arcs cannot reset cooldown for infinite slide-jump chaining).
        if input.is_grounded {
            self.slide_cooldown_ticks = self.slide_cooldown_ticks.saturating_sub(1);
        }
        self.melee_cooldown_ticks = self.melee_cooldown_ticks.saturating_sub(1);
        self.melee_active_ticks = self.melee_active_ticks.saturating_sub(1);

        let crouch_edge = input.crouch && !self.prev_crouch_held;
        let prone_edge = input.prone && !self.prev_prone_held;
        let melee_edge = input.melee && !self.prev_melee_held;

        // 2. Stance state transitions
        match self.stance {
            StanceKind::Standing => {
                if prone_edge && input.is_grounded {
                    self.stance = StanceKind::Prone;
                } else if input.crouch {
                    let can_slide = crouch_edge
                        && input.is_grounded
                        && input.sprint
                        && input.wish_dir.length_squared() > 1e-4
                        && input.horiz_speed >= config.slide_min_speed
                        && self.slide_cooldown_ticks == 0;
                    if can_slide {
                        let slide_dir = resolve_slide_dir(
                            input.horiz_velocity_dir,
                            input.wish_dir,
                            input.look_forward,
                        );
                        let boost_speed = config
                            .slide_boost_speed
                            .max(input.horiz_speed + config.slide_bonus_speed)
                            .min(config.slide_max_speed.max(config.slide_boost_speed));
                        self.stance = StanceKind::Sliding;
                        self.slide_ticks_left = config.slide_duration_ticks(tick_rate);
                        outcome.started_slide = true;
                        outcome.slide_boost_velocity = Some(slide_dir * boost_speed);
                    } else {
                        self.stance = StanceKind::Crouching;
                    }
                }
            }
            StanceKind::Sliding => {
                self.slide_ticks_left = self.slide_ticks_left.saturating_sub(1);

                let exit_stance = if input.jump && input.is_grounded {
                    // Slide-cancel jump: exit slide cleanly and carry horizontal momentum into jump.
                    outcome.slide_cancel_jump = true;
                    Some(if input.can_stand {
                        StanceKind::Standing
                    } else {
                        StanceKind::Crouching
                    })
                } else if prone_edge && input.is_grounded {
                    Some(StanceKind::Prone)
                } else if !input.is_grounded
                    || self.slide_ticks_left == 0
                    || input.horiz_speed < config.slide_stall_speed
                {
                    Some(if !input.crouch && input.can_stand {
                        StanceKind::Standing
                    } else {
                        StanceKind::Crouching
                    })
                } else {
                    None
                };

                if let Some(next_stance) = exit_stance {
                    self.slide_ticks_left = 0;
                    self.slide_cooldown_ticks = config.slide_cooldown_ticks(tick_rate);
                    self.stance = next_stance;
                }
            }
            StanceKind::Crouching => {
                if prone_edge && input.is_grounded {
                    self.stance = StanceKind::Prone;
                } else if !input.crouch && input.can_stand {
                    self.stance = StanceKind::Standing;
                }
            }
            StanceKind::Prone => {
                let wants_rise_to_stand = prone_edge
                    || input.jump
                    || (input.sprint && input.wish_dir.length_squared() > 1e-4);
                if wants_rise_to_stand {
                    if input.can_stand {
                        self.stance = StanceKind::Standing;
                    } else if input.can_crouch {
                        self.stance = StanceKind::Crouching;
                    }
                    if input.jump {
                        outcome.suppress_jump = true;
                    }
                } else if crouch_edge && input.can_crouch {
                    self.stance = StanceKind::Crouching;
                }
            }
        }

        // 3. Universal quick-melee (weapon bash) — rising-edge latched
        if melee_edge && input.allow_combat && self.melee_cooldown_ticks == 0 {
            self.melee_cooldown_ticks = config.melee_cooldown_ticks(tick_rate);
            self.melee_active_ticks = config.melee_active_ticks(tick_rate);
            outcome.triggered_melee = true;
            outcome.interrupt_ads = true;
            outcome.interrupt_reload = true;
        }

        self.prev_crouch_held = input.crouch;
        self.prev_prone_held = input.prone;
        self.prev_melee_held = input.melee;
        outcome
    }

    /// Advances stance and quick-melee timers on a starved server tick without injecting synthetic
    /// release edges or dropping a held crouch on transient UDP jitter.
    pub fn step_starved_tick(
        &mut self,
        is_grounded: bool,
        can_stand: bool,
        can_crouch: bool,
        horiz_speed: f32,
        tick_rate: u32,
        config: &StanceConfig,
    ) -> StanceStepOutcome {
        let prev_crouch = self.prev_crouch_held;
        let prev_prone = self.prev_prone_held;
        let prev_melee = self.prev_melee_held;
        let out = self.step_tick(
            StanceInput {
                crouch: prev_crouch,
                is_grounded,
                can_stand,
                can_crouch,
                horiz_speed,
                ..Default::default()
            },
            tick_rate,
            config,
        );
        self.prev_crouch_held = prev_crouch;
        self.prev_prone_held = prev_prone;
        self.prev_melee_held = prev_melee;
        out
    }

    pub fn to_snapshot_state(&self) -> StanceSnapshotState {
        StanceSnapshotState {
            stance: self.stance,
            slide_ticks_left: self.slide_ticks_left.min(u16::from(u8::MAX)) as u8,
            slide_cooldown_ticks: self.slide_cooldown_ticks.min(u16::from(u8::MAX)) as u8,
            melee_cooldown_ticks: self.melee_cooldown_ticks.min(u16::from(u8::MAX)) as u8,
        }
    }

    pub fn apply_snapshot_state(
        &mut self,
        snap: StanceSnapshotState,
        tick_rate: u32,
        config: &StanceConfig,
    ) {
        self.stance = snap.stance;
        self.slide_ticks_left = if matches!(snap.stance, StanceKind::Sliding) {
            u16::from(snap.slide_ticks_left)
        } else {
            0
        };
        self.slide_cooldown_ticks = u16::from(snap.slide_cooldown_ticks);
        self.melee_cooldown_ticks = u16::from(snap.melee_cooldown_ticks);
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

fn resolve_slide_dir(horiz_velocity_dir: Vec3, wish_dir: Vec3, look_forward: Vec3) -> Vec3 {
    for v in [horiz_velocity_dir, wish_dir, look_forward] {
        let flat = Vec3::new(v.x, 0.0, v.z);
        if flat.length_squared() > 1e-4 {
            return flat.normalized_or_zero();
        }
    }
    Vec3::new(0.0, 0.0, -1.0)
}

#[inline]
fn sec_to_ticks(sec: f32, tick_rate: u32) -> u16 {
    if !sec.is_finite() || sec <= 0.0 {
        return 0;
    }
    (sec * (tick_rate.max(1) as f32))
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16
}
