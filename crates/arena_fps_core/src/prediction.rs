use std::collections::VecDeque;

use crate::{PlayerInputCmd, SimConfig, Vec3, WeaponSnapshotState};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PredictedFrame {
    pub input: PlayerInputCmd,
    pub position: Vec3,
    pub velocity: Vec3,
    pub weapon: WeaponSnapshotState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReconcileOutcome {
    InSync,
    CorrectionNeeded { replay_inputs: Vec<PlayerInputCmd> },
}

/// Manages local client input history and server reconciliation checks.
pub struct ClientPredictionBuffer {
    history: VecDeque<PredictedFrame>,
    config: SimConfig,
}

impl ClientPredictionBuffer {
    pub fn new(config: SimConfig) -> Self {
        Self {
            history: VecDeque::with_capacity(config.max_input_history),
            config,
        }
    }

    pub fn pending_count(&self) -> usize {
        self.history.len()
    }

    pub fn record(&mut self, input: PlayerInputCmd, position: Vec3, velocity: Vec3) {
        self.record_with_weapon(input, position, velocity, WeaponSnapshotState::default());
    }

    pub fn record_with_weapon(
        &mut self,
        input: PlayerInputCmd,
        position: Vec3,
        velocity: Vec3,
        weapon: WeaponSnapshotState,
    ) {
        self.history.push_back(PredictedFrame {
            input,
            position,
            velocity,
            weapon,
        });
        while self.history.len() > self.config.max_input_history {
            self.history.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
    }

    /// Returns up to `max_count` most recent recorded input commands in oldest-to-newest order.
    pub fn recent_inputs(&self, max_count: usize) -> Vec<PlayerInputCmd> {
        let take = max_count.min(self.history.len());
        let start = self.history.len() - take;
        self.history.iter().skip(start).map(|f| f.input).collect()
    }

    /// Compares authoritative server state at `acked_tick` against the recorded prediction.
    /// Drops all acknowledged frames and returns whether rollback + replay is needed.
    pub fn reconcile(
        &mut self,
        acked_tick: u32,
        server_pos: Vec3,
        server_vel: Vec3,
    ) -> ReconcileOutcome {
        self.reconcile_with_weapon(
            acked_tick,
            server_pos,
            server_vel,
            WeaponSnapshotState::default(),
        )
    }

    pub fn reconcile_with_weapon(
        &mut self,
        acked_tick: u32,
        server_pos: Vec3,
        server_vel: Vec3,
        server_weapon: WeaponSnapshotState,
    ) -> ReconcileOutcome {
        let ack_idx = self.history.iter().position(|f| f.input.tick == acked_tick);

        let needs_correction = match ack_idx {
            Some(idx) => {
                let frame = self.history[idx];
                let pos_err = frame.position.distance(server_pos);
                let vel_err = frame.velocity.distance(server_vel);
                let weapon_mismatch = frame.weapon.weapon_id != server_weapon.weapon_id
                    || frame.weapon.ammo_in_mag != server_weapon.ammo_in_mag
                    || frame.weapon.ammo_reserve != server_weapon.ammo_reserve
                    || frame.weapon.phase_kind != server_weapon.phase_kind
                    || frame
                        .weapon
                        .phase_ticks_left
                        .abs_diff(server_weapon.phase_ticks_left)
                        > 2;
                self.history.drain(..=idx);
                pos_err > self.config.reconcile_error_threshold
                    || vel_err > self.config.reconcile_velocity_threshold
                    || weapon_mismatch
            }
            None => {
                while self
                    .history
                    .front()
                    .is_some_and(|f| f.input.tick <= acked_tick)
                {
                    self.history.pop_front();
                }
                // No matching predicted frame (e.g., server ran an idle tick after history pruned it).
                true
            }
        };

        if needs_correction {
            let replay_inputs = self.history.iter().map(|f| f.input).collect();
            ReconcileOutcome::CorrectionNeeded { replay_inputs }
        } else {
            ReconcileOutcome::InSync
        }
    }

    /// Updates the stored predicted position/velocity for an unacknowledged input after replay.
    pub fn update_frame(&mut self, tick: u32, position: Vec3, velocity: Vec3) {
        if let Some(frame) = self.history.iter_mut().find(|f| f.input.tick == tick) {
            frame.position = position;
            frame.velocity = velocity;
        }
    }

    pub fn update_frame_with_weapon(
        &mut self,
        tick: u32,
        position: Vec3,
        velocity: Vec3,
        weapon: WeaponSnapshotState,
    ) {
        if let Some(frame) = self.history.iter_mut().find(|f| f.input.tick == tick) {
            frame.position = position;
            frame.velocity = velocity;
            frame.weapon = weapon;
        }
    }
}
