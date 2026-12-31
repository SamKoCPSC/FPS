use arena_fps_core::{
    CrosshairColor, CrosshairConfig, InputBinding, KeybindAction, MAX_CAP_FPS, MAX_FOV_DEG,
    MAX_MOUSE_SENS, MIN_CAP_FPS, MIN_FOV_DEG, MIN_MOUSE_SENS, RebindOutcome, UserSettings,
    WindowModePref, clean_player_name, parse_settings_path_cli_arg, sanitize_server_ip,
};
use godot::classes::display_server::{VSyncMode, WindowMode};
use godot::classes::file_access::ModeFlags;
use godot::classes::{
    DisplayServer, Engine, FileAccess, INode, InputEvent, InputEventKey, InputEventMouseButton,
    InputMap, Node, Os,
};
use godot::global::{Key, MouseButton};
use godot::prelude::*;

const DEFAULT_SETTINGS_PATH: &str = "user://settings.cfg";

/// Authoritative runtime owner of `UserSettings`, disk persistence (`user://settings.cfg` or
/// `--settings-path=`), and live application to Godot's `InputMap`, `DisplayServer`, and `Engine`.
#[derive(GodotClass)]
#[class(base = Node)]
pub struct SettingsStore {
    settings: UserSettings,
    config_path: String,
    is_headless: bool,
    cli_windowed: bool,
    base: Base<Node>,
}

#[godot_api]
impl INode for SettingsStore {
    fn init(base: Base<Node>) -> Self {
        Self {
            settings: UserSettings::default(),
            config_path: DEFAULT_SETTINGS_PATH.to_string(),
            is_headless: false,
            cli_windowed: false,
            base,
        }
    }

    fn ready(&mut self) {
        let display_name = DisplayServer::singleton().get_name().to_string();
        let headless_display = display_name.eq_ignore_ascii_case("headless");

        let os = Os::singleton();
        let (engine_args, user_args) = (os.get_cmdline_args(), os.get_cmdline_user_args());
        let all_args: Vec<String> = engine_args
            .as_slice()
            .iter()
            .chain(user_args.as_slice())
            .map(ToString::to_string)
            .collect();

        let server_flag = all_args.iter().any(|a| a == "--server");
        self.cli_windowed = all_args.iter().any(|a| a == "--windowed");
        self.is_headless = headless_display || server_flag;

        if let Some(custom_path) = parse_settings_path_cli_arg(&all_args) {
            self.config_path = custom_path;
        }

        self.load_from_disk();
        self.apply_engine_settings();
    }
}

#[godot_api]
impl SettingsStore {
    #[signal]
    pub fn settings_changed();

    #[func]
    pub fn get_config_path(&self) -> GString {
        GString::from(self.config_path.as_str())
    }

    #[func]
    pub fn get_player_name(&self) -> GString {
        GString::from(self.settings.player_name.as_str())
    }

    #[func]
    pub fn get_mouse_sensitivity(&self) -> f32 {
        self.settings.mouse_sensitivity
    }

    #[func]
    pub fn get_invert_y(&self) -> bool {
        self.settings.invert_y
    }

    #[func]
    pub fn get_fov_deg(&self) -> f32 {
        self.settings.fov_deg
    }

    #[func]
    pub fn get_window_mode(&self) -> GString {
        GString::from(self.settings.window_mode.as_cfg_str())
    }

    #[func]
    pub fn get_vsync(&self) -> bool {
        self.settings.vsync
    }

    #[func]
    pub fn get_max_fps(&self) -> i32 {
        i32::from(self.settings.max_fps)
    }

    #[func]
    pub fn get_show_netgraph_on_join(&self) -> bool {
        self.settings.show_netgraph_on_join
    }

    #[func]
    pub fn get_show_speedometer(&self) -> bool {
        self.settings.show_speedometer
    }

    #[func]
    pub fn get_crosshair_dict(&self) -> VarDictionary {
        let ch = self.settings.crosshair;
        let mut dict = VarDictionary::new();
        dict.set("color", ch.color.as_cfg_str());
        dict.set("length", i64::from(ch.length));
        dict.set("thickness", i64::from(ch.thickness));
        dict.set("gap", i64::from(ch.gap));
        dict.set("center_dot", ch.center_dot);
        dict
    }

    #[func]
    pub fn get_keybind_token(&self, action_name: GString) -> GString {
        let name = action_name.to_string();
        KeybindAction::from_action_name(&name)
            .map(|a| GString::from(self.settings.keybinds.get(a).to_cfg_token().as_str()))
            .unwrap_or_default()
    }

