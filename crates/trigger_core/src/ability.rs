//! Generic, data-driven, deterministic ability framework.
//!
//! Abilities are defined as deterministic `AbilitySpec` records inside `AbilityRegistry`
//! so client prediction and server authority run the exact same tick simulation without external dependencies.

use std::collections::HashMap;
use std::fmt;

use crate::weapon::{fnv1a_64, is_valid_weapon_slug, write_canon_f32, write_len_str};
use crate::Vec3;

pub const ABILITY_PHASE_READY: u8 = 0;
pub const ABILITY_PHASE_CASTING: u8 = 1;
pub const ABILITY_PHASE_ACTIVE: u8 = 2;
pub const MAX_ABILITIES_PER_REGISTRY: usize = 255;

/// Data-driven 1-byte ability identifier assigned deterministically in sorted-slug order
/// inside [`AbilityRegistry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct AbilityId(pub u8);

impl AbilityId {
    /// Built-in default slot ID for `"tactical_dash"`.
    pub const TACTICAL_DASH: Self = Self(0);

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        Self(raw)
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

#[derive(Debug, Clone, PartialEq)]
pub struct AbilitySpec {
    pub id: AbilityId,
    pub slug: String,
    pub name: String,
    pub short_name: String,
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
    pub fn tactical_dash() -> Self {
        Self {
            id: AbilityId::TACTICAL_DASH,
            slug: "tactical_dash".to_string(),
            name: "Tactical Dash".to_string(),
            short_name: "DASH".to_string(),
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
        }
    }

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbilityRegistryError {
    EmptyRegistry,
    TooManyAbilities { max: usize, actual: usize },
    InvalidSlug(String),
    DuplicateSlug(String),
    InvalidSpec { slug: String, reason: &'static str },
}

impl fmt::Display for AbilityRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRegistry => write!(f, "ability registry must contain at least one ability"),
            Self::TooManyAbilities { max, actual } => {
                write!(f, "ability registry has {actual} entries (maximum is {max})")
            }
            Self::InvalidSlug(s) => write!(f, "invalid ability slug `{s}`"),
            Self::DuplicateSlug(s) => write!(f, "duplicate ability slug `{s}`"),
            Self::InvalidSpec { slug, reason } => {
                write!(f, "invalid ability spec `{slug}`: {reason}")
            }
        }
    }
}

impl std::error::Error for AbilityRegistryError {}

#[derive(Debug, Clone, PartialEq)]
pub struct AbilityRegistry {
    specs: Vec<AbilitySpec>,
    slug_to_id: HashMap<String, AbilityId>,
    content_hash: u64,
}

impl AbilityRegistry {
    pub fn new(mut specs: Vec<AbilitySpec>) -> Result<Self, AbilityRegistryError> {
        if specs.is_empty() {
            return Err(AbilityRegistryError::EmptyRegistry);
        }
        if specs.len() > MAX_ABILITIES_PER_REGISTRY {
            return Err(AbilityRegistryError::TooManyAbilities {
                max: MAX_ABILITIES_PER_REGISTRY,
                actual: specs.len(),
            });
        }
        for spec in &specs {
            if !is_valid_weapon_slug(&spec.slug) {
                return Err(AbilityRegistryError::InvalidSlug(spec.slug.clone()));
            }
            validate_ability_spec(spec)?;
        }
        specs.sort_by(|a, b| a.slug.cmp(&b.slug));
        let mut slug_to_id = HashMap::with_capacity(specs.len());
        for (idx, spec) in specs.iter_mut().enumerate() {
            let id = AbilityId(idx as u8);
            spec.id = id;
            if slug_to_id.insert(spec.slug.clone(), id).is_some() {
                return Err(AbilityRegistryError::DuplicateSlug(spec.slug.clone()));
            }
        }
        let mut reg = Self {
            specs,
            slug_to_id,
            content_hash: 0,
        };
        reg.content_hash = fnv1a_64(&reg.canonical_sim_bytes());
        Ok(reg)
    }

