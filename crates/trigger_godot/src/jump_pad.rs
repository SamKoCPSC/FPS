use godot::classes::{Area3D, IArea3D, Node3D};
use godot::prelude::*;

use crate::player_controller::PlayerController;

/// Arena jump pad that launches any PlayerController entering its trigger volume.
#[derive(GodotClass)]
#[class(base = Area3D)]
pub struct JumpPad {
    #[export]
    pub launch_speed: f32,
    base: Base<Area3D>,
}

#[godot_api]
impl IArea3D for JumpPad {
    fn init(base: Base<Area3D>) -> Self {
        Self {
            launch_speed: 16.0,
            base,
        }
    }

    fn ready(&mut self) {
        let me = self.to_gd();
        self.base()
            .signals()
            .body_entered()
            .connect_other(&me, Self::on_body_entered);
    }
}

impl JumpPad {
    fn on_body_entered(&mut self, body: Gd<Node3D>) {
        if let Ok(mut player) = body.try_cast::<PlayerController>() {
            let is_local = player.bind().is_local_player;
            let pos = player.get_global_position();
            if player.bind_mut().apply_jump_pad(self.launch_speed)
                && let Some(mut world) = self
                    .base()
                    .get_tree()
                    .get_root()
                    .and_then(|r| r.try_get_node_as::<crate::game_world::GameWorld>("Main/GameWorld"))
            {
                world.bind_mut().play_jump_pad_sfx(is_local, pos);
            }
        }
    }
}
