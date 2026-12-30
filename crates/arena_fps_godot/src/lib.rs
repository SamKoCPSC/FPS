mod conv;
mod game_world;
mod hud_controller;
mod jump_pad;
mod network_manager;
mod player_controller;

use godot::prelude::*;

struct ArenaFpsExtension;

#[gdextension]
unsafe impl ExtensionLibrary for ArenaFpsExtension {}
