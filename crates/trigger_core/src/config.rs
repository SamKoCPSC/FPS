/// Shared deterministic simulation, movement, weapon, and netcode constants.
/// Used identically by both the authoritative server and client-side prediction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimConfig {
    // Simulation tick
    pub tick_rate: u32,

    // Quake / Arena pmove parameters (meters / seconds)
    pub max_ground_speed: f32,
    pub ground_accelerate: f32,
    pub ground_friction: f32,
    pub stop_speed: f32,

    // Air-strafing parameters (Quake-style low wishspeed cap + high air accel)
    pub air_accelerate: f32,
    pub air_speed_cap: f32,

    pub gravity: f32,
    pub jump_velocity: f32,
    pub max_pitch_rad: f32,

    // Player capsule dimensions (feet at Position.y)
    pub player_radius: f32,
    pub player_height: f32,
    pub eye_height: f32,
    pub headshot_height_threshold: f32,

    // Weapon / combat (hitscan railgun)
    pub max_health: i32,
    pub body_damage: i32,
    pub head_damage: i32,
    pub max_shot_distance: f32,
    pub fire_cooldown_ticks: i32,
    pub respawn_delay_ticks: i32,

    // Netcode parameters
    pub interp_delay_ticks: u32,
    pub min_interp_delay_ticks: f64,
    pub max_interp_delay_ticks: f64,
    pub max_redundant_inputs: usize,
    pub min_input_buffer_ticks: u32,
    pub max_input_buffer_ticks: u32,
    pub clock_sync_max_scale_delta: f64,
    pub max_rewind_ticks: u32,
    pub reconcile_error_threshold: f32,
    pub reconcile_velocity_threshold: f32,
    pub max_input_history: usize,
}

impl SimConfig {
    pub const DEFAULT: Self = Self {
        tick_rate: 64,
        max_ground_speed: 9.0,
        ground_accelerate: 12.0,
        ground_friction: 6.0,
        stop_speed: 2.5,
        air_accelerate: 35.0,
        air_speed_cap: 1.25,
        gravity: 20.0,
        jump_velocity: 8.2,
        max_pitch_rad: 1.54, // ~88.2 degrees
        player_radius: 0.4,
        player_height: 1.8,
        eye_height: 1.55,
        headshot_height_threshold: 1.35,
        max_health: 100,
        body_damage: 45,
        head_damage: 100,
        max_shot_distance: 150.0,
        fire_cooldown_ticks: 28,  // ~0.44s at 64 Hz
        respawn_delay_ticks: 128, // 2.0s at 64 Hz
        interp_delay_ticks: 6,    // ~94ms default startup buffer at 64 Hz
        min_interp_delay_ticks: 2.0,
        max_interp_delay_ticks: 12.0,
        max_redundant_inputs: 4,
        min_input_buffer_ticks: 2,
        max_input_buffer_ticks: 6,
        clock_sync_max_scale_delta: 0.04,
        max_rewind_ticks: 16,     // 250ms max lag-comp rewind
        reconcile_error_threshold: 0.05,
        reconcile_velocity_threshold: 0.25,
        max_input_history: 128,
    };

    #[inline]
    pub fn tick_delta(&self) -> f32 {
        1.0 / (self.tick_rate as f32)
    }
}

impl Default for SimConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}
