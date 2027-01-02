use trigger_core::{StanceKind, WeaponId, WeaponPhase, WeaponSpec, WeaponState};
use godot::classes::{Camera3D, Node, Node3D};
use godot::prelude::*;

/// Purely visual procedural first-person viewmodel rig.
///
/// Reads Asset Contract anchors (`IronSightAim`, `Muzzle`) from the weapon scene to compute exact
/// iron-sight ADS alignment, smooth FOV zoom, spring-damped recoil kick, mouse sway, movement bob,
/// sprint & slide cant, draw raise, reload tilt, knife slash, and firearm weapon-bash lunge
/// without owning any gameplay authority.
pub struct ViewmodelRig {
    hip_pos: Vector3,
    hip_offset: Vector3,
    hip_rot: Vector3,
    ads_pos: Vector3,
    muzzle_node: Option<Gd<Node3D>>,

    smooth_ads: f32,
    sway: Vector2,
    bob_phase: f32,
    sprint_blend: f32,
    slide_blend: f32,
    recoil_z: f32,
    recoil_z_vel: f32,
    recoil_pitch: f32,
    recoil_pitch_vel: f32,
    recoil_roll: f32,
    recoil_roll_vel: f32,
    kick_sign: f32,
    melee_slash_timer: f32,
    melee_slash_sign: f32,
    bash_timer: f32,
}

impl Default for ViewmodelRig {
    fn default() -> Self {
        Self {
            hip_pos: Vector3::new(0.125, -0.118, -0.22),
            hip_offset: Vector3::ZERO,
            hip_rot: Vector3::new(0.0, 0.026_177, 0.0),
            ads_pos: Vector3::new(0.0, -0.062, -0.154),
            muzzle_node: None,
            smooth_ads: 0.0,
            sway: Vector2::ZERO,
            bob_phase: 0.0,
            sprint_blend: 0.0,
            slide_blend: 0.0,
            recoil_z: 0.0,
            recoil_z_vel: 0.0,
            recoil_pitch: 0.0,
            recoil_pitch_vel: 0.0,
            recoil_roll: 0.0,
            recoil_roll_vel: 0.0,
            kick_sign: 1.0,
            melee_slash_timer: 0.0,
            melee_slash_sign: 1.0,
            bash_timer: 0.0,
        }
    }
}

impl ViewmodelRig {
    /// Captures the authored hipfire pivot transform once during `ready()`.
    pub fn capture_hip_pose(&mut self, pivot: &Gd<Node3D>) {
        self.hip_pos = pivot.get_position();
        self.hip_rot = pivot.get_rotation();
    }

    /// Resolves `IronSightAim` & `Muzzle` anchors from the active weapon scene without clobbering
    /// the authored hipfire pivot pose.
    pub fn bind_weapon_anchors(&mut self, weapon_root: &Gd<Node>, spec: &WeaponSpec) {
        self.melee_slash_timer = 0.0;
        self.bash_timer = 0.0;
        self.hip_offset = match spec.id {
            WeaponId::AssaultRifle => Vector3::ZERO,
            WeaponId::Pistol => Vector3::new(-0.028, 0.028, -0.075),
            WeaponId::Knife => Vector3::new(-0.032, 0.048, -0.070),
        };
        if let Some(sight) = weapon_root.try_get_node_as::<Node3D>("IronSightAim") {
            self.ads_pos =
                compute_ads_pivot_pos(sight.get_position(), spec.handling.ads_eye_relief_m);
        }
        self.muzzle_node = weapon_root.try_get_node_as::<Node3D>("Muzzle");
    }

    pub fn add_look_sway(&mut self, rel_x: f32, rel_y: f32) {
        if !rel_x.is_finite() || !rel_y.is_finite() {
            return;
        }
        self.sway.x = (self.sway.x - rel_x * 0.00018).clamp(-0.028, 0.028);
        self.sway.y = (self.sway.y + rel_y * 0.00014).clamp(-0.022, 0.022);
    }

    pub fn trigger_shot_kick(&mut self, spec: &WeaponSpec, ads_alpha: f32) {
        if spec.is_melee() {
            self.melee_slash_timer = 0.28;
            self.melee_slash_sign = -self.melee_slash_sign;
            return;
        }
        let (kick_z, kick_pitch_deg) = spec.recoil.visual_kick();
        let ads_damp = 1.0 - 0.52 * ads_alpha.clamp(0.0, 1.0);
        self.recoil_z_vel += kick_z * 16.0 * ads_damp;
        self.recoil_pitch_vel += kick_pitch_deg.to_radians() * 14.0 * ads_damp;
        self.recoil_roll_vel += 0.09 * self.kick_sign * ads_damp;
        self.kick_sign = -self.kick_sign;
    }

