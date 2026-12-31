use std::collections::VecDeque;

use arena_fps_core::{
    MatchOutcome, MatchPhase, MatchStateSnapshot, NetStats, PeerRole, ScoreboardEntry, SimConfig,
};
use godot::builtin::Side;
use godot::classes::control::{LayoutPreset, MouseFilter};
use godot::classes::input::MouseMode;
use godot::classes::text_server::AutowrapMode;
use godot::classes::{
    Button, CanvasLayer, CenterContainer, ColorRect, Control, GridContainer, HBoxContainer,
    ICanvasLayer, Input, InputEvent, Label, LineEdit, MarginContainer, PanelContainer,
    StyleBoxFlat, VBoxContainer,
};
use godot::global::{Error, HorizontalAlignment};
use godot::prelude::*;

use crate::game_world::GameWorld;
use crate::network_manager::NetworkManager;

pub struct HudStatsSnapshot {
    pub hp: i32,
    pub horiz_speed: f32,
    pub kills: i32,
    pub deaths: i32,
    pub server_tick: u32,
    pub player_count: usize,
    pub show_combat_hud: bool,
}

#[derive(PartialEq, Eq)]
struct ScoreboardRowKey {
    is_local: bool,
    name: String,
    status: &'static str,
    score: String,
    kd: String,
    ping: String,
}

/// Programmatic Lobby + Competitive Arena HUD (crosshair, HP, speedometer, K/D, tick, killfeed,
/// Match Phase header/banner, Spectator bar, Tab Scoreboard, F3 Netgraph, and ESC Net-Sim).
#[derive(GodotClass)]
#[class(base = CanvasLayer)]
pub struct HudController {
    net: OnReady<Gd<NetworkManager>>,
    world: OnReady<Gd<GameWorld>>,

    lobby_root: Option<Gd<Control>>,
    status_label: Option<Gd<Label>>,

    hud_root: Option<Gd<Control>>,
    crosshair: Option<Gd<ColorRect>>,
    hp_label: Option<Gd<Label>>,
    speed_label: Option<Gd<Label>>,
    score_label: Option<Gd<Label>>,
    net_label: Option<Gd<Label>>,
    killfeed_label: Option<Gd<Label>>,
    pause_hint_label: Option<Gd<Label>>,

    match_header_label: Option<Gd<Label>>,
    match_banner_panel: Option<Gd<PanelContainer>>,
    match_banner_label: Option<Gd<Label>>,
    spectator_bar_panel: Option<Gd<PanelContainer>>,
    spectator_bar_label: Option<Gd<Label>>,

    scoreboard_center: Option<Gd<CenterContainer>>,
    scoreboard_title_label: Option<Gd<Label>>,
    scoreboard_grid: Option<Gd<GridContainer>>,
    last_scoreboard_rows: Vec<ScoreboardRowKey>,
    forced_scoreboard_visible: bool,

    netgraph_panel: Option<Gd<PanelContainer>>,
    netgraph_label: Option<Gd<Label>>,
    net_sim_bar: Option<Gd<HBoxContainer>>,
    is_client_session: bool,

    killfeed: VecDeque<String>,
    base: Base<CanvasLayer>,
}

#[godot_api]
impl ICanvasLayer for HudController {
    fn init(base: Base<CanvasLayer>) -> Self {
        Self {
            net: OnReady::from_node("../NetworkManager"),
            world: OnReady::from_node("../GameWorld"),
            lobby_root: None,
            status_label: None,
            hud_root: None,
            crosshair: None,
            hp_label: None,
            speed_label: None,
            score_label: None,
            net_label: None,
            killfeed_label: None,
            pause_hint_label: None,
            match_header_label: None,
            match_banner_panel: None,
            match_banner_label: None,
            spectator_bar_panel: None,
            spectator_bar_label: None,
            scoreboard_center: None,
            scoreboard_title_label: None,
            scoreboard_grid: None,
            last_scoreboard_rows: Vec::new(),
            forced_scoreboard_visible: false,
            netgraph_panel: None,
            netgraph_label: None,
            net_sim_bar: None,
            is_client_session: false,
            killfeed: VecDeque::with_capacity(6),
            base,
        }
    }

    fn ready(&mut self) {
        self.build_lobby_ui();
        self.build_in_game_hud();
        self.show_lobby("Ready — Host a listen server or join an IP:Port");
    }

