use std::collections::HashMap;
use std::fmt;

use crate::weapon::{fnv1a_64, write_canon_f32, write_len_str};
use crate::{
    MODE_FFA_DEATHMATCH, MODE_TEAM_CONTROL_POINT, MODE_TEAM_DEATHMATCH, TEAM_ALPHA, TEAM_BRAVO,
    TEAM_FFA, TeamId, Vec3,
};

pub const MAX_MAP_ID_BYTES: usize = 32;
pub const MAX_MAPS_PER_REGISTRY: usize = 255;
pub const DEFAULT_MAP_ID: &str = "arena_bridge";

/// Metadata describing a playable map registered in Trigger's [`MapRegistry`].
#[derive(Debug, Clone, PartialEq)]
pub struct MapSpec {
    pub id: String,
    pub display_name: String,
    pub tagline: String,
    pub scene_path: String,
    pub supported_modes: Vec<u8>,
    pub control_point_center: Vec3,
    pub control_point_radius: f32,
    pub control_point_height: f32,
}

impl MapSpec {
    pub fn supports_mode(&self, mode_id: u8) -> bool {
        self.supported_modes.contains(&mode_id)
    }

    pub fn arena_bridge() -> Self {
        Self {
            id: "arena_bridge".to_string(),
            display_name: "Bridge Arena".to_string(),
            tagline: "Elevated center bridge, flank ramps, corner cover pillars, and jump pads."
                .to_string(),
            scene_path: "res://scenes/arena.tscn".to_string(),
            supported_modes: vec![
                MODE_FFA_DEATHMATCH,
                MODE_TEAM_DEATHMATCH,
                MODE_TEAM_CONTROL_POINT,
            ],
            control_point_center: Vec3::new(0.0, 4.4, 0.0),
            control_point_radius: 4.5,
            control_point_height: 3.2,
        }
    }

