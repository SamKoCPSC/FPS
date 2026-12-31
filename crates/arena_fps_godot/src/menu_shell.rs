use arena_fps_core::{
    CrosshairColor, CrosshairConfig, KeybindAction, MAX_CAP_FPS, MAX_FOV_DEG, MAX_MOUSE_SENS,
    MAX_PLAYER_NAME_CHARS, MIN_CAP_FPS, MIN_FOV_DEG, MIN_MOUSE_SENS, REGISTERED_MODES, UiRouter,
    UiScreen, UserSettings, WindowModePref,
};
use godot::builtin::Side;
use godot::classes::control::{LayoutPreset, MouseFilter, SizeFlags};
use godot::classes::text_server::AutowrapMode;
use godot::classes::{
    Button, CenterContainer, CheckButton, ColorRect, Control, GridContainer, HBoxContainer,
    HSlider, Label, LineEdit, MarginContainer, PanelContainer, ScrollContainer, SpinBox,
    StyleBoxFlat, VBoxContainer,
};
use godot::global::{Error, HorizontalAlignment};
use godot::prelude::*;

use crate::game_world::GameWorld;
use crate::hud_controller::HudController;
use crate::network_manager::NetworkManager;
use crate::settings_store::SettingsStore;

/// Reusable 4-arm + optional center-dot dynamic crosshair used in both live HUD and Settings preview.
pub struct CrosshairWidget {
    pub root: Gd<Control>,
    top: Gd<ColorRect>,
    bottom: Gd<ColorRect>,
    left: Gd<ColorRect>,
    right: Gd<ColorRect>,
    dot: Gd<ColorRect>,
}

impl CrosshairWidget {
    pub fn build() -> Self {
        let mut root = Control::new_alloc();
        root.set_mouse_filter(MouseFilter::IGNORE);
        root.set_anchors_preset(LayoutPreset::CENTER);

        let make_bar = || {
            let mut rect = ColorRect::new_alloc();
            rect.set_mouse_filter(MouseFilter::IGNORE);
            rect
        };
        let top = make_bar();
        let bottom = make_bar();
        let left = make_bar();
        let right = make_bar();
        let dot = make_bar();

        root.add_child(&top);
        root.add_child(&bottom);
        root.add_child(&left);
        root.add_child(&right);
        root.add_child(&dot);

        let mut widget = Self {
            root,
            top,
            bottom,
            left,
            right,
            dot,
        };
        widget.apply(CrosshairConfig::default());
        widget
    }

    pub fn apply(&mut self, cfg: CrosshairConfig) {
        let cfg = cfg.sanitized();
        let (r, g, b, a) = cfg.color.rgba();
        let color = Color::from_rgba(r, g, b, a);
        let len = f32::from(cfg.length);
        let thick = f32::from(cfg.thickness);
        let half_t = thick * 0.5;
        let gap = f32::from(cfg.gap);

        set_rect(&mut self.top, -half_t, -(gap + len), half_t, -gap, color);
        set_rect(&mut self.bottom, -half_t, gap, half_t, gap + len, color);
        set_rect(&mut self.left, -(gap + len), -half_t, -gap, half_t, color);
        set_rect(&mut self.right, gap, -half_t, gap + len, half_t, color);

        let dot_half = (thick * 0.5).max(1.0);
        set_rect(
            &mut self.dot,
            -dot_half,
            -dot_half,
            dot_half,
            dot_half,
            color,
        );
        self.dot.set_visible(cfg.center_dot);
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.root.set_visible(visible);
    }
}

fn set_rect(rect: &mut Gd<ColorRect>, left: f32, top: f32, right: f32, bottom: f32, color: Color) {
    rect.set_color(color);
    rect.set_offset(Side::LEFT, left);
    rect.set_offset(Side::TOP, top);
    rect.set_offset(Side::RIGHT, right);
    rect.set_offset(Side::BOTTOM, bottom);
}

pub fn make_panel_style(border_color: Color) -> Gd<StyleBoxFlat> {
    let mut style = StyleBoxFlat::new_gd();
    style.set_bg_color(Color::from_rgba(0.05, 0.07, 0.11, 0.86));
    style.set_border_width_all(1);
    style.set_border_color(border_color);
    style.set_corner_radius_all(6);
    style
}

/// Out-of-game screens (`Home`, `Play`, `Connecting`, `PauseMenu`, `Settings`) composed inside
/// `HudController`'s `CanvasLayer`.
pub struct MenuShell {
    home_root: Gd<Control>,
    home_profile_label: Gd<Label>,
    home_status_label: Gd<Label>,

    play_root: Gd<Control>,
    play_name_input: Gd<LineEdit>,
    play_host_port_input: Gd<LineEdit>,
    play_score_limit_spin: Gd<SpinBox>,
    play_match_sec_spin: Gd<SpinBox>,
    play_warmup_sec_spin: Gd<SpinBox>,
    play_min_players_spin: Gd<SpinBox>,
    play_join_ip_input: Gd<LineEdit>,
    play_join_port_input: Gd<LineEdit>,
    play_status_label: Gd<Label>,

    connecting_root: Gd<Control>,
    connecting_target_label: Gd<Label>,
    connecting_status_label: Gd<Label>,

    pause_root: Gd<Control>,

    settings_root: Gd<Control>,
    settings_tab_buttons: [Gd<Button>; 4],
    settings_tab_pages: [Gd<Control>; 4],
    active_settings_tab: usize,
    settings_feedback_label: Gd<Label>,

    // Settings controls
    s_name_input: Gd<LineEdit>,
    s_sens_slider: Gd<HSlider>,
    s_sens_value: Gd<Label>,
    s_invert_y: Gd<CheckButton>,

    s_crosshair_preview: CrosshairWidget,
    s_color_buttons: Vec<(CrosshairColor, Gd<Button>)>,
    s_ch_len_slider: Gd<HSlider>,
    s_ch_len_value: Gd<Label>,
    s_ch_thick_slider: Gd<HSlider>,
    s_ch_thick_value: Gd<Label>,
    s_ch_gap_slider: Gd<HSlider>,
    s_ch_gap_value: Gd<Label>,
    s_ch_dot: Gd<CheckButton>,

    s_fov_slider: Gd<HSlider>,
    s_fov_value: Gd<Label>,
    s_window_buttons: Vec<(WindowModePref, Gd<Button>)>,
    s_vsync: Gd<CheckButton>,
    s_max_fps_spin: Gd<SpinBox>,
    s_show_speedo: Gd<CheckButton>,
    s_show_netgraph: Gd<CheckButton>,

    s_bind_buttons: Vec<(KeybindAction, Gd<Button>)>,
    pub settings_draft: UserSettings,
    pub capturing_bind: Option<KeybindAction>,
}

