use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use godot::classes::{Engine, INode, Node, Os, ProjectSettings};
use godot::prelude::*;
use trigger_content::{ContentError, GameContentBundle, load_game_content_with_overrides};
use trigger_core::{
    MovementConfig, parse_config_dir_cli_arg, parse_movement_cli_args, parse_weapons_dir_cli_arg,
};

const DEFAULT_CONFIG_DIR: &str = "res://config";

/// Authoritative runtime owner of [`GameContentBundle`], loaded once at startup as the
/// first child of `Main` before `NetworkManager`, `GameWorld`, and `HudController` initialize.
#[derive(GodotClass)]
#[class(base = Node)]
pub struct ContentStore {
    bundle: Arc<GameContentBundle>,
    base: Base<Node>,
}

#[godot_api]
impl INode for ContentStore {
    fn init(base: Base<Node>) -> Self {
        Self {
            bundle: Arc::new(GameContentBundle::builtin_default()),
            base,
        }
    }

    fn ready(&mut self) {
        let os = Os::singleton();
        let (engine_args, user_args) = (os.get_cmdline_args(), os.get_cmdline_user_args());
        let all_args: Vec<String> = engine_args
            .as_slice()
            .iter()
            .chain(user_args.as_slice())
            .map(ToString::to_string)
            .collect();

        let explicit_config_dir = parse_config_dir_cli_arg(&all_args);
        let raw_config_dir = explicit_config_dir
            .clone()
            .unwrap_or_else(|| DEFAULT_CONFIG_DIR.to_string());

        let resolved_config_dir = resolve_godot_path(&raw_config_dir);
        let weapons_override = parse_weapons_dir_cli_arg(&all_args).map(|p| resolve_godot_path(&p));
        let (movement_cli, movement_warnings) = parse_movement_cli_args(&all_args);
        for warning in movement_warnings {
            godot_warn!("{warning}");
        }
        let movement_cfg_override = movement_cli
            .config_path
            .as_deref()
            .map(resolve_godot_path);

        let has_explicit_override = explicit_config_dir.is_some()
            || weapons_override.is_some()
            || movement_cfg_override.is_some();

        match load_game_content_with_overrides(
            &resolved_config_dir,
            weapons_override.as_deref(),
            movement_cfg_override.as_deref(),
            movement_cli.preset,
        ) {
            Ok(loaded) => {
                godot_print!(
                    "[ContentStore] Loaded config from '{}' (hash 0x{:016x}, {} Hz, weapons={}, abilities={}, characters={}, maps={}, modes={}).",
                    resolved_config_dir.display(),
                    loaded.sim.content_hash(),
                    loaded.sim.sim.tick_rate,
                    loaded.sim.weapons.len(),
                    loaded.sim.abilities.len(),
                    loaded.sim.characters.len(),
                    loaded.sim.maps.len(),
                    loaded.sim.modes.len(),
                );
                self.bundle = Arc::new(loaded);
            }
            Err(ContentError::Io { source, .. })
                if source.kind() == io::ErrorKind::NotFound && !has_explicit_override =>
            {
                let mut fallback = GameContentBundle::builtin_default();
                if let Some(preset) = movement_cli.preset {
                    fallback.movement = MovementConfig::from_preset(preset);
                }
                godot_print!(
                    "[ContentStore] Default config dir '{}' not found; using built-in defaults (hash 0x{:016x}).",
                    resolved_config_dir.display(),
                    fallback.sim.content_hash(),
                );
                self.bundle = Arc::new(fallback);
            }
            Err(err) => {
                let mut fallback = GameContentBundle::builtin_default();
                if let Some(preset) = movement_cli.preset {
                    fallback.movement = MovementConfig::from_preset(preset);
                }
                godot_error!(
                    "[ContentStore] Failed to load config from '{}': {err}. Falling back to built-in defaults.",
                    resolved_config_dir.display()
                );
                self.bundle = Arc::new(fallback);
            }
        }

        // Keep Godot's fixed physics tick loop locked to `sim.tick_rate`.
        Engine::singleton().set_physics_ticks_per_second(self.bundle.sim.sim.tick_rate as i32);
    }
}

impl ContentStore {
    pub fn bundle(&self) -> Arc<GameContentBundle> {
        Arc::clone(&self.bundle)
    }
}

/// Resolves the shared [`GameContentBundle`] from the sibling `../ContentStore` node,
/// falling back to [`GameContentBundle::builtin_default`] if absent in standalone test scenes.
pub fn content_from_sibling(node: &Node) -> Arc<GameContentBundle> {
    if let Some(store) = node.try_get_node_as::<ContentStore>("../ContentStore") {
        return store.bind().bundle();
    }
    Arc::new(GameContentBundle::builtin_default())
}

fn resolve_godot_path(raw: &str) -> PathBuf {
    if raw.starts_with("res://") || raw.starts_with("user://") {
        PathBuf::from(ProjectSettings::singleton().globalize_path(raw).to_string())
    } else {
        PathBuf::from(raw)
    }
}
