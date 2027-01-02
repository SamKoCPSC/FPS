use crate::{
    InputButtons, PlayerInputCmd, SimConfig, StanceConfig, StanceKind, Vec3, WeaponMobilityFactors,
};

/// Deterministic Quake / Source-style arena movement velocity solver.
/// Coordinate system matches Godot 3D (right-handed, Y-up, -Z forward at yaw = 0).
pub struct PMove;

impl PMove {
    /// Computes normalized horizontal wish direction from WASD input and player yaw.
    pub fn compute_wish_direction(move_right: f32, move_forward: f32, yaw: f32) -> Vec3 {
        let (sin_y, cos_y) = yaw.sin_cos();

        // Godot forward (-Z rotated by yaw around +Y) and right (+X rotated by yaw around +Y)
        let forward = Vec3::new(-sin_y, 0.0, -cos_y);
        let right = Vec3::new(cos_y, 0.0, -sin_y);

        let wish = right * move_right + forward * move_forward;
        let len_sq = wish.length_squared();
        if len_sq > 1e-6 {
            wish / len_sq.sqrt()
        } else {
            Vec3::ZERO
        }
    }

    /// Computes unit 3D view ray direction from yaw (around +Y) and pitch (around local +X).
    pub fn compute_look_direction(yaw: f32, pitch: f32) -> Vec3 {
        let (sin_p, cos_p) = pitch.sin_cos();
        let (sin_y, cos_y) = yaw.sin_cos();
        Vec3::new(-sin_y * cos_p, sin_p, -cos_y * cos_p).normalized_or_zero()
    }

    /// Advances player velocity by one fixed simulation tick using default (1.0x) mobility.
    /// Caller passes resulting velocity into physics collision resolution (e.g., `move_and_slide`).
    pub fn step_velocity(
        velocity: Vec3,
        is_grounded: bool,
        input: PlayerInputCmd,
        dt: f32,
        config: &SimConfig,
    ) -> Vec3 {
        Self::step_velocity_with_mobility(
            velocity,
            is_grounded,
            input,
            dt,
            config,
            WeaponMobilityFactors::default(),
        )
    }

    /// Advances player velocity with weapon-driven forward/sprint and lateral strafe ground speed scales.
    pub fn step_velocity_with_mobility(
        velocity: Vec3,
        is_grounded: bool,
        input: PlayerInputCmd,
        dt: f32,
        config: &SimConfig,
        mobility: WeaponMobilityFactors,
    ) -> Vec3 {
        Self::step_velocity_with_stance(
            velocity,
            is_grounded,
            input,
            dt,
            config,
            mobility,
            StanceKind::Standing,
            &StanceConfig::DEFAULT,
        )
    }

    /// Advances player velocity with both weapon mobility and active stance (using default
    /// `MovementConfig` overridden with `stance_config`).
    #[allow(clippy::too_many_arguments)]
    pub fn step_velocity_with_stance(
        velocity: Vec3,
        is_grounded: bool,
        input: PlayerInputCmd,
        dt: f32,
        config: &SimConfig,
        mobility: WeaponMobilityFactors,
        stance: StanceKind,
        stance_config: &StanceConfig,
    ) -> Vec3 {
        let mut mv = crate::MovementConfig::sandbox();
        mv.stance = *stance_config;
        Self::step_velocity_with_movement(
            velocity,
            is_grounded,
            input,
            dt,
            config,
            mobility,
            stance,
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::ZERO,
            false,
            false,
            &mv,
        )
    }

