use crate::map::{DEFAULT_MAP_ID, MapSpec, default_map, find_map};
use crate::match_state::{
    MODE_FFA_DEATHMATCH, MODE_TEAM_CONTROL_POINT, MODE_TEAM_DEATHMATCH, MatchConfig,
};

/// Metadata describing a playable or planned game mode surfaced by the Play / Mode Select screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeDescriptor {
    pub mode_id: u8,
    pub name: &'static str,
    pub tagline: &'static str,
    pub default_config: MatchConfig,
    pub playable: bool,
}

pub const REGISTERED_MODES: &[ModeDescriptor] = &[
    ModeDescriptor {
        mode_id: MODE_FFA_DEATHMATCH,
        name: "FFA Deathmatch",
        tagline: "Free-for-all arena combat — first player to the score limit wins.",
        default_config: MatchConfig::DEFAULT,
        playable: true,
    },
    ModeDescriptor {
        mode_id: MODE_TEAM_DEATHMATCH,
        name: "Team Deathmatch",
        tagline: "Alpha vs Bravo team combat — first team to the elimination limit wins.",
        default_config: MatchConfig {
            mode_id: MODE_TEAM_DEATHMATCH,
            score_limit: 20,
            ..MatchConfig::DEFAULT
        },
        playable: true,
    },
    ModeDescriptor {
        mode_id: MODE_TEAM_CONTROL_POINT,
        name: "Team Control Point",
        tagline: "Alpha vs Bravo — capture and hold the central zone to score objective points.",
        default_config: MatchConfig {
            mode_id: MODE_TEAM_CONTROL_POINT,
            score_limit: 60,
            ..MatchConfig::DEFAULT
        },
        playable: true,
    },
];

/// Origin screen to return to when leaving Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsReturn {
    Home,
    Play,
    PauseMenu,
}

/// Top-level UI screen state owned by `UiRouter` (makes invalid overlay combinations unrepresentable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiScreen {
    Home,
    Play,
    Replays,
    Connecting { target: String, status: String },
    InGame,
    PauseMenu,
    DemoPlayback,
    Settings { return_to: SettingsReturn },
}

/// Deterministic screen router coordinating Home, Play, Replays, Connecting, InGame, PauseMenu, DemoPlayback, and Settings.
#[derive(Debug, Clone)]
pub struct UiRouter {
    screen: UiScreen,
    status_banner: String,
    selected_mode_id: u8,
    selected_map_id: &'static str,
}

impl Default for UiRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl UiRouter {
    pub fn new() -> Self {
        Self {
            screen: UiScreen::Home,
            status_banner: String::new(),
            selected_mode_id: MODE_FFA_DEATHMATCH,
            selected_map_id: DEFAULT_MAP_ID,
        }
    }

    pub fn screen(&self) -> &UiScreen {
        &self.screen
    }

