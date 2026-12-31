use crate::settings_store::SettingsStore;
use arena_fps_core::{
    DeliveryChannel, MatchConfig, NetSimConfig, NetTransport, clean_player_name,
    parse_player_name_cli_arg,
};
use godot::classes::multiplayer_peer::TransferMode;
use godot::classes::{
    DisplayServer, ENetMultiplayerPeer, MultiplayerPeer, Node, Os, SceneMultiplayer,
};
use godot::global::Error;
use godot::prelude::*;

/// Manages ENetMultiplayerPeer lifecycle and implements the pure-Rust `NetTransport` boundary
/// over Godot 4's `SceneMultiplayer` (`send_bytes_ex` / `peer_packet` / `disconnect_peer`).
#[derive(GodotClass)]
#[class(base = Node)]
pub struct NetworkManager {
    is_dedicated_server: bool,
    initial_net_sim: NetSimConfig,
    initial_match_config: MatchConfig,
    local_player_name: String,
    last_synced_settings_name: String,
    base: Base<Node>,
}

impl NetworkManager {
    pub const DEFAULT_PORT: i32 = 7777;
    pub const MAX_PLAYERS: i32 = 16;

    pub fn initial_net_sim(&self) -> NetSimConfig {
        self.initial_net_sim
    }

    pub fn initial_match_config(&self) -> MatchConfig {
        self.initial_match_config
    }

    pub fn local_player_name(&self) -> &str {
        &self.local_player_name
    }

    fn scene_multiplayer(&self) -> Option<Gd<SceneMultiplayer>> {
        self.base()
            .get_multiplayer()
            .and_then(|mp| mp.try_cast::<SceneMultiplayer>().ok())
    }
}

impl NetTransport for NetworkManager {
    fn send(&mut self, peer_id: i64, channel: DeliveryChannel, payload: &[u8]) {
        let Some(mut mp) = self.scene_multiplayer() else {
            return;
        };
        let Ok(target_id) = i32::try_from(peer_id) else {
            return;
        };
        let bytes = PackedByteArray::from(payload);
        let err = mp
            .send_bytes_ex(&bytes)
            .id(target_id)
            .mode(to_transfer_mode(channel))
            .channel(0)
            .done();
        if err != Error::OK {
            godot_warn!("[Net] send_bytes to peer {peer_id} ({channel:?}) failed: {err:?}");
        }
    }

    fn disconnect_peer(&mut self, peer_id: i64) {
        let Some(mut mp) = self.scene_multiplayer() else {
            return;
        };
        if let Ok(target_id) = i32::try_from(peer_id) {
            mp.disconnect_peer(target_id);
        }
    }
}

#[godot_api]
impl INode for NetworkManager {
    fn init(base: Base<Node>) -> Self {
        Self {
            is_dedicated_server: false,
            initial_net_sim: NetSimConfig::DISABLED,
            initial_match_config: MatchConfig::DEFAULT,
            local_player_name: "Player".to_string(),
            last_synced_settings_name: "Player".to_string(),
            base,
        }
    }

