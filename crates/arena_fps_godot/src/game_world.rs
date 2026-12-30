use std::collections::HashMap;

use arena_fps_core::{
    CapsulePose, ClockSyncController, InputButtons, InputPacketCodec, LagCompensationHistory,
    NetSimConfig, NetStats, NetTelemetry, PMove, PacketDelayQueue, PlayerInputCmd, PlayerSnapshot,
    ServerInputBuffer, SimConfig, SnapshotCodec,
};
use godot::classes::base_material_3d::ShadingMode;
use godot::classes::input::MouseMode;
use godot::classes::multiplayer_peer::ConnectionStatus;
use godot::classes::{
    BoxMesh, INode3D, Input, MeshInstance3D, Node3D, PackedScene, PhysicsRayQueryParameters3D,
    StandardMaterial3D, Time,
};
use godot::prelude::*;

use crate::conv::{to_core, to_godot};
use crate::hud_controller::HudController;
use crate::network_manager::NetworkManager;
use crate::player_controller::{LifeState, PlayerController};

const INBOUND_SIM_SEED_SALT: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Idle,
    Server { is_dedicated: bool },
    Client,
}

/// Authoritative 64 Hz simulation manager:
/// - Server: deduplicates redundant client input bundles, runs PMove + lag-compensated hitscan,
///   broadcasts snapshots with server buffer depth + timestamp echoes.
/// - Client: samples local input, predicts at fixed 1/64 s steps paced by a fractional tick
///   accumulator, sends redundant input packets, reconciles in `_physics_process`, and interpolates
///   remote peers with a dynamic jitter-tuned delay in `_process`.
#[derive(GodotClass)]
#[class(base = Node3D)]
pub struct GameWorld {
    #[export]
    pub player_scene: Option<Gd<PackedScene>>,

    net: OnReady<Gd<NetworkManager>>,
    hud: OnReady<Gd<HudController>>,
    players_root: OnReady<Gd<Node3D>>,
    fx_root: OnReady<Gd<Node3D>>,

    spawn_points: Vec<Vector3>,
    players: HashMap<i64, Gd<PlayerController>>,
    server_input_buffers: HashMap<i64, ServerInputBuffer>,
    lag_comp: LagCompensationHistory,

    clock_sync: ClockSyncController,
    telemetry: NetTelemetry,
    outbound_sim: PacketDelayQueue<Vec<u8>>,
    inbound_sim: PacketDelayQueue<Vec<u8>>,

    pending_local_snapshot: Option<PlayerSnapshot>,
    session: SessionState,
    server_tick: u32,
    client_tick: u32,
    latest_received_server_tick: u32,
    remote_render_tick: f64,
    spawn_cursor: usize,

    base: Base<Node3D>,
}

#[godot_api]
impl INode3D for GameWorld {
    fn init(base: Base<Node3D>) -> Self {
        Self {
            player_scene: None,
            net: OnReady::from_node("../NetworkManager"),
            hud: OnReady::from_node("../HudController"),
            players_root: OnReady::from_node("Players"),
            fx_root: OnReady::from_node("Fx"),
            spawn_points: Vec::new(),
            players: HashMap::new(),
            server_input_buffers: HashMap::new(),
            lag_comp: LagCompensationHistory::new(SimConfig::DEFAULT, 64),
            clock_sync: ClockSyncController::new(SimConfig::DEFAULT),
            telemetry: NetTelemetry::new(),
            outbound_sim: PacketDelayQueue::new(NetSimConfig::DISABLED),
            inbound_sim: PacketDelayQueue::new(
                NetSimConfig::DISABLED.with_seed(1 ^ INBOUND_SIM_SEED_SALT),
            ),
            pending_local_snapshot: None,
            session: SessionState::Idle,
            server_tick: 0,
            client_tick: 0,
            latest_received_server_tick: 0,
            remote_render_tick: 0.0,
            spawn_cursor: 0,
            base,
        }
    }

