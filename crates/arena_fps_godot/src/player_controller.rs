use arena_fps_core::{
    ClientPredictionBuffer, InputButtons, PMove, PlayerInputCmd, PlayerSnapshot, ReconcileOutcome,
    SimConfig, SnapshotInterpolator,
};
use godot::classes::geometry_instance_3d::ShadowCastingSetting;
use godot::classes::input::MouseMode;
use godot::classes::{
    Camera3D, CharacterBody3D, CollisionShape3D, ICharacterBody3D, Input, InputEvent,
    InputEventMouseMotion, MeshInstance3D, Node, Node3D, Shader, ShaderMaterial,
    StandardMaterial3D,
};
use godot::prelude::*;

use crate::conv::{to_core, to_godot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlMode {
    ServerAuthoritative,
    LocalPredicted,
    RemoteInterpolated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifeState {
    Alive { health: i32 },
    Dead { respawn_ticks: i32 },
}

impl LifeState {
    fn from_status(is_alive: bool, health: i32) -> Self {
        if is_alive {
            Self::Alive { health }
        } else {
            Self::Dead { respawn_ticks: 0 }
        }
    }
}

/// Represents a player in the arena.
/// Ownership and invalid-state prevention are enforced via `ControlMode` and `LifeState` enums.
#[derive(GodotClass)]
#[class(base = CharacterBody3D)]
pub struct PlayerController {
    #[export]
    pub mouse_sensitivity: f32,

    pub peer_id: i64,
    pub mode: ControlMode,
    pub is_local_player: bool,

    pub yaw: f32,
    pub pitch: f32,
    pub life: LifeState,
    pub kills: i32,
    pub deaths: i32,

    // Server-only timers
    pub fire_cooldown_ticks: i32,
    pub last_processed_input_tick: u32,

    // Client-side prediction & remote interpolation
    pub prediction: ClientPredictionBuffer,
    pub interpolator: SnapshotInterpolator,

    head: OnReady<Gd<Node3D>>,
    weapon_pivot: OnReady<Gd<Node3D>>,
    body_mesh: OnReady<Gd<MeshInstance3D>>,
    visor_mesh: OnReady<Gd<MeshInstance3D>>,
    collision_shape: OnReady<Gd<CollisionShape3D>>,

    base: Base<CharacterBody3D>,
}

#[godot_api]
impl ICharacterBody3D for PlayerController {
    fn init(base: Base<CharacterBody3D>) -> Self {
        Self {
            mouse_sensitivity: 0.0022,
            peer_id: 0,
            mode: ControlMode::ServerAuthoritative,
            is_local_player: false,
            yaw: 0.0,
            pitch: 0.0,
            life: LifeState::Alive {
                health: SimConfig::DEFAULT.max_health,
            },
            kills: 0,
            deaths: 0,
            fire_cooldown_ticks: 0,
            last_processed_input_tick: 0,
            prediction: ClientPredictionBuffer::new(SimConfig::DEFAULT),
            interpolator: SnapshotInterpolator::new(32),
            head: OnReady::from_node("Head"),
            weapon_pivot: OnReady::from_node("Head/Camera3D/WeaponPivot"),
            body_mesh: OnReady::from_node("BodyMesh"),
            visor_mesh: OnReady::from_node("Head/VisorMesh"),
            collision_shape: OnReady::from_node("CollisionShape3D"),
            base,
        }
    }

    fn ready(&mut self) {
        let mut cam = self.base().get_node_as::<Camera3D>("Head/Camera3D");
        cam.set_current(self.is_local_player);

        // Hide own body/visor in 1st-person view; show weapon viewmodel only for local alive player.
        let show_viewmodel = self.is_local_player && self.is_alive();
        self.body_mesh.set_visible(!self.is_local_player);
        self.visor_mesh.set_visible(!self.is_local_player);
        self.weapon_pivot.set_visible(show_viewmodel);

        if self.is_local_player {
            self.setup_viewmodel_materials_and_validate();
        }

        // Distinct per-peer tint (integer modulo avoids f32 precision loss on large ENet IDs)
        let hue = (((self.peer_id as u64 % 360) * 97) % 360) as f32 / 360.0;
        let mut mat = StandardMaterial3D::new_gd();
        mat.set_albedo(Color::from_hsv(f64::from(hue), 0.72, 0.88));
        mat.set_roughness(0.45);
        self.body_mesh.set_material_override(&mat);
    }

    fn unhandled_input(&mut self, event: Gd<InputEvent>) {
        if !self.is_local_player || Input::singleton().get_mouse_mode() != MouseMode::CAPTURED {
            return;
        }

        if let Ok(motion) = event.try_cast::<InputEventMouseMotion>() {
            let rel = motion.get_relative();
            self.yaw -= rel.x * self.mouse_sensitivity;
            self.set_pitch(self.pitch - rel.y * self.mouse_sensitivity);
            self.apply_look_angles();
        }
    }
}

#[godot_api]
impl PlayerController {
    #[func]
    pub fn configure(&mut self, peer_id: i64, is_local: bool, is_server: bool) {
        self.peer_id = peer_id;
        self.is_local_player = is_local;
        self.mode = if is_server {
            ControlMode::ServerAuthoritative
        } else if is_local {
            ControlMode::LocalPredicted
        } else {
            ControlMode::RemoteInterpolated
        };
        self.base_mut().set_name(&format!("Player_{peer_id}"));
    }

    #[func]
    pub fn apply_look_angles(&mut self) {
        let yaw = self.yaw;
        let pitch = self.pitch;
        self.base_mut().set_rotation(Vector3::new(0.0, yaw, 0.0));
        if self.base().is_node_ready() {
            self.head.set_rotation(Vector3::new(pitch, 0.0, 0.0));
        }
    }

    #[func]
    pub fn get_peer_id(&self) -> i64 {
        self.peer_id
    }

    #[func]
    pub fn get_health(&self) -> i32 {
        self.health()
    }

    #[func]
    pub fn get_is_alive(&self) -> bool {
        self.is_alive()
    }

    #[func]
    pub fn get_kills(&self) -> i32 {
        self.kills
    }

    #[func]
    pub fn get_deaths(&self) -> i32 {
        self.deaths
    }

    #[func]
    pub fn set_yaw(&mut self, yaw: f32) {
        if yaw.is_finite() {
            self.yaw = yaw;
        }
    }

    #[func]
    pub fn set_pitch(&mut self, pitch: f32) {
        if pitch.is_finite() {
            self.pitch = pitch.clamp(-SimConfig::DEFAULT.max_pitch_rad, SimConfig::DEFAULT.max_pitch_rad);
        }
    }
}

impl PlayerController {
    #[inline]
    pub fn is_alive(&self) -> bool {
        matches!(self.life, LifeState::Alive { .. })
    }

    #[inline]
    pub fn health(&self) -> i32 {
        match self.life {
            LifeState::Alive { health } => health,
            LifeState::Dead { .. } => 0,
        }
    }

    pub fn sample_local_input(&self, client_tick: u32, client_view_tick: u32) -> PlayerInputCmd {
        let input = Input::singleton();
        let right = input.get_axis("move_left", "move_right");
        let forward = input.get_axis("move_back", "move_forward");

        let mut buttons = InputButtons::NONE;
        if input.is_action_pressed("jump") {
            buttons = buttons.union(InputButtons::JUMP);
        }
        if input.get_mouse_mode() == MouseMode::CAPTURED && input.is_action_pressed("fire") {
            buttons = buttons.union(InputButtons::FIRE);
        }

        PlayerInputCmd {
            tick: client_tick,
            client_view_tick,
            move_right: right,
            move_forward: forward,
            yaw: self.yaw,
            pitch: self.pitch,
            buttons,
        }
    }

    /// Executes one deterministic movement + collision step using the shared PMove solver.
    pub fn simulate_movement_tick(
        &mut self,
        input: PlayerInputCmd,
        dt: f32,
        grounded_override: Option<bool>,
    ) {
        if !self.is_alive() {
            self.base_mut().set_velocity(Vector3::ZERO);
            return;
        }

        self.yaw = input.yaw;
        self.set_pitch(input.pitch);
        self.apply_look_angles();

        let is_grounded = grounded_override.unwrap_or_else(|| self.base().is_on_floor());
        let cur_vel = to_core(self.base().get_velocity());
        let next_vel = PMove::step_velocity(cur_vel, is_grounded, input, dt, &SimConfig::DEFAULT);

        self.base_mut().set_velocity(to_godot(next_vel));
        self.base_mut().move_and_slide();
    }

    pub fn apply_jump_pad(&mut self, launch_speed: f32) {
        if !self.is_alive() {
            return;
        }
        let mut vel = self.base().get_velocity();
        if vel.y < launch_speed {
            vel.y = launch_speed;
            self.base_mut().set_velocity(vel);
        }
    }

    /// Applies damage on the authoritative server. Returns `true` if this hit killed the player.
    pub fn apply_damage(&mut self, damage: i32) -> bool {
        let LifeState::Alive { health } = self.life else {
            return false;
        };
        let next_hp = (health - damage).max(0);
        if next_hp <= 0 {
            self.base_mut().set_velocity(Vector3::ZERO);
            self.deaths += 1;
            self.set_life_state(LifeState::Dead {
                respawn_ticks: SimConfig::DEFAULT.respawn_delay_ticks,
            });
            true
        } else {
            self.life = LifeState::Alive { health: next_hp };
            false
        }
    }

    pub fn respawn_at(&mut self, spawn_pos: Vector3) {
        self.base_mut().set_global_position(spawn_pos);
        self.base_mut().set_velocity(Vector3::ZERO);
        self.set_life_state(LifeState::Alive {
            health: SimConfig::DEFAULT.max_health,
        });
    }

    /// Must be called inside `_physics_process` so `move_and_slide()` replays use the fixed 64 Hz delta.
    pub fn apply_server_reconciliation(&mut self, snapshot: PlayerSnapshot, dt: f32) {
        let was_alive = self.is_alive();
        let died_since_last = snapshot.deaths != self.deaths;
        self.kills = snapshot.kills;
        self.deaths = snapshot.deaths;
        self.set_life_state(LifeState::from_status(snapshot.is_alive, snapshot.health));

        if !snapshot.is_alive || !was_alive || died_since_last {
            self.base_mut().set_global_position(to_godot(snapshot.position));
            self.base_mut().set_velocity(if snapshot.is_alive {
                to_godot(snapshot.velocity)
            } else {
                Vector3::ZERO
            });
            self.prediction.clear();
            return;
        }

        if self.mode != ControlMode::LocalPredicted {
            return;
        }

        let ReconcileOutcome::CorrectionNeeded { replay_inputs } = self.prediction.reconcile(
            snapshot.last_processed_input_tick,
            snapshot.position,
            snapshot.velocity,
        ) else {
            return;
        };

        let saved_yaw = self.yaw;
        let saved_pitch = self.pitch;

        self.base_mut().set_global_position(to_godot(snapshot.position));
        self.base_mut().set_velocity(to_godot(snapshot.velocity));

        for (i, cmd) in replay_inputs.into_iter().enumerate() {
            let grounded_seed = (i == 0).then_some(snapshot.is_grounded);
            self.simulate_movement_tick(cmd, dt, grounded_seed);
            let pos = to_core(self.base().get_global_position());
            let vel = to_core(self.base().get_velocity());
            self.prediction.update_frame(cmd.tick, pos, vel);
        }

        self.yaw = saved_yaw;
        self.pitch = saved_pitch;
        self.apply_look_angles();
    }

    pub fn apply_remote_snapshot(&mut self, snapshot: PlayerSnapshot) {
        self.kills = snapshot.kills;
        self.deaths = snapshot.deaths;
        if self.interpolator.is_empty() {
            self.set_life_state(LifeState::from_status(snapshot.is_alive, snapshot.health));
        }
        self.interpolator.push(snapshot);
    }

    pub fn update_remote_interpolation(&mut self, render_tick: f64) {
        if self.mode != ControlMode::RemoteInterpolated {
            return;
        }

        let Some(pose) = self.interpolator.sample(render_tick) else {
            return;
        };

        self.set_life_state(LifeState::from_status(pose.is_alive, pose.health));
        if !pose.is_alive {
            return;
        }

        self.base_mut().set_global_position(to_godot(pose.position));
        self.base_mut().set_velocity(to_godot(pose.velocity));
        self.yaw = pose.yaw;
        self.pitch = pose.pitch;
        self.apply_look_angles();
    }

    pub fn set_life_state(&mut self, life: LifeState) {
        self.life = life;
        let alive = self.is_alive();
        self.collision_shape.set_disabled(!alive);
        if self.is_local_player {
            self.weapon_pivot.set_visible(alive);
        } else {
            self.body_mesh.set_visible(alive);
            self.visor_mesh.set_visible(alive);
        }
    }

    #[inline]
    pub fn eye_position(&self) -> Vector3 {
        self.base().get_global_position() + Vector3::new(0.0, SimConfig::DEFAULT.eye_height, 0.0)
    }

    fn setup_viewmodel_materials_and_validate(&mut self) {
        let Some(weapon_root) = self.weapon_pivot.try_get_node_as::<Node>("Acr68Blockout") else {
            godot_warn!("[Viewmodel] Missing expected node `Head/Camera3D/WeaponPivot/Acr68Blockout`.");
            return;
        };

        // Fail loudly on Asset Contract anchor drift.
        const REQUIRED_ANCHORS: &[&str] = &[
            "Muzzle",
            "EjectPort",
            "IronSightAim",
            "OpticMount",
            "LeftHandGrip",
            "RightHandGrip",
            "MagWell",
        ];
        for anchor in REQUIRED_ANCHORS {
            if weapon_root.try_get_node_as::<Node3D>(*anchor).is_none() {
                godot_warn!("[Viewmodel] Missing Asset Contract anchor `{anchor}` on Acr68Blockout.");
            }
        }

        let vm_mat = try_load::<Shader>("res://assets/shaders/viewmodel_clay.gdshader")
            .ok()
            .map(|shader| {
                let mut mat = ShaderMaterial::new_gd();
                mat.set_shader(&shader);
                mat
            });
        if vm_mat.is_none() {
            godot_warn!("[Viewmodel] Could not load `res://assets/shaders/viewmodel_clay.gdshader`; keeping GLB clay material.");
        }

        Self::configure_viewmodel_subtree(&weapon_root, vm_mat.as_ref());
    }

    fn configure_viewmodel_subtree(node: &Gd<Node>, vm_mat: Option<&Gd<ShaderMaterial>>) {
        if let Ok(mut mesh) = node.clone().try_cast::<MeshInstance3D>() {
            mesh.set_cast_shadows_setting(ShadowCastingSetting::OFF);
            if let Some(mat) = vm_mat {
                mesh.set_material_override(mat);
            }
        }
        for child in node.get_children().iter_shared() {
            Self::configure_viewmodel_subtree(&child, vm_mat);
        }
    }
}
