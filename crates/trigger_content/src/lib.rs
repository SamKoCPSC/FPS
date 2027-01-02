mod abilities;
mod characters;
mod error;
mod maps;
mod modes;
mod movement;
mod sim;
mod weapons;

use std::path::Path;

use trigger_core::{
    AbilityId, CharacterId, MovementConfig, MovementPreset, SimContentRegistry, WeaponId,
};

pub use abilities::{AbilityAssetConfig, AbilityContentBundle, load_abilities_from_dir};
pub use characters::{
    CharacterAssetConfig, CharacterContentBundle, TeamColorsAssetConfig, TpRigAssetConfig,
    load_characters_from_dir,
};
pub use error::ContentError;
pub use maps::load_maps_from_dir;
pub use modes::load_modes_from_dir;
pub use movement::{load_movement_from_file, load_movement_from_str, movement_to_toml_string};
pub use sim::{load_sim_from_file, load_sim_from_str};
pub use weapons::{
    ClayMaterialConfig, SynthAudioFallback, TpAttachAssetConfig, ViewmodelAssetConfig,
    WeaponAssetConfig, WeaponAudioAssetConfig, WeaponContentBundle, load_weapons_from_dir,
};

/// Complete game content bundle loaded once at startup from `config/` (or built-in defaults):
/// cross-validated simulation registries (`sim`) plus Godot presentation asset metadata for
/// weapons, abilities, and characters, plus `movement` configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct GameContentBundle {
    pub sim: SimContentRegistry,
    pub movement: MovementConfig,
    pub weapon_assets: Vec<WeaponAssetConfig>,
    pub ability_assets: Vec<AbilityAssetConfig>,
    pub character_assets: Vec<CharacterAssetConfig>,
}

impl GameContentBundle {
    pub fn builtin_default() -> Self {
        let weapons = WeaponContentBundle::builtin_default();
        let abilities = AbilityContentBundle::builtin_default();
        let characters = CharacterContentBundle::builtin_default();
        Self {
            sim: SimContentRegistry::builtin_default(),
            movement: MovementConfig::sandbox(),
            weapon_assets: weapons.assets,
            ability_assets: abilities.assets,
            character_assets: characters.assets,
        }
    }