    fn unhandled_input(&mut self, event: Gd<InputEvent>) {
        if !self.hud_root.as_ref().is_some_and(|r| r.is_visible()) {
            return;
        }

        if event.is_action_pressed("toggle_netgraph") {
            let next_visible = !self.is_netgraph_visible();
            self.set_netgraph_visible(next_visible);
            return;
        }

        if !event.is_action_pressed("ui_cancel") {
            return;
        }

        let mut input = Input::singleton();
        let unlocking = input.get_mouse_mode() == MouseMode::CAPTURED;
        input.set_mouse_mode(if unlocking {
            MouseMode::VISIBLE
        } else {
            MouseMode::CAPTURED
        });
        if let Some(hint) = &mut self.pause_hint_label {
            hint.set_visible(unlocking);
        }
        self.sync_net_sim_bar_visibility(unlocking);
    }
}

#[godot_api]
impl HudController {
    #[func]
    pub fn set_netgraph_visible(&mut self, visible: bool) {
        if let Some(panel) = &mut self.netgraph_panel {
            panel.set_visible(visible);
        }
        let cursor_unlocked = Input::singleton().get_mouse_mode() == MouseMode::VISIBLE;
        self.sync_net_sim_bar_visibility(cursor_unlocked);
    }

    #[func]
    pub fn set_net_sim_bar_visible(&mut self, visible: bool) {
        if let Some(bar) = &mut self.net_sim_bar {
            bar.set_visible(visible && self.is_client_session);
        }
    }

    #[func]
    pub fn set_scoreboard_visible(&mut self, visible: bool) {
        self.forced_scoreboard_visible = visible;
        if let Some(center) = &mut self.scoreboard_center {
            center.set_visible(visible);
        }
    }

    #[func]
    pub fn get_lobby_status(&self) -> GString {
        self.status_label
            .as_ref()
            .map_or_else(GString::new, |lbl| lbl.get_text())
    }
}

impl HudController {
    pub fn is_netgraph_visible(&self) -> bool {
        self.netgraph_panel
            .as_ref()
            .is_some_and(|p| p.is_visible())
    }

    pub fn show_lobby(&mut self, status: &str) {
        self.is_client_session = false;
        self.reset_match_hud_state();
        if let Some(lobby) = &mut self.lobby_root {
            lobby.set_visible(true);
        }
        if let Some(hud) = &mut self.hud_root {
            hud.set_visible(false);
        }
        if let Some(lbl) = &mut self.status_label {
            lbl.set_text(status);
        }
    }

    pub fn set_lobby_status(&mut self, status: &str) {
        if let Some(lbl) = &mut self.status_label {
            lbl.set_text(status);
        }
    }

    pub fn show_in_game_hud(&mut self, is_client: bool) {
        self.is_client_session = is_client;
        self.reset_match_hud_state();
        if let Some(lobby) = &mut self.lobby_root {
            lobby.set_visible(false);
        }
        if let Some(hud) = &mut self.hud_root {
            hud.set_visible(true);
        }
        if let Some(hint) = &mut self.pause_hint_label {
            hint.set_visible(false);
        }
        self.sync_net_sim_bar_visibility(false);
    }

    fn reset_match_hud_state(&mut self) {
        self.forced_scoreboard_visible = false;
        self.last_scoreboard_rows.clear();
        if let Some(grid) = &mut self.scoreboard_grid {
            for mut child in grid.get_children().iter_shared() {
                grid.remove_child(&child);
                child.queue_free();
            }
        }
        if let Some(center) = &mut self.scoreboard_center {
            center.set_visible(false);
        }
        if let Some(panel) = &mut self.match_banner_panel {
            panel.set_visible(false);
        }
        if let Some(panel) = &mut self.spectator_bar_panel {
            panel.set_visible(false);
        }
        if let Some(lbl) = &mut self.match_header_label {
            lbl.set_text("WARMUP");
        }
        if let Some(ch) = &mut self.crosshair {
            ch.set_visible(true);
        }
        if let Some(lbl) = &mut self.hp_label {
            lbl.set_visible(true);
        }
        if let Some(lbl) = &mut self.speed_label {
            lbl.set_visible(true);
        }
        if let Some(lbl) = &mut self.score_label {
            lbl.set_visible(true);
        }
    }