impl MenuShell {
    pub fn build(
        parent: &mut Gd<Control>,
        hud: Gd<HudController>,
        net: Gd<NetworkManager>,
        world: Gd<GameWorld>,
        settings_store: Gd<SettingsStore>,
    ) -> Self {
        let initial_settings = settings_store.bind().current().clone();
        let initial_net_name = net.bind().local_player_name().to_string();
        let initial_match_cfg = net.bind().initial_match_config();

        let (home_root, home_profile_label, home_status_label) =
            build_home_screen(parent, hud.clone());

        let (
            play_root,
            play_name_input,
            play_host_port_input,
            play_score_limit_spin,
            play_match_sec_spin,
            play_warmup_sec_spin,
            play_min_players_spin,
            play_join_ip_input,
            play_join_port_input,
            play_status_label,
        ) = build_play_screen(
            parent,
            hud.clone(),
            net.clone(),
            settings_store.clone(),
            &initial_net_name,
            &initial_settings,
            initial_match_cfg,
        );

        let (connecting_root, connecting_target_label, connecting_status_label) =
            build_connecting_screen(parent, hud.clone(), net.clone());

        let pause_root = build_pause_screen(parent, hud.clone(), net.clone(), world);

        let (
            settings_root,
            settings_tab_buttons,
            settings_tab_pages,
            settings_feedback_label,
            s_name_input,
            s_sens_slider,
            s_sens_value,
            s_invert_y,
            s_crosshair_preview,
            s_color_buttons,
            s_ch_len_slider,
            s_ch_len_value,
            s_ch_thick_slider,
            s_ch_thick_value,
            s_ch_gap_slider,
            s_ch_gap_value,
            s_ch_dot,
            s_fov_slider,
            s_fov_value,
            s_window_buttons,
            s_vsync,
            s_max_fps_spin,
            s_show_speedo,
            s_show_netgraph,
            s_bind_buttons,
        ) = build_settings_screen(parent, hud, settings_store, &initial_settings);

        let mut shell = Self {
            home_root,
            home_profile_label,
            home_status_label,
            play_root,
            play_name_input,
            play_host_port_input,
            play_score_limit_spin,
            play_match_sec_spin,
            play_warmup_sec_spin,
            play_min_players_spin,
            play_join_ip_input,
            play_join_port_input,
            play_status_label,
            connecting_root,
            connecting_target_label,
            connecting_status_label,
            pause_root,
            settings_root,
            settings_tab_buttons,
            settings_tab_pages,
            active_settings_tab: 0,
            settings_feedback_label,
            s_name_input,
            s_sens_slider,
            s_sens_value,
            s_invert_y,
            s_crosshair_preview,
            s_color_buttons,
            s_ch_len_slider,
            s_ch_len_value,
            s_ch_thick_slider,
            s_ch_thick_value,
            s_ch_gap_slider,
            s_ch_gap_value,
            s_ch_dot,
            s_fov_slider,
            s_fov_value,
            s_window_buttons,
            s_vsync,
            s_max_fps_spin,
            s_show_speedo,
            s_show_netgraph,
            s_bind_buttons,
            settings_draft: initial_settings.clone(),
            capturing_bind: None,
        };
        shell.select_settings_tab(0);
        shell.sync_from_saved_settings(&initial_settings, &initial_net_name);
        shell
    }

    pub fn sync_screen(&mut self, router: &UiRouter) {
        let screen = router.screen();
        self.home_root.set_visible(matches!(screen, UiScreen::Home));
        self.play_root.set_visible(matches!(screen, UiScreen::Play));
        self.connecting_root
            .set_visible(matches!(screen, UiScreen::Connecting { .. }));
        self.pause_root
            .set_visible(matches!(screen, UiScreen::PauseMenu));
        self.settings_root
            .set_visible(matches!(screen, UiScreen::Settings { .. }));

        let banner = router.status_banner();
        self.home_status_label.set_text(banner);
        self.home_status_label.set_visible(!banner.is_empty());
        self.play_status_label.set_text(banner);
        self.play_status_label.set_visible(!banner.is_empty());

        if let UiScreen::Connecting { target, status } = screen {
            self.connecting_target_label.set_text(target);
            self.connecting_status_label.set_text(status);
        }
        if !matches!(screen, UiScreen::Settings { .. }) {
            self.capturing_bind = None;
            self.refresh_bind_labels();
        }
    }

    pub fn select_settings_tab(&mut self, index: usize) {
        let idx = index.min(3);
        self.active_settings_tab = idx;
        for (i, page) in self.settings_tab_pages.iter_mut().enumerate() {
            page.set_visible(i == idx);
        }
        for (i, btn) in self.settings_tab_buttons.iter_mut().enumerate() {
            btn.set_disabled(i == idx);
        }
    }

    pub fn load_settings_draft(&mut self, settings: &UserSettings) {
        self.settings_draft = settings.clone();
        self.capturing_bind = None;
        self.settings_feedback_label.set_text("");
        self.refresh_settings_widgets();
    }

    pub fn sync_from_saved_settings(&mut self, settings: &UserSettings, active_name: &str) {
        let shown_name = if active_name.is_empty() {
            settings.player_name.as_str()
        } else {
            active_name
        };
        self.home_profile_label.set_text(&format!(
            "PLAYER: {shown_name}   •   FOV {:.0}°   •   SENS {:.2}   •   {}",
            settings.fov_deg,
            settings.mouse_sensitivity,
            settings.window_mode.label()
        ));
        self.play_name_input.set_text(shown_name);
        self.play_join_ip_input.set_text(&settings.last_server_ip);
        self.play_join_port_input
            .set_text(&settings.last_server_port.to_string());
        self.settings_draft = settings.clone();
        self.refresh_settings_widgets();
    }

    pub fn set_settings_feedback(&mut self, msg: &str) {
        self.settings_feedback_label.set_text(msg);
    }

    pub fn set_draft_crosshair_color(&mut self, color: CrosshairColor) {
        self.settings_draft.crosshair.color = color;
        self.refresh_crosshair_preview();
    }

    pub fn set_draft_window_mode(&mut self, mode: WindowModePref) {
        self.settings_draft.window_mode = mode;
        for (m, btn) in &mut self.s_window_buttons {
            btn.set_disabled(*m == mode);
        }
    }

    pub fn read_draft_from_controls(&mut self) -> UserSettings {
        self.settings_draft.player_name = self.s_name_input.get_text().to_string();
        self.settings_draft.mouse_sensitivity = self.s_sens_slider.get_value() as f32;
        self.settings_draft.invert_y = self.s_invert_y.is_pressed();

        self.settings_draft.crosshair.length = self.s_ch_len_slider.get_value().round() as u8;
        self.settings_draft.crosshair.thickness = self.s_ch_thick_slider.get_value().round() as u8;
        self.settings_draft.crosshair.gap = self.s_ch_gap_slider.get_value().round() as u8;
        self.settings_draft.crosshair.center_dot = self.s_ch_dot.is_pressed();

        self.settings_draft.fov_deg = self.s_fov_slider.get_value() as f32;
        self.settings_draft.vsync = self.s_vsync.is_pressed();
        self.settings_draft.max_fps = self.s_max_fps_spin.get_value().round().max(0.0) as u16;
        self.settings_draft.show_speedometer = self.s_show_speedo.is_pressed();
        self.settings_draft.show_netgraph_on_join = self.s_show_netgraph.is_pressed();

        self.settings_draft.clone().sanitized()
    }

