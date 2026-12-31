mod conv;
mod game_world;
mod hud_controller;
mod jump_pad;
mod menu_shell;
mod network_manager;
mod player_controller;
mod server_ops_runtime;
mod settings_store;
mod viewmodel_rig;

use godot::prelude::*;

struct ArenaFpsExtension;

#[gdextension]
unsafe impl ExtensionLibrary for ArenaFpsExtension {}