    pub fn update_stats(&mut self, s: HudStatsSnapshot) {
        if let Some(ch) = &mut self.crosshair {
            ch.set_visible(s.show_combat_hud);
        }
        if let Some(lbl) = &mut self.hp_label {
            lbl.set_visible(s.show_combat_hud);
            lbl.set_text(&format!("HP  {}", s.hp));
        }
        if let Some(lbl) = &mut self.speed_label {
            lbl.set_visible(s.show_combat_hud);
            lbl.set_text(&format!("{:.1} m/s", s.horiz_speed));
        }
        if let Some(lbl) = &mut self.score_label {
            lbl.set_visible(s.show_combat_hud);
            lbl.set_text(&format!("K {} / D {}", s.kills, s.deaths));
        }
        if let Some(lbl) = &mut self.net_label {
            lbl.set_text(&format!(
                "TICK {}  |  PLAYERS {}  |  64 Hz",
                s.server_tick, s.player_count
            ));
        }
    }

    pub fn update_match_hud(
        &mut self,
        state: MatchStateSnapshot,
        winner_name: Option<&str>,
        active_count: usize,
        ready_count: usize,
        spectator_hint: Option<&str>,
    ) {
        let secs_rem = state.phase_ticks_remaining.div_ceil(SimConfig::DEFAULT.tick_rate);
        let mins = secs_rem / 60;
        let secs = secs_rem % 60;

        if let Some(lbl) = &mut self.match_header_label {
            let text = match state.phase {
                MatchPhase::Warmup => {
                    if active_count < usize::from(state.min_players) {
                        format!(
                            "WARMUP  |  WAITING ({active_count}/{} PLAYERS)",
                            state.min_players
                        )
                    } else {
                        format!(
                            "WARMUP  {mins:02}:{secs:02}  |  {ready_count}/{active_count} READY [F4]"
                        )
                    }
                }
                MatchPhase::Countdown => {
                    format!(
                        "COUNTDOWN  {mins:02}:{secs:02}  |  ROUND #{}",
                        state.round_number
                    )
                }
                MatchPhase::Live => {
                    format!("LIVE  {mins:02}:{secs:02}  |  GOAL {}", state.score_limit)
                }
                MatchPhase::PostMatch => {
                    format!(
                        "POST-MATCH  {mins:02}:{secs:02}  |  ROUND #{}",
                        state.round_number
                    )
                }
            };
            lbl.set_text(&text);
        }

        let banner_text = match state.phase {
            MatchPhase::Countdown => Some(format!("MATCH STARTS IN {}", secs_rem.max(1))),
            MatchPhase::PostMatch => Some(match state.outcome {
                MatchOutcome::PlayerWin { .. } => format!(
                    "MATCH COMPLETE — {} WINS!",
                    winner_name.unwrap_or("PLAYER").to_uppercase()
                ),
                MatchOutcome::TeamWin { team_id } => {
                    format!("MATCH COMPLETE — TEAM {team_id} WINS!")
                }
                MatchOutcome::Draw | MatchOutcome::None => "MATCH COMPLETE — DRAW".to_string(),
            }),
            _ => None,
        };
        if let (Some(panel), Some(lbl)) = (&mut self.match_banner_panel, &mut self.match_banner_label)
        {
            if let Some(text) = banner_text {
                lbl.set_text(&text);
                panel.set_visible(true);
            } else {
                panel.set_visible(false);
            }
        }

        if let (Some(panel), Some(lbl)) = (
            &mut self.spectator_bar_panel,
            &mut self.spectator_bar_label,
        ) {
            if let Some(hint) = spectator_hint {
                lbl.set_text(hint);
                panel.set_visible(true);
            } else {
                panel.set_visible(false);
            }
        }
    }