    pub fn refresh_crosshair_preview(&mut self) {
        let len = self.s_ch_len_slider.get_value().round() as u8;
        let thick = self.s_ch_thick_slider.get_value().round() as u8;
        let gap = self.s_ch_gap_slider.get_value().round() as u8;
        let dot = self.s_ch_dot.is_pressed();
        self.settings_draft.crosshair.length = len;
        self.settings_draft.crosshair.thickness = thick;
        self.settings_draft.crosshair.gap = gap;
        self.settings_draft.crosshair.center_dot = dot;

        self.s_ch_len_value.set_text(&format!("{len} px"));
        self.s_ch_thick_value.set_text(&format!("{thick} px"));
        self.s_ch_gap_value.set_text(&format!("{gap} px"));
        self.s_crosshair_preview
            .apply(self.settings_draft.crosshair);
        for (color, btn) in &mut self.s_color_buttons {
            btn.set_disabled(*color == self.settings_draft.crosshair.color);
        }
    }

    pub fn refresh_slider_labels(&mut self) {
        self.s_sens_value
            .set_text(&format!("{:.2}", self.s_sens_slider.get_value()));
        self.s_fov_value
            .set_text(&format!("{:.0}°", self.s_fov_slider.get_value()));
    }

    pub fn start_bind_capture(&mut self, action: KeybindAction) {
        self.capturing_bind = Some(action);
        self.settings_feedback_label.set_text(&format!(
            "Press a key or mouse button for '{}' (ESC cancels)...",
            action.display_name()
        ));
        self.refresh_bind_labels();
    }

    pub fn refresh_bind_labels(&mut self) {
        for (action, btn) in &mut self.s_bind_buttons {
            if self.capturing_bind == Some(*action) {
                btn.set_text("[ Press key... ]");
            } else {
                btn.set_text(&self.settings_draft.keybinds.get(*action).display_label());
            }
        }
    }

    pub fn set_host_inputs(&mut self, score_limit: i32, match_sec: i32, warmup_sec: i32, min_players: i32) {
        self.play_score_limit_spin
            .set_value_no_signal(f64::from(score_limit));
        self.play_match_sec_spin
            .set_value_no_signal(f64::from(match_sec));
        self.play_warmup_sec_spin
            .set_value_no_signal(f64::from(warmup_sec));
        self.play_min_players_spin
            .set_value_no_signal(f64::from(min_players));
    }

    pub fn host_config_from_inputs(&self) -> (String, String, i32, i32, i32, i32) {
        (
            self.play_name_input.get_text().to_string(),
            self.play_host_port_input.get_text().to_string(),
            self.play_score_limit_spin.get_value().round() as i32,
            self.play_match_sec_spin.get_value().round() as i32,
            self.play_warmup_sec_spin.get_value().round() as i32,
            self.play_min_players_spin.get_value().round() as i32,
        )
    }

    fn refresh_settings_widgets(&mut self) {
        let s = self.settings_draft.clone();
        self.s_name_input.set_text(&s.player_name);
        self.s_sens_slider
            .set_value_no_signal(f64::from(s.mouse_sensitivity));
        self.s_invert_y.set_pressed_no_signal(s.invert_y);

        self.s_ch_len_slider
            .set_value_no_signal(f64::from(s.crosshair.length));
        self.s_ch_thick_slider
            .set_value_no_signal(f64::from(s.crosshair.thickness));
        self.s_ch_gap_slider
            .set_value_no_signal(f64::from(s.crosshair.gap));
        self.s_ch_dot.set_pressed_no_signal(s.crosshair.center_dot);

        self.s_fov_slider.set_value_no_signal(f64::from(s.fov_deg));
        self.s_vsync.set_pressed_no_signal(s.vsync);
        self.s_max_fps_spin
            .set_value_no_signal(f64::from(s.max_fps));
        self.s_show_speedo.set_pressed_no_signal(s.show_speedometer);
        self.s_show_netgraph
            .set_pressed_no_signal(s.show_netgraph_on_join);

        for (mode, btn) in &mut self.s_window_buttons {
            btn.set_disabled(*mode == s.window_mode);
        }
        self.refresh_slider_labels();
        self.refresh_crosshair_preview();
        self.refresh_bind_labels();
    }
}

fn build_backdrop_root(
    parent: &mut Gd<Control>,
    scrim_alpha: f32,
    pass_through_scrim: bool,
) -> (Gd<Control>, Gd<CenterContainer>) {
    let mut root = Control::new_alloc();
    root.set_anchors_preset(LayoutPreset::FULL_RECT);
    if pass_through_scrim {
        root.set_mouse_filter(MouseFilter::IGNORE);
    }
    parent.add_child(&root);

    let mut scrim = ColorRect::new_alloc();
    scrim.set_color(Color::from_rgba(0.03, 0.05, 0.09, scrim_alpha));
    scrim.set_anchors_preset(LayoutPreset::FULL_RECT);
    if pass_through_scrim {
        scrim.set_mouse_filter(MouseFilter::IGNORE);
    }
    root.add_child(&scrim);

    let mut center = CenterContainer::new_alloc();
    center.set_anchors_preset(LayoutPreset::FULL_RECT);
    if pass_through_scrim {
        center.set_mouse_filter(MouseFilter::IGNORE);
    }
    root.add_child(&center);

    (root, center)
}

fn make_card(center: &mut Gd<CenterContainer>, width: f32, border: Color, padding: i32) -> Gd<VBoxContainer> {
    let mut panel = PanelContainer::new_alloc();
    panel.set_custom_minimum_size(Vector2::new(width, 0.0));
    panel.add_theme_stylebox_override("panel", &make_panel_style(border));
    center.add_child(&panel);

    let mut margin = MarginContainer::new_alloc();
    for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
        margin.add_theme_constant_override(side, padding);
    }
    panel.add_child(&margin);

    let mut vbox = VBoxContainer::new_alloc();
    vbox.add_theme_constant_override("separation", 12);
    margin.add_child(&vbox);
    vbox
}

fn make_label(text: &str, font_size: i32, color: Color, align: HorizontalAlignment) -> Gd<Label> {
    let mut lbl = Label::new_alloc();
    lbl.set_text(text);
    lbl.set_horizontal_alignment(align);
    lbl.add_theme_font_size_override("font_size", font_size);
    lbl.add_theme_color_override("font_color", color);
    lbl
}

fn make_button(text: &str, min_height: f32) -> Gd<Button> {
    let mut btn = Button::new_alloc();
    btn.set_text(text);
    btn.set_custom_minimum_size(Vector2::new(0.0, min_height));
    btn
}

