use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trigger_core::{
    BallisticsKind, BloomSpread, FireMode, KickAndSpringRecoil, RecoilModel, SpreadModel, WeaponId,
    WeaponRegistry, WeaponSpec, is_valid_weapon_slug,
};

use crate::ContentError;

#[derive(Debug, Clone, PartialEq)]
pub struct ClayMaterialConfig {
    pub base_color: [f32; 4],
    pub accent_mesh: Option<String>,
    pub accent_color: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewmodelAssetConfig {
    pub scene: String,
    pub fp_arms_scene: String,
    pub hip_offset: [f32; 3],
    pub muzzle_flash_scale: f32,
    pub clay_material: Option<ClayMaterialConfig>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TpAttachAssetConfig {
    pub scene: Option<String>,
    pub offset: [f32; 3],
    pub rotation_deg: [f32; 3],
    pub scale: f32,
}

impl TpAttachAssetConfig {
    pub fn resolved_scene<'a>(&'a self, viewmodel: &'a ViewmodelAssetConfig) -> &'a str {
        self.scene.as_deref().unwrap_or(viewmodel.scene.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynthAudioFallback {
    #[default]
    Rifle,
    Pistol,
    Knife,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeaponAudioAssetConfig {
    pub shot_cue: Option<String>,
    pub fallback_synth: SynthAudioFallback,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeaponAssetConfig {
    pub viewmodel: ViewmodelAssetConfig,
    pub tp_attach: TpAttachAssetConfig,
    pub audio: WeaponAudioAssetConfig,
}

impl Default for WeaponAssetConfig {
    fn default() -> Self {
        Self {
            viewmodel: ViewmodelAssetConfig {
                scene: String::new(),
                fp_arms_scene: String::new(),
                hip_offset: [0.0, 0.0, 0.0],
                muzzle_flash_scale: 1.0,
                clay_material: None,
            },
            tp_attach: TpAttachAssetConfig {
                scene: None,
                offset: [0.0, 0.0, 0.0],
                rotation_deg: [0.0, 0.0, 0.0],
                scale: 1.0,
            },
            audio: WeaponAudioAssetConfig {
                shot_cue: None,
                fallback_synth: SynthAudioFallback::Rifle,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeaponContentBundle {
    pub sim: WeaponRegistry,
    pub assets: Vec<WeaponAssetConfig>,
}

impl WeaponContentBundle {
    pub fn builtin_default() -> Self {
        let sim = WeaponRegistry::builtin_default();
        // Order matches sorted-slug WeaponId(0..3): assault_rifle, knife, pistol.
        let assets = vec![
            WeaponAssetConfig {
                viewmodel: ViewmodelAssetConfig {
                    scene: "res://assets/weapons/assault_rifle/assault_rifle_blockout.glb"
                        .to_string(),
                    fp_arms_scene: "res://assets/characters/fp_arms/fp_arms_rifle.glb".to_string(),
                    hip_offset: [0.0, 0.0, 0.0],
                    muzzle_flash_scale: 1.0,
                    clay_material: Some(ClayMaterialConfig {
                        base_color: [0.60, 0.59, 0.57, 1.0],
                        accent_mesh: None,
                        accent_color: None,
                    }),
                },
                tp_attach: TpAttachAssetConfig {
                    scene: None,
                    offset: [0.01, 0.03, 0.08],
                    rotation_deg: [13.3, -23.5, -27.1],
                    scale: 0.94,
                },
                audio: WeaponAudioAssetConfig {
                    shot_cue: Some("shot_rifle".to_string()),
                    fallback_synth: SynthAudioFallback::Rifle,
                },
            },
            WeaponAssetConfig {
                viewmodel: ViewmodelAssetConfig {
                    scene: "res://assets/weapons/knife/knife_blockout.glb".to_string(),
                    fp_arms_scene: "res://assets/characters/fp_arms/fp_arms_knife.glb".to_string(),
                    hip_offset: [-0.032, 0.048, -0.070],
                    muzzle_flash_scale: 1.0,
                    clay_material: Some(ClayMaterialConfig {
                        base_color: [0.33, 0.35, 0.39, 1.0],
                        accent_mesh: Some("Knife_Blade".to_string()),
                        accent_color: Some([0.76, 0.79, 0.84, 1.0]),
                    }),
                },
                tp_attach: TpAttachAssetConfig {
                    scene: None,
                    offset: [0.0, 0.02, 0.03],
                    rotation_deg: [13.3, -23.5, -27.1],
                    scale: 0.96,
                },
                audio: WeaponAudioAssetConfig {
                    shot_cue: Some("knife_slash".to_string()),
                    fallback_synth: SynthAudioFallback::Knife,
                },
            },
            WeaponAssetConfig {
                viewmodel: ViewmodelAssetConfig {
                    scene: "res://assets/weapons/pistol/pistol_blockout.glb".to_string(),
                    fp_arms_scene: "res://assets/characters/fp_arms/fp_arms_pistol.glb".to_string(),
                    hip_offset: [-0.028, 0.028, -0.075],
                    muzzle_flash_scale: 0.72,
                    clay_material: Some(ClayMaterialConfig {
                        base_color: [0.46, 0.48, 0.52, 1.0],
                        accent_mesh: Some("Pistol_Slide".to_string()),
                        accent_color: Some([0.32, 0.34, 0.38, 1.0]),
                    }),
                },
                tp_attach: TpAttachAssetConfig {
                    scene: None,
                    offset: [0.0, 0.04, 0.04],
                    rotation_deg: [13.3, -23.5, -27.1],
                    scale: 0.96,
                },
                audio: WeaponAudioAssetConfig {
                    shot_cue: Some("shot_pistol".to_string()),
                    fallback_synth: SynthAudioFallback::Pistol,
                },
            },
        ];
        Self { sim, assets }
    }

    #[inline]
    pub fn assets_for(&self, id: WeaponId) -> Option<&WeaponAssetConfig> {
        self.assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn assets_or_default(&self, id: WeaponId) -> &WeaponAssetConfig {
        self.assets_for(id).unwrap_or(&self.assets[0])
    }
}

// ---------------------------------------------------------------------------
// Layered TOML partial patch schema (strict `deny_unknown_fields`)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponsDefaultsFile {
    default_loadout: Option<Vec<String>>,
    defaults: Option<WeaponLayerPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponArchetypeFile {
    extends: Option<String>,
    sim: Option<SimWeaponPatch>,
    assets: Option<WeaponAssetPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponEntityFile {
    id: Option<String>,
    name: Option<String>,
    extends: Option<String>,
    sim: Option<SimWeaponPatch>,
    assets: Option<WeaponAssetPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponLayerPatch {
    sim: Option<SimWeaponPatch>,
    assets: Option<WeaponAssetPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SimWeaponPatch {
    mobility: Option<MobilityPatch>,
    handling: Option<HandlingPatch>,
    fire: Option<FirePatch>,
    ballistics: Option<BallisticsPatch>,
    spread: Option<SpreadPatch>,
    recoil: Option<RecoilPatch>,
    reload: Option<ReloadPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MobilityPatch {
    move_speed_scale: Option<f32>,
    sprint_speed_scale: Option<f32>,
    hip_strafe_speed_scale: Option<f32>,
    ads_move_speed_scale: Option<f32>,
    ads_strafe_speed_scale: Option<f32>,
    firing_move_speed_scale: Option<f32>,
    firing_strafe_speed_scale: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandlingPatch {
    draw_sec: Option<f32>,
    holster_sec: Option<f32>,
    ads_enter_sec: Option<f32>,
    ads_exit_sec: Option<f32>,
    sprint_to_fire_sec: Option<f32>,
    ads_fov_scale: Option<f32>,
    ads_eye_relief_m: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FireModeTag {
    FullAuto,
    SemiAuto,
    Burst,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirePatch {
    mode: Option<FireModeTag>,
    rpm: Option<u16>,
    burst_count: Option<u8>,
    burst_interval_ticks: Option<u16>,
    burst_cooldown_ticks: Option<u16>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BallisticsPatch {
    max_range: Option<f32>,
    damage_per_bullet: Option<i32>,
    headshot_multiplier: Option<f32>,
    falloff_start_m: Option<f32>,
    falloff_end_m: Option<f32>,
    min_damage_scale: Option<f32>,
    pellets_per_shot: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SpreadKindTag {
    Bloom,
    Fixed,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpreadPatch {
    kind: Option<SpreadKindTag>,
    deg: Option<f32>,
    hip_base_deg: Option<f32>,
    ads_base_deg: Option<f32>,
    move_spread_deg: Option<f32>,
    ads_move_spread_scale: Option<f32>,
    air_spread_deg: Option<f32>,
    shot_bloom_deg: Option<f32>,
    hip_max_deg: Option<f32>,
    ads_max_deg: Option<f32>,
    decay_per_sec: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RecoilKindTag {
    KickAndSpring,
    Pattern,
    None,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoilPatch {
    kind: Option<RecoilKindTag>,
    pitch_kick_deg: Option<f32>,
    yaw_kick_min_deg: Option<f32>,
    yaw_kick_max_deg: Option<f32>,
    drift_pitch_deg: Option<f32>,
    drift_yaw_deg: Option<f32>,
    centerspeed_deg_per_sec: Option<f32>,
    first_shot_multiplier: Option<f32>,
    ads_recoil_scale: Option<f32>,
    max_pitch_deg: Option<f32>,
    max_yaw_deg: Option<f32>,
    visual_kick_z_m: Option<f32>,
    visual_kick_pitch_deg: Option<f32>,
    points: Option<Vec<[f32; 2]>>,
    reset_ticks: Option<u16>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReloadPatch {
    mag_size: Option<u8>,
    starting_reserve: Option<u16>,
    tactical_reload_sec: Option<f32>,
    empty_reload_sec: Option<f32>,
    reload_speed_scale: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponAssetPatch {
    viewmodel: Option<ViewmodelAssetPatch>,
    tp_attach: Option<TpAttachAssetPatch>,
    audio: Option<WeaponAudioAssetPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClayMaterialPatch {
    base_color: Option<[f32; 4]>,
    accent_mesh: Option<String>,
    accent_color: Option<[f32; 4]>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewmodelAssetPatch {
    scene: Option<String>,
    fp_arms_scene: Option<String>,
    hip_offset: Option<[f32; 3]>,
    muzzle_flash_scale: Option<f32>,
    clay_material: Option<ClayMaterialPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TpAttachAssetPatch {
    scene: Option<String>,
    offset: Option<[f32; 3]>,
    rotation_deg: Option<[f32; 3]>,
    scale: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WeaponAudioAssetPatch {
    shot_cue: Option<String>,
    fallback_synth: Option<SynthAudioFallback>,
}

// ---------------------------------------------------------------------------
// Loader & merger
// ---------------------------------------------------------------------------

/// Loads a layered weapon directory:
/// `Compiled baseline` < `_defaults.toml` < optional 1-hop `archetypes/<name>.toml` < `<slug>.toml`.
pub fn load_weapons_from_dir(dir: &Path) -> Result<WeaponContentBundle, ContentError> {
    let defaults_path = dir.join("_defaults.toml");
    let defaults_file = if defaults_path.exists() {
        read_toml::<WeaponsDefaultsFile>(&defaults_path)?
    } else {
        WeaponsDefaultsFile::default()
    };

    let entries = fs::read_dir(dir).map_err(|source| ContentError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    let mut weapon_paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ContentError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("toml") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("_defaults.toml") {
            continue;
        }
        weapon_paths.push(path);
    }
    weapon_paths.sort();

    let mut archetype_cache: HashMap<String, WeaponLayerPatch> = HashMap::new();
    let mut resolved_pairs: Vec<(WeaponSpec, WeaponAssetConfig)> =
        Vec::with_capacity(weapon_paths.len());

    for path in weapon_paths {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let entity = read_toml::<WeaponEntityFile>(&path)?;

        if let Some(declared_id) = &entity.id
            && declared_id != &stem
        {
            return Err(ContentError::SlugFilenameMismatch {
                path,
                expected_slug: stem,
                declared_id: declared_id.clone(),
            });
        }

        let mut spec = WeaponSpec::assault_rifle();
        spec.slug = stem.clone();
        spec.name = entity.name.unwrap_or_else(|| stem.clone());
        let mut assets = WeaponAssetConfig::default();

        if let Some(defaults_patch) = &defaults_file.defaults {
            apply_layer(&mut spec, &mut assets, defaults_patch, &defaults_path)?;
        }

        if let Some(extends) = &entity.extends {
            let arch_name = validate_archetype_ref(&path, extends)?;
            let arch_path = dir.join("archetypes").join(format!("{arch_name}.toml"));
            if !archetype_cache.contains_key(arch_name) {
                if !arch_path.is_file() {
                    return Err(ContentError::ArchetypeNotFound {
                        weapon_path: path.clone(),
                        extends: extends.clone(),
                    });
                }
                let arch_file = read_toml::<WeaponArchetypeFile>(&arch_path)?;
                if let Some(nested) = arch_file.extends {
                    return Err(ContentError::ArchetypeChainingNotAllowed {
                        path: arch_path,
                        extends: nested,
                    });
                }
                archetype_cache.insert(
                    arch_name.to_string(),
                    WeaponLayerPatch {
                        sim: arch_file.sim,
                        assets: arch_file.assets,
                    },
                );
            }
            let arch_patch = &archetype_cache[arch_name];
            apply_layer(&mut spec, &mut assets, arch_patch, &arch_path)?;
        }

        let entity_patch = WeaponLayerPatch {
            sim: entity.sim,
            assets: entity.assets,
        };
        apply_layer(&mut spec, &mut assets, &entity_patch, &path)?;
        validate_weapon_assets(&assets, &path)?;

        resolved_pairs.push((spec, assets));
    }

    // Sort pairs by slug so `assets[id]` aligns 1:1 with `WeaponRegistry::new`'s sorted-slug IDs.
    resolved_pairs.sort_by(|(a, _), (b, _)| a.slug.cmp(&b.slug));
    let mut specs = Vec::with_capacity(resolved_pairs.len());
    let mut assets = Vec::with_capacity(resolved_pairs.len());
    for (spec, asset) in resolved_pairs {
        specs.push(spec);
        assets.push(asset);
    }

    let loadout_slugs: Vec<String> = match defaults_file.default_loadout {
        Some(list) => list,
        None => specs.iter().map(|s| s.slug.clone()).collect(),
    };

    let sim = WeaponRegistry::new(specs, &loadout_slugs)?;
    Ok(WeaponContentBundle { sim, assets })
}

fn validate_archetype_ref<'a>(
    weapon_path: &Path,
    extends: &'a str,
) -> Result<&'a str, ContentError> {
    extends
        .strip_prefix("archetypes/")
        .filter(|name| is_valid_weapon_slug(name))
        .ok_or_else(|| ContentError::ArchetypeNotFound {
            weapon_path: weapon_path.to_path_buf(),
            extends: extends.to_string(),
        })
}

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ContentError> {
    let raw = fs::read_to_string(path).map_err(|source| ContentError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&raw).map_err(|err| ContentError::TomlParse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

fn apply_layer(
    spec: &mut WeaponSpec,
    assets: &mut WeaponAssetConfig,
    patch: &WeaponLayerPatch,
    path: &Path,
) -> Result<(), ContentError> {
    if let Some(sim) = &patch.sim {
        apply_sim_patch(spec, sim, path)?;
    }
    if let Some(a) = &patch.assets {
        apply_asset_patch(assets, a);
    }
    Ok(())
}

fn apply_sim_patch(
    spec: &mut WeaponSpec,
    sim: &SimWeaponPatch,
    path: &Path,
) -> Result<(), ContentError> {
    if let Some(m) = &sim.mobility {
        apply_opt(&mut spec.mobility.move_speed_scale, m.move_speed_scale);
        apply_opt(&mut spec.mobility.sprint_speed_scale, m.sprint_speed_scale);
        apply_opt(
            &mut spec.mobility.hip_strafe_speed_scale,
            m.hip_strafe_speed_scale,
        );
        apply_opt(
            &mut spec.mobility.ads_move_speed_scale,
            m.ads_move_speed_scale,
        );
        apply_opt(
            &mut spec.mobility.ads_strafe_speed_scale,
            m.ads_strafe_speed_scale,
        );
        apply_opt(
            &mut spec.mobility.firing_move_speed_scale,
            m.firing_move_speed_scale,
        );
        apply_opt(
            &mut spec.mobility.firing_strafe_speed_scale,
            m.firing_strafe_speed_scale,
        );
    }

    if let Some(h) = &sim.handling {
        apply_opt(&mut spec.handling.draw_sec, h.draw_sec);
        apply_opt(&mut spec.handling.holster_sec, h.holster_sec);
        apply_opt(&mut spec.handling.ads_enter_sec, h.ads_enter_sec);
        apply_opt(&mut spec.handling.ads_exit_sec, h.ads_exit_sec);
        apply_opt(&mut spec.handling.sprint_to_fire_sec, h.sprint_to_fire_sec);
        apply_opt(&mut spec.handling.ads_fov_scale, h.ads_fov_scale);
        apply_opt(&mut spec.handling.ads_eye_relief_m, h.ads_eye_relief_m);
    }

    if let Some(f) = &sim.fire {
        apply_opt(&mut spec.fire.rpm, f.rpm);
        let has_burst_fields = f.burst_count.is_some()
            || f.burst_interval_ticks.is_some()
            || f.burst_cooldown_ticks.is_some();
        match f.mode {
            Some(FireModeTag::FullAuto) => {
                if has_burst_fields {
                    return Err(val_err(path, "fire burst fields cannot be set with mode = 'full_auto'"));
                }
                spec.fire.mode = FireMode::FullAuto;
            }
            Some(FireModeTag::SemiAuto) => {
                if has_burst_fields {
                    return Err(val_err(path, "fire burst fields cannot be set with mode = 'semi_auto'"));
                }
                spec.fire.mode = FireMode::SemiAuto;
            }
            Some(FireModeTag::Burst) => {
                let (mut count, mut interval, mut cooldown) = match spec.fire.mode {
                    FireMode::Burst {
                        count,
                        burst_interval_ticks,
                        cooldown_ticks,
                    } => (count, burst_interval_ticks, cooldown_ticks),
                    _ => (3, 3, 14),
                };
                apply_opt(&mut count, f.burst_count);
                apply_opt(&mut interval, f.burst_interval_ticks);
                apply_opt(&mut cooldown, f.burst_cooldown_ticks);
                spec.fire.mode = FireMode::Burst {
                    count,
                    burst_interval_ticks: interval,
                    cooldown_ticks: cooldown,
                };
            }
            None => {
                if has_burst_fields {
                    if let FireMode::Burst {
                        count,
                        burst_interval_ticks,
                        cooldown_ticks,
                    } = &mut spec.fire.mode
                    {
                        apply_opt(count, f.burst_count);
                        apply_opt(burst_interval_ticks, f.burst_interval_ticks);
                        apply_opt(cooldown_ticks, f.burst_cooldown_ticks);
                    } else {
                        return Err(val_err(
                            path,
                            "fire burst fields require mode = 'burst' on this or parent layer",
                        ));
                    }
                }
            }
        }
    }

    if let Some(b) = &sim.ballistics {
        if let Some(max_range) = b.max_range {
            spec.ballistics.kind = BallisticsKind::Hitscan { max_range };
        }
        apply_opt(&mut spec.ballistics.damage_per_bullet, b.damage_per_bullet);
        apply_opt(
            &mut spec.ballistics.headshot_multiplier,
            b.headshot_multiplier,
        );
        apply_opt(&mut spec.ballistics.falloff_start_m, b.falloff_start_m);
        apply_opt(&mut spec.ballistics.falloff_end_m, b.falloff_end_m);
        apply_opt(&mut spec.ballistics.min_damage_scale, b.min_damage_scale);
        apply_opt(&mut spec.ballistics.pellets_per_shot, b.pellets_per_shot);
    }

    if let Some(s) = &sim.spread {
        apply_spread_patch(&mut spec.spread, s, path)?;
    }

    if let Some(r) = &sim.recoil {
        apply_recoil_patch(&mut spec.recoil, r, path)?;
    }

    if let Some(r) = &sim.reload {
        apply_opt(&mut spec.reload.mag_size, r.mag_size);
        apply_opt(&mut spec.reload.starting_reserve, r.starting_reserve);
        apply_opt(&mut spec.reload.tactical_reload_sec, r.tactical_reload_sec);
        apply_opt(&mut spec.reload.empty_reload_sec, r.empty_reload_sec);
        apply_opt(&mut spec.reload.reload_speed_scale, r.reload_speed_scale);
    }

    Ok(())
}

fn apply_spread_patch(
    dst: &mut SpreadModel,
    p: &SpreadPatch,
    path: &Path,
) -> Result<(), ContentError> {
    let has_bloom_fields = p.hip_base_deg.is_some()
        || p.ads_base_deg.is_some()
        || p.move_spread_deg.is_some()
        || p.ads_move_spread_scale.is_some()
        || p.air_spread_deg.is_some()
        || p.shot_bloom_deg.is_some()
        || p.hip_max_deg.is_some()
        || p.ads_max_deg.is_some()
        || p.decay_per_sec.is_some();

    let target_kind = match p.kind {
        Some(k) => k,
        None => match dst {
            SpreadModel::Bloom(_) => SpreadKindTag::Bloom,
            SpreadModel::Fixed { .. } => SpreadKindTag::Fixed,
        },
    };

    match target_kind {
        SpreadKindTag::Bloom => {
            if p.deg.is_some() {
                return Err(val_err(path, "spread.deg is only valid when kind = 'fixed'"));
            }
            let mut bloom = match *dst {
                SpreadModel::Bloom(existing) => existing,
                SpreadModel::Fixed { .. } => default_bloom_spread(),
            };
            apply_opt(&mut bloom.hip_base_deg, p.hip_base_deg);
            apply_opt(&mut bloom.ads_base_deg, p.ads_base_deg);
            apply_opt(&mut bloom.move_spread_deg, p.move_spread_deg);
            apply_opt(&mut bloom.ads_move_spread_scale, p.ads_move_spread_scale);
            apply_opt(&mut bloom.air_spread_deg, p.air_spread_deg);
            apply_opt(&mut bloom.shot_bloom_deg, p.shot_bloom_deg);
            apply_opt(&mut bloom.hip_max_deg, p.hip_max_deg);
            apply_opt(&mut bloom.ads_max_deg, p.ads_max_deg);
            apply_opt(&mut bloom.decay_per_sec, p.decay_per_sec);
            *dst = SpreadModel::Bloom(bloom);
        }
        SpreadKindTag::Fixed => {
            if has_bloom_fields {
                return Err(val_err(
                    path,
                    "bloom spread fields cannot be set when kind = 'fixed'",
                ));
            }
            let mut deg = match *dst {
                SpreadModel::Fixed { deg } => deg,
                SpreadModel::Bloom(_) => 0.0,
            };
            apply_opt(&mut deg, p.deg);
            *dst = SpreadModel::Fixed { deg };
        }
    }
    Ok(())
}

fn apply_recoil_patch(
    dst: &mut RecoilModel,
    p: &RecoilPatch,
    path: &Path,
) -> Result<(), ContentError> {
    let has_ks_only = p.pitch_kick_deg.is_some()
        || p.yaw_kick_min_deg.is_some()
        || p.yaw_kick_max_deg.is_some()
        || p.drift_pitch_deg.is_some()
        || p.drift_yaw_deg.is_some()
        || p.first_shot_multiplier.is_some()
        || p.ads_recoil_scale.is_some()
        || p.max_pitch_deg.is_some()
        || p.max_yaw_deg.is_some();
    let has_pattern_only = p.points.is_some() || p.reset_ticks.is_some();
    let has_shared = p.centerspeed_deg_per_sec.is_some()
        || p.visual_kick_z_m.is_some()
        || p.visual_kick_pitch_deg.is_some();

    let target_kind = match p.kind {
        Some(k) => k,
        None => match dst {
            RecoilModel::KickAndSpring(_) => RecoilKindTag::KickAndSpring,
            RecoilModel::Pattern { .. } => RecoilKindTag::Pattern,
            RecoilModel::None => RecoilKindTag::None,
        },
    };

    match target_kind {
        RecoilKindTag::None => {
            if has_ks_only || has_pattern_only || has_shared {
                return Err(val_err(
                    path,
                    "recoil parameters cannot be set when kind = 'none'",
                ));
            }
            *dst = RecoilModel::None;
        }
        RecoilKindTag::KickAndSpring => {
            if has_pattern_only {
                return Err(val_err(
                    path,
                    "recoil pattern fields cannot be set when kind = 'kick_and_spring'",
                ));
            }
            let mut ks = match dst {
                RecoilModel::KickAndSpring(existing) => *existing,
                _ => default_kick_and_spring(),
            };
            apply_opt(&mut ks.pitch_kick_deg, p.pitch_kick_deg);
            apply_opt(&mut ks.yaw_kick_min_deg, p.yaw_kick_min_deg);
            apply_opt(&mut ks.yaw_kick_max_deg, p.yaw_kick_max_deg);
            apply_opt(&mut ks.drift_pitch_deg, p.drift_pitch_deg);
            apply_opt(&mut ks.drift_yaw_deg, p.drift_yaw_deg);
            apply_opt(&mut ks.centerspeed_deg_per_sec, p.centerspeed_deg_per_sec);
            apply_opt(&mut ks.first_shot_multiplier, p.first_shot_multiplier);
            apply_opt(&mut ks.ads_recoil_scale, p.ads_recoil_scale);
            apply_opt(&mut ks.max_pitch_deg, p.max_pitch_deg);
            apply_opt(&mut ks.max_yaw_deg, p.max_yaw_deg);
            apply_opt(&mut ks.visual_kick_z_m, p.visual_kick_z_m);
            apply_opt(&mut ks.visual_kick_pitch_deg, p.visual_kick_pitch_deg);
            *dst = RecoilModel::KickAndSpring(ks);
        }
        RecoilKindTag::Pattern => {
            if has_ks_only {
                return Err(val_err(
                    path,
                    "kick_and_spring recoil fields cannot be set when kind = 'pattern'",
                ));
            }
            let (mut points, mut reset_ticks, mut centerspeed, mut vis_z, mut vis_pitch) = match dst
            {
                RecoilModel::Pattern {
                    points,
                    reset_ticks,
                    centerspeed_deg_per_sec,
                    visual_kick_z_m,
                    visual_kick_pitch_deg,
                } => (
                    points.clone(),
                    *reset_ticks,
                    *centerspeed_deg_per_sec,
                    *visual_kick_z_m,
                    *visual_kick_pitch_deg,
                ),
                _ => (Vec::new(), 16, 14.0, 0.018, 1.2),
            };
            if let Some(pts) = &p.points {
                points = pts.iter().map(|&[pitch, yaw]| (pitch, yaw)).collect();
            }
            apply_opt(&mut reset_ticks, p.reset_ticks);
            apply_opt(&mut centerspeed, p.centerspeed_deg_per_sec);
            apply_opt(&mut vis_z, p.visual_kick_z_m);
            apply_opt(&mut vis_pitch, p.visual_kick_pitch_deg);
            *dst = RecoilModel::Pattern {
                points,
                reset_ticks,
                centerspeed_deg_per_sec: centerspeed,
                visual_kick_z_m: vis_z,
                visual_kick_pitch_deg: vis_pitch,
            };
        }
    }
    Ok(())
}

fn apply_asset_patch(assets: &mut WeaponAssetConfig, patch: &WeaponAssetPatch) {
    if let Some(vm) = &patch.viewmodel {
        if let Some(scene) = &vm.scene {
            assets.viewmodel.scene = scene.clone();
        }
        if let Some(arms) = &vm.fp_arms_scene {
            assets.viewmodel.fp_arms_scene = arms.clone();
        }
        apply_opt(&mut assets.viewmodel.hip_offset, vm.hip_offset);
        apply_opt(
            &mut assets.viewmodel.muzzle_flash_scale,
            vm.muzzle_flash_scale,
        );
        if let Some(clay_patch) = &vm.clay_material {
            let clay = assets
                .viewmodel
                .clay_material
                .get_or_insert(ClayMaterialConfig {
                    base_color: [0.6, 0.6, 0.6, 1.0],
                    accent_mesh: None,
                    accent_color: None,
                });
            apply_opt(&mut clay.base_color, clay_patch.base_color);
            if let Some(mesh) = &clay_patch.accent_mesh {
                clay.accent_mesh = Some(mesh.clone());
            }
            if let Some(color) = clay_patch.accent_color {
                clay.accent_color = Some(color);
            }
        }
    }
    if let Some(tp) = &patch.tp_attach {
        if let Some(scene) = &tp.scene {
            assets.tp_attach.scene = Some(scene.clone());
        }
        apply_opt(&mut assets.tp_attach.offset, tp.offset);
        apply_opt(&mut assets.tp_attach.rotation_deg, tp.rotation_deg);
        apply_opt(&mut assets.tp_attach.scale, tp.scale);
    }
    if let Some(audio) = &patch.audio {
        if let Some(cue) = &audio.shot_cue {
            assets.audio.shot_cue = Some(cue.clone());
        }
        apply_opt(&mut assets.audio.fallback_synth, audio.fallback_synth);
    }
}

fn validate_weapon_assets(assets: &WeaponAssetConfig, path: &Path) -> Result<(), ContentError> {
    if assets.viewmodel.scene.trim().is_empty() {
        return Err(val_err(path, "assets.viewmodel.scene must not be empty"));
    }
    if assets.viewmodel.fp_arms_scene.trim().is_empty() {
        return Err(val_err(
            path,
            "assets.viewmodel.fp_arms_scene must not be empty",
        ));
    }
    if !assets.viewmodel.hip_offset.iter().all(|v| v.is_finite()) {
        return Err(val_err(path, "assets.viewmodel.hip_offset must be finite"));
    }
    if !assets.viewmodel.muzzle_flash_scale.is_finite()
        || assets.viewmodel.muzzle_flash_scale <= 0.0
    {
        return Err(val_err(
            path,
            "assets.viewmodel.muzzle_flash_scale must be finite and > 0",
        ));
    }
    if let Some(clay) = &assets.viewmodel.clay_material {
        if !clay
            .base_color
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err(val_err(
                path,
                "assets.viewmodel.clay_material.base_color channels must be in 0.0..=1.0",
            ));
        }
        if clay.accent_mesh.is_some() != clay.accent_color.is_some() {
            return Err(val_err(
                path,
                "assets.viewmodel.clay_material.accent_mesh and accent_color must both be set or both omitted",
            ));
        }
        if let Some(mesh) = &clay.accent_mesh
            && mesh.trim().is_empty()
        {
            return Err(val_err(
                path,
                "assets.viewmodel.clay_material.accent_mesh must be non-empty when set",
            ));
        }
        if let Some(acc) = clay.accent_color
            && !acc.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err(val_err(
                path,
                "assets.viewmodel.clay_material.accent_color channels must be in 0.0..=1.0",
            ));
        }
    }
    if let Some(tp_scene) = &assets.tp_attach.scene
        && tp_scene.trim().is_empty()
    {
        return Err(val_err(
            path,
            "assets.tp_attach.scene must be non-empty when set",
        ));
    }
    if !assets.tp_attach.offset.iter().all(|v| v.is_finite())
        || !assets.tp_attach.rotation_deg.iter().all(|v| v.is_finite())
    {
        return Err(val_err(
            path,
            "assets.tp_attach.offset and rotation_deg must be finite",
        ));
    }
    if !assets.tp_attach.scale.is_finite() || assets.tp_attach.scale <= 0.0 {
        return Err(val_err(
            path,
            "assets.tp_attach.scale must be finite and > 0",
        ));
    }
    if let Some(shot_cue) = &assets.audio.shot_cue
        && shot_cue.trim().is_empty()
    {
        return Err(val_err(
            path,
            "assets.audio.shot_cue must be non-empty when set",
        ));
    }
    Ok(())
}

fn default_bloom_spread() -> BloomSpread {
    match WeaponSpec::assault_rifle().spread {
        SpreadModel::Bloom(b) => b,
        SpreadModel::Fixed { .. } => unreachable!(),
    }
}

fn default_kick_and_spring() -> KickAndSpringRecoil {
    match WeaponSpec::assault_rifle().recoil {
        RecoilModel::KickAndSpring(k) => k,
        _ => unreachable!(),
    }
}

fn val_err(path: &Path, message: &str) -> ContentError {
    ContentError::Validation {
        path: path.to_path_buf(),
        message: message.to_string(),
    }
}

#[inline]
fn apply_opt<T>(dst: &mut T, src: Option<T>) {
    if let Some(v) = src {
        *dst = v;
    }
}