    pub fn update_scoreboard(
        &mut self,
        state: MatchStateSnapshot,
        rows: &[(ScoreboardEntry, String)],
        local_peer_id: i64,
    ) {
        let tab_held = Input::singleton().is_action_pressed("scoreboard");
        let show = self.forced_scoreboard_visible
            || tab_held
            || state.phase == MatchPhase::PostMatch;
        if let Some(center) = &mut self.scoreboard_center {
            center.set_visible(show);
        }
        if !show {
            return;
        }

        if let Some(title) = &mut self.scoreboard_title_label {
            title.set_text(&format!(
                "SCOREBOARD — {}  |  GOAL {}  |  ROUND #{}",
                state.phase.label(),
                state.score_limit,
                state.round_number
            ));
        }

        let next_rows: Vec<ScoreboardRowKey> = rows
            .iter()
            .map(|(entry, name)| {
                let display = if entry.peer_id == local_peer_id {
                    format!("> {name}")
                } else {
                    name.clone()
                };
                let status = if entry.role == PeerRole::Spectator {
                    "SPECTATOR"
                } else if state.phase == MatchPhase::Warmup {
                    if entry.is_ready { "READY" } else { "WAITING" }
                } else if entry.is_alive {
                    "ALIVE"
                } else {
                    "DEAD"
                };
                let (score, kd) = if entry.role == PeerRole::Spectator {
                    ("-".to_string(), "-".to_string())
                } else {
                    (
                        entry.score.to_string(),
                        format!("{} / {}", entry.kills, entry.deaths),
                    )
                };
                ScoreboardRowKey {
                    is_local: entry.peer_id == local_peer_id,
                    name: display,
                    status,
                    score,
                    kd,
                    ping: format!("{} ms", entry.ping_ms),
                }
            })
            .collect();

        if next_rows == self.last_scoreboard_rows {
            return;
        }
        self.last_scoreboard_rows = next_rows;

        let Some(grid) = &mut self.scoreboard_grid else {
            return;
        };
        for mut child in grid.get_children().iter_shared() {
            grid.remove_child(&child);
            child.queue_free();
        }

        const COLS: [(f32, HorizontalAlignment); 5] = [
            (200.0, HorizontalAlignment::LEFT),
            (110.0, HorizontalAlignment::CENTER),
            (80.0, HorizontalAlignment::RIGHT),
            (90.0, HorizontalAlignment::RIGHT),
            (80.0, HorizontalAlignment::RIGHT),
        ];
        let mut add_row = |texts: [&str; 5], font_size: i32, color: Color| {
            for (text, (width, align)) in texts.into_iter().zip(COLS) {
                let mut lbl = Label::new_alloc();
                lbl.set_mouse_filter(MouseFilter::IGNORE);
                lbl.set_text(text);
                lbl.set_horizontal_alignment(align);
                lbl.set_custom_minimum_size(Vector2::new(width, 0.0));
                lbl.add_theme_font_size_override("font_size", font_size);
                lbl.add_theme_color_override("font_color", color);
                grid.add_child(&lbl);
            }
        };

        add_row(
            ["PLAYER", "STATUS", "SCORE", "K / D", "PING"],
            13,
            Color::from_rgb(0.45, 0.9, 1.0),
        );

        for row in &self.last_scoreboard_rows {
            let tint = if row.status == "SPECTATOR" {
                Color::from_rgb(0.65, 0.72, 0.80)
            } else if row.is_local {
                Color::from_rgb(0.45, 1.0, 0.75)
            } else {
                Color::from_rgb(0.93, 0.95, 0.98)
            };
            add_row(
                [
                    row.name.as_str(),
                    row.status,
                    row.score.as_str(),
                    row.kd.as_str(),
                    row.ping.as_str(),
                ],
                14,
                tint,
            );
        }
    }

    pub fn update_netgraph(&mut self, stats: NetStats, sim_summary: &str) {
        let Some(lbl) = &mut self.netgraph_label else {
            return;
        };
        let interp_ms = stats.interp_delay_ticks * (1000.0 / f64::from(SimConfig::DEFAULT.tick_rate));
        lbl.set_text(&format!(
            "NETGRAPH [F3]  |  SIM: {sim_summary}\n\
             RTT: {:>5.1} ms  |  Jitter: {:>4.1} ms  |  Loss: {:>4.1}%\n\
             TX:  {:>5.1} KB/s  |  RX: {:>5.1} KB/s\n\
             Buf: {} / {} tk  |  Scale: {:.3}x  |  Interp: {:.1} tk ({:.0} ms)\n\
             Mispred: {}",
            stats.rtt_ms,
            stats.jitter_ms,
            stats.loss_pct,
            stats.tx_kbps,
            stats.rx_kbps,
            stats.server_buf_depth,
            stats.target_buf_ticks,
            stats.time_scale,
            stats.interp_delay_ticks,
            interp_ms,
            stats.mispredictions_total,
        ));
    }

    pub fn add_killfeed_entry(&mut self, text: &str) {
        self.killfeed.push_back(text.to_string());
        while self.killfeed.len() > 5 {
            self.killfeed.pop_front();
        }
        if let Some(lbl) = &mut self.killfeed_label {
            lbl.set_text(&self.killfeed.make_contiguous().join("\n"));
        }
    }