    /// Batch-updates settings fields supplied in `dict`, sanitizes, applies live, and saves to disk.
    #[func]
    pub fn set_and_save_from_dict(&mut self, dict: VarDictionary) -> bool {
        let mut next = self.settings.clone();

        if let Some(v) = dict.get("player_name") {
            let cleaned = clean_player_name(&v.to_string());
            if !cleaned.is_empty() {
                next.player_name = cleaned;
            }
        }
        if let Some(v) = dict.get("mouse_sensitivity").and_then(|v| v.try_to::<f64>().ok()) {
            let f = v as f32;
            if f.is_finite() {
                next.mouse_sensitivity = f.clamp(MIN_MOUSE_SENS, MAX_MOUSE_SENS);
            }
        }
        if let Some(v) = dict.get("invert_y").and_then(|v| v.try_to::<bool>().ok()) {
            next.invert_y = v;
        }
        if let Some(v) = dict.get("fov_deg").and_then(|v| v.try_to::<f64>().ok()) {
            let f = v as f32;
            if f.is_finite() {
                next.fov_deg = f.clamp(MIN_FOV_DEG, MAX_FOV_DEG);
            }
        }
        if let Some(v) = dict.get("window_mode")
            && let Some(mode) = WindowModePref::from_cfg_str(&v.to_string())
        {
            next.window_mode = mode;
        }
        if let Some(v) = dict.get("vsync").and_then(|v| v.try_to::<bool>().ok()) {
            next.vsync = v;
        }
        if let Some(v) = dict.get("max_fps").and_then(|v| v.try_to::<i64>().ok()) {
            next.max_fps = if v <= 0 {
                0
            } else {
                (v as u16).clamp(MIN_CAP_FPS, MAX_CAP_FPS)
            };
        }
        if let Some(v) = dict.get("crosshair_color")
            && let Some(color) = CrosshairColor::from_cfg_str(&v.to_string())
        {
            next.crosshair.color = color;
        }
        if let Some(v) = dict.get("crosshair_length").and_then(|v| v.try_to::<i64>().ok()) {
            next.crosshair.length = v.clamp(
                i64::from(CrosshairConfig::MIN_LENGTH),
                i64::from(CrosshairConfig::MAX_LENGTH),
            ) as u8;
        }
        if let Some(v) = dict
            .get("crosshair_thickness")
            .and_then(|v| v.try_to::<i64>().ok())
        {
            next.crosshair.thickness = v.clamp(
                i64::from(CrosshairConfig::MIN_THICKNESS),
                i64::from(CrosshairConfig::MAX_THICKNESS),
            ) as u8;
        }
        if let Some(v) = dict.get("crosshair_gap").and_then(|v| v.try_to::<i64>().ok()) {
            next.crosshair.gap = v.clamp(
                i64::from(CrosshairConfig::MIN_GAP),
                i64::from(CrosshairConfig::MAX_GAP),
            ) as u8;
        }
        if let Some(v) = dict
            .get("crosshair_center_dot")
            .and_then(|v| v.try_to::<bool>().ok())
        {
            next.crosshair.center_dot = v;
        }
        if let Some(v) = dict.get("last_server_ip") {
            next.last_server_ip = sanitize_server_ip(&v.to_string());
        }
        if let Some(v) = dict
            .get("last_server_port")
            .and_then(|v| v.try_to::<i64>().ok())
            && (1..=65535).contains(&v)
        {
            next.last_server_port = v as u16;
        }
        if let Some(v) = dict
            .get("show_netgraph_on_join")
            .and_then(|v| v.try_to::<bool>().ok())
        {
            next.show_netgraph_on_join = v;
        }
        if let Some(v) = dict
            .get("show_speedometer")
            .and_then(|v| v.try_to::<bool>().ok())
        {
            next.show_speedometer = v;
        }

        self.apply_and_save(next)
    }

    #[func]
    pub fn rebind_action_key(&mut self, action_name: GString, physical_keycode: i64) -> GString {
        let Ok(code) = u32::try_from(physical_keycode) else {
            return GString::from("INVALID");
        };
        self.rebind_action_inner(&action_name.to_string(), InputBinding::Key(code))
    }

    #[func]
    pub fn rebind_action_mouse(&mut self, action_name: GString, button_index: i32) -> GString {
        let Ok(btn) = u8::try_from(button_index) else {
            return GString::from("INVALID");
        };
        self.rebind_action_inner(&action_name.to_string(), InputBinding::MouseButton(btn))
    }

