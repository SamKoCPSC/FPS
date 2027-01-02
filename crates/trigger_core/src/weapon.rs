//! Generic, data-driven, deterministic weapon handling framework.
//!
//! All weapon specs (`MobilityConfig`, `HandlingConfig`, `FireConfig`, `BallisticsConfig`,
//! `SpreadModel`, `RecoilModel`, `ReloadConfig`) are pure `const`-constructible data so
//! client prediction and server authority share one zero-dependency simulation path.

use std::f32::consts::TAU;
use std::fmt;

pub const WEAPON_PHASE_READY: u8 = 0;
pub const WEAPON_PHASE_EQUIPPING: u8 = 1;
pub const WEAPON_PHASE_RELOADING_TACTICAL: u8 = 2;
pub const WEAPON_PHASE_RELOADING_EMPTY: u8 = 3;
pub const WEAPON_PHASE_HOLSTERING: u8 = 4;

pub const MAX_WEAPON_SLUG_BYTES: usize = 32;
pub const MAX_WEAPONS_PER_REGISTRY: usize = 255;

const MILLI_TICKS_PER_TICK: u32 = 1_000;

/// Compact 1-byte wire identifier indexing into the active `WeaponRegistry`.
///
/// IDs are assigned deterministically by sorting weapon slugs lexicographically (`0..N`).
/// For `WeaponRegistry::builtin_default()`, the built-in constants map to:
/// `"assault_rifle" = 0`, `"knife" = 1`, `"pistol" = 2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct WeaponId(pub u8);

impl WeaponId {
    pub const ASSAULT_RIFLE: Self = Self(0);
    pub const KNIFE: Self = Self(1);
    pub const PISTOL: Self = Self(2);

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        Self(raw)
    }
}

/// Movement and strafe speed multipliers driven by weapon weight, ADS, sprint, and firing state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MobilityConfig {
    pub move_speed_scale: f32,
    pub sprint_speed_scale: f32,
    pub hip_strafe_speed_scale: f32,
    pub ads_move_speed_scale: f32,
    pub ads_strafe_speed_scale: f32,
    pub firing_move_speed_scale: f32,
    pub firing_strafe_speed_scale: f32,
}

