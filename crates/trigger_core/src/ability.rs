//! Generic, data-driven, deterministic ability framework.
//!
//! Abilities are defined as `const`-constructible `AbilitySpec` records so client prediction
//! and server authority run the exact same tick simulation without external dependencies.

use crate::Vec3;

pub const ABILITY_PHASE_READY: u8 = 0;
pub const ABILITY_PHASE_CASTING: u8 = 1;
pub const ABILITY_PHASE_ACTIVE: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum AbilityId {
    #[default]
    TacticalDash = 0,
}

impl AbilityId {
    pub const ALL: [Self; 1] = [Self::TacticalDash];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn try_from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::TacticalDash),
            _ => None,
        }
    }

    #[inline]
    pub const fn spec(self) -> &'static AbilitySpec {
        match self {
            Self::TacticalDash => &AbilitySpec::TACTICAL_DASH,
        }
    }
}

/// Extensible effect payload triggered when an ability activates or remains active.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AbilityEffect {
    /// Applies a directional burst velocity impulse on activation.
    DashImpulse {
        horizontal_speed: f32,
        upward_boost: f32,
    },
    /// Scales ground movement speed while the ability is in `AbilityPhase::Active`.
    SpeedBoost { speed_multiplier: f32 },
    /// Extension hook for game-specific abilities implemented by downstream forks.
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbilitySpec {
    pub id: AbilityId,
    pub name: &'static str,
    pub short_name: &'static str,
    pub max_charges: u8,
    pub cooldown_sec: f32,
    pub cast_sec: f32,
    pub active_sec: f32,
    pub interrupts_reload: bool,
    pub interrupts_ads: bool,
    pub usable_in_air: bool,
    pub effect: AbilityEffect,
}

impl AbilitySpec {
    /// Reference movement ability: 2-charge directional tactical dash usable on ground or in mid-air.
    pub const TACTICAL_DASH: Self = Self {
        id: AbilityId::TacticalDash,
        name: "Tactical Dash",
        short_name: "DASH",
        max_charges: 2,
        cooldown_sec: 5.0,
        cast_sec: 0.0,
        active_sec: 0.18,
        interrupts_reload: false,
        interrupts_ads: true,
        usable_in_air: true,
        effect: AbilityEffect::DashImpulse {
            horizontal_speed: 18.5,
            upward_boost: 1.8,
        },
    };

