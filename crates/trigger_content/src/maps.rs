use std::path::Path;

use serde::Deserialize;
use trigger_core::{DEFAULT_MAP_ID, MapRegistry, MapSpec, ModeRegistry, Vec3};

use crate::{ContentError, list_toml_files, read_toml, resolve_file_slug};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MapsDefaultsFile {
    default_map: Option<String>,
    defaults: Option<MapLayerPatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MapFile {
    id: Option<String>,
    display_name: Option<String>,
    tagline: Option<String>,
    scene_path: Option<String>,
    supported_modes: Option<Vec<String>>,
    control_point: Option<ControlPointPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MapLayerPatch {
    supported_modes: Option<Vec<String>>,
    control_point: Option<ControlPointPatch>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlPointPatch {
    center: Option<[f32; 3]>,
    radius: Option<f32>,
    height: Option<f32>,
}

pub fn load_maps_from_dir(dir: &Path, modes: &ModeRegistry) -> Result<MapRegistry, ContentError> {
    let defaults_path = dir.join("_defaults.toml");
    let (default_map_opt, defaults_patch) = if defaults_path.exists() {
        let parsed: MapsDefaultsFile = read_toml(&defaults_path)?;
        (parsed.default_map, parsed.defaults.unwrap_or_default())
    } else {
        (None, MapLayerPatch::default())
    };

    let toml_files = list_toml_files(dir)?;

    let mut specs = Vec::with_capacity(toml_files.len());
    for path in &toml_files {
        let file: MapFile = read_toml(path)?;
        let id = resolve_file_slug(path, file.id)?;

        let mut spec = MapSpec {
            id: id.clone(),
            display_name: file.display_name.unwrap_or_else(|| id.clone()),
            tagline: file.tagline.unwrap_or_default(),
            scene_path: file.scene_path.unwrap_or_default(),
            supported_modes: modes.modes().iter().map(|m| m.mode_id).collect(),
            control_point_center: Vec3::ZERO,
            control_point_radius: 4.5,
            control_point_height: 3.2,
        };

        // Layer 1: _defaults.toml
        if let Some(mode_tokens) = &defaults_patch.supported_modes {
            spec.supported_modes = resolve_modes(mode_tokens, modes, &defaults_path)?;
        }
        apply_cp_patch(&mut spec, defaults_patch.control_point.as_ref());

        // Layer 2: individual <slug>.toml
        if let Some(mode_tokens) = &file.supported_modes {
            spec.supported_modes = resolve_modes(mode_tokens, modes, path)?;
        }
        apply_cp_patch(&mut spec, file.control_point.as_ref());

        specs.push(spec);
    }

    let default_map = default_map_opt
        .or_else(|| specs.first().map(|s| s.id.clone()))
        .unwrap_or_else(|| DEFAULT_MAP_ID.to_string());

    Ok(MapRegistry::new(specs, &default_map)?)
}

fn resolve_modes(
    tokens: &[String],
    modes: &ModeRegistry,
    path: &Path,
) -> Result<Vec<u8>, ContentError> {
    let mut ids = Vec::with_capacity(tokens.len());
    for raw in tokens {
        let Some(id) = modes.parse_mode_id(raw) else {
            return Err(ContentError::Validation {
                path: path.to_path_buf(),
                message: format!("unknown mode '{raw}' in map supported_modes"),
            });
        };
        ids.push(id);
    }
    Ok(ids)
}

fn apply_cp_patch(spec: &mut MapSpec, patch: Option<&ControlPointPatch>) {
    let Some(p) = patch else {
        return;
    };
    if let Some([x, y, z]) = p.center {
        spec.control_point_center = Vec3::new(x, y, z);
    }
    if let Some(v) = p.radius {
        spec.control_point_radius = v;
    }
    if let Some(v) = p.height {
        spec.control_point_height = v;
    }
}
