use std::collections::HashMap;
use std::sync::Arc;

use trigger_content::GameContentBundle;
use trigger_core::{
    AbilityId, AbilityInput, AbilityState, AdsMode, BASE_MOUSE_SENS_RAD_PER_PX, CharacterId,
    CharacterSpec, ClientPredictionBuffer, CrouchMode, DEFAULT_ADS_SENS_SCALE, InputButtons,
    LeanMode, LedgeProbe, LoadoutState, LoadoutStepOutcome, MovementConfig, PMove, PlayerInputCmd,
    PlayerSnapshot, ReconcileOutcome, SnapshotInterpolator, StanceInput, StanceKind,
    StanceState, SubTickShot, TEAM_ALPHA, TEAM_BRAVO, TEAM_FFA, TeamId, UserSettings, Vec3,
    WallContact, WeaponId, WeaponInput, WeaponPhase,
};
use godot::classes::geometry_instance_3d::ShadowCastingSetting;
use godot::classes::input::MouseMode;
use godot::classes::{
    AnimationPlayer, BoneAttachment3D, BoxMesh, Camera3D, CapsuleShape3D, CharacterBody3D,
    CollisionShape3D, Engine, ICharacterBody3D, Input, InputEvent, InputEventKey,
    InputEventMouseButton, InputEventMouseMotion, MeshInstance3D, Node, Node3D, PackedScene,
    PhysicsRayQueryParameters3D, PhysicsShapeQueryParameters3D, Shader, ShaderMaterial, Skeleton3D,
};
use godot::global::MouseButton;
use godot::prelude::*;

use crate::audio_router::FootstepCadence;
use crate::conv::{to_core, to_godot};
use crate::fp_anim_driver::FpAnimDriver;
use crate::tp_anim_driver::TpAnimDriver;
use crate::viewmodel_rig::ViewmodelRig;