    fn ready(&mut self) {
        if let Some(spawns_node) = self.base().try_get_node_as::<Node3D>("Arena/SpawnPoints") {
            for child in spawns_node.get_children().iter_shared() {
                if let Ok(marker) = child.try_cast::<Node3D>() {
                    self.spawn_points.push(marker.get_global_position());
                }
            }
        }
        if self.spawn_points.is_empty() {
            self.spawn_points.push(Vector3::new(0.0, 1.5, 0.0));
        }

        let initial_sim = self.net.bind().initial_net_sim();
        self.set_net_sim_config(initial_sim);

        let me = self.to_gd();
        let net = self.net.clone();
        net.signals()
            .session_started()
            .connect_other(&me, Self::on_session_started);
        net.signals()
            .session_closed()
            .connect_other(&me, Self::on_session_closed);
        net.signals()
            .session_ended()
            .connect_other(&me, Self::on_session_ended);
        net.signals()
            .peer_joined()
            .connect_other(&me, Self::on_peer_joined);
        net.signals()
            .peer_left()
            .connect_other(&me, Self::on_peer_left);
    }

    fn process(&mut self, delta: f64) {
        if self.session != SessionState::Client {
            return;
        }

        if self.is_peer_connected() {
            self.flush_net_sim();
        }

        let interp_delay = self.clock_sync.interp_delay_ticks();
        let target_render_tick = (f64::from(self.latest_received_server_tick) - interp_delay).max(0.0);
        if (self.remote_render_tick - target_render_tick).abs() > 6.0 {
            self.remote_render_tick = target_render_tick;
        } else {
            self.remote_render_tick += delta * f64::from(SimConfig::DEFAULT.tick_rate);
            self.remote_render_tick +=
                (target_render_tick - self.remote_render_tick) * (delta * 5.0).min(1.0);
        }

        let render_tick = self.remote_render_tick;
        for player in self.players.values_mut() {
            player.bind_mut().update_remote_interpolation(render_tick);
        }
    }

    fn physics_process(&mut self, _delta: f64) {
        if self.session == SessionState::Idle || !self.is_peer_connected() {
            return;
        }

        let dt = SimConfig::DEFAULT.tick_delta();
        match self.session {
            SessionState::Idle => return,
            SessionState::Server { is_dedicated } => self.step_server_tick(dt, is_dedicated),
            SessionState::Client => {
                self.flush_net_sim();
                let steps = self.clock_sync.advance_client_steps();
                if steps == 0 {
                    self.apply_pending_client_reconciliation(dt);
                } else {
                    for _ in 0..steps {
                        self.step_client_tick(dt);
                    }
                }
            }
        }

        self.update_local_hud();
    }
}

#[godot_api]
impl GameWorld {
    #[rpc(any_peer, unreliable, call_remote)]
    fn submit_client_input_rpc(&mut self, payload: PackedByteArray) {
        if !matches!(self.session, SessionState::Server { .. }) {
            return;
        }

        let Some(mp) = self.base().get_multiplayer() else {
            return;
        };
        let sender_id = i64::from(mp.get_remote_sender_id());
        let is_alive = self
            .players
            .get(&sender_id)
            .is_some_and(|p| p.bind().is_alive());
        if !is_alive {
            return;
        }

        let now_ms = Self::now_ms_u32();
        self.telemetry.record_rx(now_ms, payload.len());
        if let Ok(packet) = InputPacketCodec::try_decode(payload.as_slice(), &SimConfig::DEFAULT) {
            self.server_input_buffers
                .entry(sender_id)
                .or_insert_with(|| ServerInputBuffer::new(ServerInputBuffer::DEFAULT_MAX_QUEUED))
                .ingest_bundle(packet.client_send_time_ms, &packet.commands);
        }
    }

    #[rpc(authority, unreliable_ordered, call_remote)]
    fn receive_world_snapshot_rpc(&mut self, payload: PackedByteArray) {
        if self.session != SessionState::Client {
            return;
        }

        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms = now_ms_u64 as u32;
        self.telemetry.record_rx(now_ms, payload.len());

        if self.inbound_sim.config().is_disabled() {
            self.process_world_snapshot_bytes(payload.as_slice(), now_ms);
        } else {
            self.inbound_sim.enqueue(now_ms_u64, payload.to_vec());
        }
    }

    #[rpc(authority, reliable, call_remote)]
    fn despawn_player_rpc(&mut self, peer_id: i64) {
        self.despawn_player(peer_id);
    }

    #[rpc(authority, reliable, call_remote)]
    fn broadcast_shot_fx_rpc(&mut self, start: Vector3, end: Vector3, hit_player: bool) {
        self.spawn_tracer_beam(start, end, hit_player);
    }