    pub fn builtin_default() -> Self {
        Self::new(vec![AbilitySpec::tactical_dash()])
            .expect("built-in ability registry must be valid")
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    #[inline]
    pub fn contains(&self, id: AbilityId) -> bool {
        usize::from(id.0) < self.specs.len()
    }

    #[inline]
    pub fn spec(&self, id: AbilityId) -> Option<&AbilitySpec> {
        self.specs.get(usize::from(id.0))
    }

    #[inline]
    pub fn spec_or_default(&self, id: AbilityId) -> &AbilitySpec {
        self.spec(id).unwrap_or(&self.specs[0])
    }

    #[inline]
    pub fn specs(&self) -> &[AbilitySpec] {
        &self.specs
    }

    #[inline]
    pub fn id_by_slug(&self, slug: &str) -> Option<AbilityId> {
        self.slug_to_id.get(slug).copied()
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn write_canonical_sim_bytes(&self, out: &mut Vec<u8>) {
        const FORMAT_VERSION: u8 = 1;
        out.push(FORMAT_VERSION);
        out.extend_from_slice(&(self.specs.len() as u16).to_le_bytes());
        for spec in &self.specs {
            out.push(spec.id.0);
            write_len_str(out, &spec.slug);
            out.push(spec.max_charges);
            write_canon_f32(out, spec.cooldown_sec);
            write_canon_f32(out, spec.cast_sec);
            write_canon_f32(out, spec.active_sec);
            out.push(u8::from(spec.interrupts_reload));
            out.push(u8::from(spec.interrupts_ads));
            out.push(u8::from(spec.usable_in_air));
            match spec.effect {
                AbilityEffect::DashImpulse {
                    horizontal_speed,
                    upward_boost,
                } => {
                    out.push(0);
                    write_canon_f32(out, horizontal_speed);
                    write_canon_f32(out, upward_boost);
                }
                AbilityEffect::SpeedBoost { speed_multiplier } => {
                    out.push(1);
                    write_canon_f32(out, speed_multiplier);
                }
                AbilityEffect::Custom => {
                    out.push(2);
                }
            }
        }
    }

    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_canonical_sim_bytes(&mut out);
        out
    }
}

pub fn validate_ability_spec(spec: &AbilitySpec) -> Result<(), AbilityRegistryError> {
    let err = |reason: &'static str| AbilityRegistryError::InvalidSpec {
        slug: spec.slug.clone(),
        reason,
    };
    if spec.name.trim().is_empty() {
        return Err(err("name must be non-empty"));
    }
    if spec.short_name.trim().is_empty() {
        return Err(err("short_name must be non-empty"));
    }
    if spec.max_charges == 0 {
        return Err(err("max_charges must be >= 1"));
    }
    if !spec.cooldown_sec.is_finite() || spec.cooldown_sec <= 0.0 {
        return Err(err("cooldown_sec must be finite and > 0"));
    }
    if !spec.cast_sec.is_finite() || spec.cast_sec < 0.0 {
        return Err(err("cast_sec must be finite and >= 0"));
    }
    if !spec.active_sec.is_finite() || spec.active_sec < 0.0 {
        return Err(err("active_sec must be finite and >= 0"));
    }
    match spec.effect {
        AbilityEffect::DashImpulse {
            horizontal_speed,
            upward_boost,
        } => {
            if !horizontal_speed.is_finite() || horizontal_speed < 0.0 {
                return Err(err("effect.horizontal_speed must be finite and >= 0"));
            }
            if !upward_boost.is_finite() {
                return Err(err("effect.upward_boost must be finite"));
            }
        }
        AbilityEffect::SpeedBoost { speed_multiplier } => {
            if !speed_multiplier.is_finite() || speed_multiplier <= 0.0 {
                return Err(err("effect.speed_multiplier must be finite and > 0"));
            }
        }
        AbilityEffect::Custom => {}
    }
    Ok(())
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
        Self {
            ability_id: AbilityId::TACTICAL_DASH,
            phase_kind: ABILITY_PHASE_READY,
            charges: 2,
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
        Self {
            ability_id: AbilityId::TACTICAL_DASH,
            phase: AbilityPhase::Ready,
            charges: 2,
            cooldown_ticks_left: 0,
            prev_activate_held: false,
            pending_dir: Vec3::new(0.0, 0.0, -1.0),
        }
    }
}

impl AbilityState {
    pub fn new(ability_id: AbilityId, registry: &AbilityRegistry) -> Self {
        Self::new_with_spec(registry.spec_or_default(ability_id))
    }

    pub fn new_with_spec(spec: &AbilitySpec) -> Self {
        Self {
            ability_id: spec.id,
            phase: AbilityPhase::Ready,
            charges: spec.max_charges,
            cooldown_ticks_left: 0,
            prev_activate_held: false,
            pending_dir: Vec3::new(0.0, 0.0, -1.0),
        }
    }

    pub fn reset_for_spawn(&mut self, registry: &AbilityRegistry) {
        *self = Self::new(self.ability_id, registry);
    }

    pub fn is_active(&self) -> bool {
        matches!(self.phase, AbilityPhase::Active { .. })
    }

    pub fn cooldown_sec_remaining(&self, tick_rate: u32) -> f32 {
        f32::from(self.cooldown_ticks_left) / (tick_rate.max(1) as f32)
    }

    pub fn step_tick(
        &mut self,
        registry: &AbilityRegistry,
        input: AbilityInput,
        tick_rate: u32,
    ) -> AbilityStepOutcome {
        let spec = registry.spec_or_default(self.ability_id);
        self.step_tick_with_spec(spec, input, tick_rate)
    }

    /// Advances cooldown/phase timers on a starved server tick without injecting a synthetic
    /// button-release edge that would cause a held key to double-trigger on the next real packet.
    pub fn step_starved_tick(
        &mut self,
        registry: &AbilityRegistry,
        tick_rate: u32,
    ) -> AbilityStepOutcome {
        let prev_held = self.prev_activate_held;
        let out = self.step_tick(registry, AbilityInput::default(), tick_rate);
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

    pub fn apply_snapshot_state(
        &mut self,
        snap: AbilitySnapshotState,
        registry: &AbilityRegistry,
        tick_rate: u32,
    ) {
        let Some(spec) = registry.spec(snap.ability_id) else {
            return;
        };
        let prev_id = self.ability_id;
        self.ability_id = snap.ability_id;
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