fn build_home_screen(
    parent: &mut Gd<Control>,
    hud: Gd<HudController>,
) -> (Gd<Control>, Gd<Label>, Gd<Label>) {
    let (root, mut center) = build_backdrop_root(parent, 0.42, false);
    let mut vbox = make_card(
        &mut center,
        460.0,
        Color::from_rgba(0.25, 0.85, 0.95, 0.65),
        28,
    );

    let eyebrow = make_label(
        "COMPETITIVE ARENA FRAMEWORK",
        12,
        Color::from_rgb(0.42, 0.92, 1.0),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&eyebrow);

    let title = make_label(
        "ARENA FPS",
        34,
        Color::from_rgb(0.96, 0.98, 1.0),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&title);

    let subtitle = make_label(
        "64 Hz Authoritative  •  Sub-Tick Hitscan  •  Rust + Godot 4.4",
        12,
        Color::from_rgb(0.70, 0.77, 0.86),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&subtitle);

    let profile = make_label(
        "PLAYER: Player   •   FOV 103°   •   SENS 1.00",
        12,
        Color::from_rgb(0.45, 1.0, 0.78),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&profile);

    let play_btn = make_button("PLAY  —  HOST OR JOIN MATCH", 42.0);
    let settings_btn = make_button("SETTINGS", 38.0);
    let quit_btn = make_button("QUIT TO DESKTOP", 34.0);
    vbox.add_child(&play_btn);
    vbox.add_child(&settings_btn);
    vbox.add_child(&quit_btn);

    let mut status = make_label(
        "",
        13,
        Color::from_rgb(1.0, 0.78, 0.35),
        HorizontalAlignment::CENTER,
    );
    status.set_autowrap_mode(AutowrapMode::WORD);
    status.set_visible(false);
    vbox.add_child(&status);

    {
        let mut h = hud.clone();
        play_btn.signals().pressed().connect(move || {
            h.bind_mut().navigate_play();
        });
    }
    {
        let mut h = hud.clone();
        settings_btn.signals().pressed().connect(move || {
            h.bind_mut().navigate_settings();
        });
    }
    {
        let h = hud;
        quit_btn.signals().pressed().connect(move || {
            h.get_tree().quit();
        });
    }

    (root, profile, status)
}