    #[inline]
    pub fn weapon_assets_for(&self, id: WeaponId) -> Option<&WeaponAssetConfig> {
        self.weapon_assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn weapon_assets_or_default(&self, id: WeaponId) -> &WeaponAssetConfig {
        self.weapon_assets_for(id)
            .unwrap_or(&self.weapon_assets[0])
    }

    #[inline]
    pub fn ability_assets_for(&self, id: AbilityId) -> Option<&AbilityAssetConfig> {
        self.ability_assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn ability_assets_or_default(&self, id: AbilityId) -> &AbilityAssetConfig {
        self.ability_assets_for(id)
            .unwrap_or(&self.ability_assets[0])
    }

    #[inline]
    pub fn character_assets_for(&self, id: CharacterId) -> Option<&CharacterAssetConfig> {
        self.character_assets.get(usize::from(id.as_u8()))
    }

    #[inline]
    pub fn character_assets_or_default(&self, id: CharacterId) -> &CharacterAssetConfig {
        self.character_assets_for(id)
            .or_else(|| self.character_assets_for(self.sim.characters.default_character_id()))
            .unwrap_or(&self.character_assets[0])
    }
}

pub fn load_game_content_from_dir(config_dir: &Path) -> Result<GameContentBundle, ContentError> {
    load_game_content_with_overrides(config_dir, None, None, None)
}

pub fn load_game_content_with_overrides(
    config_dir: &Path,
    weapons_dir_override: Option<&Path>,
    movement_cfg_override: Option<&Path>,
    movement_preset_override: Option<MovementPreset>,
) -> Result<GameContentBundle, ContentError> {
    let sim_cfg = load_sim_from_file(&config_dir.join("sim.toml"))?;

    let movement = if let Some(preset) = movement_preset_override {
        MovementConfig::from_preset(preset)
    } else {
        let movement_path = movement_cfg_override
            .map(Path::to_path_buf)
            .unwrap_or_else(|| config_dir.join("movement.toml"));
        load_movement_from_file(&movement_path)?
    };

    let weapons_dir = weapons_dir_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| config_dir.join("weapons"));
    let weapons = load_weapons_from_dir(&weapons_dir)?;
    let abilities = load_abilities_from_dir(&config_dir.join("abilities"))?;
    let characters = load_characters_from_dir(
        &config_dir.join("characters"),
        &sim_cfg,
        &weapons.sim,
        &abilities.sim,
    )?;
    let modes = load_modes_from_dir(&config_dir.join("modes"))?;
    let maps = load_maps_from_dir(&config_dir.join("maps"), &modes)?;

    let sim = SimContentRegistry::new(
        sim_cfg,
        weapons.sim,
        abilities.sim,
        characters.sim,
        maps,
        modes,
    )?;

    Ok(GameContentBundle {
        sim,
        movement,
        weapon_assets: weapons.assets,
        ability_assets: abilities.assets,
        character_assets: characters.assets,
    })
}

pub(crate) fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ContentError> {
    let raw = std::fs::read_to_string(path).map_err(|source| ContentError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&raw).map_err(|err| ContentError::TomlParse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

pub(crate) fn list_toml_files(dir: &Path) -> Result<Vec<std::path::PathBuf>, ContentError> {
    let entries = std::fs::read_dir(dir).map_err(|source| ContentError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut toml_files = Vec::new();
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
    Ok(toml_files)
}

pub(crate) fn resolve_file_slug(
    path: &Path,
    declared_id: Option<String>,
) -> Result<String, ContentError> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    match declared_id {
        Some(declared) if declared != stem => Err(ContentError::SlugFilenameMismatch {
            path: path.to_path_buf(),
            expected_slug: stem,
            declared_id: declared,
        }),
        Some(declared) => Ok(declared),
        None => Ok(stem),
    }
}

pub(crate) fn require_non_empty(val: &str, field: &str, path: &Path) -> Result<(), ContentError> {
    if val.trim().is_empty() {
        return Err(ContentError::Validation {
            path: path.to_path_buf(),
            message: format!("{field} must not be empty"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use trigger_core::{
        FireMode, MovementConfig, MovementPreset, RecoilModel, SpreadModel, WeaponId,
    };

    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "trigger_content_test_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn movement_toml_checked_in_presets_overrides_roundtrip_and_strict_keys() {
        // 1. Checked-in config/movement.toml loads cleanly and matches MovementConfig::sandbox()
        let repo_file = repo_root().join("config/movement.toml");
        let parsed_repo = load_movement_from_file(&repo_file)
            .expect("checked-in config/movement.toml must load cleanly");
        assert_eq!(parsed_repo, MovementConfig::sandbox());

        // 2. Preset + explicit key overrides
        let custom_toml = r#"
[profile]
preset = "tactical"

[features]
allow_slide = true
max_air_jumps = 2

[wall]
max_wall_jumps = 3

[lean]
max_offset_m = 0.40
"#;
        let custom = load_movement_from_str(custom_toml).expect("valid custom movement toml");
        assert_eq!(custom.preset, MovementPreset::Tactical);
        assert!(custom.features.allow_lean);
        assert!(custom.features.allow_prone);
        assert!(custom.features.allow_supine);
        assert!(!custom.features.allow_wall_run);
        assert!(!custom.features.allow_dive);
        assert!(custom.features.allow_slide);
        assert_eq!(custom.features.max_air_jumps, 2);
        assert_eq!(custom.max_wall_jumps, 3);
        assert!((custom.lean_max_offset_m - 0.40).abs() < 1e-4);

        // 3. Round-trip movement_to_toml_string -> load_movement_from_str
        let round_text = movement_to_toml_string(&custom);
        let round_cfg = load_movement_from_str(&round_text).expect("round-trip movement toml");
        assert_eq!(round_cfg.preset, custom.preset);
        assert_eq!(round_cfg.features, custom.features);
        assert!((round_cfg.lean_max_offset_m - 0.40).abs() < 1e-3);

        // 4. Unknown keys and invalid presets fail strictly (no silent fallback)
        let typo_toml = "[lean]\nmax_offst_m = 0.40\n";
        assert!(matches!(
            load_movement_from_str(typo_toml),
            Err(ContentError::TomlParse { .. })
        ));
        let bad_preset = "[profile]\npreset = \"hyper_mega\"\n";
        assert!(matches!(
            load_movement_from_str(bad_preset),
            Err(ContentError::Validation { .. })
        ));
    }

    #[test]
    fn weapons_toml_checked_in_matches_builtin_default_and_supports_custom_fourth_weapon() {
        // 1. Checked-in config/weapons matches WeaponContentBundle::builtin_default()
        let repo_weapons_dir = repo_root().join("config/weapons");
        let loaded = load_weapons_from_dir(&repo_weapons_dir)
            .expect("checked-in config/weapons must load cleanly");
        let builtin = WeaponContentBundle::builtin_default();
        assert_eq!(loaded.sim, builtin.sim);
        assert_eq!(loaded.sim.content_hash(), builtin.sim.content_hash());
        assert_eq!(loaded.assets, builtin.assets);

        // 2. Adding a 4th custom weapon (`smg.toml`) via 1-hop archetype + default_loadout works with zero Rust edits
        let tmp = temp_dir("fourth_weapon");
        fs::create_dir_all(tmp.join("archetypes")).unwrap();
        for entry in fs::read_dir(&repo_weapons_dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_file() {
                fs::copy(&path, tmp.join(entry.file_name())).unwrap();
            }
        }
        for entry in fs::read_dir(repo_weapons_dir.join("archetypes")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(
                entry.path(),
                tmp.join("archetypes").join(entry.file_name()),
            )
            .unwrap();
        }
        fs::write(
            tmp.join("smg.toml"),
            r#"
id = "smg"
name = "Compact SMG"
extends = "archetypes/firearm"

[sim.fire]
mode = "full_auto"
rpm = 900

[sim.ballistics]
damage_per_bullet = 21

[sim.reload]
mag_size = 32
starting_reserve = 128

[assets.viewmodel]
scene = "res://assets/weapons/smg/smg.glb"
fp_arms_scene = "res://assets/characters/fp_arms/fp_arms_rifle.glb"
hip_offset = [-0.01, 0.01, -0.03]
muzzle_flash_scale = 0.85

[assets.audio]
shot_cue = "shot_smg"
fallback_synth = "rifle"
"#,
        )
        .unwrap();

        let with_smg = load_weapons_from_dir(&tmp).expect("4-weapon bundle should load");
        assert_eq!(with_smg.sim.len(), 4);
        let smg_id = with_smg.sim.id_by_slug("smg").expect("smg id");
        assert_eq!(smg_id, WeaponId(3)); // sorted: assault_rifle(0), knife(1), pistol(2), smg(3)
        let smg_spec = with_smg.sim.spec(smg_id).unwrap();
        assert_eq!(smg_spec.name, "Compact SMG");
        assert_eq!(smg_spec.fire.mode, FireMode::FullAuto);
        assert_eq!(smg_spec.fire.rpm, 900);
        assert_eq!(smg_spec.ballistics.damage_per_bullet, 21);
        assert_eq!(smg_spec.reload.mag_size, 32);
        // Inherited from firearm archetype
        assert!((smg_spec.handling.ads_fov_scale - 0.72).abs() < 1e-4);
        // Real PBR fork weapon omits clay_material -> None
        let smg_assets = with_smg.assets_for(smg_id).unwrap();
        assert!(smg_assets.viewmodel.clay_material.is_none());
        assert_eq!(
            smg_assets.tp_attach.resolved_scene(&smg_assets.viewmodel),
            "res://assets/weapons/smg/smg.glb"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn weapons_toml_layering_enum_swaps_asset_hash_invariance_and_strict_errors() {
        let tmp = temp_dir("layering");
        fs::create_dir_all(tmp.join("archetypes")).unwrap();

        fs::write(
            tmp.join("_defaults.toml"),
            r#"
default_loadout = ["carbine"]

[defaults.sim.mobility]
move_speed_scale = 0.90

[defaults.sim.reload]
reload_speed_scale = 1.15

[defaults.assets.viewmodel]
fp_arms_scene = "res://assets/characters/fp_arms/fp_arms_rifle.glb"
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("archetypes/rifle.toml"),
            r#"
[sim.mobility]
sprint_speed_scale = 1.30

[sim.fire]
mode = "burst"
rpm = 800
burst_count = 3
burst_interval_ticks = 3
burst_cooldown_ticks = 14

[sim.recoil]
kind = "kick_and_spring"
pitch_kick_deg = 0.75
"#,
        )
        .unwrap();

        let carbine_path = tmp.join("carbine.toml");
        fs::write(
            &carbine_path,
            r#"
name = "Pattern Carbine"
extends = "archetypes/rifle"

[sim.spread]
kind = "fixed"
deg = 0.25

[sim.recoil]
kind = "pattern"
points = [[0.8, 0.2], [1.1, -0.3]]
reset_ticks = 18
centerspeed_deg_per_sec = 15.0

[assets.viewmodel]
scene = "res://assets/weapons/carbine/carbine.glb"

[assets.audio]
shot_cue = "shot_carbine"
fallback_synth = "rifle"
"#,
        )
        .unwrap();

        let bundle1 = load_weapons_from_dir(&tmp).expect("layered bundle should load");
        let id = bundle1.sim.id_by_slug("carbine").unwrap();
        let spec = bundle1.sim.spec(id).unwrap();
        // From _defaults.toml
        assert!((spec.mobility.move_speed_scale - 0.90).abs() < 1e-4);
        assert!((spec.reload.reload_speed_scale - 1.15).abs() < 1e-4);
        // From archetypes/rifle.toml
        assert!((spec.mobility.sprint_speed_scale - 1.30).abs() < 1e-4);
        assert_eq!(
            spec.fire.mode,
            FireMode::Burst {
                count: 3,
                burst_interval_ticks: 3,
                cooldown_ticks: 14,
            }
        );
        // Atomic enum swaps in carbine.toml
        assert_eq!(spec.spread, SpreadModel::Fixed { deg: 0.25 });
        assert!(matches!(
            &spec.recoil,
            RecoilModel::Pattern { points, reset_ticks: 18, .. } if points.len() == 2
        ));

        // Modifying ONLY [assets] preserves sim.content_hash() identically!
        fs::write(
            &carbine_path,
            r#"
name = "Pattern Carbine"
extends = "archetypes/rifle"

[sim.spread]
kind = "fixed"
deg = 0.25

[sim.recoil]
kind = "pattern"
points = [[0.8, 0.2], [1.1, -0.3]]
reset_ticks = 18
centerspeed_deg_per_sec = 15.0

[assets.viewmodel]
scene = "res://assets/weapons/carbine/carbine_gold_skin.glb"
hip_offset = [0.01, -0.02, 0.03]

[assets.audio]
shot_cue = "shot_carbine_silenced"
fallback_synth = "pistol"
"#,
        )
        .unwrap();
        let bundle2 = load_weapons_from_dir(&tmp).expect("asset-only change should load");
        assert_eq!(bundle1.sim.content_hash(), bundle2.sim.content_hash());
        assert_ne!(bundle1.assets, bundle2.assets);

        // Multi-hop archetype chaining is rejected
        fs::write(
            tmp.join("archetypes/rifle.toml"),
            "extends = \"archetypes/other\"\n",
        )
        .unwrap();
        assert!(matches!(
            load_weapons_from_dir(&tmp),
            Err(ContentError::ArchetypeChainingNotAllowed { .. })
        ));

        // Unknown TOML key fails loudly
        fs::write(
            tmp.join("archetypes/rifle.toml"),
            "[sim.recoil]\nkind = \"kick_and_spring\"\nbogus_recoil_key = 1.0\n",
        )
        .unwrap();
        assert!(matches!(
            load_weapons_from_dir(&tmp),
            Err(ContentError::TomlParse { .. })
        ));

        // Filename / declared id mismatch fails loudly
        fs::write(tmp.join("archetypes/rifle.toml"), "").unwrap();
        fs::write(
            &carbine_path,
            "id = \"wrong_name\"\n[assets.viewmodel]\nscene = \"res://x.glb\"\n",
        )
        .unwrap();
        assert!(matches!(
            load_weapons_from_dir(&tmp),
            Err(ContentError::SlugFilenameMismatch { .. })
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn weapons_toml_rejects_enum_conflicts_invalid_extends_and_bad_assets() {
        let tmp = temp_dir("validation");
        fs::create_dir_all(tmp.join("archetypes")).unwrap();
        let weapon_path = tmp.join("carbine.toml");
        let base_assets = "[assets.viewmodel]\nscene = \"res://w.glb\"\nfp_arms_scene = \"res://a.glb\"\n";

        let assert_validation = |body: &str, label: &str| {
            fs::write(&weapon_path, body).unwrap();
            let err = load_weapons_from_dir(&tmp)
                .expect_err(&format!("expected validation error for {label}"));
            assert!(
                matches!(err, ContentError::Validation { .. }),
                "expected Validation error for {label}, got {err:?}"
            );
        };

        // Cross-variant fire/spread/recoil field conflicts
        assert_validation(
            &format!("[sim.fire]\nmode = \"semi_auto\"\nburst_count = 3\n{base_assets}"),
            "burst_count on semi_auto",
        );
        assert_validation(
            &format!("[sim.spread]\nkind = \"bloom\"\ndeg = 0.5\n{base_assets}"),
            "deg on bloom spread",
        );
        assert_validation(
            &format!("[sim.spread]\nkind = \"fixed\"\nhip_base_deg = 1.0\n{base_assets}"),
            "hip_base_deg on fixed spread",
        );
        assert_validation(
            &format!("[sim.recoil]\nkind = \"none\"\npitch_kick_deg = 0.5\n{base_assets}"),
            "pitch_kick_deg on none recoil",
        );
        assert_validation(
            &format!(
                "[sim.recoil]\nkind = \"pattern\"\npoints = [[0.5, 0.1]]\npitch_kick_deg = 0.5\n{base_assets}"
            ),
            "kick field on pattern recoil",
        );

        // Asset validation: empty scenes, optional empty strings, out-of-range clay RGBA, unpaired accent
        assert_validation(
            "[assets.viewmodel]\nscene = \"   \"\nfp_arms_scene = \"res://a.glb\"\n",
            "empty viewmodel.scene",
        );
        assert_validation(
            &format!("{base_assets}[assets.tp_attach]\nscene = \"   \"\n"),
            "empty optional tp_attach.scene",
        );
        assert_validation(
            &format!("{base_assets}[assets.audio]\nshot_cue = \"\"\n"),
            "empty optional audio.shot_cue",
        );
        assert_validation(
            &format!(
                "{base_assets}[assets.viewmodel.clay_material]\nbase_color = [1.5, 0.5, 0.5, 1.0]\n"
            ),
            "out-of-range clay base_color",
        );
        assert_validation(
            &format!(
                "{base_assets}[assets.viewmodel.clay_material]\nbase_color = [0.5, 0.5, 0.5, 1.0]\naccent_mesh = \"Slide\"\n"
            ),
            "unpaired accent_mesh without accent_color",
        );
        assert_validation(
            &format!(
                "{base_assets}[assets.viewmodel.clay_material]\nbase_color = [0.5, 0.5, 0.5, 1.0]\naccent_mesh = \"  \"\naccent_color = [0.2, 0.2, 0.2, 1.0]\n"
            ),
            "whitespace-only clay accent_mesh",
        );

        // Invalid extends prefix / path traversal
        for bad_extends in ["../outside", "archetypes/../escape", "firearm"] {
            fs::write(
                &weapon_path,
                format!("extends = \"{bad_extends}\"\n{base_assets}"),
            )
            .unwrap();
            assert!(
                matches!(
                    load_weapons_from_dir(&tmp),
                    Err(ContentError::ArchetypeNotFound { .. })
                ),
                "expected ArchetypeNotFound for extends={bad_extends}"
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).expect("create dst dir");
        for entry in fs::read_dir(src).expect("read src dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            let target = dst.join(entry.file_name());
            if path.is_dir() {
                copy_dir_recursive(&path, &target);
            } else {
                fs::copy(&path, &target).expect("copy file");
            }
        }
    }

    #[test]
    fn option_a_unit4_full_config_hierarchy_parity_extensibility_and_strict_errors() {
        // 1. Checked-in config/ matches GameContentBundle::builtin_default() identically (exact content_hash)
        let repo_cfg = repo_root().join("config");
        let loaded = load_game_content_from_dir(&repo_cfg)
            .expect("checked-in config/ must load cleanly");
        let builtin = GameContentBundle::builtin_default();
        assert_eq!(loaded.sim, builtin.sim);
        assert_eq!(loaded.sim.content_hash(), builtin.sim.content_hash());
        assert_eq!(loaded.movement, builtin.movement);
        assert_eq!(loaded.weapon_assets, builtin.weapon_assets);
        assert_eq!(loaded.ability_assets, builtin.ability_assets);
        assert_eq!(loaded.character_assets, builtin.character_assets);

        // 2. Adding a custom SpeedBoost ability, 2nd character, 4th mode, and 3rd map works with zero Rust edits
        let tmp = temp_dir("option_a_full");
        copy_dir_recursive(&repo_cfg, &tmp);

        fs::write(
            tmp.join("abilities/stim_pack.toml"),
            r#"
id = "stim_pack"
name = "Stim Pack"
short_name = "STIM"

[sim]
cooldown_sec = 7.0
cast_sec = 0.0
active_sec = 2.5
max_charges = 1
usable_in_air = true

[sim.effect]
kind = "speed_boost"
speed_multiplier = 1.4

[assets]
audio_cue = "ability_stim"
anim_clip = "Sprint"
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("characters/scout.toml"),
            r#"
id = "scout"
name = "Scout"

[sim]
max_health = 85
move_speed_scale = 1.12
capsule_scale = 0.94
ability = "stim_pack"
loadout = ["pistol", "knife"]

[assets.tp_rig]
scene = "res://assets/characters/tp_mannequin/tp_mannequin.glb"
chest_bone = "Chest"
weapon_socket_bone = "WeaponSocket_R"
team_armor_material_match = "Team_Armor"
team_armor_fallback_surface = 1

[assets.team_colors]
alpha = [0.10, 0.70, 0.95]
bravo = [0.95, 0.30, 0.20]
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("modes/instagib_tdm.toml"),
            r#"
id = "instagib_tdm"
name = "Instagib TDM"
tagline = "Team deathmatch with friendly fire and headshot bonus."
aliases = ["instagib"]
playable = true
ruleset = "tdm"

[rules]
friendly_fire = true
kill_points = 2
headshot_bonus_points = 1

[defaults]
score_limit = 15
match_duration_sec = 180
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("maps/arena_foundry.toml"),
            r#"
id = "arena_foundry"
display_name = "Foundry"
tagline = "Vertical steelworks arena."
scene_path = "res://scenes/arena_foundry.tscn"
supported_modes = ["ffa", "tdm", "instagib_tdm"]

[control_point]
center = [0.0, 2.0, 0.0]
radius = 4.0
height = 3.0
"#,
        )
        .unwrap();

        let extended = load_game_content_from_dir(&tmp).expect("extended config/ must load");
        assert_eq!(extended.sim.abilities.len(), 2);
        let stim_id = extended.sim.abilities.id_by_slug("stim_pack").unwrap();
        assert_eq!(
            extended.ability_assets_for(stim_id).unwrap().audio_cue.as_deref(),
            Some("ability_stim")
        );
        assert_eq!(extended.sim.characters.len(), 2);
        let scout_id = extended.sim.characters.id_by_slug("scout").unwrap();
        assert_eq!(extended.sim.characters.spec(scout_id).unwrap().max_health, 85);
        assert_eq!(extended.sim.modes.len(), 4);
        assert_eq!(extended.sim.modes.parse_mode_id("instagib"), Some(3));
        assert_eq!(extended.sim.maps.len(), 3);
        assert!(extended.sim.maps.find("arena_foundry").is_some());
        assert_ne!(extended.sim.content_hash(), builtin.sim.content_hash());

        // 3. Presentation-only edits across ALL domains preserve sim.content_hash()
        let base_extended_hash = extended.sim.content_hash();
        fs::write(
            tmp.join("abilities/stim_pack.toml"),
            r#"
id = "stim_pack"
name = "Stim Pack Mk2"
short_name = "STM2"

[sim]
cooldown_sec = 7.0
cast_sec = 0.0
active_sec = 2.5
max_charges = 1
usable_in_air = true

[sim.effect]
kind = "speed_boost"
speed_multiplier = 1.4

[assets]
audio_cue = "ability_stim_v2"
anim_clip = "Run"
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("characters/scout.toml"),
            r#"
id = "scout"
name = "Recon Scout"

[sim]
max_health = 85
move_speed_scale = 1.12
capsule_scale = 0.94
ability = "stim_pack"
loadout = ["pistol", "knife"]

[assets.tp_rig]
scene = "res://assets/characters/tp_mannequin/tp_mannequin_alt.glb"
chest_bone = "Spine2"
weapon_socket_bone = "Hand_R"
team_armor_material_match = "Armor"
team_armor_fallback_surface = 0

[assets.team_colors]
alpha = [0.20, 0.80, 1.00]
bravo = [1.00, 0.20, 0.10]
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("maps/arena_foundry.toml"),
            r#"
id = "arena_foundry"
display_name = "Foundry Night"
tagline = "Moonlit steelworks."
scene_path = "res://scenes/arena_foundry_night.tscn"
supported_modes = ["ffa", "tdm", "instagib_tdm"]

[control_point]
center = [0.0, 2.0, 0.0]
radius = 4.0
height = 3.0
"#,
        )
        .unwrap();
        let reskinned = load_game_content_from_dir(&tmp).expect("reskinned config/ must load");
        assert_eq!(reskinned.sim.content_hash(), base_extended_hash);

        // 4. Strict error checks: unknown keys, cross-variant ability effect conflict, empty asset string, broken cross-reference
        assert!(matches!(
            load_sim_from_str("[physics]\ngravty = 20.0\n"),
            Err(ContentError::TomlParse { .. })
        ));

        let bad_dir = temp_dir("option_a_errors");
        copy_dir_recursive(&repo_cfg, &bad_dir);
        fs::write(
            bad_dir.join("abilities/tactical_dash.toml"),
            "[sim.effect]\nkind = \"speed_boost\"\nhorizontal_speed = 15.0\n",
        )
        .unwrap();
        assert!(matches!(
            load_game_content_from_dir(&bad_dir),
            Err(ContentError::Validation { .. })
        ));

        // Restore ability, break character ability reference
        fs::copy(
            repo_cfg.join("abilities/tactical_dash.toml"),
            bad_dir.join("abilities/tactical_dash.toml"),
        )
        .unwrap();
        fs::write(
            bad_dir.join("characters/soldier.toml"),
            "[sim]\nability = \"nonexistent_ability\"\n",
        )
        .unwrap();
        assert!(matches!(
            load_game_content_from_dir(&bad_dir),
            Err(ContentError::Validation { .. })
        ));

        // Empty asset string rejected
        fs::write(
            bad_dir.join("characters/soldier.toml"),
            "[assets.tp_rig]\nscene = \"   \"\n",
        )
        .unwrap();
        assert!(matches!(
            load_game_content_from_dir(&bad_dir),
            Err(ContentError::Validation { .. })
        ));

        // Unknown mode on map rejected
        fs::copy(
            repo_cfg.join("characters/soldier.toml"),
            bad_dir.join("characters/soldier.toml"),
        )
        .unwrap();
        fs::write(
            bad_dir.join("maps/arena_bridge.toml"),
            "scene_path = \"res://scenes/arena.tscn\"\nsupported_modes = [\"ctf_unknown\"]\n",
        )
        .unwrap();
        assert!(matches!(
            load_game_content_from_dir(&bad_dir),
            Err(ContentError::Validation { .. })
        ));

        // 5. character_assets_or_default falls back to default_character_id() (even when non-zero),
        //    and sim.toml [player].max_health flows into characters that omit max_health.
        let fallback_dir = temp_dir("option_a_char_fallback");
        copy_dir_recursive(&repo_cfg, &fallback_dir);
        fs::write(
            fallback_dir.join("sim.toml"),
            fs::read_to_string(repo_cfg.join("sim.toml"))
                .unwrap()
                .replace("max_health = 100", "max_health = 135"),
        )
        .unwrap();
        fs::write(
            fallback_dir.join("characters/alpha_scout.toml"),
            r#"
id = "alpha_scout"
name = "Alpha Scout"

[sim]
max_health = 80
move_speed_scale = 1.15

[assets.tp_rig]
scene = "res://assets/characters/alpha_scout.glb"
"#,
        )
        .unwrap();
        let fb_bundle =
            load_game_content_from_dir(&fallback_dir).expect("fallback test bundle must load");
        // Alphabetically: alpha_scout = CharacterId(0), soldier = CharacterId(1) (default)
        assert_eq!(
            fb_bundle.sim.characters.default_character_id(),
            trigger_core::CharacterId(1)
        );
        assert_eq!(
            fb_bundle.sim.characters.default_character().max_health,
            135,
            "soldier without explicit max_health must inherit sim.toml [player].max_health"
        );
        assert_eq!(
            fb_bundle
                .sim
                .characters
                .spec_or_default(trigger_core::CharacterId(0))
                .max_health,
            80,
            "explicit per-character max_health must override sim.toml"
        );
        let fallback_assets = fb_bundle.character_assets_or_default(trigger_core::CharacterId(99));
        let default_assets = fb_bundle
            .character_assets_for(fb_bundle.sim.characters.default_character_id())
            .unwrap();
        assert_eq!(fallback_assets, default_assets);
        assert_eq!(
            fallback_assets.tp_rig.scene,
            "res://assets/characters/tp_mannequin/tp_mannequin.glb"
        );

        let _ = fs::remove_dir_all(&fallback_dir);
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&bad_dir);
    }
}