    /// Full Phase 10.5 movement solver handling downhill slide acceleration, 360° diving,
    /// wall-running, mantling, coyote/buffered jumps, mid-air jumps, and omni-sprint.
    #[allow(clippy::too_many_arguments)]
    pub fn step_velocity_with_movement(
        mut velocity: Vec3,
        is_grounded: bool,
        input: PlayerInputCmd,
        dt: f32,
        config: &SimConfig,
        mobility: WeaponMobilityFactors,
        stance: StanceKind,
        floor_normal: Vec3,
        wall_normal: Vec3,
        force_ground_jump: bool,
        trigger_air_jump: bool,
        movement: &crate::MovementConfig,
    ) -> Vec3 {
        if stance == StanceKind::Mantling {
            return Vec3::ZERO;
        }

        let wish_dir = Self::compute_wish_direction(input.move_right, input.move_forward, input.yaw);

        // Wall Running: glide along wall tangent with reduced gravity and light wall adhesion.
        if stance == StanceKind::WallRunning {
            let wn = Vec3::new(wall_normal.x, 0.0, wall_normal.z).normalized_or_zero();
            if wn.length_squared() > 0.25 {
                let tangent_a = Vec3::new(-wn.z, 0.0, wn.x);
                let ref_dir = if wish_dir.length_squared() > 1e-4 {
                    wish_dir
                } else {
                    let h = Vec3::new(velocity.x, 0.0, velocity.z);
                    if h.length_squared() > 1e-4 {
                        h.normalized_or_zero()
                    } else {
                        let (sin_y, cos_y) = input.yaw.sin_cos();
                        Vec3::new(-sin_y, 0.0, -cos_y)
                    }
                };
                let along = if tangent_a.dot(ref_dir) >= 0.0 {
                    tangent_a
                } else {
                    tangent_a * -1.0
                };
                let cur_along = (velocity.x * along.x + velocity.z * along.z).max(0.0);
                let target_speed = cur_along.max(movement.wall_run_speed);
                velocity.x = along.x * target_speed - wn.x * 0.45;
                velocity.z = along.z * target_speed - wn.z * 0.45;
                let wall_g = config.gravity * movement.wall_run_gravity_scale;
                velocity.y = (velocity.y - wall_g * dt).max(-2.2);
                return velocity;
            }
        }

        // Diving: ballistic arc with reduced air steering control until landing.
        if stance == StanceKind::Diving {
            velocity.y -= config.gravity * dt;
            let dive_accel = config.air_accelerate * movement.dive_air_control;
            return Self::accelerate(velocity, wish_dir, config.air_speed_cap, dive_accel, dt);
        }

        // Mid-air double jump impulse (preserves horizontal momentum cleanly)
        if trigger_air_jump {
            velocity.y = velocity.y.max(movement.air_jump_velocity);
            return Self::accelerate(
                velocity,
                wish_dir,
                config.air_speed_cap,
                config.air_accelerate,
                dt,
            );
        }

        // Coyote or pre-land buffered jump
        if force_ground_jump {
            velocity.y = velocity.y.max(config.jump_velocity);
            return Self::accelerate(
                velocity,
                wish_dir,
                config.air_speed_cap,
                config.air_accelerate,
                dt,
            );
        }

        let scfg = &movement.stance;
        if is_grounded && !input.buttons.contains(InputButtons::JUMP) {
            if stance == StanceKind::Sliding {
                // Downhill slope check (e.g., RampWest / RampEast): reduce slide friction and accelerate downhill
                let mut downhill_boost_dir: Option<(Vec3, f32)> = None;
                if movement.features.allow_downhill_slide && floor_normal.is_finite() {
                    let fn_unit = floor_normal.normalized_or_zero();
                    let slope_horiz = Vec3::new(fn_unit.x, 0.0, fn_unit.z);
                    let slope_sin = slope_horiz.length();
                    if slope_sin >= movement.downhill_min_slope_sin && fn_unit.y > 0.25 {
                        let downhill_dir = slope_horiz / slope_sin;
                        let along_downhill =
                            velocity.x * downhill_dir.x + velocity.z * downhill_dir.z;
                        if along_downhill > 0.0 {
                            downhill_boost_dir = Some((downhill_dir, slope_sin));
                        }
                    }
                }
                let eff_friction = if downhill_boost_dir.is_some() {
                    scfg.slide_friction * 0.12
                } else {
                    scfg.slide_friction
                };
                velocity = Self::apply_friction_with(
                    velocity,
                    dt,
                    config.stop_speed,
                    eff_friction,
                );
                if let Some((downhill_dir, slope_sin)) = downhill_boost_dir {
                    let horiz_speed = Self::horizontal_speed(velocity);
                    if horiz_speed < movement.downhill_slide_max_speed {
                        let boost = (movement.downhill_slide_accel * slope_sin * dt)
                            .min(movement.downhill_slide_max_speed - horiz_speed);
                        velocity.x += downhill_dir.x * boost;
                        velocity.z += downhill_dir.z * boost;
                    }
                }
                // Gentle lateral steering perpendicular to current slide velocity without boosting forward.
                let horiz_speed = Self::horizontal_speed(velocity);
                if horiz_speed > 1e-4 && wish_dir != Vec3::ZERO {
                    let vel_dir = Vec3::new(velocity.x / horiz_speed, 0.0, velocity.z / horiz_speed);
                    let dot = wish_dir.x * vel_dir.x + wish_dir.z * vel_dir.z;
                    let lateral = Vec3::new(
                        wish_dir.x - vel_dir.x * dot,
                        0.0,
                        wish_dir.z - vel_dir.z * dot,
                    );
                    let lat_len = lateral.length();
                    if lat_len > 1e-4 {
                        let lat_dir = lateral / lat_len;
                        let steer_speed = scfg.slide_steer_accel
                            * dt
                            * horiz_speed.min(config.max_ground_speed);
                        let steered = Vec3::new(
                            velocity.x + lat_dir.x * steer_speed,
                            0.0,
                            velocity.z + lat_dir.z * steer_speed,
                        );
                        let new_speed = Self::horizontal_speed(steered);
                        if new_speed > 1e-4 {
                            let preserve = horiz_speed / new_speed;
                            velocity.x = steered.x * preserve;
                            velocity.z = steered.z * preserve;
                        }
                    }
                }
                if velocity.y < 0.0 {
                    velocity.y = 0.0;
                }
                return velocity;
            }

            let speed_scale = directional_ground_speed_scale(
                input.move_forward,
                input.move_right,
                mobility.forward_speed_scale,
                mobility.strafe_speed_scale,
            ) * stance.move_speed_scale();
            velocity = Self::apply_friction(velocity, dt, config);
            velocity = Self::accelerate(
                velocity,
                wish_dir,
                config.max_ground_speed * speed_scale,
                config.ground_accelerate,
                dt,
            );
            if velocity.y < 0.0 {
                velocity.y = 0.0;
            }
            return velocity;
        }

        // Quake-style bunny-hop: jumping on contact tick skips friction,
        // preserving horizontal speed (including slide-cancel jump momentum!) and JumpPad launch velocity.
        velocity.y = if is_grounded {
            velocity.y.max(config.jump_velocity)
        } else {
            velocity.y - config.gravity * dt
        };
        Self::accelerate(
            velocity,
            wish_dir,
            config.air_speed_cap,
            config.air_accelerate,
            dt,
        )
    }