    /// Triggers a universal quick-melee animation: diagonal slash for melee weapons,
    /// or a snappy cross-body weapon-bash lunge for equipped firearms.
    pub fn trigger_weapon_bash(&mut self, spec: &WeaponSpec) {
        if spec.is_melee() {
            self.melee_slash_timer = 0.28;
            self.melee_slash_sign = -self.melee_slash_sign;
        } else {
            self.bash_timer = 0.26;
        }
    }

    pub fn reset(&mut self) {
        self.smooth_ads = 0.0;
        self.sway = Vector2::ZERO;
        self.bob_phase = 0.0;
        self.sprint_blend = 0.0;
        self.slide_blend = 0.0;
        self.recoil_z = 0.0;
        self.recoil_z_vel = 0.0;
        self.recoil_pitch = 0.0;
        self.recoil_pitch_vel = 0.0;
        self.recoil_roll = 0.0;
        self.recoil_roll_vel = 0.0;
        self.melee_slash_timer = 0.0;
        self.bash_timer = 0.0;
    }

    pub fn muzzle_world_position(&self) -> Option<Vector3> {
        self.muzzle_node
            .as_ref()
            .filter(|n| n.is_inside_tree())
            .map(|n| n.get_global_position())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        dt: f32,
        pivot: &mut Gd<Node3D>,
        cam: &mut Gd<Camera3D>,
        base_fov_deg: f32,
        weapon: &WeaponState,
        stance: StanceKind,
        horiz_speed: f32,
        is_grounded: bool,
        has_skeletal_clips: bool,
    ) {
        let dt = dt.clamp(0.0, 0.05);
        let spec = weapon.spec();
        // When authored skeletal clips carry the primary draw/holster/reload/bash/sprint pose,
        // keep a subtle procedural reinforcement layer so motion stays crisp without double-dipping.
        let clip_layer_scale = if has_skeletal_clips { 0.30 } else { 1.0 };

        // Smooth render-rate ADS blend (smoothstep on top of 64 Hz weapon.ads_alpha)
        let target_ads = weapon.ads_alpha.clamp(0.0, 1.0);
        let follow = (1.0 - (-dt * 28.0).exp()).clamp(0.0, 1.0);
        self.smooth_ads += (target_ads - self.smooth_ads) * follow;
        let t_ads = smoothstep(self.smooth_ads);

        // Sprint & locomotion stance blends
        let sprint_target = if weapon.is_sprinting { 1.0 } else { 0.0 };
        self.sprint_blend += (sprint_target - self.sprint_blend) * (1.0 - (-dt * 12.0).exp());
        let slide_target = match stance {
            StanceKind::Sliding => 1.0,
            StanceKind::Diving => 0.72,
            StanceKind::WallRunning => 0.38,
            StanceKind::Mantling => 0.9,
            _ => 0.0,
        };
        self.slide_blend += (slide_target - self.slide_blend) * (1.0 - (-dt * 14.0).exp());

        // Damped spring integration for shot kickback
        step_spring(&mut self.recoil_z, &mut self.recoil_z_vel, 180.0, 22.0, dt);
        step_spring(
            &mut self.recoil_pitch,
            &mut self.recoil_pitch_vel,
            190.0,
            23.0,
            dt,
        );
        step_spring(
            &mut self.recoil_roll,
            &mut self.recoil_roll_vel,
            160.0,
            20.0,
            dt,
        );
        self.recoil_z = self.recoil_z.clamp(-0.01, 0.06);
        self.recoil_pitch = self.recoil_pitch.clamp(-0.08, 0.22);
        self.recoil_roll = self.recoil_roll.clamp(-0.12, 0.12);

        // Exponential decay on mouse sway
        let sway_decay = (-dt * 12.0).exp();
        self.sway *= sway_decay;
        let sway_scale = 1.0 - 0.85 * t_ads;

        // Movement bob (attenuated sharply while ADS, sliding, diving, mantling, or airborne)
        let speed_norm = (horiz_speed / 9.0).clamp(0.0, 1.4);
        let can_bob = (is_grounded || stance == StanceKind::WallRunning)
            && !matches!(
                stance,
                StanceKind::Sliding | StanceKind::Diving | StanceKind::Mantling
            );
        if can_bob && speed_norm > 0.08 {
            self.bob_phase = (self.bob_phase + dt * (7.5 + speed_norm * 4.5)) % std::f32::consts::TAU;
        }
        let bob_amp = if can_bob {
            speed_norm * (1.0 - 0.88 * t_ads)
        } else {
            0.0
        };
        let bob_x = self.bob_phase.cos() * 0.0065 * bob_amp;
        let bob_y = (self.bob_phase * 2.0).sin().abs() * -0.0075 * bob_amp;

        // Base hipfire <-> anchor-aligned ADS pose
        let mut pos = (self.hip_pos + self.hip_offset).lerp(self.ads_pos, t_ads);
        let mut rot = self.hip_rot.lerp(Vector3::ZERO, t_ads);

        // Sprint cant (attenuated when skeletal `Sprint` clip drives ArmsRoot)
        if self.sprint_blend > 0.001 {
            let s = self.sprint_blend * (1.0 - t_ads) * clip_layer_scale;
            pos += Vector3::new(-0.032, -0.038, 0.025) * s;
            rot += Vector3::new(-0.16, 0.34, 0.18) * s;
        }

        // Tactical slide / dive / wall-run / mantle cant
        if self.slide_blend > 0.001 {
            let sl = self.slide_blend * (1.0 - t_ads);
            pos += Vector3::new(-0.026, -0.034, 0.014) * sl;
            rot += Vector3::new(0.06, 0.15, 0.24) * sl;
        }
        if stance == StanceKind::Mantling {
            pos += Vector3::new(0.0, -0.09, 0.03);
            rot += Vector3::new(-0.32, 0.08, 0.0);
        }

        // Draw / equip raise pose
        if let Some(draw_p) = weapon.draw_progress() {
            let rem = (1.0 - smoothstep(draw_p)) * clip_layer_scale;
            pos += Vector3::new(0.02, -0.14, 0.04) * rem;
            rot += Vector3::new(-0.42, 0.12, -0.15) * rem;
        }

        // Holster lower pose (mirrors draw in reverse as outgoing weapon stows)
        if let Some(holster_p) = weapon.holster_progress() {
            let drop = smoothstep(holster_p) * clip_layer_scale;
            pos += Vector3::new(0.02, -0.15, 0.045) * drop;
            rot += Vector3::new(-0.46, 0.14, -0.16) * drop;
        }

        // Reload cant & dip arc (peaks smoothly at mid-reload)
        if let Some(rel_p) = weapon.reload_progress() {
            let is_empty = matches!(
                weapon.phase,
                WeaponPhase::Reloading { is_empty: true, .. }
            );
            let arc = (rel_p * std::f32::consts::PI).sin() * clip_layer_scale;
            let depth = if is_empty { 1.15 } else { 1.0 };
            pos += Vector3::new(-0.032, -0.048 * depth, 0.030) * arc;
            rot += Vector3::new(-0.18 * depth, 0.16, 0.36) * arc;
        }

        // Procedural diagonal knife slash swing (subtle reinforcement over skeletal `Fire` clip)
        if self.melee_slash_timer > 0.0 {
            self.melee_slash_timer = (self.melee_slash_timer - dt).max(0.0);
            let t = 1.0 - (self.melee_slash_timer / 0.28).clamp(0.0, 1.0);
            let swing = (t * std::f32::consts::PI).sin() * clip_layer_scale;
            let dir = self.melee_slash_sign;
            pos += Vector3::new(-0.12 * swing * dir, -0.055 * swing, -0.095 * swing);
            rot += Vector3::new(-0.42 * swing, 0.72 * swing * dir, 0.58 * swing * dir);
        }

        // Procedural firearm Weapon Bash reinforcement
        if self.bash_timer > 0.0 {
            self.bash_timer = (self.bash_timer - dt).max(0.0);
            let p = 1.0 - (self.bash_timer / 0.26).clamp(0.0, 1.0);
            let thrust = if p < 0.34 {
                smoothstep(p / 0.34)
            } else {
                1.0 - smoothstep((p - 0.34) / 0.66)
            } * clip_layer_scale;
            pos += Vector3::new(-0.115 * thrust, -0.032 * thrust, -0.145 * thrust);
            rot += Vector3::new(-0.18 * thrust, 0.62 * thrust, 0.44 * thrust);
        }

        // Add sway, bob, and recoil kickback
        pos += Vector3::new(
            self.sway.x * sway_scale + bob_x,
            self.sway.y * sway_scale + bob_y,
            self.recoil_z,
        );
        rot += Vector3::new(
            self.recoil_pitch + self.sway.y * 1.4 * sway_scale,
            -self.sway.x * 1.6 * sway_scale,
            self.recoil_roll - self.sway.x * 2.2 * sway_scale,
        );

        pivot.set_position(pos);
        pivot.set_rotation(rot);

        // Smooth camera FOV zoom while aiming down sights
        let fov_scale = 1.0 + (spec.handling.ads_fov_scale.clamp(0.4, 1.0) - 1.0) * t_ads;
        let target_fov = (base_fov_deg * fov_scale).clamp(35.0, 120.0);
        if (cam.get_fov() - target_fov).abs() > 0.01 {
            cam.set_fov(target_fov);
        }
    }
}

#[inline]
fn compute_ads_pivot_pos(iron_sight_local: Vector3, eye_relief_m: f32) -> Vector3 {
    let relief = eye_relief_m.clamp(0.08, 0.45);
    Vector3::new(
        -iron_sight_local.x,
        -iron_sight_local.y,
        -relief - iron_sight_local.z,
    )
}

#[inline]
fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn step_spring(pos: &mut f32, vel: &mut f32, stiffness: f32, damping: f32, dt: f32) {
    let accel = -stiffness * (*pos) - damping * (*vel);
    *vel += accel * dt;
    *pos += *vel * dt;
}