    pub fn clear_killfeed(&mut self) {
        self.killfeed.clear();
        if let Some(lbl) = &mut self.killfeed_label {
            lbl.set_text("");
        }
    }

    fn sync_net_sim_bar_visibility(&mut self, cursor_unlocked: bool) {
        self.set_net_sim_bar_visible(cursor_unlocked && self.is_netgraph_visible());
    }

    fn build_lobby_ui(&mut self) {
        let mut lobby_root = Control::new_alloc();
        lobby_root.set_anchors_preset(LayoutPreset::FULL_RECT);
        self.base_mut().add_child(&lobby_root);

        let mut bg = ColorRect::new_alloc();
        bg.set_color(Color::from_rgba(0.06, 0.08, 0.12, 0.88));
        bg.set_anchors_preset(LayoutPreset::FULL_RECT);
        lobby_root.add_child(&bg);

        let mut center = CenterContainer::new_alloc();
        center.set_anchors_preset(LayoutPreset::FULL_RECT);
        lobby_root.add_child(&center);

        let mut panel = PanelContainer::new_alloc();
        panel.set_custom_minimum_size(Vector2::new(420.0, 0.0));
        center.add_child(&panel);

        let mut margin = MarginContainer::new_alloc();
        for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
            margin.add_theme_constant_override(side, 24);
        }
        panel.add_child(&margin);

        let mut vbox = VBoxContainer::new_alloc();
        vbox.add_theme_constant_override("separation", 12);
        margin.add_child(&vbox);

        let mut title = Label::new_alloc();
        title.set_text("ARENA FPS — RUST + GODOT 4.4");
        title.set_horizontal_alignment(HorizontalAlignment::CENTER);
        title.add_theme_font_size_override("font_size", 20);
        vbox.add_child(&title);

        let mut name_input = LineEdit::new_alloc();
        let initial_name = self.net.bind().local_player_name().to_string();
        name_input.set_text(&initial_name);
        name_input.set_placeholder("Player Name (max 16 chars)");
        name_input.set_max_length(arena_fps_core::MAX_PLAYER_NAME_CHARS as i32);
        vbox.add_child(&name_input);

        let mut ip_input = LineEdit::new_alloc();
        ip_input.set_text("127.0.0.1");
        ip_input.set_placeholder("Server IP");
        vbox.add_child(&ip_input);

        let mut port_input = LineEdit::new_alloc();
        port_input.set_text(&NetworkManager::DEFAULT_PORT.to_string());
        port_input.set_placeholder("Port");
        vbox.add_child(&port_input);

        let mut host_btn = Button::new_alloc();
        host_btn.set_text("Host & Play (Listen Server)");
        vbox.add_child(&host_btn);

        let mut join_btn = Button::new_alloc();
        join_btn.set_text("Join Server");
        vbox.add_child(&join_btn);

        let mut controls_hint = Label::new_alloc();
        controls_hint.set_text(
            "WASD: Move  |  SPACE: Jump  |  LMB: Railgun  |  TAB: Scoreboard  |  F4: Ready  |  M: Spectate  |  F3: Netgraph  |  ESC: Cursor",
        );
        controls_hint.set_horizontal_alignment(HorizontalAlignment::CENTER);
        controls_hint.set_autowrap_mode(AutowrapMode::WORD);
        controls_hint.add_theme_font_size_override("font_size", 12);
        vbox.add_child(&controls_hint);

        let mut status_label = Label::new_alloc();
        status_label.set_horizontal_alignment(HorizontalAlignment::CENTER);
        status_label.set_autowrap_mode(AutowrapMode::WORD);
        vbox.add_child(&status_label);

