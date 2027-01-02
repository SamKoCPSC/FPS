use std::collections::HashMap;

use trigger_core::{
    AbilityId, AbilityInput, AbilityState, AdsMode, BASE_MOUSE_SENS_RAD_PER_PX,
    ClientPredictionBuffer, CrouchMode, DEFAULT_ADS_SENS_SCALE, InputButtons, LoadoutState,
    LoadoutStepOutcome, PMove, PlayerInputCmd, PlayerSnapshot, ReconcileOutcome, SimConfig,
    SnapshotInterpolator, StanceConfig, StanceInput, StanceKind, StanceState, SubTickShot,
    TEAM_ALPHA, TEAM_BRAVO, TEAM_FFA, TeamId, UserSettings, Vec3, WeaponId, WeaponInput,
    WeaponPhase,
};
use godot::classes::geometry_instance_3d::ShadowCastingSetting;
use godot::classes::input::MouseMode;
use godot::classes::{
    AnimationPlayer, BoneAttachment3D, BoxMesh, Camera3D, CapsuleShape3D, CharacterBody3D,
    CollisionShape3D, Engine, ICharacterBody3D, Input, InputEvent, InputEventKey,
    InputEventMouseButton, InputEventMouseMotion, MeshInstance3D, Node, Node3D,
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
    pub started_slide: bool,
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
    suppress_jump_this_tick: bool,
    ability_speed_scale: f32,
    ads_toggled: bool,
    crouch_toggled: bool,
    pending_prone: bool,
    pending_melee: bool,
    applied_stance_geom: StanceKind,
    smooth_eye_height: f32,
    smooth_slide_roll: f32,
    viewmodel_rig: ViewmodelRig,
    fp_anim: FpAnimDriver,
    tp_anim: TpAnimDriver,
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
        Self {
            mouse_sensitivity: BASE_MOUSE_SENS_RAD_PER_PX,
            ads_mode: AdsMode::default(),
            crouch_mode: CrouchMode::default(),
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
                health: SimConfig::DEFAULT.max_health,
            },
            kills: 0,
            deaths: 0,
            loadout: LoadoutState::default_loadout(SimConfig::DEFAULT.tick_rate),
            ability: AbilityState::new(AbilityId::TacticalDash),
            stance: StanceState::new(),
            last_processed_input_tick: 0,
            prediction: ClientPredictionBuffer::new(SimConfig::DEFAULT),
            interpolator: SnapshotInterpolator::new(32),
            latest_render_tick: 0.0,
            pending_fire: None,
            pending_reload: false,
            pending_weapon_slot: None,
            pending_ability: false,
            pending_ability_impulse: None,
            pending_slide_boost: None,
            suppress_jump_this_tick: false,
            ability_speed_scale: 1.0,
            ads_toggled: false,
            crouch_toggled: false,
            pending_prone: false,
            pending_melee: false,
            applied_stance_geom: StanceKind::Standing,
            smooth_eye_height: StanceKind::Standing.eye_height(),
            smooth_slide_roll: 0.0,
            viewmodel_rig: ViewmodelRig::default(),
            fp_anim: FpAnimDriver::default(),
            tp_anim: TpAnimDriver::default(),
            footstep_cadence: FootstepCadence::default(),
            remote_is_grounded: true,
            fp_flash_timer: 0.0,
            fp_flash_min_frames: 0,
            fp_flash_spin: 0.0,
            weapon_rigs: HashMap::new(),
            active_viewmodel_weapon: WeaponId::AssaultRifle,
            head: OnReady::from_node("Head"),
            weapon_pivot: OnReady::from_node("Head/Camera3D/WeaponPivot"),
            collision_shape: OnReady::from_node("CollisionShape3D"),
            base,
        }
    }

    fn ready(&mut self) {
        // Run `process()` after default-priority (0) AnimationPlayers so additive 3P Chest aim
        // pitch composes cleanly on top of the evaluated clip instead of being overwritten.
        self.base_mut().set_process_priority(10);

        // Duplicate shared scene SubResources per player so stance collider resizing stays isolated.
        if let Some(shape) = self.collision_shape.get_shape()
            && let Ok(capsule) = shape.duplicate_resource().try_cast::<CapsuleShape3D>()
        {
            self.collision_shape.set_shape(&capsule);
        }

        if let Some(tp_root) = self.base().try_get_node_as::<Node3D>("TpMannequin") {
            self.tp_anim.bind_from_root(tp_root, !self.is_local_player);
        }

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

        self.smooth_eye_height = self.stance.eye_height();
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
            self.tp_anim.apply_post_anim_aim_pitch();
            return;
        }
        if !self.is_alive() {
            self.hide_all_fp_muzzle_flashes();
            return;
        }
        let dt = (delta as f32).clamp(0.0, 0.05);
        self.tick_fp_muzzle_flash(dt);

        let target_eye = self.stance.eye_height();
        let eye_follow = (1.0 - (-dt * 16.0).exp()).clamp(0.0, 1.0);
        self.smooth_eye_height += (target_eye - self.smooth_eye_height) * eye_follow;
        self.head
            .set_position(Vector3::new(0.0, self.smooth_eye_height, 0.0));

        let target_roll = if self.stance.is_sliding() { 0.075 } else { 0.0 };
        let roll_follow = (1.0 - (-dt * 14.0).exp()).clamp(0.0, 1.0);
        self.smooth_slide_roll += (target_roll - self.smooth_slide_roll) * roll_follow;
        self.apply_look_angles();

        let Some(mut cam) = self.base().try_get_node_as::<Camera3D>("Head/Camera3D") else {
            return;
        };
        let horiz_speed = PMove::horizontal_speed(to_core(self.base().get_velocity()));
        let is_grounded = self.base().is_on_floor();
        let weapon = *self.loadout.active();
        let stance = self.stance.stance();
        let base_fov = self.fov_deg;
        let has_skeletal = self.fp_anim.has_clips_for(weapon.weapon_id);
        self.fp_anim.update(dt, &weapon, self.is_alive());
        self.viewmodel_rig.update(
            dt,
            &mut self.weapon_pivot,
            &mut cam,
            base_fov,
            &weapon,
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
            let max_p = SimConfig::DEFAULT.max_pitch_rad;
            (
                (self.pitch + active.recoil_pitch_rad).clamp(-max_p, max_p),
                active.recoil_yaw_rad,
                self.smooth_slide_roll,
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
        GString::from(self.loadout.active().spec().name)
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
        i32::from(self.ability.spec().max_charges)
    }

    #[func]
    pub fn get_ability_cooldown_sec(&self) -> f32 {
        self.ability.cooldown_sec_remaining(SimConfig::DEFAULT.tick_rate)
    }

    #[func]
    pub fn get_ability_is_active(&self) -> bool {
        self.ability.is_active()
    }

    #[func]
    pub fn get_spread_deg(&self) -> f32 {
        let horiz_speed = PMove::horizontal_speed(to_core(self.base().get_velocity()));
        let speed_ratio = horiz_speed / SimConfig::DEFAULT.max_ground_speed.max(0.1);
        let active = self.loadout.active();
        active.current_spread_deg_with_stance(
            active.spec(),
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
        self.stance.eye_height()
    }

    #[func]
    pub fn get_capsule_height(&self) -> f32 {
        self.stance.capsule_height()
    }

    #[func]
    pub fn get_capsule_radius(&self) -> f32 {
        self.stance.capsule_radius()
    }

    #[func]
    pub fn get_is_sliding(&self) -> bool {
        self.stance.is_sliding()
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
            self.pitch = pitch.clamp(-SimConfig::DEFAULT.max_pitch_rad, SimConfig::DEFAULT.max_pitch_rad);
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

    /// Client-only test hook to trigger universal Quick Melee (`V` — weapon bash) on the next tick.
    #[func]
    pub fn queue_quick_melee(&mut self) {
        if !self.is_local_player || !self.is_alive() {
            return;
        }
        self.pending_melee = true;
    }

    /// Client-only test hook to latch a deterministic sub-tick shot for the next 64 Hz tick.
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
        self.pending_fire = Some(PendingSubTickFire {
            view_tick: resolved_view_tick,
            shot: SubTickShot {
                fire_frac: fire_frac.clamp(0, 255) as u8,
                view_frac: resolved_view_frac,
                aim_yaw,
                aim_pitch: aim_pitch.clamp(
                    -SimConfig::DEFAULT.max_pitch_rad,
                    SimConfig::DEFAULT.max_pitch_rad,
                ),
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
        let color = match self.team_id {
            TEAM_ALPHA => Color::from_rgb(0.16, 0.62, 0.96),
            TEAM_BRAVO => Color::from_rgb(0.95, 0.45, 0.14),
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

    /// Verifies overhead & radial clearance against static world geometry (layer 1) before
    /// expanding from Prone/Crouch/Slide to a taller/wider capsule.
    /// Combines an inset `CapsuleShape3D` overlap query (radial/wall/ledge clearance) with 5
    /// upward rays (immune to `GodotPhysics3D` hollow single-sided `CSGBox3D` trimesh blind spots).
    fn check_headroom(&self, target: StanceKind) -> bool {
        let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
        else {
            return true;
        };
        let target_h = target.capsule_height();
        let target_r = target.capsule_radius();
        let feet = self.base().get_global_position();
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

    fn sync_stance_geometry(&mut self, stance: StanceKind) {
        if stance == self.applied_stance_geom || !self.base().is_node_ready() {
            return;
        }
        self.apply_stance_geometry_immediate(stance);
    }

    fn apply_stance_geometry_immediate(&mut self, stance: StanceKind) {
        let target_h = stance.capsule_height();
        let target_r = stance.capsule_radius();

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
            self.head
                .set_position(Vector3::new(0.0, stance.eye_height(), 0.0));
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
            self.pending_melee = false;
            self.ads_toggled = false;
            self.crouch_toggled = false;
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
                self.viewmodel_rig.trigger_weapon_bash(active.spec());
                self.fp_anim.trigger_bash();
            } else if out.loadout.fired.is_some() {
                let active = self.loadout.active();
                self.viewmodel_rig
                    .trigger_shot_kick(active.spec(), active.ads_alpha);
                self.fp_anim.trigger_fire();
            }
            if out.triggered_dash {
                self.fp_anim.trigger_dash();
            }
        }
        out
    }

    fn step_combat_and_ability_tick_inner(
        &mut self,
        cmd: PlayerInputCmd,
        allow_combat: bool,
        grounded_override: Option<bool>,
        is_starved: bool,
    ) -> (CombatStepOutcome, bool, bool) {
        self.pending_ability_impulse = None;
        self.pending_slide_boost = None;
        self.suppress_jump_this_tick = false;
        self.ability_speed_scale = 1.0;

        if !self.is_alive() {
            return (
                CombatStepOutcome {
                    loadout: LoadoutStepOutcome {
                        active_weapon_id: self.loadout.active().weapon_id,
                        ..LoadoutStepOutcome::default()
                    },
                    triggered_quick_melee: false,
                    triggered_dash: false,
                    started_slide: false,
                },
                false,
                false,
            );
        }

        let tick_rate = SimConfig::DEFAULT.tick_rate;
        let is_grounded = grounded_override.unwrap_or_else(|| self.base().is_on_floor());
        let cur_vel = to_core(self.base().get_velocity());
        let horiz_speed = PMove::horizontal_speed(cur_vel);
        let horiz_vel_dir = Vec3::new(cur_vel.x, 0.0, cur_vel.z).normalized_or_zero();
        let wish_dir = PMove::compute_wish_direction(cmd.move_right, cmd.move_forward, cmd.yaw);
        let look_forward = PMove::compute_look_direction(cmd.yaw, 0.0);

        // 0. Step deterministic stance & universal quick-melee state machine first
        let (can_stand, can_crouch) = if self.stance.stance() == StanceKind::Standing {
            (true, true)
        } else {
            let stand_ok = self.check_headroom(StanceKind::Standing);
            let crouch_ok = stand_ok
                || self.stance.stance() != StanceKind::Prone
                || self.check_headroom(StanceKind::Crouching);
            (stand_ok, crouch_ok)
        };

        let stance_out = if is_starved {
            self.stance.step_starved_tick(
                is_grounded,
                can_stand,
                can_crouch,
                horiz_speed,
                tick_rate,
                &StanceConfig::DEFAULT,
            )
        } else {
            self.stance.step_tick(
                StanceInput {
                    crouch: cmd.buttons.contains(InputButtons::CROUCH),
                    prone: cmd.buttons.contains(InputButtons::PRONE),
                    sprint: cmd.buttons.contains(InputButtons::SPRINT),
                    jump: cmd.buttons.contains(InputButtons::JUMP),
                    melee: cmd.buttons.contains(InputButtons::MELEE),
                    is_grounded,
                    allow_combat,
                    can_stand,
                    can_crouch,
                    horiz_speed,
                    horiz_velocity_dir: horiz_vel_dir,
                    wish_dir,
                    look_forward,
                },
                tick_rate,
                &StanceConfig::DEFAULT,
            )
        };
        self.sync_stance_geometry(self.stance.stance());
        if stance_out.interrupt_ads {
            self.loadout.cancel_ads();
        }
        if stance_out.interrupt_reload {
            self.loadout.cancel_reload();
        }
        let started_slide = stance_out.slide_boost_velocity.is_some();
        self.pending_slide_boost = stance_out.slide_boost_velocity;
        self.suppress_jump_this_tick = stance_out.suppress_jump;

        // 1. Step deterministic ability state machine (may interrupt ADS/reload or emit impulse)
        let ability_out = if is_starved {
            self.ability.step_starved_tick(tick_rate)
        } else {
            self.ability.step_tick(
                AbilityInput {
                    activate: cmd.buttons.contains(InputButtons::ABILITY_PRIMARY),
                    allow_combat,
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
        self.pending_ability_impulse = ability_out.impulse_velocity;
        self.ability_speed_scale = ability_out.speed_multiplier;

        // 2. Step deterministic loadout & active weapon state machine
        let speed_ratio = horiz_speed / SimConfig::DEFAULT.max_ground_speed.max(0.1);
        let melee_busy = self.stance.is_melee_active();
        let weapon_input = WeaponInput {
            fire: cmd.buttons.contains(InputButtons::FIRE),
            ads: cmd.buttons.contains(InputButtons::ADS)
                && !ability_out.interrupt_ads
                && !stance_out.interrupt_ads
                && !melee_busy,
            reload: cmd.buttons.contains(InputButtons::RELOAD) && !melee_busy,
            sprint: cmd.buttons.contains(InputButtons::SPRINT) && !melee_busy,
            move_forward: cmd.move_forward,
            move_right: cmd.move_right,
            speed_ratio,
            is_grounded,
            allow_combat: allow_combat && !melee_busy,
            stance: self.stance.stance(),
        };
        let loadout_out = if is_starved {
            self.loadout
                .step_starved_tick(self.peer_id, cmd.tick, weapon_input, tick_rate)
        } else {
            let requested_slot =
                if !melee_busy && cmd.buttons.contains(InputButtons::WEAPON_SWITCH) {
                    cmd.weapon_switch_slot
                } else {
                    None
                };
            self.loadout.step_tick(
                self.peer_id,
                cmd.tick,
                weapon_input,
                requested_slot,
                tick_rate,
            )
        };
        let cleared_crouch_toggle =
            stance_out.slide_cancel_jump || matches!(self.stance.stance(), StanceKind::Prone);
        (
            CombatStepOutcome {
                loadout: loadout_out,
                triggered_quick_melee: stance_out.triggered_melee,
                triggered_dash,
                started_slide,
            },
            ability_out.interrupt_ads || stance_out.interrupt_ads,
            cleared_crouch_toggle,
        )
    }

    /// Executes one deterministic movement + collision step using the shared PMove solver,
    /// current weapon mobility multipliers, active stance (crouch/slide/prone), and ability impulse.
    pub fn simulate_movement_tick(
        &mut self,
        input: PlayerInputCmd,
        dt: f32,
        grounded_override: Option<bool>,
    ) {
        if !self.is_alive() {
            self.pending_ability_impulse = None;
            self.pending_slide_boost = None;
            self.suppress_jump_this_tick = false;
            self.base_mut().set_velocity(Vector3::ZERO);
            return;
        }

        self.yaw = input.yaw;
        self.set_pitch(input.pitch);
        self.apply_look_angles();

        let is_grounded = grounded_override.unwrap_or_else(|| self.base().is_on_floor());
        let cur_vel = to_core(self.base().get_velocity());
        let active = self.loadout.active();
        let mut mobility = active.mobility_factors(active.spec());
        let ab_scale = self.ability_speed_scale.max(0.1);
        mobility.forward_speed_scale *= ab_scale;
        mobility.strafe_speed_scale *= ab_scale;

        let mut move_input = input;
        if self.suppress_jump_this_tick {
            move_input.buttons = InputButtons::from_bits_truncate(
                move_input.buttons.bits() & !InputButtons::JUMP.bits(),
            );
            self.suppress_jump_this_tick = false;
        }

        let mut next_vel = if let Some(boost) = self.pending_slide_boost.take() {
            Vec3::new(boost.x, cur_vel.y.max(0.0), boost.z)
        } else {
            PMove::step_velocity_with_stance(
                cur_vel,
                is_grounded,
                move_input,
                dt,
                &SimConfig::DEFAULT,
                mobility,
                self.stance.stance(),
                &StanceConfig::DEFAULT,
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
        self.pending_ability_impulse = None;
        self.pending_slide_boost = None;
        self.suppress_jump_this_tick = false;
        self.crouch_toggled = false;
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
            self.base_mut().set_velocity(Vector3::ZERO);
            self.stance.reset_for_spawn();
            self.sync_stance_geometry(self.stance.stance());
            self.reset_weapon_latches();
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
        self.loadout.reset_for_spawn(SimConfig::DEFAULT.tick_rate);
        self.ability.reset_for_spawn();
        self.stance.reset_for_spawn();
        self.sync_stance_geometry(self.stance.stance());
        self.smooth_eye_height = self.stance.eye_height();
        self.smooth_slide_roll = 0.0;
        self.reset_weapon_latches();
        if self.is_local_player {
            self.sync_active_viewmodel();
        }
        self.set_life_state(LifeState::Alive {
            health: SimConfig::DEFAULT.max_health,
        });
    }

    fn reset_weapon_latches(&mut self) {
        self.pending_fire = None;
        self.pending_reload = false;
        self.pending_weapon_slot = None;
        self.pending_ability = false;
        self.pending_ability_impulse = None;
        self.pending_slide_boost = None;
        self.suppress_jump_this_tick = false;
        self.pending_prone = false;
        self.pending_melee = false;
        self.ability_speed_scale = 1.0;
        self.ads_toggled = false;
        self.crouch_toggled = false;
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
        self.prediction.clear();
        self.loadout.reset_for_spawn(SimConfig::DEFAULT.tick_rate);
        self.ability.reset_for_spawn();
        self.stance.reset_for_spawn();
        self.sync_stance_geometry(self.stance.stance());
        self.smooth_eye_height = self.stance.eye_height();
        self.smooth_slide_roll = 0.0;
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
        self.ads_sens_scale = settings.ads_sens_scale;
        if self.ads_mode == AdsMode::Hold {
            self.ads_toggled = false;
        }
        if self.crouch_mode == CrouchMode::Hold {
            self.crouch_toggled = false;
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

    /// Must be called inside `_physics_process` so `move_and_slide()` replays use the fixed 64 Hz delta.
    /// Returns `true` when client prediction diverged and required rollback + input replay.
    pub fn apply_server_reconciliation(
        &mut self,
        snapshot: PlayerSnapshot,
        dt: f32,
        allow_movement: bool,
        allow_combat: bool,
    ) -> bool {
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
            self.loadout.reset_for_spawn(SimConfig::DEFAULT.tick_rate);
            self.loadout
                .apply_active_snapshot(snapshot.weapon, SimConfig::DEFAULT.tick_rate);
            self.ability.reset_for_spawn();
            self.ability
                .apply_snapshot_state(snapshot.ability, SimConfig::DEFAULT.tick_rate);
            self.stance.reset_for_spawn();
            self.stance.apply_snapshot_state(
                snapshot.stance,
                SimConfig::DEFAULT.tick_rate,
                &StanceConfig::DEFAULT,
            );
            self.sync_stance_geometry(self.stance.stance());
            self.smooth_eye_height = self.stance.eye_height();
            self.smooth_slide_roll = 0.0;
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
        self.loadout
            .apply_active_snapshot(snapshot.weapon, SimConfig::DEFAULT.tick_rate);
        if let Some(ability) = acked_ability {
            self.ability = ability;
        }
        self.ability
            .apply_snapshot_state(snapshot.ability, SimConfig::DEFAULT.tick_rate);
        if let Some(stance) = acked_stance {
            self.stance = stance;
        }
        self.stance.apply_snapshot_state(
            snapshot.stance,
            SimConfig::DEFAULT.tick_rate,
            &StanceConfig::DEFAULT,
        );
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
        self.kills = snapshot.kills;
        self.deaths = snapshot.deaths;
        self.loadout
            .apply_active_snapshot(snapshot.weapon, SimConfig::DEFAULT.tick_rate);
        self.ability
            .apply_snapshot_state(snapshot.ability, SimConfig::DEFAULT.tick_rate);
        self.stance.apply_snapshot_state(
            snapshot.stance,
            SimConfig::DEFAULT.tick_rate,
            &StanceConfig::DEFAULT,
        );
        if self.interpolator.is_empty() {
            self.remote_is_grounded = snapshot.is_grounded;
            self.set_life_state(LifeState::from_status(snapshot.is_alive, snapshot.health));
            self.sync_stance_geometry(snapshot.stance.stance);
            self.tp_anim.update_pose(
                snapshot.is_alive,
                snapshot.is_grounded,
                snapshot.stance.stance,
                PMove::horizontal_speed(snapshot.velocity),
                snapshot.pitch,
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
                pose.weapon_id,
            );
            return;
        }

        self.base_mut().set_global_position(to_godot(pose.position));
        self.base_mut().set_velocity(to_godot(pose.velocity));
        self.yaw = pose.yaw;
        self.pitch = pose.pitch;
        self.stance.stance = pose.stance;
        self.sync_stance_geometry(pose.stance);
        self.apply_look_angles();
        self.tp_anim.update_pose(
            true,
            pose.is_grounded,
            pose.stance,
            horiz_speed,
            pose.pitch,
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
        if active_id.spec().is_melee() {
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
        self.base().get_global_position() + Vector3::new(0.0, self.stance.eye_height(), 0.0)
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
        let active_id = self.loadout.active().weapon_id;
        let spec = active_id.spec();
        self.hide_all_fp_muzzle_flashes();
        for (&wid, pair) in &mut self.weapon_rigs {
            let show = wid == active_id;
            if let Some(arms) = &mut pair.arms {
                arms.set_visible(show);
            }
            pair.weapon.set_visible(show);
        }
        if let Some(active_pair) = self.weapon_rigs.get(&active_id) {
            let as_node = active_pair.weapon.clone().upcast::<Node>();
            self.viewmodel_rig.bind_weapon_anchors(&as_node, spec);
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

        let make_clay_mat = |color: Color| -> Option<Gd<ShaderMaterial>> {
            shader.as_ref().map(|s| {
                let mut mat = ShaderMaterial::new_gd();
                mat.set_shader(s);
                mat.set_shader_parameter("albedo_color", &color.to_variant());
                mat
            })
        };

        let rifle_mat = make_clay_mat(Color::from_rgba(0.60, 0.59, 0.57, 1.0));
        let pistol_slide_mat = make_clay_mat(Color::from_rgba(0.32, 0.34, 0.38, 1.0));
        let pistol_frame_mat = make_clay_mat(Color::from_rgba(0.46, 0.48, 0.52, 1.0));
        let knife_blade_mat = make_clay_mat(Color::from_rgba(0.76, 0.79, 0.84, 1.0));
        let knife_handle_mat = make_clay_mat(Color::from_rgba(0.33, 0.35, 0.39, 1.0));
        let arms_mat = make_clay_mat(Color::from_rgba(0.68, 0.67, 0.65, 1.0));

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

        let rig_specs = [
            (
                WeaponId::AssaultRifle,
                "AssaultRifleBlockout",
                "FpArmsRifle",
                rifle_mat.as_ref(),
                None,
            ),
            (
                WeaponId::Pistol,
                "PistolBlockout",
                "FpArmsPistol",
                pistol_frame_mat.as_ref(),
                Some(("Pistol_Slide", pistol_slide_mat.as_ref())),
            ),
            (
                WeaponId::Knife,
                "KnifeBlockout",
                "FpArmsKnife",
                knife_handle_mat.as_ref(),
                Some(("Knife_Blade", knife_blade_mat.as_ref())),
            ),
        ];

        let mut mounted_rigs: HashMap<WeaponId, WeaponViewmodelPair> = HashMap::new();
        for (weapon_id, weapon_name, arms_name, base_mat, accent_mat) in rig_specs {
            let Some(mut weapon) = self.weapon_pivot.try_get_node_as::<Node3D>(weapon_name) else {
                godot_warn!(
                    "[Viewmodel] Missing expected node `Head/Camera3D/WeaponPivot/{weapon_name}`."
                );
                continue;
            };
            for anchor in REQUIRED_ANCHORS {
                if weapon.try_get_node_as::<Node3D>(*anchor).is_none() {
                    godot_warn!(
                        "[Viewmodel] Missing Asset Contract anchor `{anchor}` on {weapon_name}."
                    );
                }
            }
            let weapon_node = weapon.clone().upcast::<Node>();
            Self::configure_viewmodel_subtree(&weapon_node, base_mat, accent_mat);

            // Attach a 50 deg vFOV viewmodel-aligned 1P muzzle flash directly to the firearm's Muzzle anchor
            let fp_flash = if !weapon_id.spec().is_melee()
                && let Some(mut muzzle) = weapon.try_get_node_as::<Node3D>("Muzzle")
            {
                let mut flash_root = Node3D::new_alloc();
                flash_root.set_name("FpMuzzleFlash");
                flash_root.set_visible(false);
                let s = if weapon_id == WeaponId::Pistol { 0.72 } else { 1.0 };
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

            let arms_opt = if let Some(arms_root) =
                self.weapon_pivot.try_get_node_as::<Node3D>(arms_name)
            {
                let arms_node = arms_root.clone().upcast::<Node>();
                Self::configure_viewmodel_subtree(&arms_node, arms_mat.as_ref(), None);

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
                        let socket_node = socket.upcast::<Node>();

                        let orig_local = weapon.get_transform();
                        weapon
                            .reparent_ex(&socket_node)
                            .keep_global_transform(false)
                            .done();
                        weapon.set_transform(rest.affine_inverse() * orig_local);
                    }
                } else {
                    godot_warn!("[Viewmodel] Missing Skeleton3D inside {arms_name}.");
                }

                if let Some(anim_player) = find_first_descendant::<AnimationPlayer>(&arms_node) {
                    self.fp_anim
                        .register_weapon_player(weapon_id, anim_player, arms_name);
                }
                Some(arms_root)
            } else {
                godot_warn!(
                    "[Viewmodel] Missing expected node `Head/Camera3D/WeaponPivot/{arms_name}`."
                );
                None
            };

            mounted_rigs.insert(
                weapon_id,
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