#[allow(clippy::type_complexity)]
fn build_play_screen(
    parent: &mut Gd<Control>,
    hud: Gd<HudController>,
    net: Gd<NetworkManager>,
    settings_store: Gd<SettingsStore>,
    initial_name: &str,
    initial_settings: &UserSettings,
    initial_match_cfg: arena_fps_core::MatchConfig,
) -> (
    Gd<Control>,
    Gd<LineEdit>,
    Gd<LineEdit>,
    Gd<SpinBox>,
    Gd<SpinBox>,
    Gd<SpinBox>,
    Gd<SpinBox>,
    Gd<LineEdit>,
    Gd<LineEdit>,
    Gd<Label>,
) {
    let (mut root, mut center) = build_backdrop_root(parent, 0.56, false);
    root.set_visible(false);
    let mut vbox = make_card(
        &mut center,
        840.0,
        Color::from_rgba(0.25, 0.85, 0.95, 0.65),
        22,
    );

    // Top bar
    let mut top = HBoxContainer::new_alloc();
    top.add_theme_constant_override("separation", 12);
    let mut back_btn = make_button("← HOME", 32.0);
    back_btn.set_custom_minimum_size(Vector2::new(100.0, 32.0));
    let mut heading = make_label(
        "PLAY  —  MODE SELECT & MATCH SETUP",
        18,
        Color::from_rgb(0.95, 0.98, 1.0),
        HorizontalAlignment::CENTER,
    );
    heading.set_h_size_flags(SizeFlags::EXPAND_FILL);
    let mut cfg_btn = make_button("SETTINGS", 32.0);
    cfg_btn.set_custom_minimum_size(Vector2::new(100.0, 32.0));
    top.add_child(&back_btn);
    top.add_child(&heading);
    top.add_child(&cfg_btn);
    vbox.add_child(&top);

    // Registry-driven Mode Selector row
    let mut modes_row = HBoxContainer::new_alloc();
    modes_row.add_theme_constant_override("separation", 12);
    for mode in REGISTERED_MODES {
        let mut card = PanelContainer::new_alloc();
        card.set_h_size_flags(SizeFlags::EXPAND_FILL);
        card.add_theme_stylebox_override(
            "panel",
            &make_panel_style(if mode.playable {
                Color::from_rgba(0.25, 0.95, 0.78, 0.70)
            } else {
                Color::from_rgba(0.45, 0.52, 0.62, 0.35)
            }),
        );
        let mut m = MarginContainer::new_alloc();
        for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
            m.add_theme_constant_override(side, 10);
        }
        let mut mv = VBoxContainer::new_alloc();
        mv.add_theme_constant_override("separation", 4);
        let badge = if mode.playable { "ACTIVE MODE" } else { "PLANNED" };
        let title_lbl = make_label(
            &format!("{}  [{}]", mode.name, badge),
            14,
            if mode.playable {
                Color::from_rgb(0.45, 1.0, 0.78)
            } else {
                Color::from_rgb(0.60, 0.66, 0.75)
            },
            HorizontalAlignment::LEFT,
        );
        let mut tag_lbl = make_label(
            mode.tagline,
            12,
            Color::from_rgb(0.75, 0.81, 0.89),
            HorizontalAlignment::LEFT,
        );
        tag_lbl.set_autowrap_mode(AutowrapMode::WORD);
        mv.add_child(&title_lbl);
        mv.add_child(&tag_lbl);
        m.add_child(&mv);
        card.add_child(&m);
        modes_row.add_child(&card);
    }
    vbox.add_child(&modes_row);

    // Player name bar
    let mut name_row = HBoxContainer::new_alloc();
    name_row.add_theme_constant_override("separation", 10);
    let name_lbl = make_label(
        "Player Name:",
        14,
        Color::from_rgb(0.85, 0.90, 0.96),
        HorizontalAlignment::LEFT,
    );
    let mut name_input = LineEdit::new_alloc();
    name_input.set_text(initial_name);
    name_input.set_placeholder("Player Name (max 16 chars)");
    name_input.set_max_length(MAX_PLAYER_NAME_CHARS as i32);
    name_input.set_h_size_flags(SizeFlags::EXPAND_FILL);
    name_row.add_child(&name_lbl);
    name_row.add_child(&name_input);
    vbox.add_child(&name_row);

    // Two-column Host / Join split
    let mut cols = HBoxContainer::new_alloc();
    cols.add_theme_constant_override("separation", 16);

    // Host column
    let mut host_panel = PanelContainer::new_alloc();
    host_panel.set_h_size_flags(SizeFlags::EXPAND_FILL);
    host_panel.add_theme_stylebox_override(
        "panel",
        &make_panel_style(Color::from_rgba(0.25, 0.85, 0.95, 0.45)),
    );
    let mut hm = MarginContainer::new_alloc();
    for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
        hm.add_theme_constant_override(side, 14);
    }
    let mut hv = VBoxContainer::new_alloc();
    hv.add_theme_constant_override("separation", 8);
    hv.add_child(&make_label(
        "HOST MATCH (LISTEN SERVER)",
        14,
        Color::from_rgb(0.45, 0.92, 1.0),
        HorizontalAlignment::LEFT,
    ));

    let mut host_grid = GridContainer::new_alloc();
    host_grid.set_columns(2);
    host_grid.add_theme_constant_override("h_separation", 10);
    host_grid.add_theme_constant_override("v_separation", 6);

    let mut host_port = LineEdit::new_alloc();
    host_port.set_text(&NetworkManager::DEFAULT_PORT.to_string());
    host_port.set_h_size_flags(SizeFlags::EXPAND_FILL);

    let make_spin = |min: f64, max: f64, val: f64| {
        let mut s = SpinBox::new_alloc();
        s.set_min(min);
        s.set_max(max);
        s.set_step(1.0);
        s.set_value(val);
        s.set_h_size_flags(SizeFlags::EXPAND_FILL);
        s
    };
    let score_spin = make_spin(1.0, 9999.0, f64::from(initial_match_cfg.score_limit));
    let match_sec_spin = make_spin(5.0, 3600.0, f64::from(initial_match_cfg.match_duration_sec));
    let warmup_sec_spin = make_spin(1.0, 300.0, f64::from(initial_match_cfg.warmup_duration_sec));
    let min_players_spin = make_spin(1.0, 16.0, f64::from(initial_match_cfg.min_players));

    let add_field = |grid: &mut Gd<GridContainer>, label: &str, ctrl: &Gd<Control>| {
        let lbl = make_label(
            label,
            13,
            Color::from_rgb(0.82, 0.87, 0.94),
            HorizontalAlignment::LEFT,
        );
        grid.add_child(&lbl);
        grid.add_child(ctrl);
    };
    add_field(&mut host_grid, "UDP Port", &host_port.clone().upcast());
    add_field(&mut host_grid, "Score Limit", &score_spin.clone().upcast());
    add_field(
        &mut host_grid,
        "Match Time (s)",
        &match_sec_spin.clone().upcast(),
    );
    add_field(
        &mut host_grid,
        "Warmup Time (s)",
        &warmup_sec_spin.clone().upcast(),
    );
    add_field(
        &mut host_grid,
        "Min Players",
        &min_players_spin.clone().upcast(),
    );
    hv.add_child(&host_grid);

    let host_btn = make_button("HOST & PLAY", 38.0);
    hv.add_child(&host_btn);
    hm.add_child(&hv);
    host_panel.add_child(&hm);
    cols.add_child(&host_panel);

    // Join column
    let mut join_panel = PanelContainer::new_alloc();
    join_panel.set_h_size_flags(SizeFlags::EXPAND_FILL);
    join_panel.add_theme_stylebox_override(
        "panel",
        &make_panel_style(Color::from_rgba(0.25, 0.85, 0.95, 0.45)),
    );
    let mut jm = MarginContainer::new_alloc();
    for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
        jm.add_theme_constant_override(side, 14);
    }
    let mut jv = VBoxContainer::new_alloc();
    jv.add_theme_constant_override("separation", 8);
    jv.add_child(&make_label(
        "JOIN SERVER",
        14,
        Color::from_rgb(0.45, 0.92, 1.0),
        HorizontalAlignment::LEFT,
    ));

    let mut join_grid = GridContainer::new_alloc();
    join_grid.set_columns(2);
    join_grid.add_theme_constant_override("h_separation", 10);
    join_grid.add_theme_constant_override("v_separation", 6);

    let mut join_ip = LineEdit::new_alloc();
    join_ip.set_text(&initial_settings.last_server_ip);
    join_ip.set_placeholder("127.0.0.1");
    join_ip.set_h_size_flags(SizeFlags::EXPAND_FILL);

    let mut join_port = LineEdit::new_alloc();
    join_port.set_text(&initial_settings.last_server_port.to_string());
    join_port.set_placeholder("7777");
    join_port.set_h_size_flags(SizeFlags::EXPAND_FILL);

    add_field(&mut join_grid, "Server IP", &join_ip.clone().upcast());
    add_field(&mut join_grid, "UDP Port", &join_port.clone().upcast());
    jv.add_child(&join_grid);

    let mut join_hint = make_label(
        "Enter the host IP and UDP port to join an active match or dedicated server.",
        12,
        Color::from_rgb(0.68, 0.74, 0.83),
        HorizontalAlignment::LEFT,
    );
    join_hint.set_autowrap_mode(AutowrapMode::WORD);
    jv.add_child(&join_hint);

    let join_btn = make_button("JOIN SERVER", 38.0);
    jv.add_child(&join_btn);
    jm.add_child(&jv);
    join_panel.add_child(&jm);
    cols.add_child(&join_panel);

    vbox.add_child(&cols);

    let mut status_lbl = make_label(
        "",
        13,
        Color::from_rgb(1.0, 0.78, 0.35),
        HorizontalAlignment::CENTER,
    );
    status_lbl.set_autowrap_mode(AutowrapMode::WORD);
    status_lbl.set_visible(false);
    vbox.add_child(&status_lbl);

    // Standalone button closures (never borrow HudController across NetworkManager/SettingsStore emissions)
    {
        let mut h = hud.clone();
        back_btn.signals().pressed().connect(move || {
            h.bind_mut().navigate_home();
        });
    }
    {
        let mut h = hud.clone();
        cfg_btn.signals().pressed().connect(move || {
            h.bind_mut().navigate_settings();
        });
    }
    {
        let mut h = hud.clone();
        let mut n = net.clone();
        let mut store = settings_store.clone();
        let name_in = name_input.clone();
        let port_in = host_port.clone();
        let s_lim = score_spin.clone();
        let m_sec = match_sec_spin.clone();
        let w_sec = warmup_sec_spin.clone();
        let m_ply = min_players_spin.clone();
        host_btn.signals().pressed().connect(move || {
            let Some(port) = parse_port_str(&port_in.get_text().to_string()) else {
                h.bind_mut()
                    .set_lobby_status("Enter a port number between 1 and 65535.");
                return;
            };
            let pname = name_in.get_text().to_string();
            store.bind_mut().update_last_connection(None, port as u16, &pname);
            n.bind_mut().set_player_name(GString::from(pname.as_str()));
            n.bind_mut().set_host_match_config(
                s_lim.get_value().round() as i32,
                m_sec.get_value().round() as i32,
                w_sec.get_value().round() as i32,
                m_ply.get_value().round() as i32,
            );
            if n.bind_mut().start_server(port, false) != Error::OK {
                h.bind_mut().set_lobby_status(&format!(
                    "Could not start server on port {port}. Close any app using that port or choose another."
                ));
            }
        });
    }
    {
        let mut h = hud;
        let mut n = net;
        let mut store = settings_store;
        let name_in = name_input.clone();
        let ip_in = join_ip.clone();
        let port_in = join_port.clone();
        join_btn.signals().pressed().connect(move || {
            let ip_raw = ip_in.get_text().to_string();
            let ip = ip_raw.trim();
            if ip.is_empty() {
                h.bind_mut()
                    .set_lobby_status("Enter a server IP address or hostname.");
                return;
            }
            let Some(port) = parse_port_str(&port_in.get_text().to_string()) else {
                h.bind_mut()
                    .set_lobby_status("Enter a port number between 1 and 65535.");
                return;
            };
            let pname = name_in.get_text().to_string();
            store
                .bind_mut()
                .update_last_connection(Some(ip), port as u16, &pname);
            n.bind_mut().set_player_name(GString::from(pname.as_str()));
            h.bind_mut()
                .begin_connecting(&format!("{ip}:{port}"), &format!("Connecting to {ip}:{port}..."));
            if n.bind_mut().join_server(ip.into(), port) != Error::OK {
                h.bind_mut().show_lobby(&format!(
                    "Could not connect to {ip}:{port}. Check the address and try again."
                ));
            }
        });
    }

    (
        root,
        name_input,
        host_port,
        score_spin,
        match_sec_spin,
        warmup_sec_spin,
        min_players_spin,
        join_ip,
        join_port,
        status_lbl,
    )
}

