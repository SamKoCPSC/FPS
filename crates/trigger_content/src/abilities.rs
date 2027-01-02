use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trigger_core::{AbilityEffect, AbilityId, AbilityRegistry, AbilitySpec};

use crate::ContentError;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AbilityAssetConfig {
    pub audio_cue: Option<String>,
    pub anim_clip: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AbilityContentBundle {
    pub sim: AbilityRegistry,
    pub assets: Vec<AbilityAssetConfig>,
}

impl AbilityContentBundle {
    pub fn builtin_default() -> Self {
        let sim = AbilityRegistry::builtin_default();
        let assets = vec![AbilityAssetConfig {
            audio_cue: Some("ability_dash".to_string()),
            anim_clip: None,
        }];
        Self { sim, assets }
    }

    #[inline]
    pub fn assets_for(&self, id: AbilityId) -> Option<&AbilityAssetConfig> {
        self.assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn assets_or_default(&self, id: AbilityId) -> &AbilityAssetConfig {
        self.assets_for(id).unwrap_or(&self.assets[0])
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilitiesDefaultsFile {
    defaults: Option<AbilityLayerPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilityFile {
    id: Option<String>,
    name: Option<String>,
    short_name: Option<String>,
    sim: Option<AbilitySimPatch>,
    assets: Option<AbilityAssetsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilityLayerPatch {
    sim: Option<AbilitySimPatch>,
    assets: Option<AbilityAssetsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilitySimPatch {
    max_charges: Option<u8>,
    cooldown_sec: Option<f32>,
    cast_sec: Option<f32>,
    active_sec: Option<f32>,
    interrupts_reload: Option<bool>,
    interrupts_ads: Option<bool>,
    usable_in_air: Option<bool>,
    effect: Option<AbilityEffectPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilityEffectPatch {
    kind: Option<String>,
    horizontal_speed: Option<f32>,
    upward_boost: Option<f32>,
    speed_multiplier: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilityAssetsPatch {
    audio_cue: Option<String>,
    anim_clip: Option<String>,
}

pub fn load_abilities_from_dir(dir: &Path) -> Result<AbilityContentBundle, ContentError> {
    let defaults_path = dir.join("_defaults.toml");
    let defaults_patch = if defaults_path.exists() {
        let parsed: AbilitiesDefaultsFile = read_toml(&defaults_path)?;
        parsed.defaults.unwrap_or_default()
    } else {
        AbilityLayerPatch::default()
    };

    let entries = fs::read_dir(dir).map_err(|source| ContentError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    let mut toml_files: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ContentError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("toml") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.starts_with('_') {
            continue;
        }
        toml_files.push(path);
    }
    toml_files.sort();

    let mut specs = Vec::with_capacity(toml_files.len());
    let mut assets_by_slug: HashMap<String, AbilityAssetConfig> =
        HashMap::with_capacity(toml_files.len());

    for path in &toml_files {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let file: AbilityFile = read_toml(path)?;
        let slug = match file.id {
            Some(declared) => {
                if declared != stem {
                    return Err(ContentError::SlugFilenameMismatch {
                        path: path.clone(),
                        expected_slug: stem,
                        declared_id: declared,
                    });
                }
                declared
            }
            None => stem,
        };

        let mut spec = AbilitySpec::tactical_dash();
        spec.slug = slug.clone();
        spec.name = file.name.unwrap_or_else(|| slug.clone());
        spec.short_name = file.short_name.unwrap_or_else(|| spec.name.to_uppercase());

        let mut assets = AbilityAssetConfig::default();

        // Layer 1: _defaults.toml
        apply_ability_sim(&mut spec, defaults_patch.sim.as_ref(), &defaults_path)?;
        apply_ability_assets(&mut assets, defaults_patch.assets.as_ref(), &defaults_path)?;

        // Layer 2: individual <slug>.toml
        apply_ability_sim(&mut spec, file.sim.as_ref(), path)?;
        apply_ability_assets(&mut assets, file.assets.as_ref(), path)?;

        specs.push(spec);
        assets_by_slug.insert(slug, assets);
    }

    let sim = AbilityRegistry::new(specs)?;
    let mut ordered_assets = Vec::with_capacity(sim.len());
    for spec in sim.specs() {
        let asset = assets_by_slug.remove(&spec.slug).unwrap_or_default();
        ordered_assets.push(asset);
    }

    Ok(AbilityContentBundle {
        sim,
        assets: ordered_assets,
    })
}

fn apply_ability_sim(
    spec: &mut AbilitySpec,
    patch: Option<&AbilitySimPatch>,
    path: &Path,
) -> Result<(), ContentError> {
    let Some(p) = patch else {
        return Ok(());
    };
    if let Some(v) = p.max_charges {
        spec.max_charges = v;
    }
    if let Some(v) = p.cooldown_sec {
        spec.cooldown_sec = v;
    }
    if let Some(v) = p.cast_sec {
        spec.cast_sec = v;
    }
    if let Some(v) = p.active_sec {
        spec.active_sec = v;
    }
    if let Some(v) = p.interrupts_reload {
        spec.interrupts_reload = v;
    }
    if let Some(v) = p.interrupts_ads {
        spec.interrupts_ads = v;
    }
    if let Some(v) = p.usable_in_air {
        spec.usable_in_air = v;
    }
    if let Some(eff) = &p.effect {
        apply_effect_patch(&mut spec.effect, eff, path)?;
    }
    Ok(())
}

fn apply_effect_patch(
    slot: &mut AbilityEffect,
    patch: &AbilityEffectPatch,
    path: &Path,
) -> Result<(), ContentError> {
    let target_kind = match patch.kind.as_deref() {
        Some("dash_impulse") => "dash_impulse",
        Some("speed_boost") => "speed_boost",
        Some("custom") => "custom",
        Some(other) => {
            return Err(ContentError::Validation {
                path: path.to_path_buf(),
                message: format!(
                    "unknown ability effect kind '{other}' (expected 'dash_impulse', 'speed_boost', or 'custom')"
                ),
            });
        }
        None => match slot {
            AbilityEffect::DashImpulse { .. } => "dash_impulse",
            AbilityEffect::SpeedBoost { .. } => "speed_boost",
            AbilityEffect::Custom => "custom",
        },
    };

    match target_kind {
        "dash_impulse" => {
            if patch.speed_multiplier.is_some() {
                return Err(ContentError::Validation {
                    path: path.to_path_buf(),
                    message: "speed_multiplier is not valid for effect kind 'dash_impulse'"
                        .to_string(),
                });
            }
            let (mut horizontal_speed, mut upward_boost) = match *slot {
                AbilityEffect::DashImpulse {
                    horizontal_speed,
                    upward_boost,
                } => (horizontal_speed, upward_boost),
                _ => (18.5, 1.8),
            };
            if let Some(v) = patch.horizontal_speed {
                horizontal_speed = v;
            }
            if let Some(v) = patch.upward_boost {
                upward_boost = v;
            }
            *slot = AbilityEffect::DashImpulse {
                horizontal_speed,
                upward_boost,
            };
        }
        "speed_boost" => {
            if patch.horizontal_speed.is_some() || patch.upward_boost.is_some() {
                return Err(ContentError::Validation {
                    path: path.to_path_buf(),
                    message:
                        "horizontal_speed/upward_boost are not valid for effect kind 'speed_boost'"
                            .to_string(),
                });
            }
            let mut speed_multiplier = match *slot {
                AbilityEffect::SpeedBoost { speed_multiplier } => speed_multiplier,
                _ => 1.35,
            };
            if let Some(v) = patch.speed_multiplier {
                speed_multiplier = v;
            }
            *slot = AbilityEffect::SpeedBoost { speed_multiplier };
        }
        "custom" => {
            if patch.horizontal_speed.is_some()
                || patch.upward_boost.is_some()
                || patch.speed_multiplier.is_some()
            {
                return Err(ContentError::Validation {
                    path: path.to_path_buf(),
                    message: "dash/speed fields are not valid for effect kind 'custom'".to_string(),
                });
            }
            *slot = AbilityEffect::Custom;
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn apply_ability_assets(
    assets: &mut AbilityAssetConfig,
    patch: Option<&AbilityAssetsPatch>,
    path: &Path,
) -> Result<(), ContentError> {
    let Some(p) = patch else {
        return Ok(());
    };
    if let Some(cue) = &p.audio_cue {
        if cue.trim().is_empty() {
            return Err(ContentError::Validation {
                path: path.to_path_buf(),
                message: "assets.audio_cue must not be empty".to_string(),
            });
        }
        assets.audio_cue = Some(cue.clone());
    }
    if let Some(clip) = &p.anim_clip {
        if clip.trim().is_empty() {
            return Err(ContentError::Validation {
                path: path.to_path_buf(),
                message: "assets.anim_clip must not be empty".to_string(),
            });
        }
        assets.anim_clip = Some(clip.clone());
    }
    Ok(())
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ContentError> {
    let raw = fs::read_to_string(path).map_err(|source| ContentError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&raw).map_err(|err| ContentError::TomlParse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}