    #[func]
    pub fn reset_to_defaults(&mut self) -> bool {
        self.apply_and_save(UserSettings::default())
    }
}

impl SettingsStore {
    pub fn current(&self) -> &UserSettings {
        &self.settings
    }

    pub fn apply_and_save(&mut self, next: UserSettings) -> bool {
        self.settings = next.sanitized();
        self.apply_engine_settings();
        let saved = self.save_to_disk();
        self.signals().settings_changed().emit();
        saved
    }

    pub fn update_last_connection(&mut self, ip: Option<&str>, port: u16, player_name: &str) {
        let mut next = self.settings.clone();
        if let Some(ip) = ip {
            next.last_server_ip = sanitize_server_ip(ip);
        }
        if port >= 1 {
            next.last_server_port = port;
        }
        let cleaned = clean_player_name(player_name);
        if !cleaned.is_empty() {
            next.player_name = cleaned;
        }
        if next != self.settings {
            self.settings = next.sanitized();
            let _ = self.save_to_disk();
            self.signals().settings_changed().emit();
        }
    }

    fn rebind_action_inner(&mut self, action_name: &str, binding: InputBinding) -> GString {
        let Some(action) = KeybindAction::from_action_name(action_name) else {
            return GString::from("UNKNOWN_ACTION");
        };
        let mut next = self.settings.clone();
        match next.keybinds.rebind(action, binding) {
            RebindOutcome::Bound => {
                self.apply_and_save(next);
                GString::from("BOUND")
            }
            RebindOutcome::SwappedWith(other) => {
                self.apply_and_save(next);
                GString::from(format!("SWAPPED:{}", other.action_name()).as_str())
            }
            RebindOutcome::RejectedReserved => GString::from("RESERVED"),
            RebindOutcome::RejectedInvalid => GString::from("INVALID"),
        }
    }

    fn load_from_disk(&mut self) {
        if !FileAccess::file_exists(&self.config_path) {
            return;
        }
        let Some(file) = FileAccess::open(&self.config_path, ModeFlags::READ) else {
            godot_warn!("[Settings] Could not open '{}' for reading.", self.config_path);
            return;
        };
        let raw = file.get_as_text().to_string();
        let (parsed, warnings) = UserSettings::from_cfg_str(&raw);
        for warning in warnings {
            godot_warn!("{warning}");
        }
        self.settings = parsed;
    }

    fn save_to_disk(&self) -> bool {
        let Some(mut file) = FileAccess::open(&self.config_path, ModeFlags::WRITE) else {
            godot_warn!("[Settings] Could not open '{}' for writing.", self.config_path);
            return false;
        };
        file.store_string(&self.settings.to_cfg_string());
        file.flush();
        true
    }

    fn apply_engine_settings(&self) {
        if self.is_headless {
            return;
        }

        Engine::singleton().set_max_fps(i32::from(self.settings.max_fps));

        let mut ds = DisplayServer::singleton();
        ds.window_set_vsync_mode(if self.settings.vsync {
            VSyncMode::ENABLED
        } else {
            VSyncMode::DISABLED
        });

        if !self.cli_windowed {
            let target_mode = match self.settings.window_mode {
                WindowModePref::Windowed => WindowMode::WINDOWED,
                WindowModePref::Borderless => WindowMode::FULLSCREEN,
                WindowModePref::Fullscreen => WindowMode::EXCLUSIVE_FULLSCREEN,
            };
            if ds.window_get_mode() != target_mode {
                ds.window_set_mode(target_mode);
            }
        }

        let mut input_map = InputMap::singleton();
        for action in KeybindAction::ALL {
            let action_name = StringName::from(action.action_name());
            if !input_map.has_action(&action_name) {
                input_map.add_action(&action_name);
            }
            input_map.action_erase_events(&action_name);
            match self.settings.keybinds.get(action) {
                InputBinding::Key(code) => {
                    let mut ev = InputEventKey::new_gd();
                    ev.set_physical_keycode(Key::from_ord(code as i32));
                    input_map.action_add_event(&action_name, &ev.upcast::<InputEvent>());
                }
                InputBinding::MouseButton(btn) => {
                    let mut ev = InputEventMouseButton::new_gd();
                    ev.set_button_index(MouseButton::from_ord(i32::from(btn)));
                    input_map.action_add_event(&action_name, &ev.upcast::<InputEvent>());
                }
            }
        }
    }
}