    fn ready(&mut self) {
        if let Some(mp) = self.base().get_multiplayer() {
            let me = self.to_gd();
            mp.signals()
                .peer_connected()
                .connect_other(&me, Self::on_peer_connected);
            mp.signals()
                .peer_disconnected()
                .connect_other(&me, Self::on_peer_disconnected);
            mp.signals()
                .connected_to_server()
                .connect_other(&me, Self::on_connected_to_server);
            mp.signals()
                .connection_failed()
                .connect_other(&me, Self::on_connection_failed);
            mp.signals()
                .server_disconnected()
                .connect_other(&me, Self::on_server_disconnected);

            if let Ok(scene_mp) = mp.try_cast::<SceneMultiplayer>() {
                scene_mp
                    .signals()
                    .peer_packet()
                    .connect_other(&me, Self::on_peer_packet);
            }
        }

        let display_name = DisplayServer::singleton().get_name().to_string();
        let headless = display_name.eq_ignore_ascii_case("headless");
        let mut server_flag = false;
        let mut port = Self::DEFAULT_PORT;

        let os = Os::singleton();
        let (engine_args, user_args) = (os.get_cmdline_args(), os.get_cmdline_user_args());
        let all_args: Vec<String> = engine_args
            .as_slice()
            .iter()
            .chain(user_args.as_slice())
            .map(ToString::to_string)
            .collect();

        for arg in &all_args {
            if arg == "--server" {
                server_flag = true;
            } else if let Some(val) = arg.strip_prefix("--port=") {
                match val.parse::<i32>() {
                    Ok(parsed) if (1..=65535).contains(&parsed) => port = parsed,
                    _ => godot_warn!(
                        "[Net] Invalid --port argument '{arg}'; keeping port {port}."
                    ),
                }
            }
        }

        let store = self.base().try_get_node_as::<SettingsStore>("../SettingsStore");
        if let Some(store) = &store {
            self.last_synced_settings_name = store.bind().current().player_name.clone();
            let me = self.to_gd();
            store
                .signals()
                .settings_changed()
                .connect_other(&me, Self::on_settings_changed);
        }

        if let Some(cli_name) = parse_player_name_cli_arg(&all_args) {
            self.local_player_name = cli_name;
        } else {
            self.local_player_name = self.last_synced_settings_name.clone();
        }

        let (match_cfg, match_warnings) = MatchConfig::from_cli_args(&all_args);
        for warning in match_warnings {
            godot_warn!("{warning}");
        }
        self.initial_match_config = match_cfg;

        let (net_sim, sim_warnings) = NetSimConfig::from_cli_args(&all_args);
        for warning in sim_warnings {
            godot_warn!("{warning}");
        }
        self.initial_net_sim = net_sim;
        if !net_sim.is_disabled() {
            if headless || server_flag {
                godot_warn!(
                    "[Net] --net-* simulator flags apply only to client sessions and are ignored in server mode."
                );
            } else {
                godot_print!(
                    "[Net] Network simulator initialized from CLI: {}",
                    net_sim.summary()
                );
            }
        }

        if headless || server_flag {
            godot_print!("[Net] Auto-starting dedicated server on port {port}...");
            self.base_mut()
                .call_deferred("start_server", &[port.to_variant(), true.to_variant()]);
        }
    }
}

#[godot_api]
impl NetworkManager {
    #[signal]
    pub fn session_started(is_server: bool, is_dedicated: bool);

    #[signal]
    pub fn session_closed();

    #[signal]
    pub fn session_ended(reason: GString);

    #[signal]
    pub fn peer_joined(peer_id: i64);

    #[signal]
    pub fn peer_left(peer_id: i64);

    #[signal]
    pub fn packet_received(peer_id: i64, payload: PackedByteArray);

    #[func]
    pub fn is_dedicated_server(&self) -> bool {
        self.is_dedicated_server
    }

    #[func]
    pub fn set_player_name(&mut self, name: GString) {
        self.local_player_name = clean_player_name(&name.to_string());
    }

    #[func]
    pub fn get_player_name(&self) -> GString {
        GString::from(self.local_player_name.as_str())
    }

    #[func]
    pub fn set_host_match_config(
        &mut self,
        score_limit: i32,
        match_sec: i32,
        warmup_sec: i32,
        min_players: i32,
    ) {
        let mut cfg = self.initial_match_config;
        cfg.score_limit = score_limit.clamp(1, 9999);
        cfg.match_duration_sec = match_sec.clamp(5, 3600) as u16;
        cfg.warmup_duration_sec = warmup_sec.clamp(1, 300) as u16;
        cfg.min_players = min_players.clamp(1, 16) as u8;
        self.initial_match_config = cfg;
    }

