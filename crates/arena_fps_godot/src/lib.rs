mod conv;
mod game_world;
mod hud_controller;
mod jump_pad;
mod menu_shell;
mod network_manager;
mod player_controller;
mod settings_store;

use godot::prelude::*;

struct ArenaFpsExtension;

#[gdextension]
unsafe impl ExtensionLibrary for ArenaFpsExtension {}
