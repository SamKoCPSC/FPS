use crate::{
    MODE_FFA_DEATHMATCH, MODE_TEAM_CONTROL_POINT, MODE_TEAM_DEATHMATCH, TEAM_ALPHA, TEAM_BRAVO,
    TEAM_FFA, TeamId, Vec3,
};

pub const MAX_MAP_ID_BYTES: usize = 32;
pub const DEFAULT_MAP_ID: &str = "arena_bridge";

/// Static metadata describing a playable map registered in Trigger's `MapRegistry`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub tagline: &'static str,
    pub scene_path: &'static str,
    pub supported_modes: &'static [u8],
    pub control_point_center: Vec3,
    pub control_point_radius: f32,
    pub control_point_height: f32,
}

impl MapSpec {
    pub fn supports_mode(&self, mode_id: u8) -> bool {
        self.supported_modes.contains(&mode_id)
    }
}

const ALL_BUILTIN_MODES: &[u8] = &[
    MODE_FFA_DEATHMATCH,
    MODE_TEAM_DEATHMATCH,
    MODE_TEAM_CONTROL_POINT,
];

/// Built-in reference map registry (forks append or replace entries here).
pub const REGISTERED_MAPS: &[MapSpec] = &[
    MapSpec {
        id: "arena_bridge",
        display_name: "Bridge Arena",
        tagline: "Elevated center bridge, flank ramps, corner cover pillars, and jump pads.",
        scene_path: "res://scenes/arena.tscn",
        supported_modes: ALL_BUILTIN_MODES,
        control_point_center: Vec3::new(0.0, 4.4, 0.0),
        control_point_radius: 4.5,
        control_point_height: 3.2,
    },
    MapSpec {
        id: "arena_courtyard",
        display_name: "Courtyard",
        tagline: "Open central control plaza flanked by raised balconies, L-cover, and jump pads.",
        scene_path: "res://scenes/arena_courtyard.tscn",
        supported_modes: ALL_BUILTIN_MODES,
        control_point_center: Vec3::new(0.0, 0.0, 0.0),
        control_point_radius: 5.0,
        control_point_height: 3.2,
    },
];

pub fn default_map() -> &'static MapSpec {
    &REGISTERED_MAPS[0]
}

pub fn is_valid_map_id_token(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_MAP_ID_BYTES
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn find_map(id: &str) -> Option<&'static MapSpec> {
    let trimmed = id.trim();
    if !is_valid_map_id_token(trimmed) {
        return None;
    }
    REGISTERED_MAPS
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(trimmed))
}

pub fn sanitize_map_id(raw: &str) -> &'static str {
    find_map(raw).map_or(DEFAULT_MAP_ID, |m| m.id)
}

/// Deterministic 64 Hz King-of-the-Hill / Control Point objective state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ControlPointState {
    pub owner_team: TeamId,
    pub capturing_team: TeamId,
    pub progress_pct: u8,
    pub contested: bool,
    capture_ticks: u16,
    score_tick_accum: u16,
}

impl ControlPointState {
    pub const CAPTURE_DURATION_SEC: f32 = 3.0;

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Checks whether a player's feet position lies inside the control-point cylinder volume.
    pub fn is_inside_zone(player_pos: Vec3, center: Vec3, radius: f32, height: f32) -> bool {
        let dx = player_pos.x - center.x;
        let dz = player_pos.z - center.z;
        let dy = player_pos.y - center.y;
        dx * dx + dz * dz <= radius * radius && dy >= -0.75 && dy <= height
    }

    /// Advances the control point by one simulation tick.
    /// Returns `Some(team_id)` whenever the owning team earns +1 objective point (1 Hz while held).
    pub fn step_tick(
        &mut self,
        alpha_on: usize,
        bravo_on: usize,
        tick_rate: u32,
    ) -> Option<TeamId> {
        let rate = tick_rate.max(1);
        let cap_needed = ((Self::CAPTURE_DURATION_SEC * rate as f32).round() as u32)
            .clamp(1, u32::from(u16::MAX)) as u16;

        if alpha_on > 0 && bravo_on > 0 {
            self.contested = true;
            return None;
        }
        self.contested = false;

        let active_team = if alpha_on > 0 {
            TEAM_ALPHA
        } else if bravo_on > 0 {
            TEAM_BRAVO
        } else {
            TEAM_FFA
        };

        if active_team != TEAM_FFA {
            if active_team == self.owner_team {
                self.capturing_team = TEAM_FFA;
                self.capture_ticks = 0;
                self.progress_pct = 100;
            } else {
                if self.capturing_team != active_team {
                    self.capturing_team = active_team;
                    self.capture_ticks = 0;
                }
                self.capture_ticks = self.capture_ticks.saturating_add(1).min(cap_needed);
                self.progress_pct =
                    ((u32::from(self.capture_ticks) * 100) / u32::from(cap_needed)) as u8;
                if self.capture_ticks >= cap_needed {
                    self.owner_team = active_team;
                    self.capturing_team = TEAM_FFA;
                    self.capture_ticks = 0;
                    self.progress_pct = 100;
                    self.score_tick_accum = 0;
                }
            }
        } else if self.capture_ticks > 0 {
            self.capture_ticks = self.capture_ticks.saturating_sub(1);
            if self.capture_ticks == 0 {
                self.capturing_team = TEAM_FFA;
                self.progress_pct = if self.owner_team != TEAM_FFA { 100 } else { 0 };
            } else {
                self.progress_pct =
                    ((u32::from(self.capture_ticks) * 100) / u32::from(cap_needed)) as u8;
            }
        }

        if self.owner_team != TEAM_FFA && self.capturing_team == TEAM_FFA {
            self.score_tick_accum = self.score_tick_accum.saturating_add(1);
            if u32::from(self.score_tick_accum) >= rate {
                self.score_tick_accum = 0;
                return Some(self.owner_team);
            }
        }
        None
    }
}
