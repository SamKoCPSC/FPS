use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trigger_core::{ModeRegistry, ModeSpec, RulesetKind};

use crate::ContentError;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModesDefaultsFile {
    default_mode: Option<String>,
    mode_order: Option<Vec<String>>,
    defaults: Option<ModeLayerPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeFile {
    id: Option<String>,
    name: Option<String>,
    tagline: Option<String>,
    aliases: Option<Vec<String>>,
    playable: Option<bool>,
    ruleset: Option<String>,
    rules: Option<ModeRulesPatch>,
    defaults: Option<ModeMatchDefaultsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeLayerPatch {
    playable: Option<bool>,
    rules: Option<ModeRulesPatch>,
    defaults: Option<ModeMatchDefaultsPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeRulesPatch {
    friendly_fire: Option<bool>,
    kill_points: Option<i32>,
    headshot_bonus_points: Option<i32>,
    control_point_capture_sec: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeMatchDefaultsPatch {
    score_limit: Option<i32>,
    match_duration_sec: Option<u16>,
    warmup_duration_sec: Option<u16>,
    countdown_duration_sec: Option<u16>,
    post_match_duration_sec: Option<u16>,
    min_players: Option<u8>,
}

pub fn load_modes_from_dir(dir: &Path) -> Result<ModeRegistry, ContentError> {
    let defaults_path = dir.join("_defaults.toml");
    let (default_mode_opt, mode_order, defaults_patch) = if defaults_path.exists() {
        let parsed: ModesDefaultsFile = read_toml(&defaults_path)?;
        (
            parsed.default_mode,
            parsed.mode_order.unwrap_or_default(),
            parsed.defaults.unwrap_or_default(),
        )
    } else {
        (None, Vec::new(), ModeLayerPatch::default())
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
    for path in &toml_files {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let file: ModeFile = read_toml(path)?;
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

        let ruleset = match file.ruleset.as_deref() {
            Some("ffa") => RulesetKind::Ffa,
            Some("tdm") => RulesetKind::Tdm,
            Some("control_point") => RulesetKind::ControlPoint,
            Some(other) => {
                return Err(ContentError::Validation {
                    path: path.clone(),
                    message: format!(
                        "unknown ruleset '{other}' (expected 'ffa', 'tdm', or 'control_point')"
                    ),
                });
            }
            None => RulesetKind::Ffa,
        };

        let mut spec = match ruleset {
            RulesetKind::Ffa => ModeSpec::ffa(),
            RulesetKind::Tdm => ModeSpec::tdm(),
            RulesetKind::ControlPoint => ModeSpec::control(),
        };
        spec.slug = slug.clone();
        spec.name = file.name.unwrap_or_else(|| slug.clone());
        spec.tagline = file.tagline.unwrap_or_default();
        spec.aliases = file.aliases.unwrap_or_default();
        spec.ruleset = ruleset;

        // Layer 1: _defaults.toml
        if let Some(playable) = defaults_patch.playable {
            spec.playable = playable;
        }
        apply_rules_patch(&mut spec, defaults_patch.rules.as_ref());
        apply_match_defaults_patch(&mut spec, defaults_patch.defaults.as_ref());

        // Layer 2: individual <slug>.toml
        if let Some(playable) = file.playable {
            spec.playable = playable;
        }
        apply_rules_patch(&mut spec, file.rules.as_ref());
        apply_match_defaults_patch(&mut spec, file.defaults.as_ref());

        specs.push(spec);
    }

    let default_slug = default_mode_opt
        .or_else(|| mode_order.first().cloned())
        .or_else(|| specs.first().map(|s| s.slug.clone()))
        .unwrap_or_else(|| "ffa".to_string());

    Ok(ModeRegistry::new(specs, &default_slug, &mode_order)?)
}

fn apply_rules_patch(spec: &mut ModeSpec, patch: Option<&ModeRulesPatch>) {
    let Some(p) = patch else {
        return;
    };
    if let Some(v) = p.friendly_fire {
        spec.friendly_fire = v;
    }
    if let Some(v) = p.kill_points {
        spec.kill_points = v;
    }
    if let Some(v) = p.headshot_bonus_points {
        spec.headshot_bonus_points = v;
    }
    if let Some(v) = p.control_point_capture_sec {
        spec.control_point_capture_sec = v;
    }
}

fn apply_match_defaults_patch(spec: &mut ModeSpec, patch: Option<&ModeMatchDefaultsPatch>) {
    let Some(p) = patch else {
        return;
    };
    if let Some(v) = p.score_limit {
        spec.default_config.score_limit = v;
    }
    if let Some(v) = p.match_duration_sec {
        spec.default_config.match_duration_sec = v;
    }
    if let Some(v) = p.warmup_duration_sec {
        spec.default_config.warmup_duration_sec = v;
    }
    if let Some(v) = p.countdown_duration_sec {
        spec.default_config.countdown_duration_sec = v;
    }
    if let Some(v) = p.post_match_duration_sec {
        spec.default_config.post_match_duration_sec = v;
    }
    if let Some(v) = p.min_players {
        spec.default_config.min_players = v;
    }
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
