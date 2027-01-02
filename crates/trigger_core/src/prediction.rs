use std::collections::VecDeque;

use crate::{
    AbilityId, AbilitySnapshotState, AbilityState, LoadoutState, PlayerInputCmd, SimConfig,
    StanceSnapshotState, StanceState, Vec3, WeaponSnapshotState, WeaponState,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PredictedFrame {
    pub input: PlayerInputCmd,
    pub position: Vec3,
    pub velocity: Vec3,
    pub loadout: LoadoutState,
    pub ability: AbilityState,
    pub stance: StanceState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReconcileOutcome {
    InSync,
    CorrectionNeeded {
        replay_inputs: Vec<PlayerInputCmd>,
        acked_weapon: Option<WeaponState>,
        acked_loadout: Option<LoadoutState>,
        acked_ability: Option<AbilityState>,
        acked_stance: Option<Box<StanceState>>,
    },
}

/// Manages local client input history and server reconciliation checks.
pub struct ClientPredictionBuffer {
    history: VecDeque<PredictedFrame>,
    last_acked: Option<(u32, LoadoutState, AbilityState, StanceState)>,
    config: SimConfig,
}

impl ClientPredictionBuffer {
    pub fn new(config: SimConfig) -> Self {
        Self {
            history: VecDeque::with_capacity(config.max_input_history),
            last_acked: None,
            config,
        }
    }

    pub fn pending_count(&self) -> usize {
        self.history.len()
    }

    pub fn record(&mut self, input: PlayerInputCmd, position: Vec3, velocity: Vec3) {
        self.record_with_weapon(
            input,
            position,
            velocity,
            WeaponState::new_ready(&crate::WeaponSpec::assault_rifle()),
        );
    }

    pub fn record_with_weapon(
        &mut self,
        input: PlayerInputCmd,
        position: Vec3,
        velocity: Vec3,
        weapon: WeaponState,
    ) {
        self.record_with_state(
            input,
            position,
            velocity,
            LoadoutState::from_single(weapon),
            AbilityState::new(AbilityId::default()),
        );
    }

    pub fn record_with_state(
        &mut self,
        input: PlayerInputCmd,
        position: Vec3,
        velocity: Vec3,
        loadout: LoadoutState,
        ability: AbilityState,
    ) {
        self.record_with_full_state(
            input,
            position,
            velocity,
            loadout,
            ability,
            StanceState::new(),
        );
    }

    pub fn record_with_full_state(
        &mut self,
        input: PlayerInputCmd,
        position: Vec3,
        velocity: Vec3,
        loadout: LoadoutState,
        ability: AbilityState,
        stance: StanceState,
    ) {
        self.history.push_back(PredictedFrame {
            input,
            position,
            velocity,
            loadout,
            ability,
            stance,
        });
        while self.history.len() > self.config.max_input_history {
            self.history.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
        self.last_acked = None;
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
        self.reconcile_with_state(
            acked_tick,
            server_pos,
            server_vel,
            server_weapon,
            AbilitySnapshotState::default(),
        )
    }

    pub fn reconcile_with_state(
        &mut self,
        acked_tick: u32,
        server_pos: Vec3,
        server_vel: Vec3,
        server_weapon: WeaponSnapshotState,
        server_ability: AbilitySnapshotState,
    ) -> ReconcileOutcome {
        self.reconcile_with_full_state(
            acked_tick,
            server_pos,
            server_vel,
            server_weapon,
            server_ability,
            StanceSnapshotState::default(),
        )
    }

    pub fn reconcile_with_full_state(
        &mut self,
        acked_tick: u32,
        server_pos: Vec3,
        server_vel: Vec3,
        server_weapon: WeaponSnapshotState,
        server_ability: AbilitySnapshotState,
        server_stance: StanceSnapshotState,
    ) -> ReconcileOutcome {
        let ack_idx = self.history.iter().position(|f| f.input.tick == acked_tick);

        let (needs_correction, acked_loadout, acked_ability, acked_stance) = match ack_idx {
            Some(idx) => {
                self.history.drain(..idx);
                let frame = self
                    .history
                    .pop_front()
                    .expect("ack_idx must point to a valid history frame");
                let pred_weapon = frame.loadout.to_snapshot_state();
                let pred_ability = frame.ability.to_snapshot_state();
                let pred_stance = frame.stance.to_snapshot_state();
                let pos_err = frame.position.distance(server_pos);
                let vel_err = frame.velocity.distance(server_vel);
                let weapon_mismatch = pred_weapon.weapon_id != server_weapon.weapon_id
                    || pred_weapon.active_slot != server_weapon.active_slot
                    || pred_weapon.ammo_in_mag != server_weapon.ammo_in_mag
                    || pred_weapon.ammo_reserve != server_weapon.ammo_reserve
                    || pred_weapon.phase_kind != server_weapon.phase_kind
                    || pred_weapon
                        .phase_ticks_left
                        .abs_diff(server_weapon.phase_ticks_left)
                        > 2;
                let ability_mismatch = pred_ability.ability_id != server_ability.ability_id
                    || pred_ability.phase_kind != server_ability.phase_kind
                    || pred_ability.charges != server_ability.charges
                    || pred_ability
                        .cooldown_ticks_left
                        .abs_diff(server_ability.cooldown_ticks_left)
                        > 2;
                let stance_mismatch = pred_stance.stance != server_stance.stance
                    || pred_stance
                        .slide_ticks_left
                        .abs_diff(server_stance.slide_ticks_left)
                        > 2
                    || pred_stance
                        .slide_cooldown_ticks
                        .abs_diff(server_stance.slide_cooldown_ticks)
                        > 2
                    || pred_stance
                        .melee_cooldown_ticks
                        .abs_diff(server_stance.melee_cooldown_ticks)
                        > 2
                    || pred_stance.lean_i8.abs_diff(server_stance.lean_i8) > 8
                    || pred_stance.air_jumps_used != server_stance.air_jumps_used
                    || pred_stance.wall_jumps_used != server_stance.wall_jumps_used
                    || pred_stance.wall_run_side != server_stance.wall_run_side;
                let diverged = pos_err > self.config.reconcile_error_threshold
                    || vel_err > self.config.reconcile_velocity_threshold
                    || weapon_mismatch
                    || ability_mismatch
                    || stance_mismatch;
                let acked_loadout = diverged.then(|| frame.loadout.clone());
                let acked_ability = diverged.then_some(frame.ability);
                let acked_stance = diverged.then(|| Box::new(frame.stance));
                self.last_acked = Some((acked_tick, frame.loadout, frame.ability, frame.stance));
                (diverged, acked_loadout, acked_ability, acked_stance)
            }
            None => {
                while self
                    .history
                    .front()
                    .is_some_and(|f| f.input.tick <= acked_tick)
                {
                    self.history.pop_front();
                }
                let cached = self
                    .last_acked
                    .as_ref()
                    .filter(|(t, _, _, _)| *t == acked_tick);
                let cached_loadout = cached.map(|(_, l, _, _)| l.clone());
                let cached_ability = cached.map(|(_, _, a, _)| *a);
                let cached_stance = cached.map(|(_, _, _, s)| Box::new(*s));
                // No matching predicted frame (e.g., server ran an idle tick after history pruned it).
                (true, cached_loadout, cached_ability, cached_stance)
            }
        };

        if needs_correction {
            let replay_inputs = self.history.iter().map(|f| f.input).collect();
            let acked_weapon = acked_loadout.as_ref().map(|l| *l.active());
            ReconcileOutcome::CorrectionNeeded {
                replay_inputs,
                acked_weapon,
                acked_loadout,
                acked_ability,
                acked_stance,
            }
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
        weapon: WeaponState,
    ) {
        if let Some(frame) = self.history.iter_mut().find(|f| f.input.tick == tick) {
            frame.position = position;
            frame.velocity = velocity;
            frame.loadout = LoadoutState::from_single(weapon);
        }
    }

    pub fn update_frame_with_state(
        &mut self,
        tick: u32,
        position: Vec3,
        velocity: Vec3,
        loadout: LoadoutState,
        ability: AbilityState,
    ) {
        if let Some(frame) = self.history.iter_mut().find(|f| f.input.tick == tick) {
            frame.position = position;
            frame.velocity = velocity;
            frame.loadout = loadout;
            frame.ability = ability;
        }
    }

    pub fn update_frame_with_full_state(
        &mut self,
        tick: u32,
        position: Vec3,
        velocity: Vec3,
        loadout: LoadoutState,
        ability: AbilityState,
        stance: StanceState,
    ) {
        if let Some(frame) = self.history.iter_mut().find(|f| f.input.tick == tick) {
            frame.position = position;
            frame.velocity = velocity;
            frame.loadout = loadout;
            frame.ability = ability;
            frame.stance = stance;
        }
    }
}
