use crate::{SimConfig, Vec3};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapsulePose {
    pub peer_id: i64,
    pub feet_position: Vec3,
    pub radius: f32,
    pub height: f32,
    pub is_alive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LagCompHit {
    pub hit_peer_id: i64,
    pub distance: f32,
    pub hit_point: Vec3,
    pub is_headshot: bool,
}

#[derive(Clone, Default)]
struct FrameRecord {
    tick: u32,
    poses: Vec<CapsulePose>,
}

/// Server-side ring buffer of historical player capsule poses for lag-compensated hitscan validation.
pub struct LagCompensationHistory {
    ring: Vec<FrameRecord>,
    config: SimConfig,
    write_index: usize,
    count: usize,
    latest_tick: u32,
}

/// Maximum per-tick displacement (meters) eligible for sub-tick linear interpolation.
/// Larger jumps indicate a respawn/teleport and snap to the base tick instead of interpolating.
const MAX_INTERP_TELEPORT_DIST: f32 = 4.0;

/// Interpolates a shooter's eye origin between tick `T-1` and tick `T` at `fire_frac / 256.0`,
/// snapping to `curr_eye` if the player teleported/respawned between ticks.
pub fn interpolate_subtick_eye(prev_eye: Vec3, curr_eye: Vec3, fire_frac: u8) -> Vec3 {
    if !prev_eye.is_finite()
        || !curr_eye.is_finite()
        || prev_eye.distance(curr_eye) > MAX_INTERP_TELEPORT_DIST
    {
        return curr_eye;
    }
    prev_eye.lerp(curr_eye, f32::from(fire_frac) / 256.0)
}

/// Tracks lethal hits within a single 64 Hz server tick so shots fired at a strictly later
/// sub-tick fraction by a killed player are negated, while exact same-bin ties (`==`) still trade.
#[derive(Debug, Default)]
pub struct SubTickKillTracker {
    killed_at_frac: Vec<(i64, u8)>,
}

impl SubTickKillTracker {
    pub fn record_kill(&mut self, victim_peer_id: i64, fire_frac: u8) {
        if let Some((_, existing)) = self
            .killed_at_frac
            .iter_mut()
            .find(|(id, _)| *id == victim_peer_id)
        {
            *existing = (*existing).min(fire_frac);
        } else {
            self.killed_at_frac.push((victim_peer_id, fire_frac));
        }
    }

    pub fn was_killed_before(&self, shooter_peer_id: i64, fire_frac: u8) -> bool {
        self.killed_at_frac
            .iter()
            .any(|&(id, killed_frac)| id == shooter_peer_id && killed_frac < fire_frac)
    }
}

impl LagCompensationHistory {
    pub fn new(config: SimConfig, capacity: usize) -> Self {
        let cap = capacity.max(config.max_rewind_ticks as usize + 4);
        Self {
            ring: vec![FrameRecord::default(); cap],
            config,
            write_index: 0,
            count: 0,
            latest_tick: 0,
        }
    }

    pub fn record_tick(&mut self, server_tick: u32, poses: Vec<CapsulePose>) {
        self.ring[self.write_index] = FrameRecord {
            tick: server_tick,
            poses,
        };
        self.write_index = (self.write_index + 1) % self.ring.len();
        if self.count < self.ring.len() {
            self.count += 1;
        }
        self.latest_tick = server_tick;
    }

    pub fn clear(&mut self) {
        for slot in &mut self.ring {
            slot.tick = 0;
            slot.poses.clear();
        }
        self.write_index = 0;
        self.count = 0;
        self.latest_tick = 0;
    }

    fn frame_at_tick(&self, requested_tick: u32) -> Option<(u32, &FrameRecord)> {
        if self.count == 0 {
            return None;
        }

        let min_allowed = self.latest_tick.saturating_sub(self.config.max_rewind_ticks);
        let clamped_tick = requested_tick.clamp(min_allowed, self.latest_tick);

        let len = self.ring.len();
        let mut best_idx = (self.write_index + len - 1) % len;
        let mut best_diff = u32::MAX;

        for i in 0..self.count {
            let idx = (self.write_index + len - 1 - i) % len;
            let diff = self.ring[idx].tick.abs_diff(clamped_tick);
            if diff < best_diff {
                best_diff = diff;
                best_idx = idx;
                if diff == 0 {
                    break;
                }
            }
        }

        Some((clamped_tick, &self.ring[best_idx]))
    }

    fn find_exact_tick(&self, tick: u32) -> Option<&[CapsulePose]> {
        let len = self.ring.len();
        for i in 0..self.count {
            let idx = (self.write_index + len - 1 - i) % len;
            if self.ring[idx].tick == tick {
                return Some(&self.ring[idx].poses);
            }
        }
        None
    }

    pub fn poses_at_tick(&self, requested_tick: u32) -> Option<&[CapsulePose]> {
        self.frame_at_tick(requested_tick)
            .map(|(_, frame)| frame.poses.as_slice())
    }

    /// Rewinds player hitboxes to integer `requested_tick` (clamped) and tests a hitscan ray.
    pub fn rewind_and_raycast(
        &self,
        requested_tick: u32,
        shooter_peer_id: i64,
        ray_origin: Vec3,
        ray_dir: Vec3,
        max_distance: f32,
    ) -> Option<LagCompHit> {
        self.rewind_and_raycast_subtick(
            requested_tick,
            0,
            shooter_peer_id,
            ray_origin,
            ray_dir,
            max_distance,
        )
    }

    /// Rewinds player hitboxes to fractional `requested_tick + view_frac / 256.0` (clamped to
    /// `max_rewind_ticks`, never extrapolating past `latest_tick`) and tests a hitscan ray.
    pub fn rewind_and_raycast_subtick(
        &self,
        requested_tick: u32,
        view_frac: u8,
        shooter_peer_id: i64,
        ray_origin: Vec3,
        ray_dir: Vec3,
        max_distance: f32,
    ) -> Option<LagCompHit> {
        let (clamped_tick, frame_a) = self.frame_at_tick(requested_tick)?;
        let dir = ray_dir.normalized_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }

        let poses_b = if view_frac > 0
            && clamped_tick == requested_tick
            && frame_a.tick == clamped_tick
            && clamped_tick != self.latest_tick
        {
            self.find_exact_tick(clamped_tick.wrapping_add(1))
        } else {
            None
        };
        let alpha = f32::from(view_frac) / 256.0;

        let mut closest_dist = max_distance;
        let mut best_hit = None;

        for pa in &frame_a.poses {
            if !pa.is_alive || pa.peer_id == shooter_peer_id {
                continue;
            }

            let (feet_position, radius, height) =
                match poses_b.and_then(|b| b.iter().find(|p| p.peer_id == pa.peer_id)) {
                    Some(pb)
                        if pb.is_alive
                            && pa.feet_position.distance(pb.feet_position)
                                <= MAX_INTERP_TELEPORT_DIST =>
                    {
                        (
                            pa.feet_position.lerp(pb.feet_position, alpha),
                            pa.radius + (pb.radius - pa.radius) * alpha,
                            pa.height + (pb.height - pa.height) * alpha,
                        )
                    }
                    _ => (pa.feet_position, pa.radius, pa.height),
                };

            if let Some(hit_dist) = intersect_ray_vertical_capsule(
                ray_origin,
                dir,
                feet_position,
                radius,
                height,
                closest_dist,
            ) {
                closest_dist = hit_dist;
                let hit_point = ray_origin + dir * hit_dist;
                let height_ratio = if self.config.player_height > 1e-4 {
                    (height / self.config.player_height).clamp(0.1, 2.0)
                } else {
                    1.0
                };
                let headshot_threshold = self.config.headshot_height_threshold * height_ratio;
                let is_headshot = (hit_point.y - feet_position.y) >= headshot_threshold;
                best_hit = Some(LagCompHit {
                    hit_peer_id: pa.peer_id,
                    distance: hit_dist,
                    hit_point,
                    is_headshot,
                });
            }
        }

        best_hit
    }
}