    #[func]
    pub fn start_server(&mut self, port: i32, dedicated: bool) -> Error {
        self.close_session();
        let Some(mut mp) = self.base().get_multiplayer() else {
            godot_error!("[Net] Cannot start server: MultiplayerAPI is unavailable.");
            return Error::ERR_UNCONFIGURED;
        };

        let mut peer = ENetMultiplayerPeer::new_gd();
        let err = peer
            .create_server_ex(port)
            .max_clients(Self::MAX_PLAYERS)
            .done();
        if err != Error::OK {
            godot_error!("[Net] Failed to start server on port {port}: {err:?}");
            return err;
        }

        self.is_dedicated_server = dedicated;
        mp.set_multiplayer_peer(&peer.upcast::<MultiplayerPeer>());
        godot_print!("[Net] Server listening on UDP port {port} (dedicated={dedicated})");
        self.signals().session_started().emit(true, dedicated);
        Error::OK
    }

    #[func]
    pub fn join_server(&mut self, address: GString, port: i32) -> Error {
        self.close_session();
        let Some(mut mp) = self.base().get_multiplayer() else {
            godot_error!("[Net] Cannot join server: MultiplayerAPI is unavailable.");
            return Error::ERR_UNCONFIGURED;
        };

        let mut peer = ENetMultiplayerPeer::new_gd();
        let err = peer.create_client(&address, port);
        if err != Error::OK {
            godot_error!("[Net] Failed to connect to {address}:{port}: {err:?}");
            return err;
        }

        mp.set_multiplayer_peer(&peer.upcast::<MultiplayerPeer>());
        godot_print!("[Net] Connecting to {address}:{port}...");
        Error::OK
    }

    #[func]
    pub fn close_session(&mut self) {
        let mut had_enet = false;
        if let Some(mut mp) = self.base().get_multiplayer() {
            if let Some(mut existing) = mp.get_multiplayer_peer() {
                existing.close();
                had_enet = existing.try_cast::<ENetMultiplayerPeer>().is_ok();
            }
            mp.set_multiplayer_peer(Gd::null_arg());
        }
        self.is_dedicated_server = false;
        if had_enet {
            self.signals().session_closed().emit();
        }
    }

    /// Tears down the active ENet peer and emits `session_ended(reason)` so the Lobby shows
    /// the exact server rejection or kick reason without a follow-up generic disconnect event.
    #[func]
    pub fn close_with_reason(&mut self, reason: GString) {
        self.close_session();
        self.signals().session_ended().emit(&reason);
    }

    fn on_peer_connected(&mut self, id: i64) {
        godot_print!("[Net] Peer connected: {id}");
        self.signals().peer_joined().emit(id);
    }

    fn on_peer_disconnected(&mut self, id: i64) {
        godot_print!("[Net] Peer disconnected: {id}");
        self.signals().peer_left().emit(id);
    }

    fn on_peer_packet(&mut self, id: i64, packet: PackedByteArray) {
        self.signals().packet_received().emit(id, &packet);
    }

    fn on_connected_to_server(&mut self) {
        let uid = self
            .base()
            .get_multiplayer()
            .map(|mp| mp.get_unique_id())
            .unwrap_or(0);
        godot_print!("[Net] Connected to server as peer {uid}");
        self.signals().session_started().emit(false, false);
    }

    fn on_connection_failed(&mut self) {
        godot_print!("[Net] Connection failed.");
        self.close_session();
        self.signals().session_ended().emit(
            "Could not reach the server. Check the IP, port, and that the host is running.",
        );
    }

    fn on_server_disconnected(&mut self) {
        godot_print!("[Net] Disconnected from server.");
        self.close_session();
        self.signals()
            .session_ended()
            .emit("Disconnected from the server. Rejoin or host a new session.");
    }
    fn on_settings_changed(&mut self) {
        if let Some(store) = self
            .base()
            .try_get_node_as::<SettingsStore>("../SettingsStore")
        {
            let saved_name = store.bind().current().player_name.clone();
            if saved_name != self.last_synced_settings_name {
                self.local_player_name = saved_name.clone();
                self.last_synced_settings_name = saved_name;
            }
        }
    }
}

fn to_transfer_mode(channel: DeliveryChannel) -> TransferMode {
    match channel {
        DeliveryChannel::Unreliable => TransferMode::UNRELIABLE,
        DeliveryChannel::UnreliableOrdered => TransferMode::UNRELIABLE_ORDERED,
        DeliveryChannel::Reliable => TransferMode::RELIABLE,
    }
}