        // Connect buttons with standalone closures (holding Gd handles, never borrowing HudController)
        // so emitting session_started -> GameWorld -> hud.bind_mut().show_in_game_hud() cannot re-enter.
        {
            let mut net = self.net.clone();
            let name_in = name_input.clone();
            let port_in = port_input.clone();
            let mut status = status_label.clone();
            host_btn.signals().pressed().connect(move || {
                let Some(port) = parse_valid_port(&port_in, &mut status) else {
                    return;
                };
                net.bind_mut().set_player_name(name_in.get_text());
                if net.bind_mut().start_server(port, false) != Error::OK {
                    status.set_text(&format!(
                        "Could not start server on port {port}. Close any app using that port or choose another."
                    ));
                }
            });
        }
        {
            let mut net = self.net.clone();
            let name_in = name_input.clone();
            let ip_in = ip_input.clone();
            let port_in = port_input.clone();
            let mut status = status_label.clone();
            join_btn.signals().pressed().connect(move || {
                let ip = ip_in.get_text().to_string();
                let ip = ip.trim();
                if ip.is_empty() {
                    status.set_text("Enter a server IP address or hostname.");
                    return;
                }
                let Some(port) = parse_valid_port(&port_in, &mut status) else {
                    return;
                };
                net.bind_mut().set_player_name(name_in.get_text());
                status.set_text(&format!("Connecting to {ip}:{port}..."));
                if net.bind_mut().join_server(ip.into(), port) != Error::OK {
                    status.set_text(&format!(
                        "Could not connect to {ip}:{port}. Check the address and try again."
                    ));
                }
            });
        }