fn build_connecting_screen(
    parent: &mut Gd<Control>,
    hud: Gd<HudController>,
    net: Gd<NetworkManager>,
) -> (Gd<Control>, Gd<Label>, Gd<Label>) {
    let (mut root, mut center) = build_backdrop_root(parent, 0.64, false);
    root.set_visible(false);
    let mut vbox = make_card(
        &mut center,
        440.0,
        Color::from_rgba(0.25, 0.85, 0.95, 0.65),
        24,
    );

    vbox.add_child(&make_label(
        "CONNECTING",
        20,
        Color::from_rgb(0.45, 0.92, 1.0),
        HorizontalAlignment::CENTER,
    ));
    let target = make_label(
        "127.0.0.1:7777",
        15,
        Color::from_rgb(0.95, 0.98, 1.0),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&target);
    let mut status = make_label(
        "Establishing UDP session...",
        13,
        Color::from_rgb(0.75, 0.82, 0.90),
        HorizontalAlignment::CENTER,
    );
    status.set_autowrap_mode(AutowrapMode::WORD);
    vbox.add_child(&status);

    let cancel_btn = make_button("CANCEL", 36.0);
    vbox.add_child(&cancel_btn);

    cancel_btn.signals().pressed().connect(move || {
        let mut n = net.clone();
        let mut h = hud.clone();
        n.bind_mut().close_session();
        h.bind_mut().cancel_connecting_ui();
    });

    (root, target, status)
}

fn build_pause_screen(
    parent: &mut Gd<Control>,
    hud: Gd<HudController>,
    net: Gd<NetworkManager>,
    world: Gd<GameWorld>,
) -> Gd<Control> {
    let (mut root, mut center) = build_backdrop_root(parent, 0.52, true);
    root.set_visible(false);
    let mut vbox = make_card(
        &mut center,
        380.0,
        Color::from_rgba(0.25, 0.85, 0.95, 0.65),
        24,
    );

    vbox.add_child(&make_label(
        "MATCH MENU",
        22,
        Color::from_rgb(0.96, 0.98, 1.0),
        HorizontalAlignment::CENTER,
    ));
    vbox.add_child(&make_label(
        "Live multiplayer simulation continues in background",
        12,
        Color::from_rgb(0.68, 0.76, 0.85),
        HorizontalAlignment::CENTER,
    ));

    let resume_btn = make_button("RESUME MATCH  [ESC]", 38.0);
    let ready_btn = make_button("TOGGLE READY  [F4]", 34.0);
    let role_btn = make_button("TOGGLE SPECTATOR / JOIN  [M]", 34.0);
    let settings_btn = make_button("SETTINGS", 34.0);
    let disconnect_btn = make_button("DISCONNECT TO MENU", 34.0);

    vbox.add_child(&resume_btn);
    vbox.add_child(&ready_btn);
    vbox.add_child(&role_btn);
    vbox.add_child(&settings_btn);
    vbox.add_child(&disconnect_btn);

    {
        let mut h = hud.clone();
        resume_btn.signals().pressed().connect(move || {
            h.bind_mut().resume_from_pause();
        });
    }
    {
        let mut w = world.clone();
        let mut h = hud.clone();
        ready_btn.signals().pressed().connect(move || {
            w.bind_mut().toggle_local_ready();
            h.bind_mut().resume_from_pause();
        });
    }
    {
        let mut w = world;
        let mut h = hud.clone();
        role_btn.signals().pressed().connect(move || {
            w.bind_mut().toggle_local_role();
            h.bind_mut().resume_from_pause();
        });
    }
    {
        let mut h = hud;
        settings_btn.signals().pressed().connect(move || {
            h.bind_mut().navigate_settings();
        });
    }
    {
        let mut n = net;
        disconnect_btn.signals().pressed().connect(move || {
            n.bind_mut()
                .close_with_reason("Disconnected from match.".into());
        });
    }

    root
}

