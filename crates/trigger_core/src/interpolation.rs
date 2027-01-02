use std::collections::VecDeque;

use crate::{CharacterId, PlayerSnapshot, StanceKind, Vec3, WeaponId, wrap_angle};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InterpolatedPose {
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub is_grounded: bool,
    pub health: i32,
    pub is_alive: bool,
    pub stance: StanceKind,
    pub lean_amount: f32,
    pub wall_run_side: i8,
    pub weapon_id: WeaponId,
    pub character_id: CharacterId,
}

/// Smooths remote entity movement by interpolating between authoritative server snapshots
/// at a fixed render delay (e.g., `interp_delay_ticks` behind latest server tick).
pub struct SnapshotInterpolator {
    buffer: VecDeque<PlayerSnapshot>,
    max_samples: usize,
}

impl SnapshotInterpolator {
    pub fn new(max_samples: usize) -> Self {
        Self {
            buffer: VecDeque::with_capacity(max_samples),
            max_samples: max_samples.max(2),
        }
    }

    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    pub fn push(&mut self, snapshot: PlayerSnapshot) {
        if let Some(last) = self.buffer.back()
            && snapshot.server_tick <= last.server_tick
        {
            return;
        }

        self.buffer.push_back(snapshot);
        while self.buffer.len() > self.max_samples {
            self.buffer.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    pub fn sample(&self, render_tick: f64) -> Option<InterpolatedPose> {
        let first = self.buffer.front()?;
        if self.buffer.len() == 1 || render_tick <= f64::from(first.server_tick) {
            return Some(pose_from(first));
        }

        for i in 0..self.buffer.len() - 1 {
            let a = &self.buffer[i];
            let b = &self.buffer[i + 1];
            if render_tick < f64::from(b.server_tick) {
                if b.is_alive && (!a.is_alive || a.deaths != b.deaths) {
                    // Snap directly to spawn pose instead of streaking from death location to spawn.
                    return Some(pose_from(b));
                }

                let t = ((render_tick - f64::from(a.server_tick))
                    / f64::from(b.server_tick - a.server_tick)) as f32;
                let snap = if t < 0.5 { a } else { b };
                let lean_a = a.stance.lean_amount();
                let lean_b = b.stance.lean_amount();
                return Some(InterpolatedPose {
                    position: a.position.lerp(b.position, t),
                    velocity: a.velocity.lerp(b.velocity, t),
                    yaw: lerp_angle(a.yaw, b.yaw, t),
                    pitch: a.pitch + (b.pitch - a.pitch) * t,
                    is_grounded: snap.is_grounded,
                    health: a.health,
                    is_alive: a.is_alive,
                    stance: snap.stance.stance,
                    lean_amount: lean_a + (lean_b - lean_a) * t,
                    wall_run_side: snap.stance.wall_run_side,
                    weapon_id: snap.weapon.weapon_id,
                    character_id: snap.character_id,
                });
            }
        }

        self.buffer.back().map(pose_from)
    }
}

#[inline]
fn pose_from(s: &PlayerSnapshot) -> InterpolatedPose {
    InterpolatedPose {
        position: s.position,
        velocity: s.velocity,
        yaw: s.yaw,
        pitch: s.pitch,
        is_grounded: s.is_grounded,
        health: s.health,
        is_alive: s.is_alive,
        stance: s.stance.stance,
        lean_amount: s.stance.lean_amount(),
        wall_run_side: s.stance.wall_run_side,
        weapon_id: s.weapon.weapon_id,
        character_id: s.character_id,
    }
}

#[inline]
pub fn lerp_angle(from: f32, to: f32, t: f32) -> f32 {
    let diff = wrap_angle(wrap_angle(to) - wrap_angle(from));
    from + diff * t
}