        self.lobby_root = Some(lobby_root);
        self.status_label = Some(status_label);
    }

    fn build_in_game_hud(&mut self) {
        let mut hud_root = Control::new_alloc();
        hud_root.set_mouse_filter(MouseFilter::IGNORE);
        hud_root.set_anchors_preset(LayoutPreset::FULL_RECT);
        self.base_mut().add_child(&hud_root);

        let mut crosshair = ColorRect::new_alloc();
        crosshair.set_color(Color::from_rgba(0.2, 1.0, 0.7, 0.9));
        crosshair.set_custom_minimum_size(Vector2::new(4.0, 4.0));
        crosshair.set_size(Vector2::new(4.0, 4.0));
        crosshair.set_mouse_filter(MouseFilter::IGNORE);
        crosshair.set_anchors_preset(LayoutPreset::CENTER);
        crosshair.set_offset(Side::LEFT, -2.0);
        crosshair.set_offset(Side::TOP, -2.0);
        crosshair.set_offset(Side::RIGHT, 2.0);
        crosshair.set_offset(Side::BOTTOM, 2.0);
        hud_root.add_child(&crosshair);
        self.crosshair = Some(crosshair);

        self.net_label = Some(add_hud_label(
            &mut hud_root,
            LayoutPreset::TOP_LEFT,
            Vector2::new(16.0, 12.0),
            14,
            0.0,
            HorizontalAlignment::LEFT,
        ));
        self.killfeed_label = Some(add_hud_label(
            &mut hud_root,
            LayoutPreset::TOP_RIGHT,
            Vector2::new(-416.0, 12.0),
            14,
            400.0,
            HorizontalAlignment::RIGHT,
        ));
        self.hp_label = Some(add_hud_label(
            &mut hud_root,
            LayoutPreset::BOTTOM_LEFT,
            Vector2::new(24.0, -56.0),
            28,
            0.0,
            HorizontalAlignment::LEFT,
        ));
        self.speed_label = Some(add_hud_label(
            &mut hud_root,
            LayoutPreset::CENTER_BOTTOM,
            Vector2::new(-80.0, -56.0),
            22,
            160.0,
            HorizontalAlignment::CENTER,
        ));
        self.score_label = Some(add_hud_label(
            &mut hud_root,
            LayoutPreset::BOTTOM_RIGHT,
            Vector2::new(-180.0, -56.0),
            22,
            156.0,
            HorizontalAlignment::RIGHT,
        ));
        let mut pause_hint = add_hud_label(
            &mut hud_root,
            LayoutPreset::CENTER_BOTTOM,
            Vector2::new(-220.0, -96.0),
            16,
            440.0,
            HorizontalAlignment::CENTER,
        );
        pause_hint.set_text("Cursor unlocked — press ESC to resume aiming (F3 for Net-Sim)");
        pause_hint.set_visible(false);
        self.pause_hint_label = Some(pause_hint);

        self.build_match_hud(&mut hud_root);
        self.build_scoreboard_overlay(&mut hud_root);
        self.build_netgraph_panel(&mut hud_root);

        self.hud_root = Some(hud_root);
    }

    fn build_match_hud(&mut self, hud_root: &mut Gd<Control>) {
        // Top-Center Match Header (x = 470..810 at 1280px, clear of TOP_LEFT & TOP_RIGHT killfeed)
        let (header_panel, mut header_lbl) = make_hud_panel_label(
            LayoutPreset::CENTER_TOP,
            Vector2::new(-170.0, 8.0),
            340.0,
            15,
            Color::from_rgba(0.25, 0.85, 0.95, 0.45),
        );
        header_lbl.set_text("WARMUP");
        hud_root.add_child(&header_panel);
        self.match_header_label = Some(header_lbl);

        // Center-Top Countdown / Post-Match Banner (hidden during regular play)
        let (mut banner_panel, banner_lbl) = make_hud_panel_label(
            LayoutPreset::CENTER_TOP,
            Vector2::new(-260.0, 56.0),
            520.0,
            22,
            Color::from_rgba(1.0, 0.8, 0.25, 0.65),
        );
        banner_panel.set_visible(false);
        hud_root.add_child(&banner_panel);
        self.match_banner_panel = Some(banner_panel);
        self.match_banner_label = Some(banner_lbl);

        // Bottom-Center Spectator Bar (replaces combat HUD when spectating or respawning)
        let (mut spec_panel, spec_lbl) = make_hud_panel_label(
            LayoutPreset::CENTER_BOTTOM,
            Vector2::new(-320.0, -56.0),
            640.0,
            14,
            Color::from_rgba(0.4, 0.8, 1.0, 0.55),
        );
        spec_panel.set_visible(false);
        hud_root.add_child(&spec_panel);
        self.spectator_bar_panel = Some(spec_panel);
        self.spectator_bar_label = Some(spec_lbl);
    }

    fn build_scoreboard_overlay(&mut self, hud_root: &mut Gd<Control>) {
        let mut center = CenterContainer::new_alloc();
        center.set_mouse_filter(MouseFilter::IGNORE);
        center.set_anchors_preset(LayoutPreset::FULL_RECT);
        center.set_visible(false);

        let mut panel = PanelContainer::new_alloc();
        panel.set_mouse_filter(MouseFilter::IGNORE);
        panel.set_custom_minimum_size(Vector2::new(600.0, 0.0));
        panel.add_theme_stylebox_override(
            "panel",
            &make_panel_style(Color::from_rgba(0.25, 0.85, 0.95, 0.55)),
        );
        center.add_child(&panel);

        let mut margin = MarginContainer::new_alloc();
        margin.set_mouse_filter(MouseFilter::IGNORE);
        for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
            margin.add_theme_constant_override(side, 18);
        }
        panel.add_child(&margin);

        let mut vbox = VBoxContainer::new_alloc();
        vbox.set_mouse_filter(MouseFilter::IGNORE);
        vbox.add_theme_constant_override("separation", 10);
        margin.add_child(&vbox);

        let mut title = Label::new_alloc();
        title.set_mouse_filter(MouseFilter::IGNORE);
        title.set_horizontal_alignment(HorizontalAlignment::CENTER);
        title.add_theme_font_size_override("font_size", 16);
        title.set_text("SCOREBOARD");
        vbox.add_child(&title);

        let mut grid = GridContainer::new_alloc();
        grid.set_mouse_filter(MouseFilter::IGNORE);
        grid.set_columns(5);
        grid.add_theme_constant_override("h_separation", 8);
        grid.add_theme_constant_override("v_separation", 6);
        vbox.add_child(&grid);

        hud_root.add_child(&center);
        self.scoreboard_center = Some(center);
        self.scoreboard_title_label = Some(title);
        self.scoreboard_grid = Some(grid);
    }

    fn build_netgraph_panel(&mut self, hud_root: &mut Gd<Control>) {
        let mut panel = PanelContainer::new_alloc();
        panel.set_mouse_filter(MouseFilter::IGNORE);
        panel.set_anchors_preset(LayoutPreset::TOP_LEFT);
        panel.set_offset(Side::LEFT, 16.0);
        panel.set_offset(Side::TOP, 40.0);
        panel.set_custom_minimum_size(Vector2::new(410.0, 0.0));
        panel.set_visible(false);
        panel.add_theme_stylebox_override(
            "panel",
            &make_panel_style(Color::from_rgba(0.25, 0.85, 0.95, 0.45)),
        );

        let mut margin = MarginContainer::new_alloc();
        margin.set_mouse_filter(MouseFilter::IGNORE);
        for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
            margin.add_theme_constant_override(side, 10);
        }
        panel.add_child(&margin);

        let mut vbox = VBoxContainer::new_alloc();
        vbox.set_mouse_filter(MouseFilter::IGNORE);
        vbox.add_theme_constant_override("separation", 8);
        margin.add_child(&vbox);

        let mut ng_label = Label::new_alloc();
        ng_label.set_mouse_filter(MouseFilter::IGNORE);
        ng_label.add_theme_font_size_override("font_size", 13);
        ng_label.set_text("NETGRAPH [F3]  |  Waiting for snapshots...");
        vbox.add_child(&ng_label);

        let mut sim_bar = HBoxContainer::new_alloc();
        sim_bar.add_theme_constant_override("separation", 6);
        sim_bar.set_visible(false);

        let mut sim_prefix = Label::new_alloc();
        sim_prefix.set_text("Net-Sim:");
        sim_prefix.add_theme_font_size_override("font_size", 12);
        sim_bar.add_child(&sim_prefix);

        for (label, preset) in [
            ("Off", "off"),
            ("40ms", "good"),
            ("80ms/2%", "avg"),
            ("120ms/5%", "harsh"),
        ] {
            let mut btn = Button::new_alloc();
            btn.set_text(label);
            btn.add_theme_font_size_override("font_size", 12);
            let mut world = self.world.clone();
            btn.signals().pressed().connect(move || {
                world.bind_mut().set_net_sim_preset(preset.into());
            });
            sim_bar.add_child(&btn);
        }

        vbox.add_child(&sim_bar);
        hud_root.add_child(&panel);

        self.netgraph_panel = Some(panel);
        self.netgraph_label = Some(ng_label);
        self.net_sim_bar = Some(sim_bar);
    }
}