    pub fn screen_id(&self) -> &'static str {
        match self.screen {
            UiScreen::Home => "HOME",
            UiScreen::Play => "PLAY",
            UiScreen::Replays => "REPLAYS",
            UiScreen::Connecting { .. } => "CONNECTING",
            UiScreen::InGame => "IN_GAME",
            UiScreen::PauseMenu => "PAUSE_MENU",
            UiScreen::DemoPlayback => "DEMO_PLAYBACK",
            UiScreen::Settings { .. } => "SETTINGS",
        }
    }

    pub fn status_banner(&self) -> &str {
        &self.status_banner
    }

    pub fn set_status_banner(&mut self, msg: impl Into<String>) {
        self.status_banner = msg.into();
    }

    pub fn selected_mode(&self) -> &'static ModeDescriptor {
        REGISTERED_MODES
            .iter()
            .find(|m| m.mode_id == self.selected_mode_id && m.playable)
            .unwrap_or(&REGISTERED_MODES[0])
    }

    pub fn select_mode(&mut self, mode_id: u8) -> bool {
        if REGISTERED_MODES
            .iter()
            .any(|m| m.mode_id == mode_id && m.playable)
        {
            self.selected_mode_id = mode_id;
            true
        } else {
            false
        }
    }

    pub fn selected_map(&self) -> &'static MapSpec {
        find_map(self.selected_map_id).unwrap_or_else(default_map)
    }

    pub fn select_map(&mut self, map_id: &str) -> bool {
        if let Some(spec) = find_map(map_id) {
            self.selected_map_id = spec.id;
            true
        } else {
            false
        }
    }

    pub fn go_home(&mut self) {
        if !self.is_in_session() {
            self.screen = UiScreen::Home;
        }
    }

    pub fn open_play(&mut self) {
        if !self.is_in_session() {
            self.screen = UiScreen::Play;
        }
    }

    pub fn open_replays(&mut self) {
        if !self.is_in_session() && !self.is_in_demo_playback() {
            self.screen = UiScreen::Replays;
        }
    }

    pub fn begin_demo_playback(&mut self) {
        if !self.is_in_session() {
            self.status_banner.clear();
            self.screen = UiScreen::DemoPlayback;
        }
    }

    pub fn exit_demo_playback(&mut self, reason: impl Into<String>) {
        self.status_banner = reason.into();
        self.screen = UiScreen::Replays;
    }

    pub fn is_in_demo_playback(&self) -> bool {
        matches!(self.screen, UiScreen::DemoPlayback)
    }

    pub fn open_settings(&mut self) {
        let return_to = match self.screen {
            UiScreen::Home => SettingsReturn::Home,
            UiScreen::Play => SettingsReturn::Play,
            UiScreen::PauseMenu => SettingsReturn::PauseMenu,
            _ => return,
        };
        self.screen = UiScreen::Settings { return_to };
    }

    pub fn close_settings(&mut self) {
        let UiScreen::Settings { return_to } = self.screen else {
            return;
        };
        self.screen = match return_to {
            SettingsReturn::Home => UiScreen::Home,
            SettingsReturn::Play => UiScreen::Play,
            SettingsReturn::PauseMenu => UiScreen::PauseMenu,
        };
    }

    pub fn begin_connecting(&mut self, target: impl Into<String>, status: impl Into<String>) {
        let status = status.into();
        self.status_banner = status.clone();
        self.screen = UiScreen::Connecting {
            target: target.into(),
            status,
        };
    }

    pub fn update_connecting_status(&mut self, status: impl Into<String>) {
        let status = status.into();
        self.status_banner = status.clone();
        if let UiScreen::Connecting {
            status: ref mut cur,
            ..
        } = self.screen
        {
            *cur = status;
        }
    }

    pub fn cancel_connecting(&mut self) {
        if matches!(self.screen, UiScreen::Connecting { .. }) {
            self.status_banner = "Connection cancelled.".to_string();
            self.screen = UiScreen::Play;
        }
    }

    pub fn on_session_active(&mut self) {
        self.status_banner.clear();
        self.screen = UiScreen::InGame;
    }

    pub fn on_session_ended(&mut self, reason: impl Into<String>) {
        self.status_banner = reason.into();
        self.screen = UiScreen::Play;
    }

    /// Handles `ESC` navigation across all screens; returns `true` when the active screen changed.
    pub fn on_escape_pressed(&mut self) -> bool {
        match self.screen {
            UiScreen::Home => false,
            UiScreen::Play | UiScreen::Replays => {
                self.screen = UiScreen::Home;
                true
            }
            UiScreen::DemoPlayback => {
                self.screen = UiScreen::Replays;
                true
            }
            UiScreen::Connecting { .. } => {
                self.cancel_connecting();
                true
            }
            UiScreen::InGame => {
                self.screen = UiScreen::PauseMenu;
                true
            }
            UiScreen::PauseMenu => {
                self.screen = UiScreen::InGame;
                true
            }
            UiScreen::Settings { .. } => {
                self.close_settings();
                true
            }
        }
    }

    pub fn is_in_session(&self) -> bool {
        matches!(
            self.screen,
            UiScreen::InGame
                | UiScreen::PauseMenu
                | UiScreen::Settings {
                    return_to: SettingsReturn::PauseMenu
                }
        )
    }

    pub fn is_capturing_gameplay_input(&self) -> bool {
        matches!(self.screen, UiScreen::InGame)
    }

    pub fn shows_backdrop_camera(&self) -> bool {
        !self.is_in_session() && !self.is_in_demo_playback()
    }
}