    #[rpc(authority, reliable, call_remote)]
    fn broadcast_killfeed_rpc(&mut self, message: GString) {
        self.hud.bind_mut().add_killfeed_entry(&message.to_string());
    }

    #[func]
    pub fn set_net_sim_preset(&mut self, preset: GString) {
        let cfg = match preset.to_string().to_ascii_lowercase().as_str() {
            "off" => NetSimConfig::DISABLED,
            "good" => NetSimConfig::PRESET_GOOD,
            "avg" => NetSimConfig::PRESET_AVG,
            "harsh" => NetSimConfig::PRESET_HARSH,
            other => {
                godot_warn!("[Net] Unknown network simulator preset '{other}'; ignoring.");
                return;
            }
        };
        self.set_net_sim_config(cfg);
        godot_print!("[Net] Network simulator set to {}", cfg.summary());
    }

    #[func]
    pub fn get_peer_starvation_count(&self, peer_id: i64) -> i64 {
        self.server_input_buffers
            .get(&peer_id)
            .map_or(0, |buf| i64::from(buf.starvation_count()))
    }

    #[func]
    pub fn get_net_stats_dict(&mut self) -> VarDictionary {
        let stats = self.current_net_stats();
        let mut dict = VarDictionary::new();
        dict.set("rtt_ms", stats.rtt_ms);
        dict.set("jitter_ms", stats.jitter_ms);
        dict.set("loss_pct", f64::from(stats.loss_pct));
        dict.set("tx_kbps", f64::from(stats.tx_kbps));
        dict.set("rx_kbps", f64::from(stats.rx_kbps));
        dict.set("server_buf_depth", i64::from(stats.server_buf_depth));
        dict.set("target_buf_ticks", i64::from(stats.target_buf_ticks));
        dict.set("time_scale", stats.time_scale);
        dict.set("interp_delay_ticks", stats.interp_delay_ticks);
        dict.set("mispredictions_total", stats.mispredictions_total as i64);
        dict.set("sim_summary", self.sim_summary());
        dict
    }
}

impl GameWorld {
    pub fn set_net_sim_config(&mut self, config: NetSimConfig) {
        let sanitized = NetSimConfig::sanitized(
            config.rtt_ms,
            config.jitter_ms,
            config.loss_rate,
            config.seed,
        );
        self.outbound_sim.set_config(sanitized);
        self.inbound_sim
            .set_config(sanitized.with_seed(sanitized.seed ^ INBOUND_SIM_SEED_SALT));
    }

    pub fn current_net_stats(&mut self) -> NetStats {
        self.telemetry
            .snapshot_stats(Self::now_ms_u32(), &self.clock_sync)
    }

    fn sim_summary(&self) -> String {
        if matches!(self.session, SessionState::Server { .. }) {
            "N/A (Host)".to_string()
        } else {
            self.outbound_sim.config().summary()
        }
    }

    #[inline]
    fn now_ms_u32() -> u32 {
        Time::singleton().get_ticks_msec() as u32
    }

    fn is_dedicated(&self) -> bool {
        matches!(self.session, SessionState::Server { is_dedicated: true })
    }

    fn is_peer_connected(&self) -> bool {
        self.base()
            .get_multiplayer()
            .and_then(|mp| mp.get_multiplayer_peer())
            .is_some_and(|peer| peer.get_connection_status() == ConnectionStatus::CONNECTED)
    }

    fn local_peer_id(&self) -> i64 {
        self.base()
            .get_multiplayer()
            .map(|mp| i64::from(mp.get_unique_id()))
            .unwrap_or(0)
    }

    fn flush_net_sim(&mut self) {
        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms_u32 = now_ms_u64 as u32;

        for pkt in self.outbound_sim.drain_ready(now_ms_u64) {
            let bytes = PackedByteArray::from(pkt.as_slice());
            self.base_mut()
                .rpc_id(1, "submit_client_input_rpc", &[bytes.to_variant()]);
        }

        for pkt in self.inbound_sim.drain_ready(now_ms_u64) {
            self.process_world_snapshot_bytes(&pkt, now_ms_u32);
        }
    }

