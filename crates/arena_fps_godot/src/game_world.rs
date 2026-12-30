use std::collections::HashMap;

use arena_fps_core::{
    CapsulePose, ClientMessage, ClockSyncController, DeliveryChannel, GuardVerdict,
    HandshakeResult, InputButtons, LagCompensationHistory, NetSimConfig, NetStats, NetTelemetry,
    NetTransport, PMove, PROTOCOL_VERSION, PacketDelayQueue, PeerGuard, PeerGuardConfig,
    PlayerInputCmd, PlayerSnapshot, ProtocolCodec, ServerInputBuffer, ServerMessage, SimConfig,
    SnapshotHistory, SubTickKillTracker, SubTickShot, Vec3, interpolate_subtick_eye,
    sanitize_player_name,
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
/// Grace ticks (~125 ms at 64 Hz) after sending `Welcome(rejected)` / `Kick` before ENet teardown.
const DISCONNECT_GRACE_TICKS: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Idle,
    Server { is_dedicated: bool },
    ClientHandshaking,
    ClientActive,
}

struct PendingShot {
    peer_id: i64,
    client_view_tick: u32,
    shot: SubTickShot,
    prev_eye: Vec3,
    curr_eye: Vec3,
}

/// Authoritative 64 Hz simulation manager routed strictly through `NetTransport` + `ProtocolCodec`:
/// - Server: gates peers on `ClientMessage::Hello`, enforces `PeerGuard` rate limits/speedhack
///   budgets/strikes, runs 64 Hz `PMove` + lag-compensated hitscan, and sends per-peer quantized
///   delta snapshots from `SnapshotHistory`.
/// - Client: completes versioned handshake, predicts at fixed 1/64 s steps paced by a fractional
///   tick accumulator, sends redundant `ClientMessage::Input` bundles with `acked_server_tick`,
///   reconciles in `_physics_process`, and interpolates remote peers in `_process`.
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
    peer_names: HashMap<i64, String>,
    peer_guards: HashMap<i64, PeerGuard>,
    peer_acked_ticks: HashMap<i64, u32>,
    pending_disconnects: HashMap<i64, u32>,
    server_input_buffers: HashMap<i64, ServerInputBuffer>,
    snapshot_history: SnapshotHistory,
    lag_comp: LagCompensationHistory,

    clock_sync: ClockSyncController,
    telemetry: NetTelemetry,
    outbound_sim: PacketDelayQueue<Vec<u8>>,
    inbound_sim: PacketDelayQueue<Vec<u8>>,

    pending_local_snapshot: Option<PlayerSnapshot>,
    session: SessionState,
    suppress_auto_hello: bool,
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
            peer_names: HashMap::new(),
            peer_guards: HashMap::new(),
            peer_acked_ticks: HashMap::new(),
            pending_disconnects: HashMap::new(),
            server_input_buffers: HashMap::new(),
            snapshot_history: SnapshotHistory::new(SnapshotHistory::DEFAULT_CAPACITY),
            lag_comp: LagCompensationHistory::new(SimConfig::DEFAULT, 64),
            clock_sync: ClockSyncController::new(SimConfig::DEFAULT),
            telemetry: NetTelemetry::new(),
            outbound_sim: PacketDelayQueue::new(NetSimConfig::DISABLED),
            inbound_sim: PacketDelayQueue::new(
                NetSimConfig::DISABLED.with_seed(1 ^ INBOUND_SIM_SEED_SALT),
            ),
            pending_local_snapshot: None,
            session: SessionState::Idle,
            suppress_auto_hello: false,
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
        net.signals()
            .packet_received()
            .connect_other(&me, Self::on_packet_received);
    }

    fn process(&mut self, delta: f64) {
        if self.session != SessionState::ClientActive {
            return;
        }

        if self.is_peer_connected() {
            self.flush_net_sim();
        }

        let interp_delay = self.clock_sync.interp_delay_ticks();
        let target_render_tick =
            (f64::from(self.latest_received_server_tick) - interp_delay).max(0.0);
        if (self.remote_render_tick - target_render_tick).abs() > 6.0 {
            self.remote_render_tick = target_render_tick;
        } else {
            self.remote_render_tick += delta * f64::from(SimConfig::DEFAULT.tick_rate);
            self.remote_render_tick +=
                (target_render_tick - self.remote_render_tick) * (delta * 5.0).min(1.0);
        }

        let local_id = self.local_peer_id();
        let render_tick = self.remote_render_tick;
        for (&peer_id, player) in &mut self.players {
            let mut p = player.bind_mut();
            if peer_id == local_id {
                p.set_latest_render_tick(render_tick);
            } else {
                p.update_remote_interpolation(render_tick);
            }
        }
    }

    fn physics_process(&mut self, _delta: f64) {
        if self.session == SessionState::Idle || !self.is_peer_connected() {
            return;
        }

        let dt = SimConfig::DEFAULT.tick_delta();
        match self.session {
            SessionState::Idle | SessionState::ClientHandshaking => return,
            SessionState::Server { is_dedicated } => self.step_server_tick(dt, is_dedicated),
            SessionState::ClientActive => {
                self.flush_net_sim();
                let steps = self.clock_sync.advance_client_steps();
                if steps == 0 {
                    let local_id = self.local_peer_id();
                    if let Some(local_player) = self.players.get_mut(&local_id) {
                        local_player.bind_mut().clamp_pending_fire_to_tick_start();
                    }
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
    #[func]
    pub fn get_remote_render_tick(&self) -> f64 {
        self.remote_render_tick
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
    pub fn get_player_display_name(&self, peer_id: i64) -> GString {
        GString::from(self.display_name_for(peer_id).as_str())
    }

    #[func]
    pub fn is_client_authenticated(&self) -> bool {
        self.session == SessionState::ClientActive
    }

    #[func]
    pub fn set_suppress_auto_hello(&mut self, suppress: bool) {
        self.suppress_auto_hello = suppress;
    }

    /// Sends a raw protocol payload directly to the server (peer 1) for protocol/anti-cheat E2E tests.
    #[func]
    pub fn send_raw_to_server(&mut self, payload: PackedByteArray, reliable: bool) {
        let channel = if reliable {
            DeliveryChannel::Reliable
        } else {
            DeliveryChannel::Unreliable
        };
        self.net
            .bind_mut()
            .send(1, channel, payload.as_slice());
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

    fn display_name_for(&self, peer_id: i64) -> String {
        self.peer_names
            .get(&peer_id)
            .cloned()
            .unwrap_or_else(|| sanitize_player_name("", peer_id))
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

    fn on_packet_received(&mut self, sender_id: i64, payload: PackedByteArray) {
        match self.session {
            SessionState::Idle => {}
            SessionState::Server { .. } => {
                self.handle_server_packet(sender_id, payload.as_slice());
            }
            SessionState::ClientHandshaking | SessionState::ClientActive => {
                if sender_id == 1 {
                    self.handle_client_packet(payload.as_slice());
                }
            }
        }
    }

    fn handle_server_packet(&mut self, sender_id: i64, payload: &[u8]) {
        if self.pending_disconnects.contains_key(&sender_id) {
            return;
        }
        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms_u32 = now_ms_u64 as u32;

        // 1. Per-peer packet rate limit BEFORE decode.
        let Some(guard) = self.peer_guards.get_mut(&sender_id) else {
            return;
        };
        match guard.allow_packet(now_ms_u64) {
            GuardVerdict::Allow => {}
            GuardVerdict::Drop => return,
            GuardVerdict::Kick { reason } => {
                self.kick_peer(sender_id, reason);
                return;
            }
        }

        self.telemetry.record_rx(now_ms_u32, payload.len());

        // 2. Decode & validate versioned client envelope.
        let msg = match ProtocolCodec::try_decode_client(payload, &SimConfig::DEFAULT) {
            Ok(m) => m,
            Err(_) => {
                self.record_peer_violation(
                    sender_id,
                    now_ms_u64,
                    "Disconnected: too many malformed packets.",
                );
                return;
            }
        };

        // 3. Dispatch validated message.
        match msg {
            ClientMessage::Hello {
                protocol_version,
                sim_tick_rate,
                player_name,
            } => {
                let active_players = self.players.len();
                let res = {
                    let Some(guard) = self.peer_guards.get_mut(&sender_id) else {
                        return;
                    };
                    guard.handle_hello(
                        sender_id,
                        protocol_version,
                        sim_tick_rate,
                        &player_name,
                        active_players,
                        NetworkManager::MAX_PLAYERS as usize,
                        SimConfig::DEFAULT.tick_rate as u16,
                    )
                };

                match res {
                    HandshakeResult::Accepted { display_name } => {
                        self.peer_names.insert(sender_id, display_name.clone());
                        self.peer_acked_ticks.insert(sender_id, 0);
                        let roster: Vec<(i64, String)> = self
                            .peer_names
                            .iter()
                            .map(|(&id, name)| (id, name.clone()))
                            .collect();
                        let welcome = ProtocolCodec::encode_server(&ServerMessage::Welcome {
                            accepted: true,
                            protocol_version: PROTOCOL_VERSION,
                            assigned_peer_id: sender_id,
                            server_tick: self.server_tick,
                            reason: String::new(),
                            roster,
                        });
                        self.net
                            .bind_mut()
                            .send(sender_id, DeliveryChannel::Reliable, &welcome);

                        let spawn = self.next_spawn_point();
                        self.spawn_player(sender_id, spawn);

                        let joined = ProtocolCodec::encode_server(&ServerMessage::PlayerJoined {
                            peer_id: sender_id,
                            name: display_name.clone(),
                        });
                        self.send_to_authenticated_remotes(
                            DeliveryChannel::Reliable,
                            &joined,
                            Some(sender_id),
                        );
                        self.send_killfeed(&format!("{display_name} joined the arena"));
                    }
                    HandshakeResult::Rejected { reason } => {
                        godot_print!("[Net] Rejected peer {sender_id}: {reason}");
                        let reject = ProtocolCodec::encode_server(&ServerMessage::Welcome {
                            accepted: false,
                            protocol_version: PROTOCOL_VERSION,
                            assigned_peer_id: 0,
                            server_tick: 0,
                            reason,
                            roster: Vec::new(),
                        });
                        self.net
                            .bind_mut()
                            .send(sender_id, DeliveryChannel::Reliable, &reject);
                        self.peer_guards.remove(&sender_id);
                        self.pending_disconnects
                            .insert(sender_id, DISCONNECT_GRACE_TICKS);
                    }
                    HandshakeResult::ProtocolViolation => {
                        self.record_peer_violation(
                            sender_id,
                            now_ms_u64,
                            "Disconnected: duplicate handshake.",
                        );
                    }
                }
            }
            ClientMessage::Input {
                client_send_time_ms,
                acked_server_tick,
                commands,
            } => {
                let is_auth = self
                    .peer_guards
                    .get(&sender_id)
                    .is_some_and(PeerGuard::is_authenticated);
                if !is_auth {
                    self.record_peer_violation(
                        sender_id,
                        now_ms_u64,
                        "Disconnected: gameplay packet before handshake.",
                    );
                    return;
                }

                // Update monotonic baseline ACK even while dead so delta compression stays active.
                if acked_server_tick <= self.server_tick {
                    let entry = self.peer_acked_ticks.entry(sender_id).or_insert(0);
                    if acked_server_tick > *entry {
                        *entry = acked_server_tick;
                    }
                }

                let is_alive = self
                    .players
                    .get(&sender_id)
                    .is_some_and(|p| p.bind().is_alive());
                if !is_alive {
                    return;
                }

                let buf = self
                    .server_input_buffers
                    .entry(sender_id)
                    .or_insert_with(|| ServerInputBuffer::new(ServerInputBuffer::DEFAULT_MAX_QUEUED));
                let new_ticks = buf.count_new_ticks(&commands);
                let verdict = self
                    .peer_guards
                    .get_mut(&sender_id)
                    .map_or(GuardVerdict::Drop, |g| {
                        g.allow_input_ticks(now_ms_u64, new_ticks)
                    });
                match verdict {
                    GuardVerdict::Allow => buf.ingest_bundle(client_send_time_ms, &commands),
                    GuardVerdict::Drop => {}
                    GuardVerdict::Kick { reason } => self.kick_peer(sender_id, reason),
                }
            }
            ClientMessage::SetReady { .. }
            | ClientMessage::SetRole { .. }
            | ClientMessage::SnapshotAck { .. } => {}
        }
    }

    fn handle_client_packet(&mut self, payload: &[u8]) {
        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms_u32 = now_ms_u64 as u32;
        self.telemetry.record_rx(now_ms_u32, payload.len());

        let msg = match ProtocolCodec::try_decode_server(payload) {
            Ok(m) => m,
            Err(err) => {
                godot_warn!(
                    "[Net] Dropped malformed server packet ({} B): {err:?}",
                    payload.len()
                );
                return;
            }
        };

        match msg {
            ServerMessage::Welcome {
                accepted,
                reason,
                roster,
                ..
            } => {
                if self.session != SessionState::ClientHandshaking {
                    return;
                }
                if !accepted {
                    godot_print!("[Net] Handshake rejected: {reason}");
                    self.session = SessionState::Idle;
                    self.net.call_deferred(
                        "close_with_reason",
                        &[GString::from(reason.as_str()).to_variant()],
                    );
                    return;
                }

                self.peer_names.clear();
                for (id, name) in roster {
                    self.peer_names.insert(id, name);
                }
                self.session = SessionState::ClientActive;
                self.hud.bind_mut().show_in_game_hud(true);
                Input::singleton().set_mouse_mode(MouseMode::CAPTURED);
            }
            ServerMessage::Kick { reason } => {
                godot_print!("[Net] Kicked by server: {reason}");
                self.session = SessionState::Idle;
                self.net.call_deferred(
                    "close_with_reason",
                    &[GString::from(reason.as_str()).to_variant()],
                );
            }
            ServerMessage::Snapshot(delta_bytes) => {
                if self.session != SessionState::ClientActive {
                    return;
                }
                if self.inbound_sim.config().is_disabled() {
                    self.process_world_snapshot_bytes(&delta_bytes, now_ms_u32);
                } else {
                    self.inbound_sim.enqueue(now_ms_u64, delta_bytes);
                }
            }
            ServerMessage::PlayerJoined { peer_id, name } => {
                self.peer_names.insert(peer_id, name);
            }
            ServerMessage::PlayerLeft { peer_id } => {
                self.peer_names.remove(&peer_id);
                self.despawn_player(peer_id);
            }
            ServerMessage::ShotFx {
                start,
                end,
                hit_player,
            } => {
                if self.session == SessionState::ClientActive {
                    self.spawn_tracer_beam(to_godot(start), to_godot(end), hit_player);
                }
            }
            ServerMessage::Killfeed { message } => {
                self.hud.bind_mut().add_killfeed_entry(&message);
            }
            ServerMessage::MatchState(_) | ServerMessage::Scoreboard { .. } => {}
        }
    }

    fn flush_net_sim(&mut self) {
        let now_ms_u64 = Time::singleton().get_ticks_msec();
        let now_ms_u32 = now_ms_u64 as u32;

        for pkt in self.outbound_sim.drain_ready(now_ms_u64) {
            self.net
                .bind_mut()
                .send(1, DeliveryChannel::Unreliable, &pkt);
        }

        for pkt in self.inbound_sim.drain_ready(now_ms_u64) {
            self.process_world_snapshot_bytes(&pkt, now_ms_u32);
        }
    }

    fn process_world_snapshot_bytes(&mut self, bytes: &[u8], now_ms: u32) {
        let world_snap = match self.snapshot_history.decode_and_apply(bytes) {
            Ok(Some(snap)) => snap,
            Ok(None) => return,
            Err(err) => {
                godot_warn!(
                    "[Net] Dropped malformed delta snapshot ({} B): {err:?}",
                    bytes.len()
                );
                return;
            }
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

    fn record_peer_violation(&mut self, peer_id: i64, now_ms: u64, reason: &'static str) {
        let verdict = self
            .peer_guards
            .get_mut(&peer_id)
            .map_or(GuardVerdict::Drop, |g| g.record_violation(now_ms, reason));
        if let GuardVerdict::Kick { reason } = verdict {
            self.kick_peer(peer_id, reason);
        }
    }

    fn remove_peer(&mut self, peer_id: i64, killfeed_suffix: &str) {
        self.peer_guards.remove(&peer_id);
        self.peer_acked_ticks.remove(&peer_id);
        self.server_input_buffers.remove(&peer_id);

        if let Some(name) = self.peer_names.remove(&peer_id) {
            self.despawn_player(peer_id);
            let left = ProtocolCodec::encode_server(&ServerMessage::PlayerLeft { peer_id });
            self.send_to_authenticated_remotes(DeliveryChannel::Reliable, &left, Some(peer_id));
            self.send_killfeed(&format!("{name} {killfeed_suffix}"));
        }
    }

    fn kick_peer(&mut self, peer_id: i64, reason: &str) {
        godot_print!("[Net] Kicking peer {peer_id}: {reason}");
        let kick_bytes = ProtocolCodec::encode_server(&ServerMessage::Kick {
            reason: reason.to_string(),
        });
        self.net
            .bind_mut()
            .send(peer_id, DeliveryChannel::Reliable, &kick_bytes);

        self.remove_peer(peer_id, "was kicked");
        self.pending_disconnects
            .insert(peer_id, DISCONNECT_GRACE_TICKS);
    }

    fn send_to_authenticated_remotes(
        &mut self,
        channel: DeliveryChannel,
        payload: &[u8],
        exclude_peer: Option<i64>,
    ) {
        let targets: Vec<i64> = self
            .peer_guards
            .iter()
            .filter(|&(&id, g)| g.is_authenticated() && exclude_peer != Some(id))
            .map(|(&id, _)| id)
            .collect();
        let mut net = self.net.bind_mut();
        for peer_id in targets {
            net.send(peer_id, channel, payload);
        }
    }

    fn on_session_started(&mut self, is_server: bool, is_dedicated: bool) {
        self.clear_world();
        self.server_tick = 0;
        self.client_tick = 0;
        self.latest_received_server_tick = 0;
        self.remote_render_tick = 0.0;

        if is_server {
            self.session = SessionState::Server { is_dedicated };
            if !is_dedicated {
                let host_name = sanitize_player_name(self.net.bind().local_player_name(), 1);
                self.peer_names.insert(1, host_name);
                let spawn = self.next_spawn_point();
                self.spawn_player(1, spawn);
                self.hud.bind_mut().show_in_game_hud(false);
                Input::singleton().set_mouse_mode(MouseMode::CAPTURED);
            }
            return;
        }

        // Client connected via ENet -> enter handshaking state until `ServerMessage::Welcome`.
        self.session = SessionState::ClientHandshaking;
        self.hud.bind_mut().set_lobby_status("Handshaking...");
        if !self.suppress_auto_hello {
            let player_name = self.net.bind().local_player_name().to_string();
            let hello = ProtocolCodec::encode_client(&ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                sim_tick_rate: SimConfig::DEFAULT.tick_rate as u16,
                player_name,
            });
            self.net
                .bind_mut()
                .send(1, DeliveryChannel::Reliable, &hello);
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
        let now_ms = Time::singleton().get_ticks_msec();
        self.peer_guards
            .insert(peer_id, PeerGuard::new(now_ms, PeerGuardConfig::DEFAULT));
    }

    fn on_peer_left(&mut self, peer_id: i64) {
        if !matches!(self.session, SessionState::Server { .. }) {
            return;
        }
        self.pending_disconnects.remove(&peer_id);
        self.remove_peer(peer_id, "left");
    }

    fn step_server_tick(&mut self, dt: f32, is_dedicated: bool) {
        self.server_tick = self.server_tick.wrapping_add(1);
        let now_ms_u64 = Time::singleton().get_ticks_msec();

        // 0a. Complete pending graceful disconnects after reliable Kick/Welcome(rejected) flushes.
        let mut ready_disconnects = Vec::new();
        for (&peer_id, ticks_left) in &mut self.pending_disconnects {
            *ticks_left = ticks_left.saturating_sub(1);
            if *ticks_left == 0 {
                ready_disconnects.push(peer_id);
            }
        }
        for peer_id in ready_disconnects {
            self.pending_disconnects.remove(&peer_id);
            self.net.bind_mut().disconnect_peer(peer_id);
        }

        // 0b. Enforce 5-second handshake timeout on pending peers.
        let timed_out: Vec<(i64, &'static str)> = self
            .peer_guards
            .iter()
            .filter_map(|(&id, g)| g.check_handshake_timeout(now_ms_u64).map(|r| (id, r)))
            .collect();
        for (peer_id, reason) in timed_out {
            self.kick_peer(peer_id, reason);
        }

        // If listen server, sample host's local input directly while alive
        if !is_dedicated {
            let host_tick = f64::from(self.server_tick);
            let host_cmd = self.players.get_mut(&1).and_then(|host| {
                let mut b = host.bind_mut();
                b.is_alive().then(|| {
                    let next_tick = b.last_processed_input_tick.wrapping_add(1);
                    b.sample_local_input(next_tick, host_tick)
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
                    subtick_shot: None,
                });
            let prev_eye = to_core(p.eye_position());
            p.simulate_movement_tick(cmd, dt, None);
            let curr_eye = to_core(p.eye_position());
            p.last_processed_input_tick = cmd.tick;
            if cmd.buttons.contains(InputButtons::FIRE) && p.fire_cooldown_ticks <= 0 {
                let shot = cmd.subtick_shot.unwrap_or(SubTickShot {
                    fire_frac: 0,
                    view_frac: 0,
                    aim_yaw: cmd.yaw,
                    aim_pitch: cmd.pitch,
                });
                pending_shots.push(PendingShot {
                    peer_id,
                    client_view_tick: cmd.client_view_tick,
                    shot,
                    prev_eye,
                    curr_eye,
                });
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

        // 3. Resolve shots in ascending sub-tick order; strictly later shots by a killed peer are negated
        pending_shots.sort_by_key(|s| (s.shot.fire_frac, s.peer_id));
        let mut kill_tracker = SubTickKillTracker::default();
        for pending in pending_shots {
            if kill_tracker.was_killed_before(pending.peer_id, pending.shot.fire_frac) {
                continue;
            }
            self.handle_server_shot(pending, &mut kill_tracker);
        }

        // 4. Record quantized baseline and send per-peer delta snapshots to authenticated clients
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

        self.snapshot_history
            .record_server_snapshot(self.server_tick, &snapshots);

        let now_ms_u32 = now_ms_u64 as u32;
        let recipients: Vec<(i64, u32)> = self
            .peer_guards
            .iter()
            .filter(|(_, g)| g.is_authenticated())
            .map(|(&id, _)| (id, self.peer_acked_ticks.get(&id).copied().unwrap_or(0)))
            .collect();

        let mut net = self.net.bind_mut();
        for (peer_id, acked_tick) in recipients {
            let delta = self
                .snapshot_history
                .encode_for_peer(self.server_tick, acked_tick);
            let wire = ProtocolCodec::encode_server(&ServerMessage::Snapshot(delta));
            self.telemetry.record_tx(now_ms_u32, wire.len());
            net.send(peer_id, DeliveryChannel::UnreliableOrdered, &wire);
        }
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
        let cmd = p.sample_local_input(self.client_tick, self.remote_render_tick);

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
        let encoded = ProtocolCodec::encode_client(&ClientMessage::Input {
            client_send_time_ms: now_ms_u32,
            acked_server_tick: self.latest_received_server_tick,
            commands: bundle,
        });
        self.telemetry.record_tx(now_ms_u32, encoded.len());

        if self.outbound_sim.config().is_disabled() {
            self.net
                .bind_mut()
                .send(1, DeliveryChannel::Unreliable, &encoded);
        } else {
            self.outbound_sim.enqueue(now_ms_u64, encoded);
        }
    }

    fn handle_server_shot(&mut self, pending: PendingShot, kill_tracker: &mut SubTickKillTracker) {
        let Some(shooter) = self.players.get_mut(&pending.peer_id) else {
            return;
        };
        shooter.bind_mut().fire_cooldown_ticks = SimConfig::DEFAULT.fire_cooldown_ticks;

        // Listen-server host renders statically at `server_tick - 1` (physics_interpolation is off),
        // while remote clients interpolate smoothly; keep `fire_frac` for same-tick duel ordering.
        let eye_frac = if pending.peer_id == 1 && self.server_tick > 1 {
            0
        } else {
            pending.shot.fire_frac
        };
        let eye_core = interpolate_subtick_eye(pending.prev_eye, pending.curr_eye, eye_frac);
        let eye_origin = to_godot(eye_core);

        let look_dir_core =
            PMove::compute_look_direction(pending.shot.aim_yaw, pending.shot.aim_pitch);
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

        // Rewind enemy hitboxes to shooter's exact fractional view tick (clamped to `max_rewind_ticks`)
        let (rewind_tick, rewind_frac) = if pending.peer_id == 1 {
            (self.server_tick.saturating_sub(1).max(1), 0)
        } else {
            (pending.client_view_tick, pending.shot.view_frac)
        };

        let mut confirmed_hit = false;

        if let Some(hit) = self.lag_comp.rewind_and_raycast_subtick(
            rewind_tick,
            rewind_frac,
            pending.peer_id,
            eye_core,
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
                kill_tracker.record_kill(hit.hit_peer_id, pending.shot.fire_frac);
                if let Some(buf) = self.server_input_buffers.get_mut(&hit.hit_peer_id) {
                    buf.clear_pending();
                }
                if let Some(shooter) = self.players.get_mut(&pending.peer_id) {
                    shooter.bind_mut().kills += 1;
                }
                let shooter_name = self.display_name_for(pending.peer_id);
                let victim_name = self.display_name_for(hit.hit_peer_id);
                let tag = if hit.is_headshot { " [HEADSHOT]" } else { "" };
                self.send_killfeed(&format!("{shooter_name} fragged {victim_name}{tag}"));
            }
        }

        self.send_shot_fx(eye_origin, final_hit_point, confirmed_hit);
    }

    fn send_shot_fx(&mut self, start: Vector3, end: Vector3, hit_player: bool) {
        if !self.is_dedicated() {
            self.spawn_tracer_beam(start, end, hit_player);
        }
        let wire = ProtocolCodec::encode_server(&ServerMessage::ShotFx {
            start: to_core(start),
            end: to_core(end),
            hit_player,
        });
        self.send_to_authenticated_remotes(DeliveryChannel::Reliable, &wire, None);
    }

    fn send_killfeed(&mut self, message: &str) {
        if !self.is_dedicated() {
            self.hud.bind_mut().add_killfeed_entry(message);
        }
        let wire = ProtocolCodec::encode_server(&ServerMessage::Killfeed {
            message: message.to_string(),
        });
        self.send_to_authenticated_remotes(DeliveryChannel::Reliable, &wire, None);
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
        self.peer_names.clear();
        self.peer_guards.clear();
        self.peer_acked_ticks.clear();
        self.pending_disconnects.clear();
        self.server_input_buffers.clear();
        self.snapshot_history.clear();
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