#[allow(clippy::type_complexity)]
fn build_settings_screen(
    parent: &mut Gd<Control>,
    hud: Gd<HudController>,
    settings_store: Gd<SettingsStore>,
    initial: &UserSettings,
) -> (
    Gd<Control>,
    [Gd<Button>; 4],
    [Gd<Control>; 4],
    Gd<Label>,
    Gd<LineEdit>,
    Gd<HSlider>,
    Gd<Label>,
    Gd<CheckButton>,
    CrosshairWidget,
    Vec<(CrosshairColor, Gd<Button>)>,
    Gd<HSlider>,
    Gd<Label>,
    Gd<HSlider>,
    Gd<Label>,
    Gd<HSlider>,
    Gd<Label>,
    Gd<CheckButton>,
    Gd<HSlider>,
    Gd<Label>,
    Vec<(WindowModePref, Gd<Button>)>,
    Gd<CheckButton>,
    Gd<SpinBox>,
    Gd<CheckButton>,
    Gd<CheckButton>,
    Vec<(KeybindAction, Gd<Button>)>,
) {
    let (mut root, mut center) = build_backdrop_root(parent, 0.62, false);
    root.set_visible(false);
    let mut vbox = make_card(
        &mut center,
        780.0,
        Color::from_rgba(0.25, 0.85, 0.95, 0.65),
        22,
    );

    vbox.add_child(&make_label(
        "SETTINGS",
        20,
        Color::from_rgb(0.95, 0.98, 1.0),
        HorizontalAlignment::CENTER,
    ));

    // Tab bar
    let mut tab_bar = HBoxContainer::new_alloc();
    tab_bar.add_theme_constant_override("separation", 8);
    let tab_names = ["Controls", "Crosshair", "Video & HUD", "Keybinds"];
    let mut tab_btns_vec = Vec::with_capacity(4);
    for (idx, name) in tab_names.into_iter().enumerate() {
        let mut btn = make_button(name, 32.0);
        btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
        let mut h = hud.clone();
        btn.signals().pressed().connect(move || {
            h.bind_mut().select_settings_tab(idx as i32);
        });
        tab_bar.add_child(&btn);
        tab_btns_vec.push(btn);
    }
    vbox.add_child(&tab_bar);

    let mut page_holder = PanelContainer::new_alloc();
    page_holder.set_custom_minimum_size(Vector2::new(0.0, 340.0));
    page_holder.add_theme_stylebox_override(
        "panel",
        &make_panel_style(Color::from_rgba(0.25, 0.85, 0.95, 0.30)),
    );
    let mut pm = MarginContainer::new_alloc();
    for side in ["margin_left", "margin_right", "margin_top", "margin_bottom"] {
        pm.add_theme_constant_override(side, 16);
    }
    page_holder.add_child(&pm);
    vbox.add_child(&page_holder);

    // --- Tab 0: Controls ---
    let mut p0 = VBoxContainer::new_alloc();
    p0.add_theme_constant_override("separation", 12);
    let mut s_name = LineEdit::new_alloc();
    s_name.set_max_length(MAX_PLAYER_NAME_CHARS as i32);
    s_name.set_h_size_flags(SizeFlags::EXPAND_FILL);
    p0.add_child(&labeled_row("Default Player Name", s_name.clone().upcast()));

    let (sens_row, s_sens, s_sens_val) = make_slider_row(
        "Mouse Sensitivity",
        f64::from(MIN_MOUSE_SENS),
        f64::from(MAX_MOUSE_SENS),
        0.05,
        f64::from(initial.mouse_sensitivity),
        hud.clone(),
        false,
    );
    p0.add_child(&sens_row);

    let mut s_invert_y = CheckButton::new_alloc();
    s_invert_y.set_text("Invert Vertical Mouse (Y-Axis)");
    p0.add_child(&s_invert_y);
    pm.add_child(&p0);

    // --- Tab 1: Crosshair ---
    let mut p1 = VBoxContainer::new_alloc();
    p1.add_theme_constant_override("separation", 10);

    let mut preview_box = PanelContainer::new_alloc();
    preview_box.set_custom_minimum_size(Vector2::new(0.0, 110.0));
    preview_box.add_theme_stylebox_override(
        "panel",
        &make_panel_style(Color::from_rgba(0.35, 0.45, 0.58, 0.55)),
    );
    let mut preview_stage = Control::new_alloc();
    preview_stage.set_custom_minimum_size(Vector2::new(0.0, 106.0));
    let preview_ch = CrosshairWidget::build();
    preview_stage.add_child(&preview_ch.root);
    preview_box.add_child(&preview_stage);
    p1.add_child(&preview_box);

    let mut color_row = HBoxContainer::new_alloc();
    color_row.add_theme_constant_override("separation", 6);
    color_row.add_child(&make_label(
        "Color:",
        13,
        Color::from_rgb(0.84, 0.89, 0.96),
        HorizontalAlignment::LEFT,
    ));
    let mut color_btns = Vec::new();
    for color in CrosshairColor::ALL {
        let mut btn = make_button(color.label(), 28.0);
        btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
        let mut h = hud.clone();
        btn.signals().pressed().connect(move || {
            h.bind_mut().set_draft_crosshair_color(color);
        });
        color_row.add_child(&btn);
        color_btns.push((color, btn));
    }
    p1.add_child(&color_row);

    let (len_row, s_ch_len, s_ch_len_val) = make_slider_row(
        "Arm Length",
        f64::from(CrosshairConfig::MIN_LENGTH),
        f64::from(CrosshairConfig::MAX_LENGTH),
        1.0,
        f64::from(initial.crosshair.length),
        hud.clone(),
        true,
    );
    let (thick_row, s_ch_thick, s_ch_thick_val) = make_slider_row(
        "Thickness",
        f64::from(CrosshairConfig::MIN_THICKNESS),
        f64::from(CrosshairConfig::MAX_THICKNESS),
        1.0,
        f64::from(initial.crosshair.thickness),
        hud.clone(),
        true,
    );
    let (gap_row, s_ch_gap, s_ch_gap_val) = make_slider_row(
        "Center Gap",
        f64::from(CrosshairConfig::MIN_GAP),
        f64::from(CrosshairConfig::MAX_GAP),
        1.0,
        f64::from(initial.crosshair.gap),
        hud.clone(),
        true,
    );
    p1.add_child(&len_row);
    p1.add_child(&thick_row);
    p1.add_child(&gap_row);

    let mut s_ch_dot = CheckButton::new_alloc();
    s_ch_dot.set_text("Show Center Dot");
    {
        let mut h = hud.clone();
        s_ch_dot.signals().toggled().connect(move |_| {
            h.bind_mut().refresh_settings_preview();
        });
    }
    p1.add_child(&s_ch_dot);
    pm.add_child(&p1);

    // --- Tab 2: Video & HUD ---
    let mut p2 = VBoxContainer::new_alloc();
    p2.add_theme_constant_override("separation", 10);

    let (fov_row, s_fov, s_fov_val) = make_slider_row(
        "Field of View (FOV)",
        f64::from(MIN_FOV_DEG),
        f64::from(MAX_FOV_DEG),
        1.0,
        f64::from(initial.fov_deg),
        hud.clone(),
        false,
    );
    p2.add_child(&fov_row);

    let mut win_row = HBoxContainer::new_alloc();
    win_row.add_theme_constant_override("separation", 8);
    win_row.add_child(&make_label(
        "Window Mode:",
        13,
        Color::from_rgb(0.84, 0.89, 0.96),
        HorizontalAlignment::LEFT,
    ));
    let mut win_btns = Vec::new();
    for mode in WindowModePref::ALL {
        let mut btn = make_button(mode.label(), 28.0);
        btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
        let mut h = hud.clone();
        btn.signals().pressed().connect(move || {
            h.bind_mut().set_draft_window_mode(mode);
        });
        win_row.add_child(&btn);
        win_btns.push((mode, btn));
    }
    p2.add_child(&win_row);

    let mut s_vsync = CheckButton::new_alloc();
    s_vsync.set_text("VSync (Off recommended for lowest input latency)");
    p2.add_child(&s_vsync);

    let mut s_max_fps = SpinBox::new_alloc();
    s_max_fps.set_min(0.0);
    s_max_fps.set_max(f64::from(MAX_CAP_FPS));
    s_max_fps.set_step(10.0);
    s_max_fps.set_prefix("0=Uncapped | ");
    s_max_fps.set_tooltip_text(&format!(
        "0 for uncapped, or {MIN_CAP_FPS}..={MAX_CAP_FPS} FPS"
    ));
    s_max_fps.set_h_size_flags(SizeFlags::EXPAND_FILL);
    p2.add_child(&labeled_row("Frame Rate Limit", s_max_fps.clone().upcast()));

    let mut s_show_speedo = CheckButton::new_alloc();
    s_show_speedo.set_text("Show Speedometer (m/s) in HUD");
    p2.add_child(&s_show_speedo);

    let mut s_show_netgraph = CheckButton::new_alloc();
    s_show_netgraph.set_text("Show Netgraph [F3] automatically on join");
    p2.add_child(&s_show_netgraph);
    pm.add_child(&p2);

    // --- Tab 3: Keybinds ---
    let mut p3 = ScrollContainer::new_alloc();
    p3.set_custom_minimum_size(Vector2::new(0.0, 300.0));
    let mut bind_grid = GridContainer::new_alloc();
    bind_grid.set_columns(2);
    bind_grid.add_theme_constant_override("h_separation", 16);
    bind_grid.add_theme_constant_override("v_separation", 6);
    bind_grid.set_h_size_flags(SizeFlags::EXPAND_FILL);
    let mut bind_btns = Vec::with_capacity(KeybindAction::COUNT);
    for action in KeybindAction::ALL {
        let mut lbl = make_label(
            action.display_name(),
            13,
            Color::from_rgb(0.88, 0.92, 0.97),
            HorizontalAlignment::LEFT,
        );
        lbl.set_h_size_flags(SizeFlags::EXPAND_FILL);
        let mut btn = make_button(&initial.keybinds.get(action).display_label(), 28.0);
        btn.set_custom_minimum_size(Vector2::new(160.0, 28.0));
        let mut h = hud.clone();
        btn.signals().pressed().connect(move || {
            h.bind_mut().begin_keybind_capture(action);
        });
        bind_grid.add_child(&lbl);
        bind_grid.add_child(&btn);
        bind_btns.push((action, btn));
    }
    p3.add_child(&bind_grid);
    pm.add_child(&p3);

    let feedback = make_label(
        "",
        12,
        Color::from_rgb(0.45, 1.0, 0.78),
        HorizontalAlignment::CENTER,
    );
    vbox.add_child(&feedback);

    // Footer buttons
    let mut footer = HBoxContainer::new_alloc();
    footer.add_theme_constant_override("separation", 10);
    let mut reset_btn = make_button("RESET DEFAULTS", 36.0);
    let mut back_btn = make_button("BACK", 36.0);
    let mut save_btn = make_button("APPLY & SAVE", 36.0);
    reset_btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
    back_btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
    save_btn.set_h_size_flags(SizeFlags::EXPAND_FILL);
    footer.add_child(&reset_btn);
    footer.add_child(&back_btn);
    footer.add_child(&save_btn);
    vbox.add_child(&footer);

    // Closures never hold a HudController borrow across SettingsStore::apply_and_save!
    {
        let mut h = hud.clone();
        let mut store = settings_store.clone();
        save_btn.signals().pressed().connect(move || {
            let draft = h.bind_mut().read_settings_draft();
            let saved = store.bind_mut().apply_and_save(draft);
            h.bind_mut().set_settings_feedback(if saved {
                "Settings applied and saved."
            } else {
                "Settings applied (could not write config file)."
            });
        });
    }
    {
        let mut h = hud.clone();
        let mut store = settings_store;
        reset_btn.signals().pressed().connect(move || {
            let saved = store.bind_mut().reset_to_defaults();
            h.bind_mut().set_settings_feedback(if saved {
                "Restored default settings and saved."
            } else {
                "Restored default settings."
            });
        });
    }
    {
        let mut h = hud;
        back_btn.signals().pressed().connect(move || {
            h.bind_mut().close_settings_screen();
        });
    }

    let tab_buttons: [Gd<Button>; 4] = tab_btns_vec.try_into().expect("4 tab buttons");
    let tab_pages: [Gd<Control>; 4] = [
        p0.upcast(),
        p1.upcast(),
        p2.upcast(),
        p3.upcast(),
    ];

    (
        root,
        tab_buttons,
        tab_pages,
        feedback,
        s_name,
        s_sens,
        s_sens_val,
        s_invert_y,
        preview_ch,
        color_btns,
        s_ch_len,
        s_ch_len_val,
        s_ch_thick,
        s_ch_thick_val,
        s_ch_gap,
        s_ch_gap_val,
        s_ch_dot,
        s_fov,
        s_fov_val,
        win_btns,
        s_vsync,
        s_max_fps,
        s_show_speedo,
        s_show_netgraph,
        bind_btns,
    )
}