/// Weapon handling timings (draw, holster, ADS in/out, sprint-to-fire) and optical zoom geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandlingConfig {
    pub draw_sec: f32,
    pub holster_sec: f32,
    pub ads_enter_sec: f32,
    pub ads_exit_sec: f32,
    pub sprint_to_fire_sec: f32,
    pub ads_fov_scale: f32,
    pub ads_eye_relief_m: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireMode {
    FullAuto,
    SemiAuto,
    Burst {
        count: u8,
        burst_interval_ticks: u16,
        cooldown_ticks: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FireConfig {
    pub mode: FireMode,
    pub rpm: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BallisticsKind {
    Hitscan { max_range: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BallisticsConfig {
    pub kind: BallisticsKind,
    pub damage_per_bullet: i32,
    pub headshot_multiplier: f32,
    pub falloff_start_m: f32,
    pub falloff_end_m: f32,
    pub min_damage_scale: f32,
    pub pellets_per_shot: u8,
}

impl BallisticsConfig {
    #[inline]
    pub const fn max_range(&self) -> f32 {
        match self.kind {
            BallisticsKind::Hitscan { max_range } => max_range,
        }
    }

    /// Computes distance-attenuated bullet damage (minimum 1 HP on any valid hit).
    pub fn compute_damage(&self, distance_m: f32, is_headshot: bool) -> i32 {
        let dist = if distance_m.is_finite() {
            distance_m.max(0.0)
        } else {
            self.falloff_end_m
        };
        let min_scale = self.min_damage_scale.clamp(0.05, 1.0);
        let range_scale = if dist <= self.falloff_start_m || self.falloff_end_m <= self.falloff_start_m
        {
            1.0
        } else if dist >= self.falloff_end_m {
            min_scale
        } else {
            let t = (dist - self.falloff_start_m) / (self.falloff_end_m - self.falloff_start_m);
            1.0 + (min_scale - 1.0) * t
        };

        let hs_mult = if is_headshot {
            self.headshot_multiplier.max(1.0)
        } else {
            1.0
        };
        ((self.damage_per_bullet as f32) * range_scale * hs_mult)
            .round()
            .max(1.0) as i32
    }
}

/// Hipfire/ADS dynamic bullet spread with movement, airborne, and firing bloom accumulation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BloomSpread {
    pub hip_base_deg: f32,
    pub ads_base_deg: f32,
    pub move_spread_deg: f32,
    pub ads_move_spread_scale: f32,
    pub air_spread_deg: f32,
    pub shot_bloom_deg: f32,
    pub hip_max_deg: f32,
    pub ads_max_deg: f32,
    pub decay_per_sec: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpreadModel {
    Bloom(BloomSpread),
    Fixed { deg: f32 },
}

/// CoD-style camera kick, directional recoil drift, and spring centerspeed recentering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KickAndSpringRecoil {
    pub pitch_kick_deg: f32,
    pub yaw_kick_min_deg: f32,
    pub yaw_kick_max_deg: f32,
    pub drift_pitch_deg: f32,
    pub drift_yaw_deg: f32,
    pub centerspeed_deg_per_sec: f32,
    pub first_shot_multiplier: f32,
    pub ads_recoil_scale: f32,
    pub max_pitch_deg: f32,
    pub max_yaw_deg: f32,
    pub visual_kick_z_m: f32,
    pub visual_kick_pitch_deg: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecoilModel {
    KickAndSpring(KickAndSpringRecoil),
    Pattern {
        points: Vec<(f32, f32)>,
        reset_ticks: u16,
        centerspeed_deg_per_sec: f32,
        visual_kick_z_m: f32,
        visual_kick_pitch_deg: f32,
    },
    None,
}

impl RecoilModel {
    #[inline]
    pub fn visual_kick(&self) -> (f32, f32) {
        match self {
            Self::KickAndSpring(k) => (k.visual_kick_z_m, k.visual_kick_pitch_deg),
            Self::Pattern {
                visual_kick_z_m,
                visual_kick_pitch_deg,
                ..
            } => (*visual_kick_z_m, *visual_kick_pitch_deg),
            Self::None => (0.0, 0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReloadConfig {
    pub mag_size: u8,
    pub starting_reserve: u16,
    pub tactical_reload_sec: f32,
    pub empty_reload_sec: f32,
    pub reload_speed_scale: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeaponSpec {
    pub id: WeaponId,
    pub slug: String,
    pub name: String,
    pub mobility: MobilityConfig,
    pub handling: HandlingConfig,
    pub fire: FireConfig,
    pub ballistics: BallisticsConfig,
    pub spread: SpreadModel,
    pub recoil: RecoilModel,
    pub reload: ReloadConfig,
}

impl WeaponSpec {
    /// Assault Rifle — tuned for snappy CoD-style ADS handling and controllable spring recoil.
    pub fn assault_rifle() -> Self {
        Self {
            id: WeaponId::ASSAULT_RIFLE,
            slug: "assault_rifle".to_string(),
            name: "Assault Rifle".to_string(),
            mobility: MobilityConfig {
                move_speed_scale: 0.94,
                sprint_speed_scale: 1.32,
                hip_strafe_speed_scale: 0.90,
                ads_move_speed_scale: 0.72,
                ads_strafe_speed_scale: 0.64,
                firing_move_speed_scale: 0.86,
                firing_strafe_speed_scale: 0.78,
            },
            handling: HandlingConfig {
                draw_sec: 0.45,
                holster_sec: 0.24,
                ads_enter_sec: 0.22,
                ads_exit_sec: 0.17,
                sprint_to_fire_sec: 0.19,
                ads_fov_scale: 0.72,
                ads_eye_relief_m: 0.17,
            },
            fire: FireConfig {
                mode: FireMode::FullAuto,
                rpm: 750,
            },
            ballistics: BallisticsConfig {
                kind: BallisticsKind::Hitscan { max_range: 180.0 },
                damage_per_bullet: 28,
                headshot_multiplier: 1.5,
                falloff_start_m: 28.0,
                falloff_end_m: 65.0,
                min_damage_scale: 0.72,
                pellets_per_shot: 1,
            },
            spread: SpreadModel::Bloom(BloomSpread {
                hip_base_deg: 2.2,
                ads_base_deg: 0.08,
                move_spread_deg: 1.6,
                ads_move_spread_scale: 0.12,
                air_spread_deg: 3.4,
                shot_bloom_deg: 0.48,
                hip_max_deg: 6.5,
                ads_max_deg: 0.55,
                decay_per_sec: 5.5,
            }),
            recoil: RecoilModel::KickAndSpring(KickAndSpringRecoil {
                pitch_kick_deg: 0.62,
                yaw_kick_min_deg: -0.22,
                yaw_kick_max_deg: 0.28,
                drift_pitch_deg: 0.10,
                drift_yaw_deg: 0.04,
                centerspeed_deg_per_sec: 14.0,
                first_shot_multiplier: 1.15,
                ads_recoil_scale: 0.78,
                max_pitch_deg: 7.5,
                max_yaw_deg: 3.2,
                visual_kick_z_m: 0.022,
                visual_kick_pitch_deg: 1.35,
            }),
            reload: ReloadConfig {
                mag_size: 30,
                starting_reserve: 120,
                tactical_reload_sec: 1.75,
                empty_reload_sec: 2.25,
                reload_speed_scale: 1.0,
            },
        }
    }

    /// Semi-auto polymer-frame service Pistol — rapid draw/holster, snappy ADS, high mobility, close-range punch.
    pub fn pistol() -> Self {
        Self {
            id: WeaponId::PISTOL,
            slug: "pistol".to_string(),
            name: "Pistol".to_string(),
            mobility: MobilityConfig {
                move_speed_scale: 1.02,
                sprint_speed_scale: 1.38,
                hip_strafe_speed_scale: 0.98,
                ads_move_speed_scale: 0.86,
                ads_strafe_speed_scale: 0.80,
                firing_move_speed_scale: 0.96,
                firing_strafe_speed_scale: 0.90,
            },
            handling: HandlingConfig {
                draw_sec: 0.24,
                holster_sec: 0.15,
                ads_enter_sec: 0.13,
                ads_exit_sec: 0.11,
                sprint_to_fire_sec: 0.11,
                ads_fov_scale: 0.85,
                ads_eye_relief_m: 0.20,
            },
            fire: FireConfig {
                mode: FireMode::SemiAuto,
                rpm: 450,
            },
            ballistics: BallisticsConfig {
                kind: BallisticsKind::Hitscan { max_range: 120.0 },
                damage_per_bullet: 34,
                headshot_multiplier: 1.65,
                falloff_start_m: 14.0,
                falloff_end_m: 38.0,
                min_damage_scale: 0.55,
                pellets_per_shot: 1,
            },
            spread: SpreadModel::Bloom(BloomSpread {
                hip_base_deg: 1.35,
                ads_base_deg: 0.06,
                move_spread_deg: 0.95,
                ads_move_spread_scale: 0.14,
                air_spread_deg: 2.2,
                shot_bloom_deg: 0.65,
                hip_max_deg: 4.5,
                ads_max_deg: 0.45,
                decay_per_sec: 7.2,
            }),
            recoil: RecoilModel::KickAndSpring(KickAndSpringRecoil {
                pitch_kick_deg: 0.95,
                yaw_kick_min_deg: -0.18,
                yaw_kick_max_deg: 0.18,
                drift_pitch_deg: 0.04,
                drift_yaw_deg: 0.0,
                centerspeed_deg_per_sec: 19.0,
                first_shot_multiplier: 1.0,
                ads_recoil_scale: 0.82,
                max_pitch_deg: 5.5,
                max_yaw_deg: 1.8,
                visual_kick_z_m: 0.018,
                visual_kick_pitch_deg: 2.1,
            }),
            reload: ReloadConfig {
                mag_size: 15,
                starting_reserve: 60,
                tactical_reload_sec: 1.25,
                empty_reload_sec: 1.55,
                reload_speed_scale: 1.0,
            },
        }
    }

    /// Tactical fixed-blade Knife — fastest movement speed, instant swap, infinite melee slashes (`2.6 m` reach).
    pub fn knife() -> Self {
        Self {
            id: WeaponId::KNIFE,
            slug: "knife".to_string(),
            name: "Knife".to_string(),
            mobility: MobilityConfig {
                move_speed_scale: 1.08,
                sprint_speed_scale: 1.42,
                hip_strafe_speed_scale: 1.05,
                ads_move_speed_scale: 1.08,
                ads_strafe_speed_scale: 1.05,
                firing_move_speed_scale: 1.04,
                firing_strafe_speed_scale: 1.02,
            },
            handling: HandlingConfig {
                draw_sec: 0.20,
                holster_sec: 0.14,
                ads_enter_sec: 0.10,
                ads_exit_sec: 0.10,
                sprint_to_fire_sec: 0.08,
                ads_fov_scale: 1.0,
                ads_eye_relief_m: 0.20,
            },
            fire: FireConfig {
                mode: FireMode::SemiAuto,
                rpm: 110,
            },
            ballistics: BallisticsConfig {
                kind: BallisticsKind::Hitscan { max_range: 2.6 },
                damage_per_bullet: 55,
                headshot_multiplier: 1.82,
                falloff_start_m: 3.0,
                falloff_end_m: 3.0,
                min_damage_scale: 1.0,
                pellets_per_shot: 1,
            },
            spread: SpreadModel::Fixed { deg: 0.0 },
            recoil: RecoilModel::None,
            reload: ReloadConfig {
                mag_size: 0,
                starting_reserve: 0,
                tactical_reload_sec: 0.0,
                empty_reload_sec: 0.0,
                reload_speed_scale: 1.0,
            },
        }
    }

    /// Returns `true` for melee weapons that consume no ammo, never reload, and never enter ADS.
    #[inline]
    pub const fn is_melee(&self) -> bool {
        self.reload.mag_size == 0
    }

    pub fn draw_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.handling.draw_sec, tick_rate)
    }

    pub fn holster_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.handling.holster_sec, tick_rate)
    }

    pub fn ads_enter_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.handling.ads_enter_sec, tick_rate).max(1)
    }

    pub fn ads_exit_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.handling.ads_exit_sec, tick_rate).max(1)
    }

    pub fn sprint_to_fire_ticks(&self, tick_rate: u32) -> u16 {
        sec_to_ticks(self.handling.sprint_to_fire_sec, tick_rate)
    }

    pub fn tactical_reload_ticks(&self, tick_rate: u32) -> u16 {
        let scale = self.reload.reload_speed_scale.max(0.1);
        sec_to_ticks(self.reload.tactical_reload_sec / scale, tick_rate).max(1)
    }

    pub fn empty_reload_ticks(&self, tick_rate: u32) -> u16 {
        let scale = self.reload.reload_speed_scale.max(0.1);
        sec_to_ticks(self.reload.empty_reload_sec / scale, tick_rate).max(1)
    }

    /// Exact shot interval in fixed-point milli-ticks (`1_000` = 1 tick) so arbitrary RPM values
    /// (e.g. 750 RPM at 64 Hz = 5.12 ticks) fire with zero cumulative cadence drift.
    pub fn fire_interval_milli_ticks(&self, tick_rate: u32) -> u32 {
        let rate = u64::from(tick_rate.max(1));
        let rpm = u64::from(self.fire.rpm.max(1));
        ((60 * u64::from(MILLI_TICKS_PER_TICK) * rate) / rpm)
            .max(u64::from(MILLI_TICKS_PER_TICK)) as u32
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeaponRegistryError {
    EmptyRegistry,
    TooManyWeapons { count: usize, max: usize },
    InvalidSlug(String),
    DuplicateSlug(String),
    EmptyLoadout,
    UnknownLoadoutSlug(String),
    InvalidSpec { slug: String, reason: String },
}

impl fmt::Display for WeaponRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRegistry => write!(f, "weapon registry must contain at least one weapon"),
            Self::TooManyWeapons { count, max } => {
                write!(f, "weapon registry has {count} weapons (maximum is {max})")
            }
            Self::InvalidSlug(slug) => write!(
                f,
                "invalid weapon slug '{slug}' (must be 1..={MAX_WEAPON_SLUG_BYTES} lowercase ASCII alphanumeric, '_', or '-')"
            ),
            Self::DuplicateSlug(slug) => write!(f, "duplicate weapon slug '{slug}'"),
            Self::EmptyLoadout => write!(f, "default loadout must contain at least one weapon"),
            Self::UnknownLoadoutSlug(slug) => {
                write!(f, "default loadout references unknown weapon slug '{slug}'")
            }
            Self::InvalidSpec { slug, reason } => {
                write!(f, "invalid weapon spec '{slug}': {reason}")
            }
        }
    }
}

impl std::error::Error for WeaponRegistryError {}

pub fn is_valid_weapon_slug(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_WEAPON_SLUG_BYTES
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Validated, deterministically ordered runtime registry of all weapons in a game build.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponRegistry {
    specs: Vec<WeaponSpec>,
    default_loadout: Vec<WeaponId>,
    content_hash: u64,
}

impl WeaponRegistry {
    pub fn new(
        mut specs: Vec<WeaponSpec>,
        default_loadout_slugs: &[String],
    ) -> Result<Self, WeaponRegistryError> {
        if specs.is_empty() {
            return Err(WeaponRegistryError::EmptyRegistry);
        }
        if specs.len() > MAX_WEAPONS_PER_REGISTRY {
            return Err(WeaponRegistryError::TooManyWeapons {
                count: specs.len(),
                max: MAX_WEAPONS_PER_REGISTRY,
            });
        }
        for spec in &specs {
            if !is_valid_weapon_slug(&spec.slug) {
                return Err(WeaponRegistryError::InvalidSlug(spec.slug.clone()));
            }
            validate_weapon_spec(spec)?;
        }

        specs.sort_by(|a, b| a.slug.cmp(&b.slug));
        for pair in specs.windows(2) {
            if pair[0].slug == pair[1].slug {
                return Err(WeaponRegistryError::DuplicateSlug(pair[0].slug.clone()));
            }
        }
        for (idx, spec) in specs.iter_mut().enumerate() {
            spec.id = WeaponId(idx as u8);
        }

        if default_loadout_slugs.is_empty() {
            return Err(WeaponRegistryError::EmptyLoadout);
        }
        let mut default_loadout = Vec::with_capacity(default_loadout_slugs.len());
        for slug in default_loadout_slugs {
            let id = specs
                .iter()
                .find(|s| s.slug == *slug)
                .map(|s| s.id)
                .ok_or_else(|| WeaponRegistryError::UnknownLoadoutSlug(slug.clone()))?;
            default_loadout.push(id);
        }

        let mut reg = Self {
            specs,
            default_loadout,
            content_hash: 0,
        };
        let bytes = reg.canonical_sim_bytes();
        reg.content_hash = fnv1a_64(&bytes);
        Ok(reg)
    }

    pub fn builtin_default() -> Self {
        Self::new(
            vec![
                WeaponSpec::assault_rifle(),
                WeaponSpec::pistol(),
                WeaponSpec::knife(),
            ],
            &[
                "assault_rifle".to_string(),
                "pistol".to_string(),
                "knife".to_string(),
            ],
        )
        .expect("built-in default weapon registry must be valid")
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
    pub fn contains(&self, id: WeaponId) -> bool {
        usize::from(id.0) < self.specs.len()
    }

    #[inline]
    pub fn spec(&self, id: WeaponId) -> Option<&WeaponSpec> {
        self.specs.get(usize::from(id.0))
    }

    #[inline]
    pub fn spec_or_default(&self, id: WeaponId) -> &WeaponSpec {
        self.spec(id).unwrap_or(&self.specs[0])
    }

    #[inline]
    pub fn specs(&self) -> &[WeaponSpec] {
        &self.specs
    }

    pub fn id_by_slug(&self, slug: &str) -> Option<WeaponId> {
        self.specs
            .iter()
            .find(|s| s.slug == slug)
            .map(|s| s.id)
    }

    #[inline]
    pub fn default_loadout(&self) -> &[WeaponId] {
        &self.default_loadout
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// Deterministic little-endian binary encoding of all simulation-relevant weapon data.
    /// Used both for `content_hash()` handshake verification and future server-pushed overrides.
    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        const CANONICAL_FORMAT_VERSION: u8 = 1;
        let mut out = Vec::with_capacity(self.specs.len() * 192 + 16);
        out.push(CANONICAL_FORMAT_VERSION);
        out.extend_from_slice(&(self.specs.len() as u16).to_le_bytes());

        for spec in &self.specs {
            write_len_str(&mut out, &spec.slug);
            write_len_str(&mut out, &spec.name);

            let m = spec.mobility;
            for v in [
                m.move_speed_scale,
                m.sprint_speed_scale,
                m.hip_strafe_speed_scale,
                m.ads_move_speed_scale,
                m.ads_strafe_speed_scale,
                m.firing_move_speed_scale,
                m.firing_strafe_speed_scale,
            ] {
                write_canon_f32(&mut out, v);
            }

            let h = spec.handling;
            for v in [
                h.draw_sec,
                h.holster_sec,
                h.ads_enter_sec,
                h.ads_exit_sec,
                h.sprint_to_fire_sec,
                h.ads_fov_scale,
                h.ads_eye_relief_m,
            ] {
                write_canon_f32(&mut out, v);
            }

            match spec.fire.mode {
                FireMode::FullAuto => out.push(0),
                FireMode::SemiAuto => out.push(1),
                FireMode::Burst {
                    count,
                    burst_interval_ticks,
                    cooldown_ticks,
                } => {
                    out.push(2);
                    out.push(count);
                    out.extend_from_slice(&burst_interval_ticks.to_le_bytes());
                    out.extend_from_slice(&cooldown_ticks.to_le_bytes());
                }
            }
            out.extend_from_slice(&spec.fire.rpm.to_le_bytes());

            let b = spec.ballistics;
            match b.kind {
                BallisticsKind::Hitscan { max_range } => {
                    out.push(0);
                    write_canon_f32(&mut out, max_range);
                }
            }
            out.extend_from_slice(&b.damage_per_bullet.to_le_bytes());
            write_canon_f32(&mut out, b.headshot_multiplier);
            write_canon_f32(&mut out, b.falloff_start_m);
            write_canon_f32(&mut out, b.falloff_end_m);
            write_canon_f32(&mut out, b.min_damage_scale);
            out.push(b.pellets_per_shot);

            match spec.spread {
                SpreadModel::Bloom(s) => {
                    out.push(0);
                    for v in [
                        s.hip_base_deg,
                        s.ads_base_deg,
                        s.move_spread_deg,
                        s.ads_move_spread_scale,
                        s.air_spread_deg,
                        s.shot_bloom_deg,
                        s.hip_max_deg,
                        s.ads_max_deg,
                        s.decay_per_sec,
                    ] {
                        write_canon_f32(&mut out, v);
                    }
                }
                SpreadModel::Fixed { deg } => {
                    out.push(1);
                    write_canon_f32(&mut out, deg);
                }
            }

            match &spec.recoil {
                RecoilModel::None => out.push(0),
                RecoilModel::KickAndSpring(k) => {
                    out.push(1);
                    for v in [
                        k.pitch_kick_deg,
                        k.yaw_kick_min_deg,
                        k.yaw_kick_max_deg,
                        k.drift_pitch_deg,
                        k.drift_yaw_deg,
                        k.centerspeed_deg_per_sec,
                        k.first_shot_multiplier,
                        k.ads_recoil_scale,
                        k.max_pitch_deg,
                        k.max_yaw_deg,
                        k.visual_kick_z_m,
                        k.visual_kick_pitch_deg,
                    ] {
                        write_canon_f32(&mut out, v);
                    }
                }
                RecoilModel::Pattern {
                    points,
                    reset_ticks,
                    centerspeed_deg_per_sec,
                    visual_kick_z_m,
                    visual_kick_pitch_deg,
                } => {
                    out.push(2);
                    out.extend_from_slice(&(points.len() as u16).to_le_bytes());
                    for &(p, y) in points {
                        write_canon_f32(&mut out, p);
                        write_canon_f32(&mut out, y);
                    }
                    out.extend_from_slice(&reset_ticks.to_le_bytes());
                    write_canon_f32(&mut out, *centerspeed_deg_per_sec);
                    write_canon_f32(&mut out, *visual_kick_z_m);
                    write_canon_f32(&mut out, *visual_kick_pitch_deg);
                }
            }

            let r = spec.reload;
            out.push(r.mag_size);
            out.extend_from_slice(&r.starting_reserve.to_le_bytes());
            write_canon_f32(&mut out, r.tactical_reload_sec);
            write_canon_f32(&mut out, r.empty_reload_sec);
            write_canon_f32(&mut out, r.reload_speed_scale);
        }

        out.extend_from_slice(&(self.default_loadout.len() as u16).to_le_bytes());
        for &id in &self.default_loadout {
            out.push(id.as_u8());
        }
        out
    }
}

impl Default for WeaponRegistry {
    fn default() -> Self {
        Self::builtin_default()
    }
}

fn validate_weapon_spec(spec: &WeaponSpec) -> Result<(), WeaponRegistryError> {
    let err = |reason: &str| WeaponRegistryError::InvalidSpec {
        slug: spec.slug.clone(),
        reason: reason.to_string(),
    };
    if spec.name.trim().is_empty() {
        return Err(err("display name must not be empty"));
    }

    let check_pos = |v: f32, name: &str| -> Result<(), WeaponRegistryError> {
        if !v.is_finite() || v <= 0.0 {
            return Err(WeaponRegistryError::InvalidSpec {
                slug: spec.slug.clone(),
                reason: format!("{name} must be finite and > 0 (got {v})"),
            });
        }
        Ok(())
    };
    let check_non_neg = |v: f32, name: &str| -> Result<(), WeaponRegistryError> {
        if !v.is_finite() || v < 0.0 {
            return Err(WeaponRegistryError::InvalidSpec {
                slug: spec.slug.clone(),
                reason: format!("{name} must be finite and >= 0 (got {v})"),
            });
        }
        Ok(())
    };
    let check_finite = |v: f32, name: &str| -> Result<(), WeaponRegistryError> {
        if !v.is_finite() {
            return Err(WeaponRegistryError::InvalidSpec {
                slug: spec.slug.clone(),
                reason: format!("{name} must be finite (got {v})"),
            });
        }
        Ok(())
    };

    let m = spec.mobility;
    check_pos(m.move_speed_scale, "mobility.move_speed_scale")?;
    check_pos(m.sprint_speed_scale, "mobility.sprint_speed_scale")?;
    check_pos(m.hip_strafe_speed_scale, "mobility.hip_strafe_speed_scale")?;
    check_pos(m.ads_move_speed_scale, "mobility.ads_move_speed_scale")?;
    check_pos(m.ads_strafe_speed_scale, "mobility.ads_strafe_speed_scale")?;
    check_pos(m.firing_move_speed_scale, "mobility.firing_move_speed_scale")?;
    check_pos(m.firing_strafe_speed_scale, "mobility.firing_strafe_speed_scale")?;

    let h = spec.handling;
    check_non_neg(h.draw_sec, "handling.draw_sec")?;
    check_non_neg(h.holster_sec, "handling.holster_sec")?;
    check_non_neg(h.ads_enter_sec, "handling.ads_enter_sec")?;
    check_non_neg(h.ads_exit_sec, "handling.ads_exit_sec")?;
    check_non_neg(h.sprint_to_fire_sec, "handling.sprint_to_fire_sec")?;
    if !h.ads_fov_scale.is_finite() || !(0.2..=1.0).contains(&h.ads_fov_scale) {
        return Err(err("handling.ads_fov_scale must be within 0.2..=1.0"));
    }
    check_non_neg(h.ads_eye_relief_m, "handling.ads_eye_relief_m")?;

    if spec.fire.rpm == 0 {
        return Err(err("fire.rpm must be > 0"));
    }
    if let FireMode::Burst {
        count,
        burst_interval_ticks,
        ..
    } = spec.fire.mode
    {
        if count < 2 {
            return Err(err("fire.burst count must be >= 2"));
        }
        if burst_interval_ticks == 0 {
            return Err(err("fire.burst_interval_ticks must be > 0"));
        }
    }

    let b = spec.ballistics;
    check_pos(b.max_range(), "ballistics.max_range")?;
    if b.damage_per_bullet <= 0 {
        return Err(err("ballistics.damage_per_bullet must be > 0"));
    }
    if !b.headshot_multiplier.is_finite() || b.headshot_multiplier < 1.0 {
        return Err(err("ballistics.headshot_multiplier must be finite and >= 1.0"));
    }
    check_non_neg(b.falloff_start_m, "ballistics.falloff_start_m")?;
    check_non_neg(b.falloff_end_m, "ballistics.falloff_end_m")?;
    if b.falloff_end_m < b.falloff_start_m {
        return Err(err("ballistics.falloff_end_m must be >= falloff_start_m"));
    }
    if !b.min_damage_scale.is_finite() || !(0.05..=1.0).contains(&b.min_damage_scale) {
        return Err(err("ballistics.min_damage_scale must be within 0.05..=1.0"));
    }
    if b.pellets_per_shot == 0 {
        return Err(err("ballistics.pellets_per_shot must be >= 1"));
    }

    match spec.spread {
        SpreadModel::Bloom(s) => {
            check_non_neg(s.hip_base_deg, "spread.hip_base_deg")?;
            check_non_neg(s.ads_base_deg, "spread.ads_base_deg")?;
            check_non_neg(s.move_spread_deg, "spread.move_spread_deg")?;
            check_non_neg(s.ads_move_spread_scale, "spread.ads_move_spread_scale")?;
            check_non_neg(s.air_spread_deg, "spread.air_spread_deg")?;
            check_non_neg(s.shot_bloom_deg, "spread.shot_bloom_deg")?;
            check_non_neg(s.hip_max_deg, "spread.hip_max_deg")?;
            check_non_neg(s.ads_max_deg, "spread.ads_max_deg")?;
            check_non_neg(s.decay_per_sec, "spread.decay_per_sec")?;
        }
        SpreadModel::Fixed { deg } => {
            check_non_neg(deg, "spread.deg")?;
        }
    }

    match &spec.recoil {
        RecoilModel::None => {}
        RecoilModel::KickAndSpring(k) => {
            check_finite(k.pitch_kick_deg, "recoil.pitch_kick_deg")?;
            check_finite(k.yaw_kick_min_deg, "recoil.yaw_kick_min_deg")?;
            check_finite(k.yaw_kick_max_deg, "recoil.yaw_kick_max_deg")?;
            if k.yaw_kick_max_deg < k.yaw_kick_min_deg {
                return Err(err("recoil.yaw_kick_max_deg must be >= yaw_kick_min_deg"));
            }
            check_finite(k.drift_pitch_deg, "recoil.drift_pitch_deg")?;
            check_finite(k.drift_yaw_deg, "recoil.drift_yaw_deg")?;
            check_non_neg(k.centerspeed_deg_per_sec, "recoil.centerspeed_deg_per_sec")?;
            check_pos(k.first_shot_multiplier, "recoil.first_shot_multiplier")?;
            check_non_neg(k.ads_recoil_scale, "recoil.ads_recoil_scale")?;
            check_non_neg(k.max_pitch_deg, "recoil.max_pitch_deg")?;
            check_non_neg(k.max_yaw_deg, "recoil.max_yaw_deg")?;
            check_finite(k.visual_kick_z_m, "recoil.visual_kick_z_m")?;
            check_finite(k.visual_kick_pitch_deg, "recoil.visual_kick_pitch_deg")?;
        }
        RecoilModel::Pattern {
            points,
            centerspeed_deg_per_sec,
            visual_kick_z_m,
            visual_kick_pitch_deg,
            ..
        } => {
            if points.is_empty() || points.len() > usize::from(u16::MAX) {
                return Err(err("recoil.pattern points must be non-empty"));
            }
            for &(p, y) in points {
                check_finite(p, "recoil.points.pitch")?;
                check_finite(y, "recoil.points.yaw")?;
            }
            check_non_neg(*centerspeed_deg_per_sec, "recoil.centerspeed_deg_per_sec")?;
            check_finite(*visual_kick_z_m, "recoil.visual_kick_z_m")?;
            check_finite(*visual_kick_pitch_deg, "recoil.visual_kick_pitch_deg")?;
        }
    }

    let r = spec.reload;
    check_non_neg(r.tactical_reload_sec, "reload.tactical_reload_sec")?;
    check_non_neg(r.empty_reload_sec, "reload.empty_reload_sec")?;
    check_pos(r.reload_speed_scale, "reload.reload_speed_scale")?;

    Ok(())
}

#[inline]
pub(crate) fn write_canon_f32(out: &mut Vec<u8>, v: f32) {
    let norm = if v == 0.0 { 0.0f32 } else { v };
    out.extend_from_slice(&norm.to_bits().to_le_bytes());
}

#[inline]
pub(crate) fn write_canon_f64(out: &mut Vec<u8>, v: f64) {
    let norm = if v == 0.0 { 0.0f64 } else { v };
    out.extend_from_slice(&norm.to_bits().to_le_bytes());
}

pub(crate) fn write_len_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
}

pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// Parses optional `--weapons-dir=<path>` (or `--weapons-dir <path>`) CLI flag.
pub fn parse_weapons_dir_cli_arg(args: &[String]) -> Option<String> {
    let mut out = None;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(val) = arg.strip_prefix("--weapons-dir=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                out = Some(trimmed.to_string());
            }
        } else if arg == "--weapons-dir" && i + 1 < args.len() {
            i += 1;
            let trimmed = args[i].trim();
            if !trimmed.is_empty() {
                out = Some(trimmed.to_string());
            }
        }
        i += 1;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponPhase {
    Ready,
    Equipping {
        ticks_left: u16,
        total_ticks: u16,
    },
    Holstering {
        ticks_left: u16,
        total_ticks: u16,
    },
    Reloading {
        ticks_left: u16,
        total_ticks: u16,
        is_empty: bool,
    },
}

/// Active ground-speed multipliers derived from the weapon's current ADS/sprint/firing state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponMobilityFactors {
    pub forward_speed_scale: f32,
    pub strafe_speed_scale: f32,
    pub is_sprinting: bool,
}

impl Default for WeaponMobilityFactors {
    fn default() -> Self {
        Self {
            forward_speed_scale: 1.0,
            strafe_speed_scale: 1.0,
            is_sprinting: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeaponInput {
    pub fire: bool,
    pub ads: bool,
    pub reload: bool,
    pub sprint: bool,
    pub move_forward: f32,
    pub move_right: f32,
    pub speed_ratio: f32,
    pub is_grounded: bool,
    pub allow_combat: bool,
    pub allow_omni_sprint: bool,
    pub stance: crate::StanceKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FiredShot {
    pub spread_yaw_rad: f32,
    pub spread_pitch_rad: f32,
    pub recoil_pitch_rad: f32,
    pub recoil_yaw_rad: f32,
    pub kick_pitch_rad: f32,
    pub kick_yaw_rad: f32,
    pub shot_seq: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeaponStepOutcome {
    pub fired: Option<FiredShot>,
    pub started_reload: bool,
    pub finished_reload: bool,
    pub dry_fire: bool,
}

/// Compact 8-byte wire subset of `WeaponState` carried in quantized delta snapshots (`MASK_WEAPON`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeaponSnapshotState {
    pub weapon_id: WeaponId,
    pub active_slot: u8,
    pub ammo_in_mag: u8,
    pub ammo_reserve: u16,
    pub phase_kind: u8,
    pub phase_ticks_left: u8,
    pub ads_q: u8,
}

impl WeaponSnapshotState {
    pub fn default_for(spec: &WeaponSpec) -> Self {
        Self {
            weapon_id: spec.id,
            active_slot: 0,
            ammo_in_mag: spec.reload.mag_size,
            ammo_reserve: spec.reload.starting_reserve,
            phase_kind: WEAPON_PHASE_READY,
            phase_ticks_left: 0,
            ads_q: 0,
        }
    }
}

impl Default for WeaponSnapshotState {
    fn default() -> Self {
        Self {
            weapon_id: WeaponId::ASSAULT_RIFLE,
            active_slot: 0,
            ammo_in_mag: 30,
            ammo_reserve: 120,
            phase_kind: WEAPON_PHASE_READY,
            phase_ticks_left: 0,
            ads_q: 0,
        }
    }
}

/// Deterministic per-player weapon simulation state shared by client prediction and server authority.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponState {
    pub weapon_id: WeaponId,
    pub ammo_in_mag: u8,
    pub ammo_reserve: u16,
    pub phase: WeaponPhase,
    pub fire_cooldown_milli: u32,
    pub burst_remaining: u8,
    pub burst_cooldown_ticks: u16,
    pub sprint_to_fire_left: u16,
    pub firing_window_ticks: u16,
    pub is_sprinting: bool,
    pub ads_alpha: f32,
    pub recoil_pitch_rad: f32,
    pub recoil_yaw_rad: f32,
    pub bloom_deg: f32,
    pub burst_shot_index: u16,
    pub ticks_since_shot: u16,
    pub shot_seq: u32,
    pub prev_fire_held: bool,
}

impl WeaponState {
    pub fn new(spec: &WeaponSpec, tick_rate: u32) -> Self {
        let mut state = Self::new_ready(spec);
        let draw_ticks = spec.draw_ticks(tick_rate);
        if draw_ticks > 0 {
            state.phase = WeaponPhase::Equipping {
                ticks_left: draw_ticks,
                total_ticks: draw_ticks,
            };
        }
        state
    }

    pub fn new_ready(spec: &WeaponSpec) -> Self {
        Self {
            weapon_id: spec.id,
            ammo_in_mag: spec.reload.mag_size,
            ammo_reserve: spec.reload.starting_reserve,
            phase: WeaponPhase::Ready,
            fire_cooldown_milli: 0,
            burst_remaining: 0,
            burst_cooldown_ticks: 0,
            sprint_to_fire_left: 0,
            firing_window_ticks: 0,
            is_sprinting: false,
            ads_alpha: 0.0,
            recoil_pitch_rad: 0.0,
            recoil_yaw_rad: 0.0,
            bloom_deg: 0.0,
            burst_shot_index: 0,
            ticks_since_shot: u16::MAX,
            shot_seq: 0,
            prev_fire_held: false,
        }
    }

    pub fn reset_for_spawn(&mut self, spec: &WeaponSpec, tick_rate: u32) {
        *self = Self::new(spec, tick_rate);
    }

    pub fn step_tick(
        &mut self,
        spec: &WeaponSpec,
        peer_id: i64,
        input_tick: u32,
        input: WeaponInput,
        tick_rate: u32,
    ) -> WeaponStepOutcome {
        let mut outcome = WeaponStepOutcome::default();
        let dt = 1.0 / (tick_rate.max(1) as f32);

        // 1. Advance per-tick timers
        self.fire_cooldown_milli = self.fire_cooldown_milli.saturating_sub(MILLI_TICKS_PER_TICK);
        self.burst_cooldown_ticks = self.burst_cooldown_ticks.saturating_sub(1);
        self.sprint_to_fire_left = self.sprint_to_fire_left.saturating_sub(1);
        self.firing_window_ticks = self.firing_window_ticks.saturating_sub(1);
        self.ticks_since_shot = self.ticks_since_shot.saturating_add(1);

        // 2. Decay firing bloom and recenter recoil via centerspeed when not actively firing
        if let SpreadModel::Bloom(bloom) = spec.spread {
            self.bloom_deg = (self.bloom_deg - bloom.decay_per_sec.max(0.0) * dt).max(0.0);
        } else {
            self.bloom_deg = 0.0;
        }
        self.decay_recoil(spec, input.fire, input.allow_combat, dt);

        // 3. Advance equip / holster / reload phase timers
        let mut completed_phase_this_tick = false;
        match &mut self.phase {
            WeaponPhase::Ready => {}
            WeaponPhase::Equipping { ticks_left, .. } => {
                *ticks_left = ticks_left.saturating_sub(1);
                if *ticks_left == 0 {
                    self.phase = WeaponPhase::Ready;
                    completed_phase_this_tick = true;
                }
            }
            WeaponPhase::Holstering { ticks_left, .. } => {
                *ticks_left = ticks_left.saturating_sub(1);
            }
            WeaponPhase::Reloading { ticks_left, .. } => {
                *ticks_left = ticks_left.saturating_sub(1);
                if *ticks_left == 0 {
                    let missing = u16::from(spec.reload.mag_size.saturating_sub(self.ammo_in_mag));
                    let loaded = missing.min(self.ammo_reserve);
                    self.ammo_in_mag = self.ammo_in_mag.saturating_add(loaded as u8);
                    self.ammo_reserve = self.ammo_reserve.saturating_sub(loaded);
                    self.phase = WeaponPhase::Ready;
                    outcome.finished_reload = true;
                    completed_phase_this_tick = true;
                }
            }
        }

        // 4. Manual reload request (takes priority over ADS & firing when ready)
        if matches!(self.phase, WeaponPhase::Ready)
            && !completed_phase_this_tick
            && input.allow_combat
            && input.reload
            && self.ammo_in_mag < spec.reload.mag_size
            && self.ammo_reserve > 0
        {
            self.begin_reload(spec, tick_rate);
            outcome.started_reload = true;
        }

        // 5. Sprint & ADS blend (sprint drops ADS; forward-only unless omni-sprint is enabled)
        let has_sprint_dir = if input.allow_omni_sprint {
            input.move_forward.hypot(input.move_right) > 0.25
        } else {
            input.move_forward > 0.25
        };
        let can_sprint = input.sprint
            && input.stance.allows_sprint()
            && input.is_grounded
            && has_sprint_dir
            && !input.fire
            && self.burst_remaining == 0
            && self.firing_window_ticks == 0
            && matches!(self.phase, WeaponPhase::Ready);

        if can_sprint {
            self.is_sprinting = true;
            self.sprint_to_fire_left = spec.sprint_to_fire_ticks(tick_rate);
        } else {
            self.is_sprinting = false;
        }

        let want_ads = !spec.is_melee()
            && input.ads
            && !self.is_sprinting
            && matches!(self.phase, WeaponPhase::Ready);
        if want_ads {
            let step = 1.0 / f32::from(spec.ads_enter_ticks(tick_rate));
            self.ads_alpha = (self.ads_alpha + step).min(1.0);
        } else {
            let step = 1.0 / f32::from(spec.ads_exit_ticks(tick_rate));
            self.ads_alpha = (self.ads_alpha - step).max(0.0);
        }

        // 6. Trigger evaluation & shot emission
        if matches!(self.phase, WeaponPhase::Ready)
            && !completed_phase_this_tick
            && input.allow_combat
            && !self.is_sprinting
            && self.sprint_to_fire_left == 0
        {
            let trigger_edge = input.fire && !self.prev_fire_held;
            let wants_shot = match spec.fire.mode {
                FireMode::FullAuto => input.fire,
                FireMode::SemiAuto => trigger_edge,
                FireMode::Burst { count, .. } => {
                    if self.burst_remaining > 0 {
                        true
                    } else if trigger_edge && self.burst_cooldown_ticks == 0 && count > 0 {
                        self.burst_remaining = count;
                        true
                    } else {
                        false
                    }
                }
            };

            if wants_shot && self.fire_cooldown_milli < MILLI_TICKS_PER_TICK {
                if !spec.is_melee() && self.ammo_in_mag == 0 {
                    self.burst_remaining = 0;
                    if self.ammo_reserve > 0 {
                        self.begin_reload(spec, tick_rate);
                        outcome.started_reload = true;
                    } else if trigger_edge {
                        outcome.dry_fire = true;
                    }
                } else {
                    outcome.fired = Some(self.emit_shot(spec, peer_id, input_tick, input, tick_rate));
                }
            }
        }

        self.prev_fire_held = input.fire;
        outcome
    }

    pub fn mobility_factors(&self, spec: &WeaponSpec) -> WeaponMobilityFactors {
        let m = spec.mobility;
        if self.is_sprinting {
            return WeaponMobilityFactors {
                forward_speed_scale: m.sprint_speed_scale,
                strafe_speed_scale: m.hip_strafe_speed_scale,
                is_sprinting: true,
            };
        }

        let ads = self.ads_alpha.clamp(0.0, 1.0);
        let mut forward = lerp(m.move_speed_scale, m.ads_move_speed_scale, ads);
        let mut strafe = lerp(m.hip_strafe_speed_scale, m.ads_strafe_speed_scale, ads);

        if self.firing_window_ticks > 0 {
            forward = forward.min(m.firing_move_speed_scale);
            strafe = strafe.min(m.firing_strafe_speed_scale);
        }

        WeaponMobilityFactors {
            forward_speed_scale: forward.max(0.1),
            strafe_speed_scale: strafe.max(0.1),
            is_sprinting: false,
        }
    }

    pub fn current_spread_deg(&self, spec: &WeaponSpec, speed_ratio: f32, is_grounded: bool) -> f32 {
        self.current_spread_deg_with_stance(
            spec,
            speed_ratio,
            is_grounded,
            crate::StanceKind::Standing,
        )
    }

    pub fn current_spread_deg_with_stance(
        &self,
        spec: &WeaponSpec,
        speed_ratio: f32,
        is_grounded: bool,
        stance: crate::StanceKind,
    ) -> f32 {
        match spec.spread {
            SpreadModel::Fixed { deg } => deg.max(0.0),
            SpreadModel::Bloom(b) => {
                let ads = self.ads_alpha.clamp(0.0, 1.0);
                let speed = if speed_ratio.is_finite() {
                    speed_ratio.clamp(0.0, 1.5)
                } else {
                    0.0
                };
                let stance_scale = lerp(stance.hip_spread_scale(), 1.0, ads);
                let base = lerp(b.hip_base_deg, b.ads_base_deg, ads) * stance_scale;
                let move_scale = lerp(1.0, b.ads_move_spread_scale, ads);
                let move_part = b.move_spread_deg * speed * move_scale * stance_scale;
                let air_part = if is_grounded {
                    0.0
                } else {
                    b.air_spread_deg * lerp(1.0, 0.45, ads)
                };
                let cap = lerp(b.hip_max_deg * stance.hip_spread_scale(), b.ads_max_deg, ads).max(base);
                (base + move_part + air_part + self.bloom_deg * stance_scale)
                    .min(cap)
                    .max(0.0)
            }
        }
    }

    pub fn reload_progress(&self) -> Option<f32> {
        match self.phase {
            WeaponPhase::Reloading {
                ticks_left,
                total_ticks,
                ..
            } => {
                let total = f32::from(total_ticks.max(1));
                Some((1.0 - f32::from(ticks_left) / total).clamp(0.0, 1.0))
            }
            _ => None,
        }
    }

    pub fn draw_progress(&self) -> Option<f32> {
        match self.phase {
            WeaponPhase::Equipping {
                ticks_left,
                total_ticks,
            } => {
                let total = f32::from(total_ticks.max(1));
                Some((1.0 - f32::from(ticks_left) / total).clamp(0.0, 1.0))
            }
            _ => None,
        }
    }

    pub fn holster_progress(&self) -> Option<f32> {
        match self.phase {
            WeaponPhase::Holstering {
                ticks_left,
                total_ticks,
            } => {
                let total = f32::from(total_ticks.max(1));
                Some((1.0 - f32::from(ticks_left) / total).clamp(0.0, 1.0))
            }
            _ => None,
        }
    }

    pub fn begin_equip(&mut self, spec: &WeaponSpec, tick_rate: u32) {
        let draw_ticks = spec.draw_ticks(tick_rate);
        self.phase = if draw_ticks > 0 {
            WeaponPhase::Equipping {
                ticks_left: draw_ticks,
                total_ticks: draw_ticks,
            }
        } else {
            WeaponPhase::Ready
        };
        self.is_sprinting = false;
        self.ads_alpha = 0.0;
        self.burst_remaining = 0;
        self.firing_window_ticks = 0;
    }

    /// Starts holstering this weapon (cancelling any active reload/ADS/sprint).
    /// Returns `true` if a non-zero holster phase started, or `false` if instant.
    pub fn begin_holster(&mut self, spec: &WeaponSpec, tick_rate: u32) -> bool {
        self.cancel_ads();
        self.is_sprinting = false;
        self.burst_remaining = 0;
        self.firing_window_ticks = 0;
        let holster_ticks = spec.holster_ticks(tick_rate);
        if holster_ticks > 0 {
            self.phase = WeaponPhase::Holstering {
                ticks_left: holster_ticks,
                total_ticks: holster_ticks,
            };
            true
        } else {
            self.phase = WeaponPhase::Ready;
            false
        }
    }

    pub fn cancel_ads(&mut self) {
        self.ads_alpha = 0.0;
    }

    pub fn cancel_reload(&mut self) {
        if matches!(self.phase, WeaponPhase::Reloading { .. }) {
            self.phase = WeaponPhase::Ready;
        }
    }

    pub fn to_snapshot_state(&self) -> WeaponSnapshotState {
        let (phase_kind, phase_ticks_left) = match self.phase {
            WeaponPhase::Ready => (WEAPON_PHASE_READY, 0),
            WeaponPhase::Equipping { ticks_left, .. } => (
                WEAPON_PHASE_EQUIPPING,
                ticks_left.min(u16::from(u8::MAX)) as u8,
            ),
            WeaponPhase::Holstering { ticks_left, .. } => (
                WEAPON_PHASE_HOLSTERING,
                ticks_left.min(u16::from(u8::MAX)) as u8,
            ),
            WeaponPhase::Reloading {
                ticks_left,
                is_empty,
                ..
            } => (
                if is_empty {
                    WEAPON_PHASE_RELOADING_EMPTY
                } else {
                    WEAPON_PHASE_RELOADING_TACTICAL
                },
                ticks_left.min(u16::from(u8::MAX)) as u8,
            ),
        };
        let ads_q = (self.ads_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        WeaponSnapshotState {
            weapon_id: self.weapon_id,
            active_slot: 0,
            ammo_in_mag: self.ammo_in_mag,
            ammo_reserve: self.ammo_reserve,
            phase_kind,
            phase_ticks_left,
            ads_q,
        }
    }

    pub fn apply_snapshot_state(
        &mut self,
        snap: WeaponSnapshotState,
        registry: &WeaponRegistry,
        tick_rate: u32,
    ) {
        let Some(spec) = registry.spec(snap.weapon_id) else {
            return;
        };
        let prev_weapon_id = self.weapon_id;
        self.weapon_id = snap.weapon_id;
        self.ammo_in_mag = snap.ammo_in_mag.min(spec.reload.mag_size);
        self.ammo_reserve = snap.ammo_reserve;
        let cur_ads_q = (self.ads_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        if prev_weapon_id != snap.weapon_id || cur_ads_q != snap.ads_q {
            self.ads_alpha = f32::from(snap.ads_q) / 255.0;
        }
        let ticks = u16::from(snap.phase_ticks_left);
        self.phase = match snap.phase_kind {
            WEAPON_PHASE_EQUIPPING if ticks > 0 => WeaponPhase::Equipping {
                ticks_left: ticks,
                total_ticks: spec.draw_ticks(tick_rate).max(ticks),
            },
            WEAPON_PHASE_HOLSTERING if ticks > 0 => WeaponPhase::Holstering {
                ticks_left: ticks,
                total_ticks: spec.holster_ticks(tick_rate).max(ticks),
            },
            WEAPON_PHASE_RELOADING_TACTICAL if ticks > 0 => WeaponPhase::Reloading {
                ticks_left: ticks,
                total_ticks: spec.tactical_reload_ticks(tick_rate).max(ticks),
                is_empty: false,
            },
            WEAPON_PHASE_RELOADING_EMPTY if ticks > 0 => WeaponPhase::Reloading {
                ticks_left: ticks,
                total_ticks: spec.empty_reload_ticks(tick_rate).max(ticks),
                is_empty: true,
            },
            _ => WeaponPhase::Ready,
        };
    }

    fn begin_reload(&mut self, spec: &WeaponSpec, tick_rate: u32) {
        let is_empty = self.ammo_in_mag == 0;
        let total_ticks = if is_empty {
            spec.empty_reload_ticks(tick_rate)
        } else {
            spec.tactical_reload_ticks(tick_rate)
        };
        self.phase = WeaponPhase::Reloading {
            ticks_left: total_ticks,
            total_ticks,
            is_empty,
        };
        self.burst_remaining = 0;
        self.is_sprinting = false;
    }

    fn decay_recoil(&mut self, spec: &WeaponSpec, fire_held: bool, allow_combat: bool, dt: f32) {
        let sustaining_fire = allow_combat
            && matches!(self.phase, WeaponPhase::Ready)
            && !self.is_sprinting
            && self.sprint_to_fire_left == 0
            && ((matches!(spec.fire.mode, FireMode::FullAuto) && fire_held && self.ammo_in_mag > 0)
                || self.burst_remaining > 0);

        let (centerspeed_deg, reset_burst) = match &spec.recoil {
            RecoilModel::KickAndSpring(k) => (
                k.centerspeed_deg_per_sec,
                !sustaining_fire && self.ticks_since_shot > 10,
            ),
            RecoilModel::Pattern {
                reset_ticks,
                centerspeed_deg_per_sec,
                ..
            } => (
                *centerspeed_deg_per_sec,
                self.ticks_since_shot >= *reset_ticks,
            ),
            RecoilModel::None => {
                self.recoil_pitch_rad = 0.0;
                self.recoil_yaw_rad = 0.0;
                self.burst_shot_index = 0;
                return;
            }
        };

        if reset_burst {
            self.burst_shot_index = 0;
        }
        if !sustaining_fire && self.ticks_since_shot > 1 {
            let step = centerspeed_deg.max(0.0).to_radians() * dt;
            self.recoil_pitch_rad = move_toward(self.recoil_pitch_rad, 0.0, step);
            self.recoil_yaw_rad = move_toward(self.recoil_yaw_rad, 0.0, step);
        }
    }

    fn emit_shot(
        &mut self,
        spec: &WeaponSpec,
        peer_id: i64,
        input_tick: u32,
        input: WeaponInput,
        tick_rate: u32,
    ) -> FiredShot {
        if !spec.is_melee() {
            self.ammo_in_mag = self.ammo_in_mag.saturating_sub(1);
        }
        self.shot_seq = self.shot_seq.wrapping_add(1);
        let shot_seq = self.shot_seq;

        let interval_milli = spec.fire_interval_milli_ticks(tick_rate);
        match spec.fire.mode {
            FireMode::FullAuto | FireMode::SemiAuto => {
                self.fire_cooldown_milli = self.fire_cooldown_milli.saturating_add(interval_milli);
            }
            FireMode::Burst {
                burst_interval_ticks,
                cooldown_ticks,
                ..
            } => {
                if self.burst_remaining > 1 {
                    self.burst_remaining -= 1;
                    self.fire_cooldown_milli = self
                        .fire_cooldown_milli
                        .saturating_add(u32::from(burst_interval_ticks.max(1)) * MILLI_TICKS_PER_TICK);
                } else {
                    self.burst_remaining = 0;
                    self.burst_cooldown_ticks = cooldown_ticks;
                    self.fire_cooldown_milli = 0;
                }
            }
        }

        let hold_ticks = ((interval_milli / MILLI_TICKS_PER_TICK) + 4).min(24) as u16;
        self.firing_window_ticks = hold_ticks;

        // Deterministic seeded spread within current cone
        let spread_deg = self.current_spread_deg_with_stance(
            spec,
            input.speed_ratio,
            input.is_grounded,
            input.stance,
        );
        let (spread_yaw_rad, spread_pitch_rad) =
            sample_deterministic_spread(peer_id, input_tick, shot_seq, spread_deg);

        // Capture recoil active for this shot before applying kick for subsequent shots
        let shot_recoil_pitch = self.recoil_pitch_rad;
        let shot_recoil_yaw = self.recoil_yaw_rad;

        // Apply firing bloom
        if let SpreadModel::Bloom(b) = spec.spread {
            let cap = lerp(b.hip_max_deg, b.ads_max_deg, self.ads_alpha.clamp(0.0, 1.0));
            let ads_bloom_scale = lerp(1.0, 0.35, self.ads_alpha.clamp(0.0, 1.0));
            self.bloom_deg = (self.bloom_deg + b.shot_bloom_deg * ads_bloom_scale).min(cap);
        }

        // Apply recoil kick + drift
        let (kick_pitch_rad, kick_yaw_rad) =
            self.apply_recoil_kick(spec, peer_id, input_tick, shot_seq);

        self.burst_shot_index = self.burst_shot_index.saturating_add(1);
        self.ticks_since_shot = 0;

        FiredShot {
            spread_yaw_rad,
            spread_pitch_rad,
            recoil_pitch_rad: shot_recoil_pitch,
            recoil_yaw_rad: shot_recoil_yaw,
            kick_pitch_rad,
            kick_yaw_rad,
            shot_seq,
        }
    }

    fn apply_recoil_kick(
        &mut self,
        spec: &WeaponSpec,
        peer_id: i64,
        input_tick: u32,
        shot_seq: u32,
    ) -> (f32, f32) {
        match &spec.recoil {
            RecoilModel::KickAndSpring(k) => {
                let first_mult = if self.burst_shot_index == 0 {
                    k.first_shot_multiplier
                } else {
                    1.0
                };
                let ads_mult = lerp(1.0, k.ads_recoil_scale, self.ads_alpha.clamp(0.0, 1.0));
                let scale = first_mult * ads_mult;

                let rand_u = hash_to_unit_f32(peer_id, input_tick, shot_seq, 0xA511_E9B3);
                let yaw_rand_deg = lerp(k.yaw_kick_min_deg, k.yaw_kick_max_deg, rand_u);

                let kick_pitch_rad = (k.pitch_kick_deg + k.drift_pitch_deg).to_radians() * scale;
                let kick_yaw_rad = (yaw_rand_deg + k.drift_yaw_deg).to_radians() * scale;

                let max_p = k.max_pitch_deg.max(0.0).to_radians();
                let max_y = k.max_yaw_deg.max(0.0).to_radians();
                self.recoil_pitch_rad = (self.recoil_pitch_rad + kick_pitch_rad).clamp(-max_p, max_p);
                self.recoil_yaw_rad = (self.recoil_yaw_rad + kick_yaw_rad).clamp(-max_y, max_y);
                (kick_pitch_rad, kick_yaw_rad)
            }
            RecoilModel::Pattern { points, .. } => {
                if points.is_empty() {
                    return (0.0, 0.0);
                }
                let idx = usize::from(self.burst_shot_index).min(points.len() - 1);
                let (p_deg, y_deg) = points[idx];
                let kick_pitch_rad = p_deg.to_radians();
                let kick_yaw_rad = y_deg.to_radians();
                self.recoil_pitch_rad += kick_pitch_rad;
                self.recoil_yaw_rad += kick_yaw_rad;
                (kick_pitch_rad, kick_yaw_rad)
            }
            RecoilModel::None => (0.0, 0.0),
        }
    }
}

fn sec_to_ticks(sec: f32, tick_rate: u32) -> u16 {
    if !sec.is_finite() || sec <= 0.0 {
        return 0;
    }
    ((sec * tick_rate.max(1) as f32).round() as u32).min(u32::from(u16::MAX)) as u16
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn move_toward(current: f32, target: f32, max_delta: f32) -> f32 {
    let diff = target - current;
    if diff.abs() <= max_delta {
        target
    } else {
        current + diff.signum() * max_delta
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn hash_to_unit_f32(peer_id: i64, input_tick: u32, shot_seq: u32, salt: u64) -> f32 {
    let seed = (peer_id as u64)
        .wrapping_mul(0xD1B5_4A32_D192_ED03)
        ^ (u64::from(input_tick) << 32)
        ^ u64::from(shot_seq)
        ^ salt;
    let h = splitmix64(seed);
    // Top 24 bits -> uniform [0.0, 1.0)
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

fn sample_deterministic_spread(
    peer_id: i64,
    input_tick: u32,
    shot_seq: u32,
    spread_deg: f32,
) -> (f32, f32) {
    if !spread_deg.is_finite() || spread_deg <= 1e-5 {
        return (0.0, 0.0);
    }
    let u_radius = hash_to_unit_f32(peer_id, input_tick, shot_seq, 0x517C_C1B7_2722_0A95);
    let u_angle = hash_to_unit_f32(peer_id, input_tick, shot_seq, 0x2545_F491_4F6C_DD1D);
    let radius_rad = spread_deg.to_radians() * u_radius.sqrt();
    let angle = u_angle * TAU;
    let (sin_a, cos_a) = angle.sin_cos();
    (radius_rad * cos_a, radius_rad * sin_a)
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadoutStepOutcome {
    pub fired: Option<FiredShot>,
    pub started_reload: bool,
    pub finished_reload: bool,
    pub dry_fire: bool,
    pub started_holster: bool,
    pub switched_slot: bool,
    pub active_weapon_id: WeaponId,
}

/// Arbitrary-length per-player weapon loadout (1..=255 slots) with deterministic
/// holster -> slot switch -> draw lifecycle and per-slot ammo persistence.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadoutState {
    slots: Vec<WeaponState>,
    active_slot: u8,
    previous_slot: u8,
    pending_slot: Option<u8>,
}

impl LoadoutState {
    pub fn default_loadout(registry: &WeaponRegistry, tick_rate: u32) -> Self {
        Self::new(registry.default_loadout(), registry, tick_rate)
    }

    pub fn from_single(weapon: WeaponState) -> Self {
        Self {
            slots: vec![weapon],
            active_slot: 0,
            previous_slot: 0,
            pending_slot: None,
        }
    }

    pub fn to_snapshot_state(&self) -> WeaponSnapshotState {
        let mut snap = self.active().to_snapshot_state();
        snap.active_slot = self.active_slot;
        snap
    }

    pub fn new(weapons: &[WeaponId], registry: &WeaponRegistry, tick_rate: u32) -> Self {
        let mut slots = Vec::with_capacity(weapons.len().clamp(1, usize::from(u8::MAX)));
        for (idx, &weapon_id) in weapons.iter().take(usize::from(u8::MAX)).enumerate() {
            let spec = registry.spec_or_default(weapon_id);
            if idx == 0 {
                slots.push(WeaponState::new(spec, tick_rate));
            } else {
                slots.push(WeaponState::new_ready(spec));
            }
        }
        if slots.is_empty() {
            slots.push(WeaponState::new(registry.spec_or_default(WeaponId(0)), tick_rate));
        }
        let previous_slot = if slots.len() > 1 { 1 } else { 0 };
        Self {
            slots,
            active_slot: 0,
            previous_slot,
            pending_slot: None,
        }
    }

    /// Appends another weapon slot (up to 255 total) and returns its slot index.
    pub fn push_weapon(&mut self, weapon_id: WeaponId, registry: &WeaponRegistry) -> u8 {
        if self.slots.len() >= usize::from(u8::MAX) {
            return (self.slots.len() - 1) as u8;
        }
        let idx = self.slots.len() as u8;
        let spec = registry.spec_or_default(weapon_id);
        self.slots.push(WeaponState::new_ready(spec));
        if self.slots.len() == 2 && self.previous_slot == self.active_slot {
            self.previous_slot = idx;
        }
        idx
    }

    #[inline]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    pub fn slots(&self) -> &[WeaponState] {
        &self.slots
    }

    #[inline]
    pub fn slot(&self, idx: u8) -> Option<&WeaponState> {
        self.slots.get(usize::from(idx))
    }

    #[inline]
    pub fn active_slot(&self) -> u8 {
        self.active_slot
    }

    #[inline]
    pub fn previous_slot(&self) -> u8 {
        self.previous_slot
    }

    #[inline]
    pub fn pending_slot(&self) -> Option<u8> {
        self.pending_slot
    }

    #[inline]
    pub fn active(&self) -> &WeaponState {
        &self.slots[usize::from(self.active_slot)]
    }

    #[inline]
    pub fn active_mut(&mut self) -> &mut WeaponState {
        &mut self.slots[usize::from(self.active_slot)]
    }

    pub fn is_swapping(&self) -> bool {
        matches!(
            self.active().phase,
            WeaponPhase::Holstering { .. } | WeaponPhase::Equipping { .. }
        )
    }

    /// Computes the wrapped target slot for mouse-wheel / next-prev cycling across all slots.
    pub fn cycle_target_slot(&self, delta: i32) -> u8 {
        let count = self.slots.len() as i32;
        if count <= 1 {
            return self.active_slot;
        }
        let base = i32::from(self.pending_slot.unwrap_or(self.active_slot));
        (base + delta).rem_euclid(count) as u8
    }

    /// Resolves the target slot for quick-swap (`Q`): returns `previous_slot` if distinct and valid.
    pub fn quick_swap_target_slot(&self) -> Option<u8> {
        if self.slots.len() <= 1 {
            return None;
        }
        let current = self.pending_slot.unwrap_or(self.active_slot);
        if usize::from(self.previous_slot) < self.slots.len() && self.previous_slot != current {
            Some(self.previous_slot)
        } else {
            Some(self.cycle_target_slot(1))
        }
    }

    pub fn reset_for_spawn(&mut self, registry: &WeaponRegistry, tick_rate: u32) {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            let spec = registry.spec_or_default(slot.weapon_id);
            *slot = if idx == 0 {
                WeaponState::new(spec, tick_rate)
            } else {
                WeaponState::new_ready(spec)
            };
        }
        self.active_slot = 0;
        self.previous_slot = if self.slots.len() > 1 { 1 } else { 0 };
        self.pending_slot = None;
    }

    pub fn cancel_ads(&mut self) {
        self.active_mut().cancel_ads();
    }

    pub fn cancel_reload(&mut self) {
        self.active_mut().cancel_reload();
    }

    pub fn step_tick(
        &mut self,
        registry: &WeaponRegistry,
        peer_id: i64,
        input_tick: u32,
        input: WeaponInput,
        requested_slot: Option<u8>,
        tick_rate: u32,
    ) -> LoadoutStepOutcome {
        let mut outcome = LoadoutStepOutcome::default();

        // 1. Handle explicit deterministic slot switch request
        if let Some(req) = requested_slot
            && usize::from(req) < self.slots.len()
        {
            let active_spec = registry.spec_or_default(self.active().weapon_id);
            if req == self.active_slot {
                if matches!(self.active().phase, WeaponPhase::Holstering { .. }) {
                    self.pending_slot = None;
                    self.active_mut().begin_equip(active_spec, tick_rate);
                }
            } else if matches!(self.active().phase, WeaponPhase::Holstering { .. }) {
                self.pending_slot = Some(req);
            } else if self.active_mut().begin_holster(active_spec, tick_rate) {
                self.pending_slot = Some(req);
                self.active_mut().prev_fire_held = input.fire;
                outcome.started_holster = true;
            } else {
                self.complete_slot_switch(req, registry, tick_rate);
                self.active_mut().prev_fire_held = input.fire;
                outcome.switched_slot = true;
            }
        }

        // 2. Step active slot simulation & detect holster completion
        if !outcome.started_holster && !outcome.switched_slot {
            let active_spec = registry.spec_or_default(self.active().weapon_id);
            let step = self
                .active_mut()
                .step_tick(active_spec, peer_id, input_tick, input, tick_rate);
            outcome.fired = step.fired;
            outcome.started_reload = step.started_reload;
            outcome.finished_reload = step.finished_reload;
            outcome.dry_fire = step.dry_fire;

            if matches!(self.active().phase, WeaponPhase::Holstering { ticks_left: 0, .. }) {
                let target = self
                    .pending_slot
                    .take()
                    .filter(|&s| usize::from(s) < self.slots.len() && s != self.active_slot);
                if let Some(next_slot) = target {
                    self.complete_slot_switch(next_slot, registry, tick_rate);
                    outcome.switched_slot = true;
                } else {
                    self.active_mut().phase = WeaponPhase::Ready;
                }
            }
        }

        outcome.active_weapon_id = self.active().weapon_id;
        outcome
    }

    /// Advances active weapon/holster timers on a starved server tick without injecting a
    /// synthetic trigger-release edge (preventing phantom SemiAuto/Burst shots on UDP jitter).
    pub fn step_starved_tick(
        &mut self,
        registry: &WeaponRegistry,
        peer_id: i64,
        input_tick: u32,
        input: WeaponInput,
        tick_rate: u32,
    ) -> LoadoutStepOutcome {
        let prev_fire = self.active().prev_fire_held;
        let out = self.step_tick(registry, peer_id, input_tick, input, None, tick_rate);
        if !out.switched_slot {
            self.active_mut().prev_fire_held = prev_fire;
        }
        out
    }

    /// Reconciles the active slot against an authoritative server snapshot while preserving
    /// non-active slots' ammo counts locally. Ignores out-of-bounds `snap.active_slot` or unknown `weapon_id`.
    pub fn apply_active_snapshot(
        &mut self,
        snap: WeaponSnapshotState,
        registry: &WeaponRegistry,
        tick_rate: u32,
    ) {
        let target_idx = usize::from(snap.active_slot);
        if target_idx >= self.slots.len() || !registry.contains(snap.weapon_id) {
            return;
        }
        if snap.active_slot != self.active_slot {
            let outgoing_idx = usize::from(self.active_slot);
            Self::reset_outgoing_slot_transient_state(&mut self.slots[outgoing_idx]);
            self.previous_slot = self.active_slot;
            self.active_slot = snap.active_slot;
            self.pending_slot = None;
        } else if snap.phase_kind != WEAPON_PHASE_HOLSTERING || snap.phase_ticks_left == 0 {
            self.pending_slot = None;
        }
        self.active_mut()
            .apply_snapshot_state(snap, registry, tick_rate);
    }

    fn reset_outgoing_slot_transient_state(outgoing: &mut WeaponState) {
        outgoing.phase = WeaponPhase::Ready;
        outgoing.ads_alpha = 0.0;
        outgoing.is_sprinting = false;
        outgoing.burst_remaining = 0;
        outgoing.firing_window_ticks = 0;
        outgoing.recoil_pitch_rad = 0.0;
        outgoing.recoil_yaw_rad = 0.0;
        outgoing.bloom_deg = 0.0;
    }

    fn complete_slot_switch(&mut self, next_slot: u8, registry: &WeaponRegistry, tick_rate: u32) {
        let outgoing_idx = usize::from(self.active_slot);
        Self::reset_outgoing_slot_transient_state(&mut self.slots[outgoing_idx]);
        self.previous_slot = self.active_slot;
        self.active_slot = next_slot;
        self.pending_slot = None;
        let next_spec = registry.spec_or_default(self.slots[usize::from(next_slot)].weapon_id);
        self.slots[usize::from(next_slot)].begin_equip(next_spec, tick_rate);
    }
}

impl Default for LoadoutState {
    fn default() -> Self {
        Self::default_loadout(&WeaponRegistry::builtin_default(), 64)
    }
}

