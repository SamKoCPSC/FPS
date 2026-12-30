use std::collections::VecDeque;

use godot::classes::control::{LayoutPreset, MouseFilter};
use godot::classes::input::MouseMode;
use godot::classes::text_server::AutowrapMode;
use godot::classes::{
    Button, CanvasLayer, CenterContainer, ColorRect, Control, ICanvasLayer, Input, InputEvent,
    Label, LineEdit, MarginContainer, PanelContainer, VBoxContainer,
};
use godot::builtin::Side;
use godot::global::{Error, HorizontalAlignment};
use godot::prelude::*;

use crate::network_manager::NetworkManager;

/// Programmatic Lobby + Competitive Arena HUD (crosshair, HP, speedometer, K/D, tick, killfeed).
#[derive(GodotClass)]
#[class(base = CanvasLayer)]
pub struct HudController {
    net: OnReady<Gd<NetworkManager>>,

    lobby_root: Option<Gd<Control>>,
    status_label: Option<Gd<Label>>,

    hud_root: Option<Gd<Control>>,
    hp_label: Option<Gd<Label>>,
    speed_label: Option<Gd<Label>>,
    score_label: Option<Gd<Label>>,
    net_label: Option<Gd<Label>>,
    killfeed_label: Option<Gd<Label>>,
    pause_hint_label: Option<Gd<Label>>,

    killfeed: VecDeque<String>,
    base: Base<CanvasLayer>,
}

#[godot_api]
impl ICanvasLayer for HudController {
    fn init(base: Base<CanvasLayer>) -> Self {
        Self {
            net: OnReady::from_node("../NetworkManager"),
            lobby_root: None,
            status_label: None,
            hud_root: None,
            hp_label: None,
            speed_label: None,
            score_label: None,
            net_label: None,
            killfeed_label: None,
            pause_hint_label: None,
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
        if !self.hud_root.as_ref().is_some_and(|r| r.is_visible())
            || !event.is_action_pressed("ui_cancel")
        {
            return;
        }

        let mut input = Input::singleton();
        let captured = input.get_mouse_mode() == MouseMode::CAPTURED;
        input.set_mouse_mode(if captured {
            MouseMode::VISIBLE
        } else {
            MouseMode::CAPTURED
        });
        if let Some(hint) = &mut self.pause_hint_label {
            hint.set_visible(captured);
        }
    }
}

impl HudController {
    pub fn show_lobby(&mut self, status: &str) {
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

    pub fn show_in_game_hud(&mut self) {
        if let Some(lobby) = &mut self.lobby_root {
            lobby.set_visible(false);
        }
        if let Some(hud) = &mut self.hud_root {
            hud.set_visible(true);
        }
        if let Some(hint) = &mut self.pause_hint_label {
            hint.set_visible(false);
        }
    }

    pub fn update_stats(
        &mut self,
        hp: i32,
        horiz_speed: f32,
        kills: i32,
        deaths: i32,
        server_tick: u32,
        player_count: usize,
    ) {
        if let Some(lbl) = &mut self.hp_label {
            lbl.set_text(&format!("HP  {hp}"));
        }
        if let Some(lbl) = &mut self.speed_label {
            lbl.set_text(&format!("{horiz_speed:.1} m/s"));
        }
        if let Some(lbl) = &mut self.score_label {
            lbl.set_text(&format!("K {kills} / D {deaths}"));
        }
        if let Some(lbl) = &mut self.net_label {
            lbl.set_text(&format!("TICK {server_tick}  |  PLAYERS {player_count}  |  64 Hz"));
        }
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
        panel.set_custom_minimum_size(Vector2::new(400.0, 0.0));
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
        controls_hint
            .set_text("WASD: Move / Air-Strafe  |  SPACE: Jump / B-Hop  |  LMB: Railgun  |  ESC: Cursor");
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
            let port_in = port_input.clone();
            let mut status = status_label.clone();
            host_btn.signals().pressed().connect(move || {
                let Some(port) = parse_valid_port(&port_in, &mut status) else {
                    return;
                };
                if net.bind_mut().start_server(port, false) != Error::OK {
                    status.set_text(&format!(
                        "Could not start server on port {port}. Close any app using that port or choose another."
                    ));
                }
            });
        }
        {
            let mut net = self.net.clone();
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
            Vector2::new(-520.0, 12.0),
            14,
            504.0,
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
            LayoutPreset::CENTER_TOP,
            Vector2::new(-180.0, 48.0),
            16,
            360.0,
            HorizontalAlignment::CENTER,
        );
        pause_hint.set_text("Cursor unlocked — press ESC to resume aiming");
        pause_hint.set_visible(false);
        self.pause_hint_label = Some(pause_hint);

        self.hud_root = Some(hud_root);
    }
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