    fn process_world_snapshot_bytes(&mut self, bytes: &[u8], now_ms: u32) {
        let Ok(world_snap) = SnapshotCodec::try_decode(bytes) else {
            return;
        };
        if world_snap.server_tick <= self.latest_received_server_tick {
            return;
        }

        self.latest_received_server_tick = world_snap.server_tick;
        self.telemetry.record_snapshot_tick(world_snap.server_tick);
        let local_id = self.local_peer_id();

        for &snap in &world_snap.players {
            if !self.players.contains_key(&snap.peer_id) {
                self.spawn_player(snap.peer_id, to_godot(snap.position));
            }

            if snap.peer_id == local_id {
                self.clock_sync.on_snapshot(
                    now_ms,
                    world_snap.server_tick,
                    snap.echoed_client_time_ms,
                    snap.server_input_buffer_depth,
                    snap.is_alive,
                );
                // Defer reconciliation to `_physics_process` so `move_and_slide()` uses the 64 Hz delta.
                self.pending_local_snapshot = Some(snap);
            } else if let Some(player) = self.players.get_mut(&snap.peer_id) {
                player.bind_mut().apply_remote_snapshot(snap);
            }
        }

        // Prune peers absent from the authoritative roster to prevent cross-channel ENet ghosts.
        let stale: Vec<i64> = self
            .players
            .keys()
            .copied()
            .filter(|&id| !world_snap.players.iter().any(|s| s.peer_id == id))
            .collect();
        for peer_id in stale {
            self.despawn_player(peer_id);
        }
    }

    fn on_session_started(&mut self, is_server: bool, is_dedicated: bool) {
        self.clear_world();
        self.session = if is_server {
            SessionState::Server { is_dedicated }
        } else {
            SessionState::Client
        };
        self.server_tick = 0;
        self.client_tick = 0;
        self.latest_received_server_tick = 0;
        self.remote_render_tick = 0.0;

        if is_server && !is_dedicated {
            let spawn = self.next_spawn_point();
            self.spawn_player(1, spawn);
        }

        if !is_dedicated {
            self.hud.bind_mut().show_in_game_hud(!is_server);
            Input::singleton().set_mouse_mode(MouseMode::CAPTURED);
        }
    }

    fn on_session_closed(&mut self) {
        self.session = SessionState::Idle;
        self.clear_world();
    }

    fn on_session_ended(&mut self, reason: GString) {
        self.session = SessionState::Idle;
        self.clear_world();
        Input::singleton().set_mouse_mode(MouseMode::VISIBLE);
        self.hud.bind_mut().show_lobby(&reason.to_string());
    }

    fn on_peer_joined(&mut self, peer_id: i64) {
        if !matches!(self.session, SessionState::Server { .. }) {
            return;
        }
        let spawn = self.next_spawn_point();
        self.spawn_player(peer_id, spawn);
        self.send_killfeed(&format!("Peer {peer_id} joined the arena"));
    }

    fn on_peer_left(&mut self, peer_id: i64) {
        if !matches!(self.session, SessionState::Server { .. }) {
            return;
        }
        self.despawn_player(peer_id);
        self.base_mut()
            .rpc("despawn_player_rpc", &[peer_id.to_variant()]);
        self.send_killfeed(&format!("Peer {peer_id} left"));
    }