/// Analytic intersection between a ray and a vertical capsule whose bottom touches `feet_pos.y`
/// and top touches `feet_pos.y + height`.
pub fn intersect_ray_vertical_capsule(
    origin: Vec3,
    dir: Vec3,
    feet_pos: Vec3,
    radius: f32,
    height: f32,
    max_dist: f32,
) -> Option<f32> {
    let dir = dir.normalized_or_zero();
    if dir == Vec3::ZERO {
        return None;
    }

    let bottom_sphere_y = feet_pos.y + radius;
    let top_sphere_y = feet_pos.y + (height - radius).max(radius);
    let mut best = max_dist;
    let mut hit = false;

    // 1. Infinite cylinder along Y centered at (feet_pos.x, *, feet_pos.z)
    let ox = origin.x - feet_pos.x;
    let oz = origin.z - feet_pos.z;
    let a = dir.x * dir.x + dir.z * dir.z;
    let b = 2.0 * (ox * dir.x + oz * dir.z);
    let c = ox * ox + oz * oz - radius * radius;

    if a > 1e-8 {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let sqrt_d = disc.sqrt();
            let mut t = (-b - sqrt_d) / (2.0 * a);
            if t < 0.0 {
                t = (-b + sqrt_d) / (2.0 * a);
            }

            if t >= 0.0 && t < best {
                let y = origin.y + dir.y * t;
                if y >= bottom_sphere_y && y <= top_sphere_y {
                    best = t;
                    hit = true;
                }
            }
        }
    }

    // 2. Top and bottom hemispherical caps
    for sphere_y in [top_sphere_y, bottom_sphere_y] {
        if let Some(t) = intersect_ray_sphere(
            origin,
            dir,
            Vec3::new(feet_pos.x, sphere_y, feet_pos.z),
            radius,
            best,
        ) {
            best = t;
            hit = true;
        }
    }

    hit.then_some(best)
}

fn intersect_ray_sphere(
    origin: Vec3,
    dir: Vec3,
    center: Vec3,
    radius: f32,
    max_dist: f32,
) -> Option<f32> {
    let oc = origin - center;
    let b = oc.dot(dir);
    let c = oc.dot(oc) - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }

    let sqrt_d = disc.sqrt();
    let mut t = -b - sqrt_d;
    if t < 0.0 {
        t = -b + sqrt_d;
    }
    (t >= 0.0 && t < max_dist).then_some(t)
}