fn labeled_row(text: &str, control: Gd<Control>) -> Gd<HBoxContainer> {
    let mut row = HBoxContainer::new_alloc();
    row.add_theme_constant_override("separation", 10);
    let mut lbl = make_label(
        text,
        13,
        Color::from_rgb(0.84, 0.89, 0.96),
        HorizontalAlignment::LEFT,
    );
    lbl.set_custom_minimum_size(Vector2::new(170.0, 0.0));
    row.add_child(&lbl);
    row.add_child(&control);
    row
}

fn make_slider_row(
    label: &str,
    min: f64,
    max: f64,
    step: f64,
    initial: f64,
    hud: Gd<HudController>,
    updates_crosshair: bool,
) -> (Gd<HBoxContainer>, Gd<HSlider>, Gd<Label>) {
    let mut row = HBoxContainer::new_alloc();
    row.add_theme_constant_override("separation", 10);

    let mut lbl = make_label(
        label,
        13,
        Color::from_rgb(0.84, 0.89, 0.96),
        HorizontalAlignment::LEFT,
    );
    lbl.set_custom_minimum_size(Vector2::new(170.0, 0.0));

    let mut slider = HSlider::new_alloc();
    slider.set_min(min);
    slider.set_max(max);
    slider.set_step(step);
    slider.set_value_no_signal(initial);
    slider.set_h_size_flags(SizeFlags::EXPAND_FILL);

    let mut value_lbl = make_label(
        "",
        13,
        Color::from_rgb(0.45, 1.0, 0.78),
        HorizontalAlignment::RIGHT,
    );
    value_lbl.set_custom_minimum_size(Vector2::new(64.0, 0.0));

    slider.signals().value_changed().connect(move |_| {
        let mut h = hud.clone();
        if updates_crosshair {
            h.bind_mut().refresh_settings_preview();
        } else {
            h.bind_mut().refresh_settings_sliders();
        }
    });

    row.add_child(&lbl);
    row.add_child(&slider);
    row.add_child(&value_lbl);
    (row, slider, value_lbl)
}

pub fn parse_port_str(raw: &str) -> Option<i32> {
    match raw.trim().parse::<i32>() {
        Ok(port) if (1..=65535).contains(&port) => Some(port),
        _ => None,
    }
}
