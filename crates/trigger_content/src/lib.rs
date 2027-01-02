mod error;
mod movement;
mod weapons;

pub use error::ContentError;
pub use movement::{load_movement_from_file, load_movement_from_str, movement_to_toml_string};
pub use weapons::{
    ClayMaterialConfig, SynthAudioFallback, TpAttachAssetConfig, ViewmodelAssetConfig,
    WeaponAssetConfig, WeaponAudioAssetConfig, WeaponContentBundle, load_weapons_from_dir,
};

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
}