    fn step_server_tick(&mut self, dt: f32, is_dedicated: bool) {
        self.server_tick = self.server_tick.wrapping_add(1);

        // If listen server, sample host's local input directly while alive
        if !is_dedicated {
            let host_cmd = self.players.get(&1).and_then(|host| {
                let b = host.bind();
                b.is_alive().then(|| {
                    b.sample_local_input(
                        b.last_processed_input_tick.wrapping_add(1),
                        self.server_tick,
                    )
                })
            });
            if let Some(cmd) = host_cmd {
                self.server_input_buffers
                    .entry(1)
                    .or_insert_with(|| ServerInputBuffer::new(ServerInputBuffer::DEFAULT_MAX_QUEUED))
                    .ingest_bundle(0, &[cmd]);
            }
        }

        // 1. Advance movement/respawns for all players and collect shots fired this tick
        let mut pending_shots = Vec::new();
        for (&peer_id, player) in &mut self.players {
            let mut p = player.bind_mut();
            if p.fire_cooldown_ticks > 0 {
                p.fire_cooldown_ticks -= 1;
            }
            if let LifeState::Dead { respawn_ticks } = &mut p.life {
                *respawn_ticks -= 1;
                if let Some(buf) = self.server_input_buffers.get_mut(&peer_id) {
                    buf.advance_dead_tick();
                }
                if *respawn_ticks <= 0 {
                    let spawn = self.spawn_points[self.spawn_cursor % self.spawn_points.len()];
                    self.spawn_cursor = self.spawn_cursor.wrapping_add(1);
                    p.respawn_at(spawn);
                }
                continue;
            }

            let cmd = self
                .server_input_buffers
                .get_mut(&peer_id)
                .and_then(ServerInputBuffer::pop_next)
                .unwrap_or(PlayerInputCmd {
                    tick: p.last_processed_input_tick,
                    client_view_tick: self.server_tick,
                    move_right: 0.0,
                    move_forward: 0.0,
                    yaw: p.yaw,
                    pitch: p.pitch,
                    buttons: InputButtons::NONE,
                });
            p.simulate_movement_tick(cmd, dt, None);
            p.last_processed_input_tick = cmd.tick;
            if cmd.buttons.contains(InputButtons::FIRE) && p.fire_cooldown_ticks <= 0 {
                p.fire_cooldown_ticks = SimConfig::DEFAULT.fire_cooldown_ticks;
                pending_shots.push((peer_id, cmd));
            }
        }

        // 2. Record authoritative pre-damage poses so host & mutual same-tick shots are order-independent
        let mut poses = Vec::with_capacity(self.players.len());
        for player in self.players.values() {
            let p = player.bind();
            poses.push(CapsulePose {
                peer_id: p.peer_id,
                feet_position: to_core(player.get_global_position()),
                radius: SimConfig::DEFAULT.player_radius,
                height: SimConfig::DEFAULT.player_height,
                is_alive: p.is_alive(),
            });
        }
        self.lag_comp.record_tick(self.server_tick, poses);

        // 3. Resolve all shots fired this tick against recorded poses
        for (shooter_id, cmd) in pending_shots {
            self.handle_server_shot(shooter_id, cmd);
        }

        // 4. Broadcast post-combat authoritative world snapshot to all remote clients
        let mut snapshots = Vec::with_capacity(self.players.len());
        for player in self.players.values() {
            let p = player.bind();
            let (buf_depth, echoed_time) = self
                .server_input_buffers
                .get(&p.peer_id)
                .map_or((0, 0), |b| (b.buffered_len(), b.last_client_time_ms()));
            snapshots.push(PlayerSnapshot {
                peer_id: p.peer_id,
                server_tick: self.server_tick,
                last_processed_input_tick: p.last_processed_input_tick,
                position: to_core(player.get_global_position()),
                velocity: to_core(player.get_velocity()),
                yaw: p.yaw,
                pitch: p.pitch,
                is_grounded: player.is_on_floor(),
                health: p.health(),
                is_alive: p.is_alive(),
                kills: p.kills,
                deaths: p.deaths,
                server_input_buffer_depth: buf_depth,
                echoed_client_time_ms: echoed_time,
            });
        }

        let encoded = SnapshotCodec::encode(self.server_tick, &snapshots);
        self.telemetry.record_tx(Self::now_ms_u32(), encoded.len());
        let bytes = PackedByteArray::from(encoded.as_slice());
        self.base_mut()
            .rpc("receive_world_snapshot_rpc", &[bytes.to_variant()]);
    }

    fn apply_pending_client_reconciliation(&mut self, dt: f32) {
        let local_id = self.local_peer_id();
        let Some(local_snap) = self.pending_local_snapshot.take() else {
            return;
        };
        if let Some(local_player) = self.players.get_mut(&local_id)
            && local_player
                .bind_mut()
                .apply_server_reconciliation(local_snap, dt)
        {
            self.telemetry.record_misprediction();
        }
    }