    pub fn cooldown_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.cooldown_sec, tick_rate).max(1)
    }

    pub fn cast_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.cast_sec, tick_rate)
    }

    pub fn active_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.active_sec, tick_rate)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AbilityPhase {
    #[default]
    Ready,
    Casting {
        ticks_left: u16,
        total_ticks: u16,
    },
    Active {
        ticks_left: u16,
        total_ticks: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AbilityInput {
    pub activate: bool,
    pub allow_combat: bool,
    pub is_grounded: bool,
    pub wish_dir: Vec3,
    pub look_forward: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbilityStepOutcome {
    pub activated: bool,
    pub finished: bool,
    pub interrupt_ads: bool,
    pub interrupt_reload: bool,
    pub impulse_velocity: Option<Vec3>,
    pub speed_multiplier: f32,
}

impl Default for AbilityStepOutcome {
    fn default() -> Self {
        Self {
            activated: false,
            finished: false,
            interrupt_ads: false,
            interrupt_reload: false,
            impulse_velocity: None,
            speed_multiplier: 1.0,
        }
    }
}

/// Compact 5-byte wire subset of `AbilityState` carried in delta snapshots (`MASK_ABILITY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbilitySnapshotState {
    pub ability_id: AbilityId,
    pub phase_kind: u8,
    pub charges: u8,
    pub cooldown_ticks_left: u16,
}

impl Default for AbilitySnapshotState {
    fn default() -> Self {
        let spec = AbilityId::TacticalDash.spec();
        Self {
            ability_id: AbilityId::TacticalDash,
            phase_kind: ABILITY_PHASE_READY,
            charges: spec.max_charges,
            cooldown_ticks_left: 0,
        }
    }
}

/// Deterministic per-player ability simulation state shared by client prediction and server authority.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbilityState {
    pub ability_id: AbilityId,
    pub phase: AbilityPhase,
    pub charges: u8,
    pub cooldown_ticks_left: u16,
    pub prev_activate_held: bool,
    pending_dir: Vec3,
}

impl Default for AbilityState {
    fn default() -> Self {
        Self::new(AbilityId::TacticalDash)
    }
}

impl AbilityState {
    pub fn new(ability_id: AbilityId) -> Self {
        let spec = ability_id.spec();
        Self {
            ability_id,
            phase: AbilityPhase::Ready,
            charges: spec.max_charges,
            cooldown_ticks_left: 0,
            prev_activate_held: false,
            pending_dir: Vec3::new(0.0, 0.0, -1.0),
        }
    }

    #[inline]
    pub const fn spec(&self) -> &'static AbilitySpec {
        self.ability_id.spec()
    }

    pub fn reset_for_spawn(&mut self) {
        *self = Self::new(self.ability_id);
    }

    pub fn is_active(&self) -> bool {
        matches!(self.phase, AbilityPhase::Active { .. })
    }

    pub fn cooldown_sec_remaining(&self, tick_rate: u32) -> f32 {
        f32::from(self.cooldown_ticks_left) / (tick_rate.max(1) as f32)
    }

    pub fn step_tick(&mut self, input: AbilityInput, tick_rate: u32) -> AbilityStepOutcome {
        let spec = self.spec();
        self.step_tick_with_spec(spec, input, tick_rate)
    }

    /// Advances cooldown/phase timers on a starved server tick without injecting a synthetic
    /// button-release edge that would cause a held key to double-trigger on the next real packet.
    pub fn step_starved_tick(&mut self, tick_rate: u32) -> AbilityStepOutcome {
        let prev_held = self.prev_activate_held;
        let out = self.step_tick(AbilityInput::default(), tick_rate);
        self.prev_activate_held = prev_held;
        out
    }

    pub fn step_tick_with_spec(
        &mut self,
        spec: &AbilitySpec,
        input: AbilityInput,
        tick_rate: u32,
    ) -> AbilityStepOutcome {
        let mut outcome = AbilityStepOutcome::default();

        // 1. Advance charge recharge cooldown
        if self.charges < spec.max_charges {
            if self.cooldown_ticks_left == 0 {
                self.cooldown_ticks_left = spec.cooldown_ticks(tick_rate);
            } else {
                self.cooldown_ticks_left = self.cooldown_ticks_left.saturating_sub(1);
                if self.cooldown_ticks_left == 0 {
                    self.charges = (self.charges + 1).min(spec.max_charges);
                    if self.charges < spec.max_charges {
                        self.cooldown_ticks_left = spec.cooldown_ticks(tick_rate);
                    }
                }
            }
        } else {
            self.cooldown_ticks_left = 0;
        }

        // 2. Advance active / casting phase timers
        let mut completed_cast = false;
        match &mut self.phase {
            AbilityPhase::Ready => {}
            AbilityPhase::Casting { ticks_left, .. } => {
                *ticks_left = ticks_left.saturating_sub(1);
                if *ticks_left == 0 {
                    completed_cast = true;
                }
            }
            AbilityPhase::Active { ticks_left, .. } => {
                *ticks_left = ticks_left.saturating_sub(1);
                if *ticks_left == 0 {
                    self.phase = AbilityPhase::Ready;
                    outcome.finished = true;
                }
            }
        }

        if completed_cast {
            self.trigger_effect(spec, self.pending_dir, tick_rate, &mut outcome);
        }

        // 3. Rising-edge activation when ready and a charge is available
        let trigger_edge = input.activate && !self.prev_activate_held;
        if trigger_edge
            && input.allow_combat
            && matches!(self.phase, AbilityPhase::Ready)
            && self.charges > 0
            && (spec.usable_in_air || input.is_grounded)
        {
            self.charges = self.charges.saturating_sub(1);
            if self.charges < spec.max_charges && self.cooldown_ticks_left == 0 {
                self.cooldown_ticks_left = spec.cooldown_ticks(tick_rate);
            }
            let dir = resolve_horizontal_dir(input.wish_dir, input.look_forward);
            let cast_ticks = spec.cast_ticks(tick_rate);
            if cast_ticks > 0 {
                self.pending_dir = dir;
                self.phase = AbilityPhase::Casting {
                    ticks_left: cast_ticks,
                    total_ticks: cast_ticks,
                };
                outcome.interrupt_ads = spec.interrupts_ads;
                outcome.interrupt_reload = spec.interrupts_reload;
            } else {
                self.trigger_effect(spec, dir, tick_rate, &mut outcome);
            }
        }

        // 4. Ongoing movement modifier while active
        if matches!(self.phase, AbilityPhase::Active { .. })
            && let AbilityEffect::SpeedBoost { speed_multiplier } = spec.effect
        {
            outcome.speed_multiplier = speed_multiplier.max(0.1);
        }

        self.prev_activate_held = input.activate;
        outcome
    }

    pub fn to_snapshot_state(&self) -> AbilitySnapshotState {
        let phase_kind = match self.phase {
            AbilityPhase::Ready => ABILITY_PHASE_READY,
            AbilityPhase::Casting { .. } => ABILITY_PHASE_CASTING,
            AbilityPhase::Active { .. } => ABILITY_PHASE_ACTIVE,
        };
        AbilitySnapshotState {
            ability_id: self.ability_id,
            phase_kind,
            charges: self.charges,
            cooldown_ticks_left: self.cooldown_ticks_left,
        }
    }

    pub fn apply_snapshot_state(&mut self, snap: AbilitySnapshotState, tick_rate: u32) {
        let prev_id = self.ability_id;
        self.ability_id = snap.ability_id;
        let spec = self.ability_id.spec();
        self.charges = snap.charges.min(spec.max_charges);
        self.cooldown_ticks_left = if self.charges >= spec.max_charges {
            0
        } else {
            snap.cooldown_ticks_left
        };
        let cur_phase_kind = match self.phase {
            AbilityPhase::Ready => ABILITY_PHASE_READY,
            AbilityPhase::Casting { .. } => ABILITY_PHASE_CASTING,
            AbilityPhase::Active { .. } => ABILITY_PHASE_ACTIVE,
        };
        if prev_id != snap.ability_id || cur_phase_kind != snap.phase_kind {
            self.phase = match snap.phase_kind {
                ABILITY_PHASE_CASTING => {
                    let ticks = spec.cast_ticks(tick_rate).max(1);
                    AbilityPhase::Casting {
                        ticks_left: ticks,
                        total_ticks: ticks,
                    }
                }
                ABILITY_PHASE_ACTIVE => {
                    let ticks = spec.active_ticks(tick_rate).max(1);
                    AbilityPhase::Active {
                        ticks_left: ticks,
                        total_ticks: ticks,
                    }
                }
                _ => AbilityPhase::Ready,
            };
        }
    }

    fn trigger_effect(
        &mut self,
        spec: &AbilitySpec,
        dir: Vec3,
        tick_rate: u32,
        outcome: &mut AbilityStepOutcome,
    ) {
        outcome.activated = true;
        outcome.interrupt_ads = spec.interrupts_ads;
        outcome.interrupt_reload = spec.interrupts_reload;

        match spec.effect {
            AbilityEffect::DashImpulse {
                horizontal_speed,
                upward_boost,
            } => {
                outcome.impulse_velocity = Some(Vec3::new(
                    dir.x * horizontal_speed,
                    upward_boost,
                    dir.z * horizontal_speed,
                ));
            }
            AbilityEffect::SpeedBoost { speed_multiplier } => {
                outcome.speed_multiplier = speed_multiplier.max(0.1);
            }
            AbilityEffect::Custom => {}
        }

        let active_ticks = spec.active_ticks(tick_rate);
        if active_ticks > 0 {
            self.phase = AbilityPhase::Active {
                ticks_left: active_ticks,
                total_ticks: active_ticks,
            };
        } else {
            self.phase = AbilityPhase::Ready;
        }
    }
}

fn resolve_horizontal_dir(wish_dir: Vec3, look_forward: Vec3) -> Vec3 {
    let wish_xz = Vec3::new(wish_dir.x, 0.0, wish_dir.z);
    if wish_xz.length_squared() > 1e-4 {
        return wish_xz.normalized_or_zero();
    }
    let look_xz = Vec3::new(look_forward.x, 0.0, look_forward.z);
    if look_xz.length_squared() > 1e-4 {
        return look_xz.normalized_or_zero();
    }
    Vec3::new(0.0, 0.0, -1.0)
}

fn sec_to_ticks(sec: f32, tick_rate: u32) -> u16 {
    if !sec.is_finite() || sec <= 0.0 {
        return 0;
    }
    ((sec * tick_rate.max(1) as f32).round() as u32).min(u32::from(u16::MAX)) as u16
}
