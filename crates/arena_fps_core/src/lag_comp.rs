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

    pub fn poses_at_tick(&self, requested_tick: u32) -> Option<&[CapsulePose]> {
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

        Some(&self.ring[best_idx].poses)
    }

    /// Rewinds player hitboxes to `requested_tick` (clamped) and tests a hitscan ray against all
    /// alive opponents up to `max_distance` (already clipped against static world geometry).
    pub fn rewind_and_raycast(
        &self,
        requested_tick: u32,
        shooter_peer_id: i64,
        ray_origin: Vec3,
        ray_dir: Vec3,
        max_distance: f32,
    ) -> Option<LagCompHit> {
        let poses = self.poses_at_tick(requested_tick)?;
        let dir = ray_dir.normalized_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }

        let mut closest_dist = max_distance;
        let mut best_hit = None;

        for pose in poses {
            if !pose.is_alive || pose.peer_id == shooter_peer_id {
                continue;
            }

            if let Some(hit_dist) = intersect_ray_vertical_capsule(
                ray_origin,
                dir,
                pose.feet_position,
                pose.radius,
                pose.height,
                closest_dist,
            ) {
                closest_dist = hit_dist;
                let hit_point = ray_origin + dir * hit_dist;
                let is_headshot =
                    (hit_point.y - pose.feet_position.y) >= self.config.headshot_height_threshold;
                best_hit = Some(LagCompHit {
                    hit_peer_id: pose.peer_id,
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