pub(crate) fn find_first_descendant<T: Inherits<Node>>(node: &Gd<Node>) -> Option<Gd<T>> {
    if let Ok(found) = node.clone().try_cast::<T>() {
        return Some(found);
    }
    for child in node.get_children().iter_shared() {
        if let Some(found) = find_first_descendant::<T>(&child) {
            return Some(found);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CombatStepOutcome {
    pub loadout: LoadoutStepOutcome,
    pub triggered_quick_melee: bool,
    pub triggered_dash: bool,
    pub triggered_ability: Option<AbilityId>,
    pub started_slide: bool,
    pub started_dive: bool,
    pub landed_from_dive: bool,
    pub started_wall_run: bool,
    pub triggered_wall_jump: bool,
    pub started_mantle: bool,
    pub triggered_air_jump: bool,
}

#[derive(Debug, Clone, Copy)]
struct PendingSubTickFire {
    view_tick: u32,
    shot: SubTickShot,
}

fn split_render_tick(render_tick: f64) -> (u32, u8) {
    if !render_tick.is_finite() || render_tick <= 0.0 {
        return (0, 0);
    }
    let floored = render_tick.floor();
    (
        floored as u32,
        SubTickShot::quantize_frac(render_tick - floored),
    )
}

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

struct WeaponViewmodelPair {
    arms: Option<Gd<Node3D>>,
    weapon: Gd<Node3D>,
    fp_flash: Option<Gd<Node3D>>,
}

/// Represents a player in the arena.
/// Ownership and invalid-state prevention are enforced via `ControlMode` and `LifeState` enums.
#[derive(GodotClass)]
#[class(base = CharacterBody3D)]
pub struct PlayerController {
    #[export]
    pub mouse_sensitivity: f32,
    pub ads_mode: AdsMode,
    pub crouch_mode: CrouchMode,
    pub lean_mode: LeanMode,
    pub ads_sens_scale: f32,
    pub invert_y: bool,
    pub fov_deg: f32,

    pub peer_id: i64,
    pub team_id: TeamId,
    pub mode: ControlMode,
    pub is_local_player: bool,

    pub yaw: f32,
    pub pitch: f32,
    pub life: LifeState,
    pub kills: i32,
    pub deaths: i32,

    // Authoritative movement & game content bundle (movement synced via Welcome; sim content validated by content hash)
    pub movement: MovementConfig,
    pub content: Arc<GameContentBundle>,
    pub character_id: CharacterId,

    // Deterministic loadout, ability & stance simulation state (predicted on client, authoritative on server)
    pub loadout: LoadoutState,
    pub ability: AbilityState,
    pub stance: StanceState,
    pub last_processed_input_tick: u32,

    // Client-side prediction, remote interpolation & input latches
    pub prediction: ClientPredictionBuffer,
    pub interpolator: SnapshotInterpolator,
    latest_render_tick: f64,
    pending_fire: Option<PendingSubTickFire>,
    pending_reload: bool,
    pending_weapon_slot: Option<u8>,
    pending_ability: bool,
    pending_ability_impulse: Option<Vec3>,
    pending_slide_boost: Option<Vec3>,
    pending_dive_velocity: Option<Vec3>,
    pending_wall_jump_velocity: Option<Vec3>,
    pending_mantle_pos: Option<Vec3>,
    force_ground_jump_this_tick: bool,
    trigger_air_jump_this_tick: bool,
    suppress_jump_this_tick: bool,
    ability_speed_scale: f32,
    ads_toggled: bool,
    crouch_toggled: bool,
    lean_toggle_dir: i8,
    pending_prone: bool,
    pending_dive: bool,
    pending_melee: bool,
    applied_stance_geom: StanceKind,
    smooth_eye_height: f32,
    smooth_lean_offset: f32,
    smooth_camera_roll: f32,
    viewmodel_rig: ViewmodelRig,
    fp_anim: FpAnimDriver,
    tp_anim: TpAnimDriver,
    tp_rig_root: Option<Gd<Node3D>>,
    footstep_cadence: FootstepCadence,
    remote_is_grounded: bool,
    fp_flash_timer: f32,
    fp_flash_min_frames: u8,
    fp_flash_spin: f32,
    weapon_rigs: HashMap<WeaponId, WeaponViewmodelPair>,
    active_viewmodel_weapon: WeaponId,

    head: OnReady<Gd<Node3D>>,
    weapon_pivot: OnReady<Gd<Node3D>>,
    collision_shape: OnReady<Gd<CollisionShape3D>>,

    base: Base<CharacterBody3D>,
}

#[godot_api]
impl ICharacterBody3D for PlayerController {
    fn init(base: Base<CharacterBody3D>) -> Self {
        let content = Arc::new(GameContentBundle::builtin_default());
        let character_id = content.sim.characters.default_character_id();
        let character = content.sim.characters.spec_or_default(character_id);
        let sim_cfg = content.sim.sim;
        let loadout = LoadoutState::new(&character.loadout, &content.sim.weapons, sim_cfg.tick_rate);
        let ability = AbilityState::new(character.ability, &content.sim.abilities);
        let active_viewmodel_weapon = loadout.active().weapon_id;
        let initial_health = character.max_health;
        let initial_eye = StanceKind::Standing.eye_height() * character.capsule_scale;
        Self {
            mouse_sensitivity: BASE_MOUSE_SENS_RAD_PER_PX,
            ads_mode: AdsMode::default(),
            crouch_mode: CrouchMode::default(),
            lean_mode: LeanMode::default(),
            ads_sens_scale: DEFAULT_ADS_SENS_SCALE,
            invert_y: false,
            fov_deg: 103.0,
            peer_id: 0,
            team_id: TEAM_FFA,
            mode: ControlMode::ServerAuthoritative,
            is_local_player: false,
            yaw: 0.0,
            pitch: 0.0,
            life: LifeState::Alive {
                health: initial_health,
            },
            kills: 0,
            deaths: 0,
            movement: content.movement,
            content,
            character_id,
            loadout,
            ability,
            stance: StanceState::new(),
            last_processed_input_tick: 0,
            prediction: ClientPredictionBuffer::new(sim_cfg),
            interpolator: SnapshotInterpolator::new(32),
            latest_render_tick: 0.0,
            pending_fire: None,
            pending_reload: false,
            pending_weapon_slot: None,
            pending_ability: false,
            pending_ability_impulse: None,
            pending_slide_boost: None,
            pending_dive_velocity: None,
            pending_wall_jump_velocity: None,
            pending_mantle_pos: None,
            force_ground_jump_this_tick: false,
            trigger_air_jump_this_tick: false,
            suppress_jump_this_tick: false,
            ability_speed_scale: 1.0,
            ads_toggled: false,
            crouch_toggled: false,
            lean_toggle_dir: 0,
            pending_prone: false,
            pending_dive: false,
            pending_melee: false,
            applied_stance_geom: StanceKind::Standing,
            smooth_eye_height: initial_eye,
            smooth_lean_offset: 0.0,
            smooth_camera_roll: 0.0,
            viewmodel_rig: ViewmodelRig::default(),
            fp_anim: FpAnimDriver::default(),
            tp_anim: TpAnimDriver::default(),
            tp_rig_root: None,
            footstep_cadence: FootstepCadence::default(),
            remote_is_grounded: true,
            fp_flash_timer: 0.0,
            fp_flash_min_frames: 0,
            fp_flash_spin: 0.0,
            weapon_rigs: HashMap::new(),
            active_viewmodel_weapon,
            head: OnReady::from_node("Head"),
            weapon_pivot: OnReady::from_node("Head/Camera3D/WeaponPivot"),
            collision_shape: OnReady::from_node("CollisionShape3D"),
            base,
        }
    }

    fn ready(&mut self) {
        // Run `process()` after default-priority (0) AnimationPlayers so additive 3P Chest aim
        // pitch & lean roll compose cleanly on top of the evaluated clip instead of being overwritten.
        self.base_mut().set_process_priority(10);

        // Duplicate shared scene SubResources per player so stance collider resizing stays isolated.
        if let Some(shape) = self.collision_shape.get_shape()
            && let Ok(capsule) = shape.duplicate_resource().try_cast::<CapsuleShape3D>()
        {
            self.collision_shape.set_shape(&capsule);
        }

        self.mount_tp_character_rig();

        let mut cam = self.base().get_node_as::<Camera3D>("Head/Camera3D");
        cam.set_current(self.is_local_player);
        cam.set_fov(self.fov_deg);

        // Hide own 3P body in 1st-person view; show weapon viewmodel only for local alive player.
        let show_viewmodel = self.is_local_player && self.is_alive();
        self.tp_anim.set_visible(!self.is_local_player);
        self.weapon_pivot.set_visible(show_viewmodel);

        if self.is_local_player {
            self.setup_viewmodel_materials_and_validate();
        }

        self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
        self.smooth_lean_offset = 0.0;
        self.smooth_camera_roll = 0.0;
        self.apply_stance_geometry_immediate(self.stance.stance());
        if self.is_local_player {
            self.head
                .set_position(Vector3::new(0.0, self.smooth_eye_height, 0.0));
        }

        self.apply_body_team_material();
    }

    fn process(&mut self, delta: f64) {
        if !self.base().is_node_ready() {
            return;
        }
        if !self.is_local_player {
            let dt = (delta as f32).clamp(0.0, 0.05);
            self.tp_anim.step_ability_oneshot(dt);
            self.tp_anim.apply_post_anim_aim_pitch();
            return;
        }
        if !self.is_alive() {
            self.hide_all_fp_muzzle_flashes();
            return;
        }
        let dt = (delta as f32).clamp(0.0, 0.05);
        self.tick_fp_muzzle_flash(dt);

        let target_eye = self.scaled_eye_height(self.stance.stance());
        let eye_follow = (1.0 - (-dt * 16.0).exp()).clamp(0.0, 1.0);
        self.smooth_eye_height += (target_eye - self.smooth_eye_height) * eye_follow;

        let clipped_lean = self.clipped_lean_offset(self.yaw);
        let (sin_y, cos_y) = self.yaw.sin_cos();
        let right = Vec3::new(cos_y, 0.0, -sin_y);
        let target_lean_x = clipped_lean.dot(right);
        let lean_follow = (1.0 - (-dt * 18.0).exp()).clamp(0.0, 1.0);
        self.smooth_lean_offset += (target_lean_x - self.smooth_lean_offset) * lean_follow;

        self.head.set_position(Vector3::new(
            self.smooth_lean_offset,
            self.smooth_eye_height,
            0.0,
        ));

        let stance = self.stance.stance();
        let lean_roll = if self.movement.features.allow_lean {
            -self.stance.lean_amount * self.movement.lean_max_roll_deg.to_radians()
        } else {
            0.0
        };
        let stance_roll = match stance {
            StanceKind::Sliding => 0.075,
            StanceKind::WallRunning => {
                f32::from(self.stance.wall_run_side) * self.movement.wall_run_roll_deg.to_radians()
            }
            StanceKind::Diving => 0.055,
            _ => 0.0,
        };
        let target_roll = lean_roll + stance_roll;
        let roll_follow = (1.0 - (-dt * 14.0).exp()).clamp(0.0, 1.0);
        self.smooth_camera_roll += (target_roll - self.smooth_camera_roll) * roll_follow;
        self.apply_look_angles();

        let Some(mut cam) = self.base().try_get_node_as::<Camera3D>("Head/Camera3D") else {
            return;
        };
        let horiz_speed = PMove::horizontal_speed(to_core(self.base().get_velocity()));
        let is_grounded = self.base().is_on_floor();
        let weapon = *self.loadout.active();
        let spec = self.content.sim.weapons.spec_or_default(weapon.weapon_id);
        let base_fov = self.fov_deg;
        let has_skeletal = self.fp_anim.has_clips_for(weapon.weapon_id);
        self.fp_anim.update(dt, &weapon, spec, self.is_alive());
        self.viewmodel_rig.update(
            dt,
            &mut self.weapon_pivot,
            &mut cam,
            base_fov,
            &weapon,
            spec,
            stance,
            horiz_speed,
            is_grounded,
            has_skeletal,
        );
    }

    fn unhandled_input(&mut self, event: Gd<InputEvent>) {
        if !self.is_local_player || Input::singleton().get_mouse_mode() != MouseMode::CAPTURED {
            return;
        }

        if let Ok(motion) = event.clone().try_cast::<InputEventMouseMotion>() {
            let rel = motion.get_relative();
            let pitch_sign = if self.invert_y { 1.0 } else { -1.0 };
            let ads_mult =
                1.0 + (self.ads_sens_scale - 1.0) * self.loadout.active().ads_alpha.clamp(0.0, 1.0);
            let eff_sens = self.mouse_sensitivity * ads_mult;
            self.yaw -= rel.x * eff_sens;
            self.set_pitch(self.pitch + rel.y * eff_sens * pitch_sign);
            self.viewmodel_rig.add_look_sway(rel.x, rel.y);
            self.apply_look_angles();
            return;
        }

        if !self.is_alive() {
            return;
        }

        if let Ok(mouse_btn) = event.clone().try_cast::<InputEventMouseButton>()
            && mouse_btn.is_pressed()
        {
            let delta = match mouse_btn.get_button_index() {
                MouseButton::WHEEL_UP => Some(-1),
                MouseButton::WHEEL_DOWN => Some(1),
                _ => None,
            };
            if let Some(d) = delta {
                let target = self.loadout.cycle_target_slot(d);
                self.queue_weapon_switch_internal(target);
                return;
            }
        }

        if event.is_action_pressed("weapon_slot_1") && !event.is_echo() {
            self.queue_weapon_switch_internal(0);
            return;
        }
        if event.is_action_pressed("weapon_slot_2") && !event.is_echo() {
            self.queue_weapon_switch_internal(1);
            return;
        }
        if event.is_action_pressed("weapon_slot_3") && !event.is_echo() {
            self.queue_weapon_switch_internal(2);
            return;
        }
        if event.is_action_pressed("weapon_quick_swap") && !event.is_echo() {
            if let Some(target) = self.loadout.quick_swap_target_slot() {
                self.pending_weapon_slot = Some(target);
            }
            return;
        }

        if event.is_action_pressed("ability_primary") && !event.is_echo() {
            self.pending_ability = true;
            return;
        }

        if self.crouch_mode == CrouchMode::Toggle
            && event.is_action_pressed("crouch")
            && !event.is_echo()
        {
            self.crouch_toggled = !self.crouch_toggled;
            return;
        }

        if event.is_action_pressed("prone") && !event.is_echo() {
            self.pending_prone = true;
            self.crouch_toggled = false;
            return;
        }

        if event.is_action_pressed("dive") && !event.is_echo() {
            self.pending_dive = true;
            self.crouch_toggled = false;
            return;
        }

        if self.lean_mode == LeanMode::Toggle && !event.is_echo() {
            if event.is_action_pressed("lean_left") {
                self.lean_toggle_dir = if self.lean_toggle_dir == -1 { 0 } else { -1 };
                return;
            }
            if event.is_action_pressed("lean_right") {
                self.lean_toggle_dir = if self.lean_toggle_dir == 1 { 0 } else { 1 };
                return;
            }
        }

        if event.is_action_pressed("quick_melee") && !event.is_echo() {
            self.pending_melee = true;
            return;
        }

        if self.ads_mode == AdsMode::Toggle
            && event.is_action_pressed("aim")
            && !event.is_echo()
        {
            self.ads_toggled = !self.ads_toggled;
            return;
        }

        if event.is_action_pressed("reload") && !event.is_echo() {
            self.pending_reload = true;
            return;
        }

        if self.pending_fire.is_none()
            && event.is_action_pressed("fire")
            && !event.is_echo()
        {
            let fire_frac =
                SubTickShot::quantize_frac(Engine::singleton().get_physics_interpolation_fraction());
            let (view_tick, view_frac) = split_render_tick(self.latest_render_tick);
            self.pending_fire = Some(PendingSubTickFire {
                view_tick,
                shot: SubTickShot {
                    fire_frac,
                    view_frac,
                    aim_yaw: self.yaw,
                    aim_pitch: self.pitch,
                },
            });
            return;
        }

        // Direct digit keys 4..=9 select arbitrary extra slots after all rebindable actions.
        if let Ok(key_ev) = event.try_cast::<InputEventKey>()
            && key_ev.is_pressed()
            && !key_ev.is_echo()
        {
            let code = key_ev.get_physical_keycode().ord() as u32;
            if (b'4' as u32..=b'9' as u32).contains(&code) {
                let slot = (code - b'1' as u32) as u8;
                self.queue_weapon_switch_internal(slot);
            }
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
        let active = self.loadout.active();
        let (head_pitch, head_yaw, head_roll) = if self.is_local_player {
            let max_p = self.content.sim.sim.max_pitch_rad;
            (
                (self.pitch + active.recoil_pitch_rad).clamp(-max_p, max_p),
                active.recoil_yaw_rad,
                self.smooth_camera_roll,
            )
        } else {
            (self.pitch, 0.0, 0.0)
        };
        self.base_mut().set_rotation(Vector3::new(0.0, yaw, 0.0));
        if self.base().is_node_ready() {
            self.head
                .set_rotation(Vector3::new(head_pitch, head_yaw, head_roll));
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
    pub fn get_yaw(&self) -> f32 {
        self.yaw
    }

    #[func]
    pub fn get_pitch(&self) -> f32 {
        self.pitch
    }

    #[func]
    pub fn get_ammo_in_mag(&self) -> i32 {
        i32::from(self.loadout.active().ammo_in_mag)
    }

    #[func]
    pub fn get_ammo_reserve(&self) -> i32 {
        i32::from(self.loadout.active().ammo_reserve)
    }

    #[func]
    pub fn get_ads_alpha(&self) -> f32 {
        self.loadout.active().ads_alpha
    }

    #[func]
    pub fn get_ads_toggled(&self) -> bool {
        self.ads_toggled
    }

    #[func]
    pub fn get_is_reloading(&self) -> bool {
        matches!(self.loadout.active().phase, WeaponPhase::Reloading { .. })
    }

    #[func]
    pub fn get_is_swapping(&self) -> bool {
        self.loadout.is_swapping()
    }

    #[func]
    pub fn get_is_sprinting(&self) -> bool {
        self.loadout.active().is_sprinting
    }

    #[func]
    pub fn get_weapon_name(&self) -> GString {
        GString::from(
            self.content
                .sim
                .weapons
                .spec_or_default(self.loadout.active().weapon_id)
                .name
                .as_str(),
        )
    }

    #[func]
    pub fn get_active_slot(&self) -> i32 {
        i32::from(self.loadout.active_slot())
    }

    #[func]
    pub fn get_slot_count(&self) -> i32 {
        self.loadout.slot_count() as i32
    }

    #[func]
    pub fn get_active_weapon_id(&self) -> i32 {
        i32::from(self.loadout.active().weapon_id.as_u8())
    }

    #[func]
    pub fn get_ability_charges(&self) -> i32 {
        i32::from(self.ability.charges)
    }

    #[func]
    pub fn get_ability_max_charges(&self) -> i32 {
        i32::from(
            self.content
                .sim
                .abilities
                .spec_or_default(self.ability.ability_id)
                .max_charges,
        )
    }

    #[func]
    pub fn get_ability_cooldown_sec(&self) -> f32 {
        self.ability
            .cooldown_sec_remaining(self.content.sim.sim.tick_rate)
    }

    #[func]
    pub fn get_ability_is_active(&self) -> bool {
        self.ability.is_active()
    }

    #[func]
    pub fn get_spread_deg(&self) -> f32 {
        let horiz_speed = PMove::horizontal_speed(to_core(self.base().get_velocity()));
        let speed_ratio = horiz_speed / self.content.sim.sim.max_ground_speed.max(0.1);
        let active = self.loadout.active();
        let spec = self.content.sim.weapons.spec_or_default(active.weapon_id);
        active.current_spread_deg_with_stance(
            spec,
            speed_ratio,
            self.base().is_on_floor(),
            self.stance.stance(),
        )
    }

    #[func]
    pub fn get_stance_name(&self) -> GString {
        GString::from(self.stance.stance().hud_label())
    }

    #[func]
    pub fn get_eye_height(&self) -> f32 {
        self.scaled_eye_height(self.stance.stance())
    }

    #[func]
    pub fn get_capsule_height(&self) -> f32 {
        self.scaled_capsule_height(self.stance.stance())
    }

    #[func]
    pub fn get_capsule_radius(&self) -> f32 {
        self.scaled_capsule_radius(self.stance.stance())
    }

    #[func]
    pub fn get_is_sliding(&self) -> bool {
        self.stance.is_sliding()
    }

    #[func]
    pub fn get_is_diving(&self) -> bool {
        self.stance.is_diving()
    }

    #[func]
    pub fn get_is_wall_running(&self) -> bool {
        self.stance.is_wall_running()
    }

    #[func]
    pub fn get_is_mantling(&self) -> bool {
        self.stance.is_mantling()
    }

    #[func]
    pub fn get_lean_amount(&self) -> f32 {
        self.stance.lean_amount
    }

    #[func]
    pub fn get_wall_run_side(&self) -> i32 {
        i32::from(self.stance.wall_run_side)
    }

    #[func]
    pub fn get_air_jumps_used(&self) -> i32 {
        i32::from(self.stance.air_jumps_used)
    }

    #[func]
    pub fn get_wall_jumps_used(&self) -> i32 {
        i32::from(self.stance.wall_jumps_used)
    }

    #[func]
    pub fn get_is_melee_active(&self) -> bool {
        self.stance.is_melee_active()
    }

    #[func]
    pub fn get_crouch_toggled(&self) -> bool {
        self.crouch_toggled
    }

    #[func]
    pub fn get_recoil_pitch_rad(&self) -> f32 {
        self.loadout.active().recoil_pitch_rad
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
            let max_p = self.content.sim.sim.max_pitch_rad;
            self.pitch = pitch.clamp(-max_p, max_p);
        }
    }

    /// Client-only test hook to queue a deterministic weapon slot switch for the next tick.
    #[func]
    pub fn queue_weapon_switch(&mut self, slot: i32) {
        if !self.is_local_player || !self.is_alive() || slot < 0 || slot > i32::from(u8::MAX) {
            return;
        }
        self.queue_weapon_switch_internal(slot as u8);
    }

    /// Client-only test hook to queue a quick-swap (`Q`) for the next tick.
    #[func]
    pub fn queue_quick_swap(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        if let Some(target) = self.loadout.quick_swap_target_slot() {
            self.pending_weapon_slot = Some(target);
        }
    }

    /// Client-only test hook to trigger the primary ability (`E`) on the next tick.
    #[func]
    pub fn queue_ability_activate(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.pending_ability = true;
    }

    /// Client-only test hook to toggle Prone (`Z`) on the next tick.
    #[func]
    pub fn queue_prone(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.pending_prone = true;
        self.crouch_toggled = false;
    }

    /// Client-only test hook to trigger a 360° Sprint Dive or Prone<->Supine roll (`Alt`).
    #[func]
    pub fn queue_dive(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.pending_dive = true;
        self.crouch_toggled = false;
    }

    /// Client-only test hook to set tactical lean toggle direction (`-1` left, `0` center, `+1` right).
    #[func]
    pub fn set_lean_toggle(&mut self, dir: i32) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.lean_toggle_dir = dir.clamp(-1, 1) as i8;
    }

    /// Client-only test hook to trigger universal Quick Melee (`V` — weapon bash) on the next tick.
    #[func]
    pub fn queue_quick_melee(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.pending_melee = true;
    }

    /// Client-only test hook to latch a deterministic sub-tick shot for the next simulation tick.
    /// Pass `view_tick < 0` to inherit the client's live `latest_render_tick` floor & fraction.
    #[func]
    pub fn queue_subtick_fire(
        &mut self,
        fire_frac: i32,
        view_tick: i64,
        view_frac: i32,
        aim_yaw: f32,
        aim_pitch: f32,
    ) {
        if !self.is_local_player || !self.is_alive() || !aim_yaw.is_finite() || !aim_pitch.is_finite()
        {
            return;
        }
        let (resolved_view_tick, resolved_view_frac) = if view_tick < 0 {
            split_render_tick(self.latest_render_tick)
        } else {
            (
                view_tick.min(i64::from(u32::MAX)) as u32,
                view_frac.clamp(0, 255) as u8,
            )
        };
        let max_p = self.content.sim.sim.max_pitch_rad;
        self.pending_fire = Some(PendingSubTickFire {
            view_tick: resolved_view_tick,
            shot: SubTickShot {
                fire_frac: fire_frac.clamp(0, 255) as u8,
                view_frac: resolved_view_frac,
                aim_yaw,
                aim_pitch: aim_pitch.clamp(-max_p, max_p),
            },
        });
    }

    #[func]
    pub fn get_team_id(&self) -> i32 {
        i32::from(self.team_id)
    }

    #[func]
    pub fn get_fp_anim_clip(&self) -> GString {
        GString::from(self.fp_anim.current_clip())
    }

    #[func]
    pub fn get_tp_anim_clip(&self) -> GString {
        GString::from(self.tp_anim.current_clip())
    }
}

impl PlayerController {
    #[inline]
    pub fn character_spec(&self) -> &CharacterSpec {
        self.content.sim.characters.spec_or_default(self.character_id)
    }

    #[inline]
    pub fn capsule_scale(&self) -> f32 {
        let base_height_scale =
            self.content.sim.sim.player_height / StanceKind::Standing.capsule_height();
        self.character_spec().capsule_scale * base_height_scale
    }

    #[inline]
    pub fn scaled_eye_height(&self, stance: StanceKind) -> f32 {
        stance.eye_height() * self.capsule_scale()
    }

    #[inline]
    pub fn scaled_capsule_height(&self, stance: StanceKind) -> f32 {
        stance.capsule_height() * self.capsule_scale()
    }

    #[inline]
    pub fn scaled_capsule_radius(&self, stance: StanceKind) -> f32 {
        stance.capsule_radius() * self.capsule_scale()
    }

    fn mount_tp_character_rig(&mut self) {
        // Always drop stale `Gd<T>` handles inside `TpAnimDriver` before freeing `old_rig`
        // so a failed reload can never leave freed handles dereferenced on the next frame.
        self.tp_anim = TpAnimDriver::default();
        if let Some(mut old_rig) = self.tp_rig_root.take() {
            if old_rig.is_inside_tree() {
                self.base_mut().remove_child(&old_rig);
            }
            old_rig.queue_free();
        }
        let char_assets = self
            .content
            .character_assets_or_default(self.character_id)
            .clone();
        let scene_path = char_assets.tp_rig.scene.as_str();
        let Ok(packed) = try_load::<PackedScene>(scene_path) else {
            godot_warn!("[Character] Could not load 3P rig scene `{scene_path}`.");
            return;
        };
        let Some(mut tp_root) = packed
            .instantiate()
            .and_then(|n| n.try_cast::<Node3D>().ok())
        else {
            godot_warn!("[Character] 3P rig scene `{scene_path}` did not instantiate as Node3D.");
            return;
        };
        tp_root.set_name("TpCharacterRig");
        tp_root.set_scale(Vector3::splat(self.capsule_scale()));
        self.base_mut().add_child(&tp_root);
        let initial_weapon = self.loadout.active().weapon_id;
        self.tp_anim.bind_from_root(
            tp_root.clone(),
            !self.is_local_player,
            initial_weapon,
            &char_assets,
            &self.content,
        );
        self.tp_anim.set_visible(!self.is_local_player);
        self.tp_rig_root = Some(tp_root);
        self.apply_body_team_material();
    }

    pub fn set_team_visual(&mut self, team_id: TeamId) {
        if self.team_id == team_id {
            return;
        }
        self.team_id = team_id;
        if self.base().is_node_ready() {
            self.apply_body_team_material();
        }
    }

    fn apply_body_team_material(&mut self) {
        let colors = &self
            .content
            .character_assets_or_default(self.character_id)
            .team_colors;
        let color = match self.team_id {
            TEAM_ALPHA => Color::from_rgb(colors.alpha[0], colors.alpha[1], colors.alpha[2]),
            TEAM_BRAVO => Color::from_rgb(colors.bravo[0], colors.bravo[1], colors.bravo[2]),
            _ => {
                // Distinct per-peer tint (integer modulo avoids f32 precision loss on large ENet IDs)
                let hue = (((self.peer_id as u64 % 360) * 97) % 360) as f32 / 360.0;
                Color::from_hsv(f64::from(hue), 0.72, 0.88)
            }
        };
        self.tp_anim.apply_team_color(color);
    }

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

    #[inline]
    pub fn set_latest_render_tick(&mut self, render_tick: f64) {
        self.latest_render_tick = render_tick;
    }

    /// Clamps a carried-over `pending_fire` to the start of the next simulation tick when
    /// `ClockSyncController` skips a physics step (`steps == 0`).
    #[inline]
    pub fn clamp_pending_fire_to_tick_start(&mut self) {
        if let Some(captured) = &mut self.pending_fire {
            captured.shot.fire_frac = 0;
        }
    }

    fn queue_weapon_switch_internal(&mut self, slot: u8) {
        if usize::from(slot) >= self.loadout.slot_count() {
            return;
        }
        if slot != self.loadout.active_slot() || self.loadout.pending_slot().is_some() {
            self.pending_weapon_slot = Some(slot);
        }
    }

    pub fn set_movement_config(&mut self, cfg: MovementConfig) {
        self.movement = cfg.sanitized();
        if !self.movement.features.allow_lean {
            self.lean_toggle_dir = 0;
        }
    }

    pub fn set_game_content(
        &mut self,
        content: Arc<GameContentBundle>,
        character_id: Option<CharacterId>,
    ) {
        let requested_id =
            character_id.unwrap_or_else(|| content.sim.characters.default_character_id());
        let character = content.sim.characters.spec_or_default(requested_id);
        let resolved_char_id = character.id;
        let tick_rate = content.sim.sim.tick_rate;
        let interp_cap = (content.sim.sim.max_interp_delay_ticks.ceil() as usize + 16).max(32);
        self.character_id = resolved_char_id;
        self.loadout = LoadoutState::new(&character.loadout, &content.sim.weapons, tick_rate);
        self.ability = AbilityState::new(character.ability, &content.sim.abilities);
        self.prediction = ClientPredictionBuffer::new(content.sim.sim);
        self.interpolator = SnapshotInterpolator::new(interp_cap);
        self.active_viewmodel_weapon = self.loadout.active().weapon_id;
        if let LifeState::Alive { health } = &mut self.life {
            *health = character.max_health;
        }
        self.content = content;
        self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
        if self.base().is_node_ready() {
            self.mount_tp_character_rig();
            self.apply_stance_geometry_immediate(self.stance.stance());
            if self.is_local_player {
                self.sync_active_viewmodel();
            }
        }
    }

    pub fn set_character_id(&mut self, character_id: CharacterId) -> bool {
        let resolved = self
            .content
            .sim
            .characters
            .spec_or_default(character_id)
            .id;
        if self.character_id == resolved {
            return false;
        }
        let tick_rate = self.content.sim.sim.tick_rate;
        let (char_loadout, char_ability) = {
            let character = self.content.sim.characters.spec_or_default(resolved);
            (character.loadout.clone(), character.ability)
        };
        self.character_id = resolved;
        self.loadout = LoadoutState::new(&char_loadout, &self.content.sim.weapons, tick_rate);
        self.ability = AbilityState::new(char_ability, &self.content.sim.abilities);
        self.prediction.clear();
        self.active_viewmodel_weapon = self.loadout.active().weapon_id;
        self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
        if self.base().is_node_ready() {
            self.mount_tp_character_rig();
            self.apply_stance_geometry_immediate(self.stance.stance());
            if self.is_local_player {
                self.sync_active_viewmodel();
            }
        }
        true
    }

    /// Verifies overhead & radial clearance against static world geometry (layer 1) before
    /// expanding from Prone/Supine/Crouch/Slide to a taller/wider capsule.
    fn check_headroom(&self, target: StanceKind) -> bool {
        self.check_headroom_at(self.base().get_global_position(), target)
    }

    /// Generalized headroom & radial capsule clearance check at an arbitrary `feet` position.
    /// Combines an inset `CapsuleShape3D` overlap query with 5 upward rays (immune to
    /// `GodotPhysics3D` hollow single-sided `CSGBox3D` trimesh blind spots).
    fn check_headroom_at(&self, feet: Vector3, target: StanceKind) -> bool {
        let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
        else {
            return true;
        };
        let target_h = self.scaled_capsule_height(target);
        let target_r = self.scaled_capsule_radius(target);
        let exclude = Array::from(&[self.base().get_rid()]);

        // 1. Inset capsule overlap check (radial expansion & thin ledges/corners)
        let probe_r = (target_r - 0.02).max(0.1);
        let mut probe = CapsuleShape3D::new_gd();
        probe.set_radius(probe_r);
        probe.set_height((target_h - 0.04).max(2.0 * probe_r));

        let center = Vector3::new(feet.x, feet.y + target_h * 0.5 + 0.02, feet.z);
        let mut shape_query = PhysicsShapeQueryParameters3D::new_gd();
        shape_query.set_shape(&probe);
        shape_query.set_transform(Transform3D::new(Basis::IDENTITY, center));
        shape_query.set_collision_mask(1);
        shape_query.set_exclude(&exclude);
        if !space_state
            .intersect_shape_ex(&shape_query)
            .max_results(1)
            .done()
            .is_empty()
        {
            return false;
        }

        // 2. Vertical underside ray checks (catches hollow CSGBox3D ConcavePolygonShape3D slabs)
        let start_y = feet.y + 0.25;
        let end_y = feet.y + target_h + 0.04;
        let r = target_r * 0.72;
        let offsets = [
            Vector2::ZERO,
            Vector2::new(r, 0.0),
            Vector2::new(-r, 0.0),
            Vector2::new(0.0, r),
            Vector2::new(0.0, -r),
        ];
        for off in offsets {
            let from = Vector3::new(feet.x + off.x, start_y, feet.z + off.y);
            let to = Vector3::new(feet.x + off.x, end_y, feet.z + off.y);
            if let Some(mut ray_query) = PhysicsRayQueryParameters3D::create(from, to) {
                ray_query.set_collision_mask(1);
                ray_query.set_exclude(&exclude);
                if !space_state.intersect_ray(&ray_query).is_empty() {
                    return false;
                }
            }
        }
        true
    }

    /// Deterministic horizontal wall-surface probe (layer 1) for wall running and wall jumping.
    fn probe_wall_contact(&self, yaw: f32) -> WallContact {
        if !self.movement.features.allow_wall_run && !self.movement.features.allow_wall_jump {
            return WallContact::default();
        }
        let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
        else {
            return WallContact::default();
        };
        let scale = self.capsule_scale();
        let feet = self.base().get_global_position();
        let origin = Vector3::new(feet.x, feet.y + 1.05 * scale, feet.z);
        let (sin_y, cos_y) = yaw.sin_cos();
        let forward = Vector3::new(-sin_y, 0.0, -cos_y);
        let right = Vector3::new(cos_y, 0.0, -sin_y);
        let diag_l = (-right + forward).normalized_or_zero();
        let diag_r = (right + forward).normalized_or_zero();
        let dirs = [-right, right, diag_l, diag_r];
        let reach = self.scaled_capsule_radius(StanceKind::Standing) + 0.38 * scale;
        let exclude = Array::from(&[self.base().get_rid()]);

        let mut best_dist = f32::MAX;
        let mut best = WallContact::default();
        for dir in dirs {
            let Some(mut query) =
                PhysicsRayQueryParameters3D::create(origin, origin + dir * reach)
            else {
                continue;
            };
            query.set_collision_mask(1);
            query.set_exclude(&exclude);
            let hit = space_state.intersect_ray(&query);
            if hit.is_empty() {
                continue;
            }
            let (Some(pos_v), Some(norm_v)) = (hit.get("position"), hit.get("normal")) else {
                continue;
            };
            let (Ok(hit_pos), Ok(hit_norm)) =
                (pos_v.try_to::<Vector3>(), norm_v.try_to::<Vector3>())
            else {
                continue;
            };
            if !hit_norm.is_finite() || hit_norm.y.abs() >= 0.28 {
                continue;
            }
            let flat_n = Vec3::new(hit_norm.x, 0.0, hit_norm.z).normalized_or_zero();
            if flat_n.length_squared() < 0.5 {
                continue;
            }
            let dist = origin.distance_to(hit_pos);
            if dist < best_dist {
                best_dist = dist;
                // Outward normal of a left wall points toward +right; right wall points toward -right.
                let right_core = Vec3::new(right.x, 0.0, right.z);
                let side = if right_core.dot(flat_n) >= 0.0 { -1 } else { 1 };
                best = WallContact {
                    normal: flat_n,
                    side,
                };
            }
        }
        best
    }

    /// Deterministic chest-wall + walkable top-ledge probe (layer 1) for mantling / vaulting.
    fn probe_ledge_mantle(&self, yaw: f32) -> LedgeProbe {
        if !self.movement.features.allow_mantle {
            return LedgeProbe::default();
        }
        let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
        else {
            return LedgeProbe::default();
        };

        let scale = self.capsule_scale();
        let feet = self.base().get_global_position();
        let (sin_y, cos_y) = yaw.sin_cos();
        let forward = Vector3::new(-sin_y, 0.0, -cos_y);
        let exclude = Array::from(&[self.base().get_rid()]);
        let reach = self.scaled_capsule_radius(StanceKind::Standing) + 0.45 * scale;

        // 1. Detect vertical wall face directly ahead at chest/waist height.
        let mut wall_hit: Option<(Vector3, Vector3)> = None;
        for probe_y in [1.05 * scale, 0.55 * scale] {
            let from = Vector3::new(feet.x, feet.y + probe_y, feet.z);
            let Some(mut q) = PhysicsRayQueryParameters3D::create(from, from + forward * reach)
            else {
                continue;
            };
            q.set_collision_mask(1);
            q.set_exclude(&exclude);
            let hit = space_state.intersect_ray(&q);
            if let (Some(pv), Some(nv)) = (hit.get("position"), hit.get("normal"))
                && let (Ok(pos), Ok(norm)) = (pv.try_to::<Vector3>(), nv.try_to::<Vector3>())
                && norm.is_finite()
                && norm.y.abs() < 0.35
                && norm.dot(forward) < -0.35
            {
                wall_hit = Some((pos, norm));
                break;
            }
        }
        let Some((wall_pos, wall_norm)) = wall_hit else {
            return LedgeProbe::default();
        };

        // 2. Step horizontally past the wall lip and raycast downward to find the walkable top surface.
        let inward = Vector3::new(-wall_norm.x, 0.0, -wall_norm.z).normalized_or_zero();
        if inward.length_squared() < 0.25 {
            return LedgeProbe::default();
        }
        let clearance = self.movement.mantle_forward_clearance * scale;
        let top_x = wall_pos.x + inward.x * clearance;
        let top_z = wall_pos.z + inward.z * clearance;
        let top_from = Vector3::new(
            top_x,
            feet.y + self.movement.mantle_max_height + 0.25,
            top_z,
        );
        let top_to = Vector3::new(
            top_x,
            feet.y + (self.movement.mantle_min_height - 0.05).max(0.05),
            top_z,
        );
        let Some(mut down_q) = PhysicsRayQueryParameters3D::create(top_from, top_to) else {
            return LedgeProbe::default();
        };
        down_q.set_collision_mask(1);
        down_q.set_exclude(&exclude);
        let top_hit = space_state.intersect_ray(&down_q);
        let (Some(tpv), Some(tnv)) = (top_hit.get("position"), top_hit.get("normal")) else {
            return LedgeProbe::default();
        };
        let (Ok(top_pos), Ok(top_norm)) = (tpv.try_to::<Vector3>(), tnv.try_to::<Vector3>())
        else {
            return LedgeProbe::default();
        };
        if !top_norm.is_finite() || top_norm.y < 0.72 {
            return LedgeProbe::default();
        }

        let dy = top_pos.y - feet.y;
        if dy < self.movement.mantle_min_height || dy > self.movement.mantle_max_height {
            return LedgeProbe::default();
        }

        let landing_stance = if self.movement.features.allow_crouch {
            StanceKind::Crouching
        } else {
            StanceKind::Standing
        };
        let landing_h = self.scaled_capsule_height(landing_stance);

        // 3. Ensure clear full-height vertical rise above current feet and clear horizontal path
        // across the ledge lip so thin parapets/walls cannot be phase-teleported through.
        let rise_from = Vector3::new(feet.x, feet.y + 0.5 * scale, feet.z);
        let rise_to = Vector3::new(feet.x, top_pos.y + landing_h, feet.z);
        if let Some(mut rise_q) = PhysicsRayQueryParameters3D::create(rise_from, rise_to) {
            rise_q.set_collision_mask(1);
            rise_q.set_exclude(&exclude);
            if !space_state.intersect_ray(&rise_q).is_empty() {
                return LedgeProbe::default();
            }
        }
        for y_off in [
            0.20 * scale,
            0.65 * scale,
            (landing_h - 0.10 * scale).max(0.40 * scale),
        ] {
            let lip_from = Vector3::new(feet.x, top_pos.y + y_off, feet.z);
            let lip_to = Vector3::new(top_x, top_pos.y + y_off, top_z);
            if let Some(mut lip_q) = PhysicsRayQueryParameters3D::create(lip_from, lip_to) {
                lip_q.set_collision_mask(1);
                lip_q.set_exclude(&exclude);
                if !space_state.intersect_ray(&lip_q).is_empty() {
                    return LedgeProbe::default();
                }
            }
        }

        let target_feet = Vector3::new(top_x, top_pos.y + 0.02, top_z);
        if !self.check_headroom_at(target_feet, landing_stance) {
            return LedgeProbe::default();
        }

        LedgeProbe {
            can_mantle: true,
            target_feet: to_core(target_feet),
        }
    }

    /// Computes wall-clipped lateral eye/camera offset for tactical leaning (layer 1).
    /// Shared by `eye_position()` (authoritative hitscan origin) and `process()` (1P camera).
    fn clipped_lean_offset(&self, yaw: f32) -> Vec3 {
        let raw = self.stance.lean_offset_vec(yaw, &self.movement);
        let raw_len = raw.length();
        if raw_len < 1e-4 {
            return Vec3::ZERO;
        }
        let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
        else {
            return raw;
        };
        let feet = self.base().get_global_position();
        let origin = Vector3::new(
            feet.x,
            feet.y + self.scaled_eye_height(self.stance.stance()),
            feet.z,
        );
        let dir = raw / raw_len;
        let wall_margin = 0.16_f32;
        let probe_end = origin + to_godot(dir * (raw_len + wall_margin));
        let Some(mut query) = PhysicsRayQueryParameters3D::create(origin, probe_end) else {
            return raw;
        };
        query.set_collision_mask(1);
        query.set_exclude(&Array::from(&[self.base().get_rid()]));
        let hit = space_state.intersect_ray(&query);
        if let Some(pos_v) = hit.get("position")
            && let Ok(hit_pos) = pos_v.try_to::<Vector3>()
        {
            let allowed = (origin.distance_to(hit_pos) - wall_margin).clamp(0.0, raw_len);
            return dir * allowed;
        }
        raw
    }

    fn sync_stance_geometry(&mut self, stance: StanceKind) {
        if stance == self.applied_stance_geom || !self.base().is_node_ready() {
            return;
        }
        self.apply_stance_geometry_immediate(stance);
    }

    fn apply_stance_geometry_immediate(&mut self, stance: StanceKind) {
        let target_h = self.scaled_capsule_height(stance);
        let target_r = self.scaled_capsule_radius(stance);

        if let Some(shape) = self.collision_shape.get_shape()
            && let Ok(mut capsule) = shape.try_cast::<CapsuleShape3D>()
        {
            if target_h < capsule.get_height() {
                capsule.set_radius(target_r);
                capsule.set_height(target_h);
            } else {
                capsule.set_height(target_h);
                capsule.set_radius(target_r);
            }
        }
        self.collision_shape
            .set_position(Vector3::new(0.0, target_h * 0.5, 0.0));

        if !self.is_local_player {
            let scaled_eye = self.scaled_eye_height(stance);
            self.head.set_position(Vector3::new(0.0, scaled_eye, 0.0));
        }

        self.applied_stance_geom = stance;
    }

    pub fn sample_local_input(
        &mut self,
        client_tick: u32,
        remote_render_tick: f64,
        allow_gameplay_input: bool,
    ) -> PlayerInputCmd {
        if !allow_gameplay_input {
            self.pending_fire = None;
            self.pending_reload = false;
            self.pending_weapon_slot = None;
            self.pending_ability = false;
            self.pending_prone = false;
            self.pending_dive = false;
            self.pending_melee = false;
            self.ads_toggled = false;
            self.crouch_toggled = false;
            self.lean_toggle_dir = 0;
            let (client_view_tick, _) = split_render_tick(remote_render_tick);
            return PlayerInputCmd {
                tick: client_tick,
                client_view_tick,
                move_right: 0.0,
                move_forward: 0.0,
                yaw: self.yaw,
                pitch: self.pitch,
                buttons: InputButtons::NONE,
                subtick_shot: None,
                weapon_switch_slot: None,
            };
        }

        let input = Input::singleton();
        let right = input.get_axis("move_left", "move_right");
        let forward = input.get_axis("move_back", "move_forward");

        let mut buttons = InputButtons::NONE;
        let jump_pressed = input.is_action_pressed("jump");
        if jump_pressed {
            buttons = buttons.union(InputButtons::JUMP);
            if self.crouch_mode == CrouchMode::Toggle {
                self.crouch_toggled = false;
            }
        }
        if input.is_action_pressed("sprint") {
            buttons = buttons.union(InputButtons::SPRINT);
        }

        let crouch_active = match self.crouch_mode {
            CrouchMode::Hold => input.is_action_pressed("crouch"),
            CrouchMode::Toggle => self.crouch_toggled,
        };
        if crouch_active {
            buttons = buttons.union(InputButtons::CROUCH);
        }

        let prone_pressed = self.pending_prone || input.is_action_pressed("prone");
        self.pending_prone = false;
        if prone_pressed {
            buttons = buttons.union(InputButtons::PRONE);
        }

        let dive_pressed = self.pending_dive || input.is_action_pressed("dive");
        self.pending_dive = false;
        if dive_pressed {
            buttons = buttons.union(InputButtons::DIVE);
        }

        let (lean_left_active, lean_right_active) = match self.lean_mode {
            LeanMode::Hold => (
                input.is_action_pressed("lean_left") || self.lean_toggle_dir < 0,
                input.is_action_pressed("lean_right") || self.lean_toggle_dir > 0,
            ),
            LeanMode::Toggle => (self.lean_toggle_dir < 0, self.lean_toggle_dir > 0),
        };
        if lean_left_active {
            buttons = buttons.union(InputButtons::LEAN_LEFT);
        }
        if lean_right_active {
            buttons = buttons.union(InputButtons::LEAN_RIGHT);
        }

        let melee_pressed = self.pending_melee || input.is_action_pressed("quick_melee");
        self.pending_melee = false;
        if melee_pressed {
            buttons = buttons.union(InputButtons::MELEE);
        }

        let reload_pressed = self.pending_reload || input.is_action_pressed("reload");
        self.pending_reload = false;
        if reload_pressed {
            buttons = buttons.union(InputButtons::RELOAD);
        }

        let ability_pressed = self.pending_ability || input.is_action_pressed("ability_primary");
        self.pending_ability = false;
        if ability_pressed {
            buttons = buttons.union(InputButtons::ABILITY_PRIMARY);
        }

        let weapon_switch_slot = self.pending_weapon_slot.take();
        if weapon_switch_slot.is_some() {
            buttons = buttons.union(InputButtons::WEAPON_SWITCH);
        }

        let ads_active = match self.ads_mode {
            AdsMode::Hold => input.is_action_pressed("aim"),
            AdsMode::Toggle => self.ads_toggled,
        };
        if ads_active {
            buttons = buttons.union(InputButtons::ADS);
        }

        let (mut client_view_tick, default_view_frac) = split_render_tick(remote_render_tick);
        let subtick_shot = if let Some(captured) = self.pending_fire.take() {
            buttons = buttons.union(InputButtons::FIRE);
            client_view_tick = captured.view_tick;
            Some(captured.shot)
        } else if input.get_mouse_mode() == MouseMode::CAPTURED && input.is_action_pressed("fire") {
            buttons = buttons.union(InputButtons::FIRE);
            Some(SubTickShot {
                fire_frac: 0,
                view_frac: default_view_frac,
                aim_yaw: self.yaw,
                aim_pitch: self.pitch,
            })
        } else {
            None
        };

        PlayerInputCmd {
            tick: client_tick,
            client_view_tick,
            move_right: right,
            move_forward: forward,
            yaw: self.yaw,
            pitch: self.pitch,
            buttons,
            subtick_shot,
            weapon_switch_slot,
        }
    }

    /// Advances deterministic `StanceState`, `AbilityState`, and `LoadoutState` by one 64 Hz tick.
    pub fn step_combat_and_ability_tick(
        &mut self,
        cmd: PlayerInputCmd,
        allow_combat: bool,
        grounded_override: Option<bool>,
    ) -> CombatStepOutcome {
        self.step_combat_and_ability_tick_ex(cmd, allow_combat, grounded_override, false)
    }

    /// Advances timers on a starved server tick without injecting synthetic trigger/ability/stance
    /// release edges.
    pub fn step_combat_and_ability_tick_starved(
        &mut self,
        cmd: PlayerInputCmd,
        allow_combat: bool,
        grounded_override: Option<bool>,
    ) -> CombatStepOutcome {
        self.step_combat_and_ability_tick_ex(cmd, allow_combat, grounded_override, true)
    }

    fn step_combat_and_ability_tick_ex(
        &mut self,
        cmd: PlayerInputCmd,
        allow_combat: bool,
        grounded_override: Option<bool>,
        is_starved: bool,
    ) -> CombatStepOutcome {
        let (out, interrupted_ads, cleared_crouch_toggle) = self.step_combat_and_ability_tick_inner(
            cmd,
            allow_combat,
            grounded_override,
            is_starved,
        );
        if out.loadout.started_reload
            || out.loadout.started_holster
            || out.loadout.switched_slot
            || interrupted_ads
            || self.loadout.active().is_sprinting
        {
            self.ads_toggled = false;
        }
        if cleared_crouch_toggle {
            self.crouch_toggled = false;
        }
        if self.is_local_player {
            if self.loadout.active().weapon_id != self.active_viewmodel_weapon {
                self.sync_active_viewmodel();
            }
            if out.triggered_quick_melee {
                let active = self.loadout.active();
                let spec = self.content.sim.weapons.spec_or_default(active.weapon_id);
                self.viewmodel_rig.trigger_weapon_bash(spec);
                self.fp_anim.trigger_bash();
            } else if out.loadout.fired.is_some() {
                let active = self.loadout.active();
                let spec = self.content.sim.weapons.spec_or_default(active.weapon_id);
                self.viewmodel_rig.trigger_shot_kick(spec, active.ads_alpha);
                self.fp_anim.trigger_fire();
            }
            if out.triggered_dash {
                self.fp_anim.trigger_dash();
            }
        }
        if let Some(ab_id) = out.triggered_ability
            && let Some(clip) = self
                .content
                .ability_assets_for(ab_id)
                .and_then(|a| a.anim_clip.as_deref())
        {
            self.tp_anim.play_ability_clip(clip);
        }
        out
    }

    fn clear_movement_tick_latches(&mut self) {
        self.pending_ability_impulse = None;
        self.pending_slide_boost = None;
        self.pending_dive_velocity = None;
        self.pending_wall_jump_velocity = None;
        self.pending_mantle_pos = None;
        self.force_ground_jump_this_tick = false;
        self.trigger_air_jump_this_tick = false;
        self.suppress_jump_this_tick = false;
    }

    fn step_combat_and_ability_tick_inner(
        &mut self,
        cmd: PlayerInputCmd,
        allow_combat: bool,
        grounded_override: Option<bool>,
        is_starved: bool,
    ) -> (CombatStepOutcome, bool, bool) {
        self.clear_movement_tick_latches();
        self.ability_speed_scale = 1.0;

        if !self.is_alive() {
            return (
                CombatStepOutcome {
                    loadout: LoadoutStepOutcome {
                        active_weapon_id: self.loadout.active().weapon_id,
                        ..LoadoutStepOutcome::default()
                    },
                    ..CombatStepOutcome::default()
                },
                false,
                false,
            );
        }

        let tick_rate = self.content.sim.sim.tick_rate;
        let is_grounded = grounded_override.unwrap_or_else(|| self.base().is_on_floor());
        let cur_vel = to_core(self.base().get_velocity());
        let horiz_speed = PMove::horizontal_speed(cur_vel);
        let horiz_vel_dir = Vec3::new(cur_vel.x, 0.0, cur_vel.z).normalized_or_zero();
        let wish_dir = PMove::compute_wish_direction(cmd.move_right, cmd.move_forward, cmd.yaw);
        let look_forward = PMove::compute_look_direction(cmd.yaw, 0.0);
        let feet_pos = to_core(self.base().get_global_position());

        // 0. Step deterministic stance, parkour, lean & universal quick-melee state machine first
        let stance = self.stance.stance();
        let feat = self.movement.features;
        let skip_headroom = stance == StanceKind::Standing
            || (stance == StanceKind::Mantling && self.stance.mantle_ticks_left > 1)
            || (stance == StanceKind::Diving
                && (!is_grounded
                    || self.stance.dive_air_grace_ticks > 1
                    || feat.allow_prone
                    || (self.stance.dive_is_backward && feat.allow_supine)));
        let (can_stand, can_crouch) = if skip_headroom {
            (true, true)
        } else {
            let stand_ok = self.check_headroom(StanceKind::Standing);
            let crouch_ok = stand_ok
                || (!stance.is_low_prone() && stance != StanceKind::Diving)
                || self.check_headroom(StanceKind::Crouching);
            (stand_ok, crouch_ok)
        };

        let wall = if !is_starved
            && (!is_grounded || stance == StanceKind::WallRunning)
            && matches!(stance, StanceKind::Standing | StanceKind::WallRunning)
        {
            self.probe_wall_contact(cmd.yaw)
        } else {
            WallContact::default()
        };
        let ledge = if !is_starved
            && feat.allow_mantle
            && matches!(
                stance,
                StanceKind::Standing | StanceKind::Crouching | StanceKind::WallRunning
            )
            && (cmd.buttons.contains(InputButtons::JUMP) || self.stance.jump_buffer_ticks_left > 0)
        {
            self.probe_ledge_mantle(cmd.yaw)
        } else {
            LedgeProbe::default()
        };

        let sprint_allowed = feat.allow_sprint && cmd.buttons.contains(InputButtons::SPRINT);

        let stance_out = if is_starved {
            self.stance.step_starved_tick_with_movement(
                is_grounded,
                can_stand,
                can_crouch,
                horiz_speed,
                tick_rate,
                &self.movement,
            )
        } else {
            self.stance.step_tick_with_movement(
                StanceInput {
                    crouch: cmd.buttons.contains(InputButtons::CROUCH),
                    prone: cmd.buttons.contains(InputButtons::PRONE),
                    sprint: sprint_allowed,
                    jump: cmd.buttons.contains(InputButtons::JUMP),
                    melee: cmd.buttons.contains(InputButtons::MELEE),
                    dive: cmd.buttons.contains(InputButtons::DIVE),
                    lean_left: cmd.buttons.contains(InputButtons::LEAN_LEFT),
                    lean_right: cmd.buttons.contains(InputButtons::LEAN_RIGHT),
                    is_grounded,
                    allow_combat,
                    can_stand,
                    can_crouch,
                    horiz_speed,
                    vertical_vel: cur_vel.y,
                    move_forward: cmd.move_forward,
                    yaw: cmd.yaw,
                    feet_pos,
                    horiz_velocity_dir: horiz_vel_dir,
                    wish_dir,
                    look_forward,
                    wall,
                    ledge,
                },
                tick_rate,
                &self.movement,
            )
        };
        self.sync_stance_geometry(self.stance.stance());
        if stance_out.interrupt_ads {
            self.loadout.cancel_ads();
        }
        if stance_out.interrupt_reload {
            self.loadout.cancel_reload();
        }
        self.pending_slide_boost = stance_out.slide_boost_velocity;
        self.pending_dive_velocity = stance_out.dive_launch_velocity;
        self.pending_wall_jump_velocity = stance_out.wall_jump_velocity;
        self.pending_mantle_pos = stance_out.mantle_position;
        self.force_ground_jump_this_tick = stance_out.triggered_buffered_or_coyote_jump;
        self.trigger_air_jump_this_tick = stance_out.triggered_air_jump;
        self.suppress_jump_this_tick = stance_out.suppress_jump;

        // 1. Step deterministic ability state machine (may interrupt ADS/reload or emit impulse)
        let stance_allows_combat = self.stance.stance().allows_combat();
        let ability_out = if is_starved {
            self.ability
                .step_starved_tick(&self.content.sim.abilities, tick_rate)
        } else {
            self.ability.step_tick(
                &self.content.sim.abilities,
                AbilityInput {
                    activate: cmd.buttons.contains(InputButtons::ABILITY_PRIMARY),
                    allow_combat: allow_combat && stance_allows_combat,
                    is_grounded,
                    wish_dir,
                    look_forward,
                },
                tick_rate,
            )
        };
        if ability_out.interrupt_ads {
            self.loadout.cancel_ads();
        }
        if ability_out.interrupt_reload {
            self.loadout.cancel_reload();
        }
        let triggered_dash = ability_out.impulse_velocity.is_some();
        let triggered_ability = ability_out.activated.then_some(self.ability.ability_id);
        self.pending_ability_impulse = ability_out.impulse_velocity;
        self.ability_speed_scale = ability_out.speed_multiplier;

        // 2. Step deterministic loadout & active weapon state machine
        let speed_ratio = horiz_speed / self.content.sim.sim.max_ground_speed.max(0.1);
        let melee_busy = self.stance.is_melee_active();
        let weapon_input = WeaponInput {
            fire: cmd.buttons.contains(InputButtons::FIRE),
            ads: cmd.buttons.contains(InputButtons::ADS)
                && !ability_out.interrupt_ads
                && !stance_out.interrupt_ads
                && !melee_busy
                && stance_allows_combat,
            reload: cmd.buttons.contains(InputButtons::RELOAD)
                && !melee_busy
                && stance_allows_combat,
            sprint: sprint_allowed && !melee_busy,
            move_forward: cmd.move_forward,
            move_right: cmd.move_right,
            speed_ratio,
            is_grounded,
            allow_combat: allow_combat && !melee_busy && stance_allows_combat,
            allow_omni_sprint: self.movement.features.allow_omni_sprint,
            stance: self.stance.stance(),
        };
        let loadout_out = if is_starved {
            self.loadout.step_starved_tick(
                &self.content.sim.weapons,
                self.peer_id,
                cmd.tick,
                weapon_input,
                tick_rate,
            )
        } else {
            let requested_slot =
                if !melee_busy && stance_allows_combat && cmd.buttons.contains(InputButtons::WEAPON_SWITCH)
                {
                    cmd.weapon_switch_slot
                } else {
                    None
                };
            self.loadout.step_tick(
                &self.content.sim.weapons,
                self.peer_id,
                cmd.tick,
                weapon_input,
                requested_slot,
                tick_rate,
            )
        };
        let cleared_crouch_toggle = stance_out.slide_cancel_jump
            || stance_out.started_dive
            || stance_out.started_mantle
            || self.stance.stance().is_low_prone();
        (
            CombatStepOutcome {
                loadout: loadout_out,
                triggered_quick_melee: stance_out.triggered_melee,
                triggered_dash,
                triggered_ability,
                started_slide: stance_out.started_slide,
                started_dive: stance_out.started_dive,
                landed_from_dive: stance_out.landed_from_dive,
                started_wall_run: stance_out.started_wall_run,
                triggered_wall_jump: stance_out.triggered_wall_jump,
                started_mantle: stance_out.started_mantle,
                triggered_air_jump: stance_out.triggered_air_jump,
            },
            ability_out.interrupt_ads || stance_out.interrupt_ads,
            cleared_crouch_toggle,
        )
    }

    /// Executes one deterministic movement + collision step using the shared PMove solver,
    /// active `MovementConfig`, weapon & character mobility multipliers, stance/parkour state,
    /// and ability impulse.
    pub fn simulate_movement_tick(
        &mut self,
        input: PlayerInputCmd,
        dt: f32,
        grounded_override: Option<bool>,
    ) {
        if !self.is_alive() {
            self.clear_movement_tick_latches();
            self.base_mut().set_velocity(Vector3::ZERO);
            return;
        }

        self.yaw = input.yaw;
        self.set_pitch(input.pitch);
        self.apply_look_angles();

        if let Some(mantle_pos) = self.pending_mantle_pos.take() {
            self.clear_movement_tick_latches();
            self.base_mut().set_global_position(to_godot(mantle_pos));
            self.base_mut().set_velocity(Vector3::ZERO);
            return;
        }

        let is_grounded = grounded_override.unwrap_or_else(|| self.base().is_on_floor());
        let floor_normal = if is_grounded {
            let n = to_core(self.base().get_floor_normal());
            if n.length_squared() > 0.25 {
                n
            } else {
                Vec3::new(0.0, 1.0, 0.0)
            }
        } else {
            Vec3::new(0.0, 1.0, 0.0)
        };
        let cur_vel = to_core(self.base().get_velocity());
        let active = self.loadout.active();
        let spec = self.content.sim.weapons.spec_or_default(active.weapon_id);
        let mut mobility = active.mobility_factors(spec);
        if mobility.is_sprinting && self.movement.features.allow_omni_sprint {
            mobility.strafe_speed_scale =
                mobility.strafe_speed_scale.max(mobility.forward_speed_scale * 0.92);
        }
        let ab_scale = self.ability_speed_scale.max(0.1) * self.character_spec().move_speed_scale;
        mobility.forward_speed_scale *= ab_scale;
        mobility.strafe_speed_scale *= ab_scale;

        let mut move_input = input;
        if self.suppress_jump_this_tick {
            move_input.buttons = InputButtons::from_bits_truncate(
                move_input.buttons.bits() & !InputButtons::JUMP.bits(),
            );
            self.suppress_jump_this_tick = false;
        }
        let force_ground_jump = std::mem::take(&mut self.force_ground_jump_this_tick);
        let trigger_air_jump = std::mem::take(&mut self.trigger_air_jump_this_tick);

        let mut next_vel = if let Some(wall_vel) = self.pending_wall_jump_velocity.take() {
            wall_vel
        } else if let Some(dive_vel) = self.pending_dive_velocity.take() {
            dive_vel
        } else if let Some(boost) = self.pending_slide_boost.take() {
            Vec3::new(boost.x, cur_vel.y.max(0.0), boost.z)
        } else {
            PMove::step_velocity_with_movement(
                cur_vel,
                is_grounded,
                move_input,
                dt,
                &self.content.sim.sim,
                mobility,
                self.stance.stance(),
                floor_normal,
                self.stance.wall_run_normal,
                force_ground_jump,
                trigger_air_jump,
                &self.movement,
            )
        };

        if let Some(impulse) = self.pending_ability_impulse.take() {
            next_vel.x = impulse.x;
            next_vel.z = impulse.z;
            next_vel.y = next_vel.y.max(0.0) + impulse.y;
        }

        self.base_mut().set_velocity(to_godot(next_vel));
        self.base_mut().move_and_slide();
    }

    /// Applies look angles during match freeze-time (`Countdown` / `PostMatch`) while zeroing velocity.
    pub fn apply_frozen_look(&mut self, input: PlayerInputCmd) {
        self.clear_movement_tick_latches();
        self.crouch_toggled = false;
        self.lean_toggle_dir = 0;
        if !self.is_alive() {
            return;
        }
        self.yaw = input.yaw;
        self.set_pitch(input.pitch);
        self.apply_look_angles();
        self.base_mut().set_velocity(Vector3::ZERO);
    }

    pub fn apply_jump_pad(&mut self, launch_speed: f32) -> bool {
        if !self.is_alive() {
            return false;
        }
        let mut vel = self.base().get_velocity();
        if vel.y < launch_speed {
            vel.y = launch_speed;
            self.base_mut().set_velocity(vel);
            return true;
        }
        false
    }

    /// Applies damage on the authoritative server. Returns `true` if this hit killed the player.
    pub fn apply_damage(&mut self, damage: i32) -> bool {
        let LifeState::Alive { health } = self.life else {
            return false;
        };
        let next_hp = (health - damage).max(0);
        if next_hp <= 0 {
            let respawn_ticks = self.content.sim.sim.respawn_delay_ticks;
            self.base_mut().set_velocity(Vector3::ZERO);
            self.stance.reset_for_spawn();
            self.sync_stance_geometry(self.stance.stance());
            self.reset_weapon_latches();
            self.deaths += 1;
            self.set_life_state(LifeState::Dead { respawn_ticks });
            true
        } else {
            self.life = LifeState::Alive { health: next_hp };
            false
        }
    }

    pub fn respawn_at(&mut self, spawn_pos: Vector3) {
        let tick_rate = self.content.sim.sim.tick_rate;
        let max_health = self.character_spec().max_health;
        self.base_mut().set_global_position(spawn_pos);
        self.base_mut().set_velocity(Vector3::ZERO);
        self.loadout
            .reset_for_spawn(&self.content.sim.weapons, tick_rate);
        self.ability.reset_for_spawn(&self.content.sim.abilities);
        self.stance.reset_for_spawn();
        self.sync_stance_geometry(self.stance.stance());
        self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
        self.smooth_lean_offset = 0.0;
        self.smooth_camera_roll = 0.0;
        self.reset_weapon_latches();
        if self.is_local_player {
            self.sync_active_viewmodel();
        }
        self.set_life_state(LifeState::Alive { health: max_health });
    }

    fn reset_weapon_latches(&mut self) {
        self.pending_fire = None;
        self.pending_reload = false;
        self.pending_weapon_slot = None;
        self.pending_ability = false;
        self.clear_movement_tick_latches();
        self.pending_prone = false;
        self.pending_dive = false;
        self.pending_melee = false;
        self.ability_speed_scale = 1.0;
        self.ads_toggled = false;
        self.crouch_toggled = false;
        self.lean_toggle_dir = 0;
        self.viewmodel_rig.reset();
        self.fp_anim.reset();
        self.footstep_cadence.reset();
    }

    pub fn reset_for_match(&mut self, spawn_pos: Vector3) {
        self.kills = 0;
        self.deaths = 0;
        self.prediction.clear();
        self.respawn_at(spawn_pos);
    }

    pub fn reset_client_for_round(&mut self) {
        let tick_rate = self.content.sim.sim.tick_rate;
        self.prediction.clear();
        self.loadout
            .reset_for_spawn(&self.content.sim.weapons, tick_rate);
        self.ability.reset_for_spawn(&self.content.sim.abilities);
        self.stance.reset_for_spawn();
        self.sync_stance_geometry(self.stance.stance());
        self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
        self.smooth_lean_offset = 0.0;
        self.smooth_camera_roll = 0.0;
        self.reset_weapon_latches();
        if self.is_local_player {
            self.sync_active_viewmodel();
        }
    }

    pub fn set_camera_current(&mut self, current: bool) {
        if !self.base().is_node_ready() {
            return;
        }
        if let Some(mut cam) = self.base().try_get_node_as::<Camera3D>("Head/Camera3D") {
            cam.set_current(current);
        }
    }

    pub fn apply_user_settings(&mut self, settings: &UserSettings) {
        self.mouse_sensitivity = settings.effective_mouse_rad_per_px();
        self.ads_mode = settings.ads_mode;
        self.crouch_mode = settings.crouch_mode;
        self.lean_mode = settings.lean_mode;
        self.ads_sens_scale = settings.ads_sens_scale;
        if self.ads_mode == AdsMode::Hold {
            self.ads_toggled = false;
        }
        if self.crouch_mode == CrouchMode::Hold {
            self.crouch_toggled = false;
        }
        if self.lean_mode == LeanMode::Hold {
            self.lean_toggle_dir = 0;
        }
        self.invert_y = settings.invert_y;
        self.fov_deg = settings.fov_deg;
        if self.base().is_node_ready()
            && let Some(mut cam) = self.base().try_get_node_as::<Camera3D>("Head/Camera3D")
        {
            cam.set_fov(self.fov_deg);
        }
    }

    pub fn camera_fov(&self) -> f32 {
        if self.base().is_node_ready()
            && let Some(cam) = self.base().try_get_node_as::<Camera3D>("Head/Camera3D")
        {
            return cam.get_fov();
        }
        self.fov_deg
    }

    /// Must be called inside `_physics_process` so `move_and_slide()` replays use the fixed sim delta.
    /// Returns `true` when client prediction diverged and required rollback + input replay.
    pub fn apply_server_reconciliation(
        &mut self,
        snapshot: PlayerSnapshot,
        dt: f32,
        allow_movement: bool,
        allow_combat: bool,
    ) -> bool {
        let tick_rate = self.content.sim.sim.tick_rate;
        let was_alive = self.is_alive();
        let died_since_last = snapshot.deaths != self.deaths;
        self.kills = snapshot.kills;
        self.deaths = snapshot.deaths;
        let character_changed = self.set_character_id(snapshot.character_id);
        self.set_life_state(LifeState::from_status(snapshot.is_alive, snapshot.health));

        if !snapshot.is_alive || !was_alive || died_since_last || character_changed {
            self.base_mut().set_global_position(to_godot(snapshot.position));
            self.base_mut().set_velocity(if snapshot.is_alive {
                to_godot(snapshot.velocity)
            } else {
                Vector3::ZERO
            });
            self.loadout
                .reset_for_spawn(&self.content.sim.weapons, tick_rate);
            self.loadout.apply_active_snapshot(
                snapshot.weapon,
                &self.content.sim.weapons,
                tick_rate,
            );
            self.ability.reset_for_spawn(&self.content.sim.abilities);
            self.ability.apply_snapshot_state(
                snapshot.ability,
                &self.content.sim.abilities,
                tick_rate,
            );
            self.stance.reset_for_spawn();
            self.stance.apply_snapshot_state(
                snapshot.stance,
                tick_rate,
                &self.movement.stance,
            );
            self.sync_stance_geometry(self.stance.stance());
            self.smooth_eye_height = self.scaled_eye_height(self.stance.stance());
            self.smooth_lean_offset = 0.0;
            self.smooth_camera_roll = 0.0;
            self.reset_weapon_latches();
            if self.is_local_player {
                self.sync_active_viewmodel();
            }
            self.prediction.clear();
            return false;
        }

        if self.mode != ControlMode::LocalPredicted {
            return false;
        }

        let ReconcileOutcome::CorrectionNeeded {
            replay_inputs,
            acked_loadout,
            acked_ability,
            acked_stance,
            ..
        } = self.prediction.reconcile_with_full_state(
            snapshot.last_processed_input_tick,
            snapshot.position,
            snapshot.velocity,
            snapshot.weapon,
            snapshot.ability,
            snapshot.stance,
        )
        else {
            return false;
        };

        let saved_yaw = self.yaw;
        let saved_pitch = self.pitch;

        self.base_mut().set_global_position(to_godot(snapshot.position));
        self.base_mut().set_velocity(to_godot(snapshot.velocity));
        if let Some(loadout) = acked_loadout {
            self.loadout = loadout;
        }
        self.loadout.apply_active_snapshot(
            snapshot.weapon,
            &self.content.sim.weapons,
            tick_rate,
        );
        if let Some(ability) = acked_ability {
            self.ability = ability;
        }
        self.ability.apply_snapshot_state(
            snapshot.ability,
            &self.content.sim.abilities,
            tick_rate,
        );
        let had_matching_stance = if let Some(stance) = acked_stance {
            self.stance = *stance;
            self.stance.stance == snapshot.stance.stance
        } else {
            self.stance = StanceState::new();
            false
        };
        self.stance.apply_snapshot_state(
            snapshot.stance,
            tick_rate,
            &self.movement.stance,
        );
        if !had_matching_stance && snapshot.stance.stance.is_low_prone() {
            self.stance.sync_prone_anchor_for_yaw(snapshot.yaw);
        }
        self.sync_stance_geometry(self.stance.stance());

        for (i, cmd) in replay_inputs.into_iter().enumerate() {
            let grounded_seed = (i == 0).then_some(snapshot.is_grounded);
            self.step_combat_and_ability_tick_inner(cmd, allow_combat, grounded_seed, false);
            if allow_movement {
                self.simulate_movement_tick(cmd, dt, grounded_seed);
            } else {
                self.apply_frozen_look(cmd);
            }
            let pos = to_core(self.base().get_global_position());
            let vel = to_core(self.base().get_velocity());
            self.prediction.update_frame_with_full_state(
                cmd.tick,
                pos,
                vel,
                self.loadout.clone(),
                self.ability,
                self.stance,
            );
        }

        self.yaw = saved_yaw;
        self.pitch = saved_pitch;
        self.apply_look_angles();
        if self.is_local_player && self.loadout.active().weapon_id != self.active_viewmodel_weapon {
            self.sync_active_viewmodel();
        }
        true
    }

    pub fn apply_remote_snapshot(&mut self, snapshot: PlayerSnapshot) {
        let tick_rate = self.content.sim.sim.tick_rate;
        let had_history = !self.interpolator.is_empty();
        let prev_ability = self.ability.to_snapshot_state();
        self.kills = snapshot.kills;
        self.deaths = snapshot.deaths;
        self.set_character_id(snapshot.character_id);
        self.loadout.apply_active_snapshot(
            snapshot.weapon,
            &self.content.sim.weapons,
            tick_rate,
        );
        self.ability.apply_snapshot_state(
            snapshot.ability,
            &self.content.sim.abilities,
            tick_rate,
        );
        self.stance.apply_snapshot_state(
            snapshot.stance,
            tick_rate,
            &self.movement.stance,
        );
        let ability_triggered = had_history
            && snapshot.is_alive
            && ((prev_ability.phase_kind == trigger_core::ABILITY_PHASE_READY
                && snapshot.ability.phase_kind != trigger_core::ABILITY_PHASE_READY)
                || (snapshot.ability.ability_id == prev_ability.ability_id
                    && snapshot.ability.charges < prev_ability.charges));
        if ability_triggered
            && let Some(clip) = self
                .content
                .ability_assets_for(snapshot.ability.ability_id)
                .and_then(|a| a.anim_clip.as_deref())
                .map(str::to_string)
        {
            self.tp_anim.play_ability_clip(&clip);
        }
        if !had_history {
            self.remote_is_grounded = snapshot.is_grounded;
            self.set_life_state(LifeState::from_status(snapshot.is_alive, snapshot.health));
            self.sync_stance_geometry(snapshot.stance.stance);
            self.tp_anim.update_pose(
                snapshot.is_alive,
                snapshot.is_grounded,
                snapshot.stance.stance,
                PMove::horizontal_speed(snapshot.velocity),
                snapshot.pitch,
                snapshot.stance.lean_amount(),
                snapshot.stance.wall_run_side,
                snapshot.weapon.weapon_id,
            );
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
        self.remote_is_grounded = pose.is_grounded;
        let horiz_speed = PMove::horizontal_speed(pose.velocity);

        if !pose.is_alive {
            self.tp_anim.update_pose(
                false,
                pose.is_grounded,
                pose.stance,
                0.0,
                pose.pitch,
                0.0,
                0,
                pose.weapon_id,
            );
            return;
        }

        self.base_mut().set_global_position(to_godot(pose.position));
        self.base_mut().set_velocity(to_godot(pose.velocity));
        self.yaw = pose.yaw;
        self.pitch = pose.pitch;
        self.stance.stance = pose.stance;
        self.stance.lean_amount = pose.lean_amount;
        self.stance.wall_run_side = pose.wall_run_side;
        self.sync_stance_geometry(pose.stance);
        self.apply_look_angles();
        self.tp_anim.update_pose(
            true,
            pose.is_grounded,
            pose.stance,
            horiz_speed,
            pose.pitch,
            pose.lean_amount,
            pose.wall_run_side,
            pose.weapon_id,
        );
    }

    pub fn set_life_state(&mut self, life: LifeState) {
        let was_alive = self.is_alive();
        self.life = life;
        let alive = self.is_alive();
        self.collision_shape.set_disabled(!alive);
        if self.is_local_player {
            self.weapon_pivot.set_visible(alive);
            self.tp_anim.set_visible(false);
        } else {
            // Keep remote 3P mannequin visible on death so the `Death` collapse clip plays out.
            self.tp_anim.set_visible(true);
            if was_alive != alive {
                let speed = if alive {
                    PMove::horizontal_speed(to_core(self.base().get_velocity()))
                } else {
                    0.0
                };
                self.tp_anim.update_pose(
                    alive,
                    self.remote_is_grounded,
                    self.stance.stance(),
                    speed,
                    self.pitch,
                    self.stance.lean_amount,
                    self.stance.wall_run_side,
                    self.loadout.active().weapon_id,
                );
            }
        }
    }

    /// Synchronizes 3P mannequin animation & grounded state for non-local `ServerAuthoritative`
    /// players on a Host & Play server (where `update_remote_interpolation` is not called).
    pub fn sync_server_tp_visual(&mut self) {
        if self.is_local_player || !self.base().is_node_ready() {
            return;
        }
        let alive = self.is_alive();
        let grounded = self.base().is_on_floor();
        self.remote_is_grounded = grounded;
        let speed = if alive {
            PMove::horizontal_speed(to_core(self.base().get_velocity()))
        } else {
            0.0
        };
        self.tp_anim.update_pose(
            alive,
            grounded,
            self.stance.stance(),
            speed,
            self.pitch,
            self.stance.lean_amount,
            self.stance.wall_run_side,
            self.loadout.active().weapon_id,
        );
    }

    /// Triggers the 50 deg vFOV viewmodel-projected 1P muzzle flash anchored directly to the
    /// active firearm's `Muzzle` node (visible for >= 2 rendered frames and ~65 ms).
    pub fn trigger_fp_muzzle_flash(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        let active_id = self.active_viewmodel_weapon;
        if self.content.sim.weapons.spec_or_default(active_id).is_melee() {
            return;
        }
        self.fp_flash_spin = (self.fp_flash_spin + 73.0) % 360.0;
        self.fp_flash_timer = 0.065;
        self.fp_flash_min_frames = 2;
        if let Some(pair) = self.weapon_rigs.get_mut(&active_id)
            && let Some(flash) = &mut pair.fp_flash
        {
            flash.set_rotation_degrees(Vector3::new(0.0, 0.0, self.fp_flash_spin));
            flash.set_visible(true);
        }
    }

    fn tick_fp_muzzle_flash(&mut self, dt: f32) {
        if self.fp_flash_timer <= 0.0 && self.fp_flash_min_frames == 0 {
            return;
        }
        self.fp_flash_timer = (self.fp_flash_timer - dt).max(0.0);
        self.fp_flash_min_frames = self.fp_flash_min_frames.saturating_sub(1);
        if self.fp_flash_timer <= 0.0 && self.fp_flash_min_frames == 0 {
            self.hide_all_fp_muzzle_flashes();
        }
    }

    fn hide_all_fp_muzzle_flashes(&mut self) {
        self.fp_flash_timer = 0.0;
        self.fp_flash_min_frames = 0;
        for pair in self.weapon_rigs.values_mut() {
            if let Some(flash) = &mut pair.fp_flash {
                flash.set_visible(false);
            }
        }
    }

    /// Advances stride-distance footstep cadence; returns `Some((stance, world_feet_pos))` on step.
    pub fn step_footstep(&mut self, dt: f32) -> Option<(StanceKind, Vector3)> {
        if !self.is_alive() || !self.base().is_node_ready() {
            self.footstep_cadence.reset();
            return None;
        }
        let is_grounded = if self.is_local_player {
            self.base().is_on_floor()
        } else {
            self.remote_is_grounded
        };
        let horiz_speed = PMove::horizontal_speed(to_core(self.base().get_velocity()));
        let stance = self.stance.stance();
        if self.footstep_cadence.step(dt, horiz_speed, is_grounded, stance) {
            Some((stance, self.base().get_global_position()))
        } else {
            None
        }
    }

    #[inline]
    pub fn eye_position(&self) -> Vector3 {
        let base = self.base().get_global_position()
            + Vector3::new(0.0, self.scaled_eye_height(self.stance.stance()), 0.0);
        base + to_godot(self.clipped_lean_offset(self.yaw))
    }

    pub fn muzzle_world_position(&self) -> Option<Vector3> {
        if !self.is_alive() {
            return None;
        }
        if self.is_local_player {
            self.viewmodel_rig.muzzle_world_position()
        } else {
            self.tp_anim.muzzle_world_position()
        }
    }

    fn sync_active_viewmodel(&mut self) {
        self.hide_all_fp_muzzle_flashes();
        let active_id = self.loadout.active().weapon_id;
        let spec = self.content.sim.weapons.spec_or_default(active_id);
        let hip_offset = self
            .content
            .weapon_assets_for(active_id)
            .map_or([0.0, 0.0, 0.0], |a| a.viewmodel.hip_offset);
        for (&wid, pair) in &mut self.weapon_rigs {
            let show = wid == active_id;
            if let Some(arms) = &mut pair.arms {
                arms.set_visible(show);
            }
            pair.weapon.set_visible(show);
        }
        if let Some(active_pair) = self.weapon_rigs.get(&active_id) {
            let as_node = active_pair.weapon.clone().upcast::<Node>();
            self.viewmodel_rig
                .bind_weapon_anchors(&as_node, spec, hip_offset);
        }
        let is_equipping = matches!(self.loadout.active().phase, WeaponPhase::Equipping { .. });
        self.fp_anim
            .set_active_weapon(active_id, is_equipping, spec.handling.draw_sec);
        self.active_viewmodel_weapon = active_id;
    }

    fn setup_viewmodel_materials_and_validate(&mut self) {
        self.viewmodel_rig.capture_hip_pose(&self.weapon_pivot);

        let shader = try_load::<Shader>("res://assets/shaders/viewmodel_clay.gdshader").ok();
        if shader.is_none() {
            godot_warn!(
                "[Viewmodel] Could not load `res://assets/shaders/viewmodel_clay.gdshader`; keeping GLB clay material."
            );
        }
        let flash_shader = try_load::<Shader>("res://assets/shaders/viewmodel_flash.gdshader").ok();
        let flash_mat = flash_shader.as_ref().map(|s| {
            let mut mat = ShaderMaterial::new_gd();
            mat.set_shader(s);
            mat.set_shader_parameter(
                "flash_color",
                &Color::from_rgba(1.0, 0.80, 0.30, 0.95).to_variant(),
            );
            mat
        });

        let make_clay_mat = |rgba: [f32; 4]| -> Option<Gd<ShaderMaterial>> {
            shader.as_ref().map(|s| {
                let mut mat = ShaderMaterial::new_gd();
                mat.set_shader(s);
                mat.set_shader_parameter(
                    "albedo_color",
                    &Color::from_rgba(rgba[0], rgba[1], rgba[2], rgba[3]).to_variant(),
                );
                mat
            })
        };
        let arms_clay_mat = make_clay_mat([0.68, 0.67, 0.65, 1.0]);

        const REQUIRED_ANCHORS: &[&str] = &[
            "Muzzle",
            "EjectPort",
            "IronSightAim",
            "OpticMount",
            "LeftHandGrip",
            "RightHandGrip",
            "MagWell",
        ];
        const REQUIRED_BONES: &[&str] = &[
            "ArmsRoot",
            "WeaponAttach",
            "UpperArm_L",
            "Forearm_L",
            "Hand_L",
            "UpperArm_R",
            "Forearm_R",
            "Hand_R",
        ];

        let content = Arc::clone(&self.content);
        let mut mounted_rigs: HashMap<WeaponId, WeaponViewmodelPair> = HashMap::new();

        for spec in content.sim.weapons.specs() {
            let Some(assets) = content.weapon_assets_for(spec.id) else {
                continue;
            };
            let weapon_scene_path = assets.viewmodel.scene.as_str();
            let Ok(weapon_scene) = try_load::<PackedScene>(weapon_scene_path) else {
                godot_warn!(
                    "[Viewmodel] Could not load 1P weapon scene `{weapon_scene_path}` for `{}`.",
                    spec.slug
                );
                continue;
            };
            let Some(mut weapon) = weapon_scene
                .instantiate()
                .and_then(|n| n.try_cast::<Node3D>().ok())
            else {
                godot_warn!(
                    "[Viewmodel] Weapon scene `{weapon_scene_path}` for `{}` did not instantiate as Node3D.",
                    spec.slug
                );
                continue;
            };
            let weapon_name = format!("Weapon_{}", spec.slug);
            weapon.set_name(&weapon_name);
            let orig_local = weapon.get_transform();

            for anchor in REQUIRED_ANCHORS {
                if weapon.try_get_node_as::<Node3D>(*anchor).is_none() {
                    godot_warn!(
                        "[Viewmodel] Missing Asset Contract anchor `{anchor}` on {weapon_name}."
                    );
                }
            }

            let base_mat = assets
                .viewmodel
                .clay_material
                .as_ref()
                .and_then(|cm| make_clay_mat(cm.base_color));
            let accent_mat_owned = assets.viewmodel.clay_material.as_ref().and_then(|cm| {
                let mesh_name = cm.accent_mesh.as_deref()?;
                let rgba = cm.accent_color?;
                Some((mesh_name, make_clay_mat(rgba)))
            });
            let accent_ref = accent_mat_owned
                .as_ref()
                .map(|(name, mat)| (*name, mat.as_ref()));

            let weapon_node = weapon.clone().upcast::<Node>();
            Self::configure_viewmodel_subtree(&weapon_node, base_mat.as_ref(), accent_ref);

            // Attach a 50 deg vFOV viewmodel-aligned 1P muzzle flash directly to the firearm's Muzzle anchor
            let fp_flash = if !spec.is_melee()
                && let Some(mut muzzle) = weapon.try_get_node_as::<Node3D>("Muzzle")
            {
                let mut flash_root = Node3D::new_alloc();
                flash_root.set_name("FpMuzzleFlash");
                flash_root.set_visible(false);
                let s = assets.viewmodel.muzzle_flash_scale;
                let fin_sizes = [
                    Vector3::new(0.14 * s, 0.026 * s, 0.026 * s),
                    Vector3::new(0.026 * s, 0.14 * s, 0.026 * s),
                    Vector3::new(0.024 * s, 0.024 * s, 0.16 * s),
                ];
                for size in fin_sizes {
                    let mut box_mesh = BoxMesh::new_gd();
                    box_mesh.set_size(size);
                    let mut mi = MeshInstance3D::new_alloc();
                    mi.set_mesh(&box_mesh);
                    mi.set_cast_shadows_setting(ShadowCastingSetting::OFF);
                    if let Some(mat) = &flash_mat {
                        mi.set_material_override(mat);
                    }
                    flash_root.add_child(&mi);
                }
                flash_root.set_position(Vector3::new(0.0, 0.0, -0.05 * s));
                muzzle.add_child(&flash_root);
                Some(flash_root)
            } else {
                None
            };

            let mut attached_to_socket = false;
            let arms_path = assets.viewmodel.fp_arms_scene.as_str();
            let arms_opt = if arms_path.is_empty() {
                None
            } else if let Some(mut arms_root) = try_load::<PackedScene>(arms_path)
                .ok()
                .and_then(|s| s.instantiate())
                .and_then(|n| n.try_cast::<Node3D>().ok())
            {
                let arms_name = format!("FpArms_{}", spec.slug);
                arms_root.set_name(&arms_name);
                self.weapon_pivot.add_child(&arms_root);

                let arms_node = arms_root.clone().upcast::<Node>();
                let arms_override = assets
                    .viewmodel
                    .clay_material
                    .as_ref()
                    .and(arms_clay_mat.as_ref());
                Self::configure_viewmodel_subtree(&arms_node, arms_override, None);

                if let Some(mut skeleton) = find_first_descendant::<Skeleton3D>(&arms_node) {
                    for bone in REQUIRED_BONES {
                        if skeleton.find_bone(*bone) < 0 {
                            godot_warn!(
                                "[Viewmodel] Missing FP arms Asset Contract bone `{bone}` on {arms_name}."
                            );
                        }
                    }

                    let weapon_attach_idx = skeleton.find_bone("WeaponAttach");
                    if weapon_attach_idx >= 0 {
                        let rest = skeleton.get_bone_global_rest(weapon_attach_idx);
                        let mut socket = BoneAttachment3D::new_alloc();
                        socket.set_name("WeaponSocket");
                        socket.set_bone_name("WeaponAttach");
                        skeleton.add_child(&socket);
                        socket.add_child(&weapon);
                        weapon.set_transform(rest.affine_inverse() * orig_local);
                        attached_to_socket = true;
                    }
                } else {
                    godot_warn!("[Viewmodel] Missing Skeleton3D inside {arms_name}.");
                }

                if let Some(anim_player) = find_first_descendant::<AnimationPlayer>(&arms_node) {
                    self.fp_anim
                        .register_weapon_player(spec.id, anim_player, &arms_name);
                }
                Some(arms_root)
            } else {
                godot_warn!(
                    "[Viewmodel] Could not instantiate FP arms scene `{arms_path}` for `{}`.",
                    spec.slug
                );
                None
            };

            if !attached_to_socket {
                self.weapon_pivot.add_child(&weapon);
            }

            mounted_rigs.insert(
                spec.id,
                WeaponViewmodelPair {
                    arms: arms_opt,
                    weapon,
                    fp_flash,
                },
            );
        }

        self.weapon_rigs = mounted_rigs;
        self.sync_active_viewmodel();
    }

    fn configure_viewmodel_subtree(
        node: &Gd<Node>,
        vm_mat: Option<&Gd<ShaderMaterial>>,
        accent: Option<(&str, Option<&Gd<ShaderMaterial>>)>,
    ) {
        if let Ok(mut mesh) = node.clone().try_cast::<MeshInstance3D>() {
            mesh.set_cast_shadows_setting(ShadowCastingSetting::OFF);
            let chosen = accent
                .filter(|(target, _)| mesh.get_name() == *target)
                .and_then(|(_, mat)| mat)
                .or(vm_mat);
            if let Some(mat) = chosen {
                mesh.set_material_override(mat);
            }
        }
        for child in node.get_children().iter_shared() {
            Self::configure_viewmodel_subtree(&child, vm_mat, accent);
        }
    }
}
