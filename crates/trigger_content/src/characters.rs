use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trigger_core::{
    AbilityRegistry, CharacterId, CharacterRegistry, CharacterSpec, WeaponRegistry,
};

use crate::ContentError;

#[derive(Debug, Clone, PartialEq)]
pub struct TpRigAssetConfig {
    pub scene: String,
    pub chest_bone: String,
    pub weapon_socket_bone: String,
    pub team_armor_material_match: String,
    pub team_armor_fallback_surface: i32,
}

impl Default for TpRigAssetConfig {
    fn default() -> Self {
        Self {
            scene: "res://assets/characters/tp_mannequin/tp_mannequin.glb".to_string(),
            chest_bone: "Chest".to_string(),
            weapon_socket_bone: "WeaponSocket_R".to_string(),
            team_armor_material_match: "Team_Armor".to_string(),
            team_armor_fallback_surface: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TeamColorsAssetConfig {
    pub alpha: [f32; 3],
    pub bravo: [f32; 3],
}

impl Default for TeamColorsAssetConfig {
    fn default() -> Self {
        Self {
            alpha: [0.16, 0.62, 0.96],
            bravo: [0.95, 0.45, 0.14],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CharacterAssetConfig {
    pub tp_rig: TpRigAssetConfig,
    pub team_colors: TeamColorsAssetConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterContentBundle {
    pub sim: CharacterRegistry,
    pub assets: Vec<CharacterAssetConfig>,
}

impl CharacterContentBundle {
    pub fn builtin_default() -> Self {
        let sim = CharacterRegistry::builtin_default();
        let assets = vec![CharacterAssetConfig::default()];
        Self { sim, assets }
    }

    #[inline]
    pub fn assets_for(&self, id: CharacterId) -> Option<&CharacterAssetConfig> {
        self.assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn assets_or_default(&self, id: CharacterId) -> &CharacterAssetConfig {
        self.assets_for(id).unwrap_or(&self.assets[0])
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharactersDefaultsFile {
    default_character: Option<String>,
    defaults: Option<CharacterLayerPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharacterFile {
    id: Option<String>,
    name: Option<String>,
    sim: Option<CharacterSimPatch>,
    assets: Option<CharacterAssetsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharacterLayerPatch {
    sim: Option<CharacterSimPatch>,
    assets: Option<CharacterAssetsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharacterSimPatch {
    max_health: Option<i32>,
    move_speed_scale: Option<f32>,
    capsule_scale: Option<f32>,
    ability: Option<String>,
    loadout: Option<Vec<String>>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharacterAssetsPatch {
    tp_rig: Option<TpRigAssetPatch>,
    team_colors: Option<TeamColorsAssetPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TpRigAssetPatch {
    scene: Option<String>,
    chest_bone: Option<String>,
    weapon_socket_bone: Option<String>,
    team_armor_material_match: Option<String>,
    team_armor_fallback_surface: Option<i32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamColorsAssetPatch {
    alpha: Option<[f32; 3]>,
    bravo: Option<[f32; 3]>,
}

pub fn load_characters_from_dir(
    dir: &Path,
    weapons: &WeaponRegistry,
    abilities: &AbilityRegistry,
) -> Result<CharacterContentBundle, ContentError> {
    let defaults_path = dir.join("_defaults.toml");
    let (default_character_opt, defaults_patch) = if defaults_path.exists() {
        let parsed: CharactersDefaultsFile = read_toml(&defaults_path)?;
        (parsed.default_character, parsed.defaults.unwrap_or_default())
    } else {
        (None, CharacterLayerPatch::default())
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
    let mut assets_by_slug: HashMap<String, CharacterAssetConfig> =
        HashMap::with_capacity(toml_files.len());

    let fallback_ability_id = abilities
        .specs()
        .first()
        .map(|s| s.id)
        .unwrap_or(trigger_core::AbilityId::TACTICAL_DASH);

    for path in &toml_files {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let file: CharacterFile = read_toml(path)?;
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

        let mut spec = CharacterSpec::soldier();
        spec.slug = slug.clone();
        spec.name = file.name.unwrap_or_else(|| slug.clone());
        spec.ability = fallback_ability_id;
        spec.loadout = weapons.default_loadout().to_vec();

        let mut assets = CharacterAssetConfig::default();

        // Layer 1: _defaults.toml
        apply_char_sim(
            &mut spec,
            defaults_patch.sim.as_ref(),
            weapons,
            abilities,
            &defaults_path,
        )?;
        apply_char_assets(&mut assets, defaults_patch.assets.as_ref(), &defaults_path)?;

        // Layer 2: individual <slug>.toml
        apply_char_sim(&mut spec, file.sim.as_ref(), weapons, abilities, path)?;
        apply_char_assets(&mut assets, file.assets.as_ref(), path)?;

        specs.push(spec);
        assets_by_slug.insert(slug, assets);
    }

    let default_slug = default_character_opt
        .or_else(|| specs.first().map(|s| s.slug.clone()))
        .unwrap_or_else(|| "soldier".to_string());

    let sim = CharacterRegistry::new(specs, &default_slug)?;
    let mut ordered_assets = Vec::with_capacity(sim.len());
    for spec in sim.specs() {
        let asset = assets_by_slug.remove(&spec.slug).unwrap_or_default();
        ordered_assets.push(asset);
    }

    Ok(CharacterContentBundle {
        sim,
        assets: ordered_assets,
    })
}

fn apply_char_sim(
    spec: &mut CharacterSpec,
    patch: Option<&CharacterSimPatch>,
    weapons: &WeaponRegistry,
    abilities: &AbilityRegistry,
    path: &Path,
) -> Result<(), ContentError> {
    let Some(p) = patch else {
        return Ok(());
    };
    if let Some(v) = p.max_health {
        spec.max_health = v;
    }
    if let Some(v) = p.move_speed_scale {
        spec.move_speed_scale = v;
    }
    if let Some(v) = p.capsule_scale {
        spec.capsule_scale = v;
    }
    if let Some(ability_slug) = &p.ability {
        let Some(id) = abilities.id_by_slug(ability_slug) else {
            return Err(ContentError::Validation {
                path: path.to_path_buf(),
                message: format!("unknown ability slug '{ability_slug}'"),
            });
        };
        spec.ability = id;
    }
    if let Some(loadout_slugs) = &p.loadout {
        let mut ids = Vec::with_capacity(loadout_slugs.len());
        for wslug in loadout_slugs {
            let Some(wid) = weapons.id_by_slug(wslug) else {
                return Err(ContentError::Validation {
                    path: path.to_path_buf(),
                    message: format!("unknown weapon slug '{wslug}' in character loadout"),
                });
            };
            ids.push(wid);
        }
        spec.loadout = ids;
    }
    Ok(())
}

fn apply_char_assets(
    assets: &mut CharacterAssetConfig,
    patch: Option<&CharacterAssetsPatch>,
    path: &Path,
) -> Result<(), ContentError> {
    let Some(p) = patch else {
        return Ok(());
    };
    if let Some(rig) = &p.tp_rig {
        if let Some(v) = &rig.scene {
            require_non_empty(v, "assets.tp_rig.scene", path)?;
            assets.tp_rig.scene = v.clone();
        }
        if let Some(v) = &rig.chest_bone {
            require_non_empty(v, "assets.tp_rig.chest_bone", path)?;
            assets.tp_rig.chest_bone = v.clone();
        }
        if let Some(v) = &rig.weapon_socket_bone {
            require_non_empty(v, "assets.tp_rig.weapon_socket_bone", path)?;
            assets.tp_rig.weapon_socket_bone = v.clone();
        }
        if let Some(v) = &rig.team_armor_material_match {
            require_non_empty(v, "assets.tp_rig.team_armor_material_match", path)?;
            assets.tp_rig.team_armor_material_match = v.clone();
        }
        if let Some(v) = rig.team_armor_fallback_surface {
            if v < 0 {
                return Err(ContentError::Validation {
                    path: path.to_path_buf(),
                    message: "assets.tp_rig.team_armor_fallback_surface must be >= 0".to_string(),
                });
            }
            assets.tp_rig.team_armor_fallback_surface = v;
        }
    }
    if let Some(colors) = &p.team_colors {
        if let Some(rgb) = colors.alpha {
            validate_rgb(rgb, "assets.team_colors.alpha", path)?;
            assets.team_colors.alpha = rgb;
        }
        if let Some(rgb) = colors.bravo {
            validate_rgb(rgb, "assets.team_colors.bravo", path)?;
            assets.team_colors.bravo = rgb;
        }
    }
    Ok(())
}

fn require_non_empty(val: &str, field: &str, path: &Path) -> Result<(), ContentError> {
    if val.trim().is_empty() {
        return Err(ContentError::Validation {
            path: path.to_path_buf(),
            message: format!("{field} must not be empty"),
        });
    }
    Ok(())
}

fn validate_rgb(rgb: [f32; 3], field: &str, path: &Path) -> Result<(), ContentError> {
    if !rgb.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)) {
        return Err(ContentError::Validation {
            path: path.to_path_buf(),
            message: format!("{field} RGB components must be finite and in 0.0..=1.0"),
        });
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
