mod audio_router;
mod content_store;
mod conv;
mod fp_anim_driver;
mod game_world;
mod hud_controller;
mod jump_pad;
mod menu_shell;
mod network_manager;
mod player_controller;
mod server_ops_runtime;
mod settings_store;
mod tp_anim_driver;
mod viewmodel_rig;

use godot::prelude::*;

struct TriggerExtension;

#[gdextension]
unsafe impl ExtensionLibrary for TriggerExtension {}