    fn step_client_tick(&mut self, dt: f32) {
        self.apply_pending_client_reconciliation(dt);

        let local_id = self.local_peer_id();
        let Some(local_player) = self.players.get_mut(&local_id) else {
            return;
        };

        let mut p = local_player.bind_mut();
        if !p.is_alive() {
            return;
        }

        self.client_tick = self.client_tick.wrapping_add(1);
        let view_tick = self.remote_render_tick.round().max(0.0) as u32;
        let cmd = p.sample_local_input(self.client_tick, view_tick);

        // Local client-side prediction
        p.simulate_movement_tick(cmd, dt, None);
        let pos = to_core(p.base().get_global_position());
        let vel = to_core(p.base().get_velocity());
        p.prediction.record(cmd, pos, vel);
        let bundle = p
            .prediction
            .recent_inputs(SimConfig::DEFAULT.max_redundant_inputs);
        drop(p);

        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms_u32 = now_ms_u64 as u32;
        let encoded = InputPacketCodec::encode(now_ms_u32, &bundle);
        self.telemetry.record_tx(now_ms_u32, encoded.len());

        if self.outbound_sim.config().is_disabled() {
            let bytes = PackedByteArray::from(encoded.as_slice());
            self.base_mut()
                .rpc_id(1, "submit_client_input_rpc", &[bytes.to_variant()]);
        } else {
            self.outbound_sim.enqueue(now_ms_u64, encoded);
        }
    }

    fn handle_server_shot(&mut self, shooter_id: i64, cmd: PlayerInputCmd) {
        let Some((eye_origin, shooter_yaw, shooter_pitch)) = self.players.get(&shooter_id).map(|p| {
            let b = p.bind();
            (b.eye_position(), b.yaw, b.pitch)
        }) else {
            return;
        };

        let look_dir_core = PMove::compute_look_direction(shooter_yaw, shooter_pitch);
        let look_dir = to_godot(look_dir_core);
        let ray_end = eye_origin + look_dir * SimConfig::DEFAULT.max_shot_distance;

        // First clip shot against static world geometry (layer 1)
        let mut max_player_dist = SimConfig::DEFAULT.max_shot_distance;
        let mut final_hit_point = ray_end;

        if let Some(mut space_state) = self
            .base()
            .get_world_3d()
            .and_then(|w| w.get_direct_space_state())
            && let Some(mut query) = PhysicsRayQueryParameters3D::create(eye_origin, ray_end)
        {
            query.set_collision_mask(1);
            let world_hit = space_state.intersect_ray(&query);
            if let Some(pos_var) = world_hit.get("position")
                && let Ok(wall_point) = pos_var.try_to::<Vector3>()
            {
                max_player_dist = eye_origin.distance_to(wall_point);
                final_hit_point = wall_point;
            }
        }

        // Rewind enemy hitboxes to shooter's view tick (clamped to `max_rewind_ticks`)
        let rewind_tick = if shooter_id == 1 {
            self.server_tick
        } else {
            cmd.client_view_tick
        };

        let mut confirmed_hit = false;

        if let Some(hit) = self.lag_comp.rewind_and_raycast(
            rewind_tick,
            shooter_id,
            to_core(eye_origin),
            look_dir_core,
            max_player_dist,
        ) {
            let mut killed = false;
            if let Some(victim) = self.players.get_mut(&hit.hit_peer_id) {
                let mut v = victim.bind_mut();
                if v.is_alive() {
                    confirmed_hit = true;
                    final_hit_point = to_godot(hit.hit_point);
                    let dmg = if hit.is_headshot {
                        SimConfig::DEFAULT.head_damage
                    } else {
                        SimConfig::DEFAULT.body_damage
                    };
                    killed = v.apply_damage(dmg);
                }
            }

            if killed {
                if let Some(buf) = self.server_input_buffers.get_mut(&hit.hit_peer_id) {
                    buf.clear_pending();
                }
                if let Some(shooter) = self.players.get_mut(&shooter_id) {
                    shooter.bind_mut().kills += 1;
                }
                let tag = if hit.is_headshot { " [HEADSHOT]" } else { "" };
                self.send_killfeed(&format!(
                    "Peer {shooter_id} fragged Peer {}{tag}",
                    hit.hit_peer_id
                ));
            }
        }

        self.send_shot_fx(eye_origin, final_hit_point, confirmed_hit);
    }

    fn send_shot_fx(&mut self, start: Vector3, end: Vector3, hit_player: bool) {
        if !self.is_dedicated() {
            self.spawn_tracer_beam(start, end, hit_player);
        }
        self.base_mut().rpc(
            "broadcast_shot_fx_rpc",
            &[start.to_variant(), end.to_variant(), hit_player.to_variant()],
        );
    }