    pub fn apply_friction(velocity: Vec3, dt: f32, config: &SimConfig) -> Vec3 {
        Self::apply_friction_with(velocity, dt, config.stop_speed, config.ground_friction)
    }

    pub fn apply_friction_with(
        velocity: Vec3,
        dt: f32,
        stop_speed: f32,
        friction: f32,
    ) -> Vec3 {
        let speed = Self::horizontal_speed(velocity);
        if speed < 1e-5 {
            return Vec3::new(0.0, velocity.y, 0.0);
        }

        let control = speed.max(stop_speed);
        let drop = control * friction * dt;
        let new_speed = (speed - drop).max(0.0);
        let scale = new_speed / speed;

        Vec3::new(velocity.x * scale, velocity.y, velocity.z * scale)
    }

    /// Classic Quake/Source dot-product acceleration.
    /// In the air, capping `wish_speed` to `air_speed_cap` (1.25 m/s) while projecting onto `wish_dir`
    /// allows smooth perpendicular curving to build speed past `max_ground_speed`.
    pub fn accelerate(
        velocity: Vec3,
        wish_dir: Vec3,
        wish_speed: f32,
        accel: f32,
        dt: f32,
    ) -> Vec3 {
        if wish_dir == Vec3::ZERO {
            return velocity;
        }

        let current_speed = velocity.x * wish_dir.x + velocity.z * wish_dir.z;
        let add_speed = wish_speed - current_speed;
        if add_speed <= 0.0 {
            return velocity;
        }

        let accel_speed = (accel * dt * wish_speed).min(add_speed);
        Vec3::new(
            velocity.x + accel_speed * wish_dir.x,
            velocity.y,
            velocity.z + accel_speed * wish_dir.z,
        )
    }

    #[inline]
    pub fn horizontal_speed(velocity: Vec3) -> f32 {
        velocity.x.hypot(velocity.z)
    }
}

fn directional_ground_speed_scale(
    move_forward: f32,
    move_right: f32,
    forward_scale: f32,
    strafe_scale: f32,
) -> f32 {
    let f_scale = if forward_scale.is_finite() {
        forward_scale.clamp(0.1, 2.5)
    } else {
        1.0
    };
    let s_scale = if strafe_scale.is_finite() {
        strafe_scale.clamp(0.1, 2.5)
    } else {
        1.0
    };
    let f_w = move_forward.abs();
    let r_w = move_right.abs();
    let mag = f_w.hypot(r_w);
    if mag < 1e-5 {
        return f_scale;
    }
    (f_w * f_scale).hypot(r_w * s_scale) / mag
}