fn make_panel_style(border_color: Color) -> Gd<StyleBoxFlat> {
    let mut style = StyleBoxFlat::new_gd();
    style.set_bg_color(Color::from_rgba(0.05, 0.07, 0.11, 0.82));
    style.set_border_width_all(1);
    style.set_border_color(border_color);
    style.set_corner_radius_all(6);
    style
}

fn make_hud_panel_label(
    preset: LayoutPreset,
    offset: Vector2,
    width: f32,
    font_size: i32,
    border_color: Color,
) -> (Gd<PanelContainer>, Gd<Label>) {
    let mut panel = PanelContainer::new_alloc();
    panel.set_mouse_filter(MouseFilter::IGNORE);
    panel.set_anchors_preset(preset);
    panel.set_offset(Side::LEFT, offset.x);
    panel.set_offset(Side::TOP, offset.y);
    panel.set_offset(Side::RIGHT, offset.x + width);
    panel.set_custom_minimum_size(Vector2::new(width, 0.0));
    panel.add_theme_stylebox_override("panel", &make_panel_style(border_color));

    let mut margin = MarginContainer::new_alloc();
    margin.set_mouse_filter(MouseFilter::IGNORE);
    for side in ["margin_left", "margin_right"] {
        margin.add_theme_constant_override(side, 12);
    }
    for side in ["margin_top", "margin_bottom"] {
        margin.add_theme_constant_override(side, 6);
    }
    panel.add_child(&margin);

    let mut lbl = Label::new_alloc();
    lbl.set_mouse_filter(MouseFilter::IGNORE);
    lbl.set_horizontal_alignment(HorizontalAlignment::CENTER);
    lbl.add_theme_font_size_override("font_size", font_size);
    margin.add_child(&lbl);

    (panel, lbl)
}

fn parse_valid_port(port_input: &Gd<LineEdit>, status_label: &mut Gd<Label>) -> Option<i32> {
    let raw = port_input.get_text().to_string();
    match raw.trim().parse::<i32>() {
        Ok(port) if (1..=65535).contains(&port) => Some(port),
        _ => {
            status_label.set_text("Enter a port number between 1 and 65535.");
            None
        }
    }
}

fn add_hud_label(
    hud_root: &mut Gd<Control>,
    preset: LayoutPreset,
    offset: Vector2,
    font_size: i32,
    min_width: f32,
    align: HorizontalAlignment,
) -> Gd<Label> {
    let mut label = Label::new_alloc();
    label.set_mouse_filter(MouseFilter::IGNORE);
    label.set_horizontal_alignment(align);
    label.set_custom_minimum_size(Vector2::new(min_width, 0.0));
    label.set_anchors_preset(preset);
    label.set_offset(Side::LEFT, offset.x);
    label.set_offset(Side::TOP, offset.y);
    if min_width > 0.0 {
        label.set_offset(Side::RIGHT, offset.x + min_width);
    }
    label.add_theme_font_size_override("font_size", font_size);
    hud_root.add_child(&label);
    label
}