    fn send_killfeed(&mut self, message: &str) {
        if !self.is_dedicated() {
            self.hud.bind_mut().add_killfeed_entry(message);
        }
        let gstr = GString::from(message);
        self.base_mut()
            .rpc("broadcast_killfeed_rpc", &[gstr.to_variant()]);
    }

    fn spawn_tracer_beam(&mut self, start: Vector3, end: Vector3, hit_player: bool) {
        let delta = end - start;
        let length = delta.length();
        if !length.is_finite() || length < 0.05 {
            return;
        }

        let mut mesh = BoxMesh::new_gd();
        mesh.set_size(Vector3::new(0.035, 0.035, length));

        let mut mat = StandardMaterial3D::new_gd();
        mat.set_shading_mode(ShadingMode::UNSHADED);
        mat.set_albedo(if hit_player {
            Color::from_rgb(1.0, 0.25, 0.35)
        } else {
            Color::from_rgb(0.25, 0.85, 1.0)
        });

        let mut beam = MeshInstance3D::new_alloc();
        beam.set_mesh(&mesh);
        beam.set_material_override(&mat);

        self.fx_root.add_child(&beam);
        beam.set_global_position(start + delta * 0.5);
        let dir = delta / length;
        let up = if dir.dot(Vector3::UP).abs() > 0.99 {
            Vector3::RIGHT
        } else {
            Vector3::UP
        };
        beam.look_at_ex(end).up(up).done();

        if let Some(timer) = self.base().get_tree().create_timer(0.12) {
            timer.signals().timeout().connect(move || {
                if beam.is_instance_valid() {
                    beam.queue_free();
                }
            });
        }
    }

    fn spawn_player(&mut self, peer_id: i64, spawn_pos: Vector3) {
        if self.players.contains_key(&peer_id) {
            return;
        }
        let Some(scene) = &self.player_scene else {
            godot_error!("[World] `player_scene` is not assigned on GameWorld.");
            return;
        };
        let mut player = scene.instantiate_as::<PlayerController>();
        let is_server = matches!(self.session, SessionState::Server { .. });
        let is_local = !self.is_dedicated() && peer_id == self.local_peer_id();
        player.bind_mut().configure(peer_id, is_local, is_server);
        self.players_root.add_child(&player);
        player.set_global_position(spawn_pos);
        self.players.insert(peer_id, player);
    }

    fn despawn_player(&mut self, peer_id: i64) {
        if let Some(mut player) = self.players.remove(&peer_id) {
            if player.bind().is_local_player {
                self.pending_local_snapshot = None;
            }
            player.queue_free();
        }
        self.server_input_buffers.remove(&peer_id);
    }

    fn clear_world(&mut self) {
        for (_, mut player) in self.players.drain() {
            player.queue_free();
        }
        self.server_input_buffers.clear();
        self.pending_local_snapshot = None;
        self.lag_comp.clear();
        self.clock_sync.reset();
        self.telemetry.reset();
        self.outbound_sim.clear();
        self.inbound_sim.clear();
        self.hud.bind_mut().clear_killfeed();
    }

    fn next_spawn_point(&mut self) -> Vector3 {
        let pt = self.spawn_points[self.spawn_cursor % self.spawn_points.len()];
        self.spawn_cursor = self.spawn_cursor.wrapping_add(1);
        pt
    }

    fn update_local_hud(&mut self) {
        if self.is_dedicated() {
            return;
        }
        let local_id = self.local_peer_id();
        let Some(local) = self.players.get(&local_id) else {
            return;
        };

        let p = local.bind();
        let horiz_speed = PMove::horizontal_speed(to_core(local.get_velocity()));
        let tick = match self.session {
            SessionState::Server { .. } => self.server_tick,
            _ => self.latest_received_server_tick,
        };
        let (hp, kills, deaths) = (p.health(), p.kills, p.deaths);
        drop(p);

        self.hud
            .bind_mut()
            .update_stats(hp, horiz_speed, kills, deaths, tick, self.players.len());

        if self.hud.bind().is_netgraph_visible() {
            let stats = self.current_net_stats();
            let sim_summary = self.sim_summary();
            self.hud.bind_mut().update_netgraph(stats, &sim_summary);
        }
    }
}