    pub fn arena_courtyard() -> Self {
        Self {
            id: "arena_courtyard".to_string(),
            display_name: "Courtyard".to_string(),
            tagline:
                "Open central control plaza flanked by raised balconies, L-cover, and jump pads."
                    .to_string(),
            scene_path: "res://scenes/arena_courtyard.tscn".to_string(),
            supported_modes: vec![
                MODE_FFA_DEATHMATCH,
                MODE_TEAM_DEATHMATCH,
                MODE_TEAM_CONTROL_POINT,
            ],
            control_point_center: Vec3::new(0.0, 0.0, 0.0),
            control_point_radius: 5.0,
            control_point_height: 3.2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapRegistryError {
    EmptyRegistry,
    TooManyMaps { max: usize, actual: usize },
    InvalidMapId(String),
    DuplicateMapId(String),
    UnknownDefaultMap(String),
    InvalidSpec { id: String, reason: &'static str },
}

impl fmt::Display for MapRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRegistry => write!(f, "map registry must contain at least one map"),
            Self::TooManyMaps { max, actual } => {
                write!(f, "map registry has {actual} entries (maximum is {max})")
            }
            Self::InvalidMapId(id) => write!(f, "invalid map id `{id}`"),
            Self::DuplicateMapId(id) => write!(f, "duplicate map id `{id}`"),
            Self::UnknownDefaultMap(id) => write!(f, "default_map `{id}` is not registered"),
            Self::InvalidSpec { id, reason } => write!(f, "invalid map spec `{id}`: {reason}"),
        }
    }
}

impl std::error::Error for MapRegistryError {}

#[derive(Debug, Clone, PartialEq)]
pub struct MapRegistry {
    maps: Vec<MapSpec>,
    id_to_index: HashMap<String, usize>,
    default_index: usize,
    content_hash: u64,
}

impl MapRegistry {
    pub fn new(
        mut maps: Vec<MapSpec>,
        default_map_id: &str,
    ) -> Result<Self, MapRegistryError> {
        if maps.is_empty() {
            return Err(MapRegistryError::EmptyRegistry);
        }
        if maps.len() > MAX_MAPS_PER_REGISTRY {
            return Err(MapRegistryError::TooManyMaps {
                max: MAX_MAPS_PER_REGISTRY,
                actual: maps.len(),
            });
        }

        for spec in &mut maps {
            if !is_valid_map_id_token(&spec.id) || spec.id != spec.id.to_ascii_lowercase() {
                return Err(MapRegistryError::InvalidMapId(spec.id.clone()));
            }
            if spec.display_name.trim().is_empty() {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "display_name must not be empty",
                });
            }
            if spec.scene_path.trim().is_empty() {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "scene_path must not be empty",
                });
            }
            if spec.supported_modes.is_empty() {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "supported_modes must not be empty",
                });
            }
            if !spec.control_point_center.x.is_finite()
                || !spec.control_point_center.y.is_finite()
                || !spec.control_point_center.z.is_finite()
            {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "control_point_center must be finite",
                });
            }
            if !spec.control_point_radius.is_finite() || spec.control_point_radius <= 0.0 {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "control_point_radius must be finite and > 0",
                });
            }
            if !spec.control_point_height.is_finite() || spec.control_point_height <= 0.0 {
                return Err(MapRegistryError::InvalidSpec {
                    id: spec.id.clone(),
                    reason: "control_point_height must be finite and > 0",
                });
            }
            spec.supported_modes.sort_unstable();
            spec.supported_modes.dedup();
        }

        maps.sort_by(|a, b| a.id.cmp(&b.id));

        let mut id_to_index = HashMap::with_capacity(maps.len());
        for (idx, spec) in maps.iter().enumerate() {
            if id_to_index.insert(spec.id.clone(), idx).is_some() {
                return Err(MapRegistryError::DuplicateMapId(spec.id.clone()));
            }
        }

        let default_key = default_map_id.trim().to_ascii_lowercase();
        let Some(&default_index) = id_to_index.get(&default_key) else {
            return Err(MapRegistryError::UnknownDefaultMap(
                default_map_id.to_string(),
            ));
        };

        let mut registry = Self {
            maps,
            id_to_index,
            default_index,
            content_hash: 0,
        };
        registry.content_hash = fnv1a_64(&registry.canonical_sim_bytes());
        Ok(registry)
    }

    pub fn builtin_default() -> Self {
        Self::new(
            vec![MapSpec::arena_bridge(), MapSpec::arena_courtyard()],
            DEFAULT_MAP_ID,
        )
        .expect("built-in maps must form a valid MapRegistry")
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.maps.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    #[inline]
    pub fn maps(&self) -> &[MapSpec] {
        &self.maps
    }

    #[inline]
    pub fn default_map(&self) -> &MapSpec {
        &self.maps[self.default_index]
    }

    pub fn find(&self, id: &str) -> Option<&MapSpec> {
        let trimmed = id.trim();
        if !is_valid_map_id_token(trimmed) {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        self.id_to_index.get(&lower).map(|&idx| &self.maps[idx])
    }

    pub fn sanitize_id<'a>(&'a self, raw: &str) -> &'a str {
        self.find(raw)
            .map_or(self.default_map().id.as_str(), |m| m.id.as_str())
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn write_canonical_sim_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"trigger.maps.v1\0");
        write_len_str(out, &self.maps[self.default_index].id);
        out.extend_from_slice(&(self.maps.len() as u32).to_le_bytes());
        for spec in &self.maps {
            write_len_str(out, &spec.id);
            out.extend_from_slice(&(spec.supported_modes.len() as u32).to_le_bytes());
            for &mode_id in &spec.supported_modes {
                out.push(mode_id);
            }
            write_canon_f32(out, spec.control_point_center.x);
            write_canon_f32(out, spec.control_point_center.y);
            write_canon_f32(out, spec.control_point_center.z);
            write_canon_f32(out, spec.control_point_radius);
            write_canon_f32(out, spec.control_point_height);
        }
    }

    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_canonical_sim_bytes(&mut out);
        out
    }
}

pub fn is_valid_map_id_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_MAP_ID_BYTES
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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

    /// Advances the control point by one simulation tick using [`Self::CAPTURE_DURATION_SEC`].
    /// Returns `Some(team_id)` whenever the owning team earns +1 objective point (1 Hz while held).
    pub fn step_tick(
        &mut self,
        alpha_on: usize,
        bravo_on: usize,
        tick_rate: u32,
    ) -> Option<TeamId> {
        self.step_tick_with_duration(alpha_on, bravo_on, tick_rate, Self::CAPTURE_DURATION_SEC)
    }

    /// Advances the control point by one simulation tick with a mode-configured capture duration.
    pub fn step_tick_with_duration(
        &mut self,
        alpha_on: usize,
        bravo_on: usize,
        tick_rate: u32,
        capture_duration_sec: f32,
    ) -> Option<TeamId> {
        let rate = tick_rate.max(1);
        let dur = if capture_duration_sec.is_finite() && capture_duration_sec > 0.0 {
            capture_duration_sec
        } else {
            Self::CAPTURE_DURATION_SEC
        };
        let cap_needed = ((dur * rate as f32).round() as u32).clamp(1, u32::from(u16::MAX)) as u16;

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
