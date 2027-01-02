use std::fmt::Write as _;

use crate::{DEFAULT_MAP_ID, MapRegistry, MatchConfig, ModeRegistry, PeerGuardConfig};

pub const SERVER_CONFIG_VERSION: u32 = 1;
pub const MIN_SERVER_PLAYERS: u8 = 1;
pub const MAX_SERVER_PLAYERS: u8 = 32;
pub const DEFAULT_SERVER_PORT: u16 = 7777;
pub const DEFAULT_SERVER_MAX_PLAYERS: u8 = 16;
pub const MAX_SERVER_NAME_CHARS: usize = 48;
pub const MAX_PATH_CHARS: usize = 260;

/// Persistent dedicated/listen server configuration (`server.cfg`), merged with CLI overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub server_name: String,
    pub port: u16,
    pub max_players: u8,
    pub map_id: String,
    pub match_config: MatchConfig,
    pub guard_config: PeerGuardConfig,
    pub ops_log_path: Option<String>,
    pub auto_record_demos: bool,
    pub demo_dir: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            server_name: "Trigger Dedicated".to_string(),
            port: DEFAULT_SERVER_PORT,
            max_players: DEFAULT_SERVER_MAX_PLAYERS,
            map_id: DEFAULT_MAP_ID.to_string(),
            match_config: MatchConfig::DEFAULT,
            guard_config: PeerGuardConfig::DEFAULT,
            ops_log_path: None,
            auto_record_demos: false,
            demo_dir: "user://demos".to_string(),
        }
    }
}

impl ServerConfig {
    pub fn sanitized(self) -> Self {
        self.sanitized_with(
            &MapRegistry::builtin_default(),
            &ModeRegistry::builtin_default(),
        )
    }

    pub fn sanitized_with(mut self, maps: &MapRegistry, modes: &ModeRegistry) -> Self {
        self.server_name = clean_server_name(&self.server_name);
        if self.port == 0 {
            self.port = DEFAULT_SERVER_PORT;
        }
        self.max_players = self
            .max_players
            .clamp(MIN_SERVER_PLAYERS, MAX_SERVER_PLAYERS);
        self.map_id = maps.sanitize_id(&self.map_id).to_string();
        if modes.find_by_id(self.match_config.mode_id).is_none() {
            self.match_config.mode_id = modes.default_mode().mode_id;
        }

        self.match_config.score_limit = self.match_config.score_limit.clamp(1, 9999);
        self.match_config.match_duration_sec =
            self.match_config.match_duration_sec.clamp(5, 3600);
        self.match_config.warmup_duration_sec =
            self.match_config.warmup_duration_sec.clamp(1, 300);
        self.match_config.countdown_duration_sec =
            self.match_config.countdown_duration_sec.clamp(1, 15);
        self.match_config.post_match_duration_sec =
            self.match_config.post_match_duration_sec.clamp(1, 60);
        self.match_config.min_players = self
            .match_config
            .min_players
            .clamp(1, self.max_players.min(16));

        self.guard_config.handshake_timeout_ms =
            self.guard_config.handshake_timeout_ms.clamp(1_000, 60_000);
        self.guard_config.max_strikes_before_kick =
            self.guard_config.max_strikes_before_kick.clamp(1, 1_000);
        self.guard_config.strike_window_ms =
            self.guard_config.strike_window_ms.clamp(1_000, 120_000);
        if !self.guard_config.max_packets_per_sec.is_finite()
            || self.guard_config.max_packets_per_sec < 10.0
        {
            self.guard_config.max_packets_per_sec = PeerGuardConfig::DEFAULT.max_packets_per_sec;
        }
        if !self.guard_config.max_ticks_per_sec.is_finite()
            || self.guard_config.max_ticks_per_sec < 64.0
        {
            self.guard_config.max_ticks_per_sec = PeerGuardConfig::DEFAULT.max_ticks_per_sec;
        }

        self.ops_log_path = self.ops_log_path.and_then(|p| clean_optional_path(&p));
        self.demo_dir = clean_optional_path(&self.demo_dir)
            .unwrap_or_else(|| "user://demos".to_string());
        self
    }

    pub fn to_cfg_string(&self) -> String {
        self.to_cfg_string_with(
            &MapRegistry::builtin_default(),
            &ModeRegistry::builtin_default(),
        )
    }

    pub fn to_cfg_string_with(&self, maps: &MapRegistry, modes: &ModeRegistry) -> String {
        let s = self.clone().sanitized_with(maps, modes);
        let mut out = String::with_capacity(512);
        let _ = writeln!(out, "# Trigger Dedicated Server Config v{SERVER_CONFIG_VERSION}");
        let _ = writeln!(out, "[server]");
        let _ = writeln!(out, "version = {SERVER_CONFIG_VERSION}");
        let _ = writeln!(out, "name = {}", quote_cfg(&s.server_name));
        let _ = writeln!(out, "port = {}", s.port);
        let _ = writeln!(out, "max_players = {}", s.max_players);
        let _ = writeln!(out);
        let _ = writeln!(out, "[match]");
        let _ = writeln!(out, "map_id = {}", s.map_id);
        let _ = writeln!(
            out,
            "mode_id = {}",
            modes.slug_for(s.match_config.mode_id)
        );
        let _ = writeln!(out, "score_limit = {}", s.match_config.score_limit);
        let _ = writeln!(
            out,
            "match_duration_sec = {}",
            s.match_config.match_duration_sec
        );
        let _ = writeln!(
            out,
            "warmup_duration_sec = {}",
            s.match_config.warmup_duration_sec
        );
        let _ = writeln!(
            out,
            "countdown_duration_sec = {}",
            s.match_config.countdown_duration_sec
        );
        let _ = writeln!(
            out,
            "post_match_duration_sec = {}",
            s.match_config.post_match_duration_sec
        );
        let _ = writeln!(out, "min_players = {}", s.match_config.min_players);
        let _ = writeln!(out);
        let _ = writeln!(out, "[guard]");
        let _ = writeln!(
            out,
            "handshake_timeout_ms = {}",
            s.guard_config.handshake_timeout_ms
        );
        let _ = writeln!(
            out,
            "max_strikes_before_kick = {}",
            s.guard_config.max_strikes_before_kick
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "[ops]");
        let _ = writeln!(
            out,
            "ops_log_path = {}",
            quote_cfg(s.ops_log_path.as_deref().unwrap_or(""))
        );
        let _ = writeln!(out, "auto_record_demos = {}", s.auto_record_demos);
        let _ = writeln!(out, "demo_dir = {}", quote_cfg(&s.demo_dir));
        out
    }

    pub fn from_cfg_str(raw: &str) -> (Self, Vec<String>) {
        Self::from_cfg_str_with(
            raw,
            &MapRegistry::builtin_default(),
            &ModeRegistry::builtin_default(),
        )
    }

    pub fn from_cfg_str_with(
        raw: &str,
        maps: &MapRegistry,
        modes: &ModeRegistry,
    ) -> (Self, Vec<String>) {
        let mut cfg = Self {
            map_id: maps.default_map().id.clone(),
            match_config: modes.default_mode().default_config,
            ..Self::default()
        };
        let mut warnings = Vec::new();
        let mut section = String::new();

        for (idx, line_raw) in raw.lines().enumerate() {
            let line_no = idx + 1;
            let line = line_raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            let Some((key_raw, val_raw)) = line.split_once('=') else {
                warnings.push(format!("[ServerCfg] Line {line_no}: expected 'key = value'."));
                continue;
            };
            let key = key_raw.trim().to_ascii_lowercase();
            let val = unquote_cfg(val_raw.trim());

            match (section.as_str(), key.as_str()) {
                ("server", "version") => {
                    if let Ok(v) = val.parse::<u32>()
                        && v > SERVER_CONFIG_VERSION
                    {
                        warnings.push(format!(
                            "[ServerCfg] Config version {v} is newer than supported v{SERVER_CONFIG_VERSION}."
                        ));
                    }
                }
                ("server", "name") => {
                    let cleaned = clean_server_name_raw(&val);
                    if cleaned.is_empty() {
                        warnings.push(format!(
                            "[ServerCfg] Line {line_no}: blank server name; keeping default."
                        ));
                    } else {
                        cfg.server_name = cleaned;
                    }
                }
                ("server", "port") => match val.parse::<u16>() {
                    Ok(p) if p >= 1 => cfg.port = p,
                    _ => warnings.push(format!(
                        "[ServerCfg] Line {line_no}: invalid port '{val}'; keeping {}.",
                        cfg.port
                    )),
                },
                ("server", "max_players") => {
                    let mut n = u16::from(cfg.max_players);
                    parse_clamped(
                        line_no,
                        "max_players",
                        &val,
                        u16::from(MIN_SERVER_PLAYERS),
                        u16::from(MAX_SERVER_PLAYERS),
                        &mut n,
                        &mut warnings,
                    );
                    cfg.max_players = n as u8;
                }
                ("match", "map_id") => match maps.find(&val) {
                    Some(spec) => cfg.map_id = spec.id.clone(),
                    None => warnings.push(format!(
                        "[ServerCfg] Line {line_no}: unknown map_id '{val}'; keeping '{}'.",
                        cfg.map_id
                    )),
                },
                ("match", "mode_id") => match modes.parse_mode_id(&val) {
                    Some(mode) => cfg.match_config.mode_id = mode,
                    None => warnings.push(format!(
                        "[ServerCfg] Line {line_no}: invalid mode_id '{val}'; keeping '{}'.",
                        modes.slug_for(cfg.match_config.mode_id)
                    )),
                },
                ("match", "score_limit") => parse_clamped(
                    line_no,
                    "score_limit",
                    &val,
                    1,
                    9999,
                    &mut cfg.match_config.score_limit,
                    &mut warnings,
                ),
                ("match", "match_duration_sec") => parse_clamped(
                    line_no,
                    "match_duration_sec",
                    &val,
                    5,
                    3600,
                    &mut cfg.match_config.match_duration_sec,
                    &mut warnings,
                ),
                ("match", "warmup_duration_sec") => parse_clamped(
                    line_no,
                    "warmup_duration_sec",
                    &val,
                    1,
                    300,
                    &mut cfg.match_config.warmup_duration_sec,
                    &mut warnings,
                ),
                ("match", "countdown_duration_sec") => parse_clamped(
                    line_no,
                    "countdown_duration_sec",
                    &val,
                    1,
                    15,
                    &mut cfg.match_config.countdown_duration_sec,
                    &mut warnings,
                ),
                ("match", "post_match_duration_sec") => parse_clamped(
                    line_no,
                    "post_match_duration_sec",
                    &val,
                    1,
                    60,
                    &mut cfg.match_config.post_match_duration_sec,
                    &mut warnings,
                ),
                ("match", "min_players") => {
                    let mut n = u16::from(cfg.match_config.min_players);
                    parse_clamped(line_no, "min_players", &val, 1, 16, &mut n, &mut warnings);
                    cfg.match_config.min_players = n as u8;
                }
                ("guard", "handshake_timeout_ms") => parse_clamped(
                    line_no,
                    "handshake_timeout_ms",
                    &val,
                    1_000,
                    60_000,
                    &mut cfg.guard_config.handshake_timeout_ms,
                    &mut warnings,
                ),
                ("guard", "max_strikes_before_kick") => parse_clamped(
                    line_no,
                    "max_strikes_before_kick",
                    &val,
                    1,
                    1_000,
                    &mut cfg.guard_config.max_strikes_before_kick,
                    &mut warnings,
                ),
                ("ops", "ops_log_path") => {
                    cfg.ops_log_path = clean_optional_path(&val);
                }
                ("ops", "auto_record_demos") => match parse_bool(&val) {
                    Some(b) => cfg.auto_record_demos = b,
                    None => warnings.push(format!(
                        "[ServerCfg] Line {line_no}: invalid boolean '{val}' for auto_record_demos."
                    )),
                },
                ("ops", "demo_dir") => {
                    if let Some(clean) = clean_optional_path(&val) {
                        cfg.demo_dir = clean;
                    }
                }
                _ => warnings.push(format!(
                    "[ServerCfg] Line {line_no}: unrecognized key '{section}.{key}'."
                )),
            }
        }

        (cfg.sanitized_with(maps, modes), warnings)
    }

    pub fn apply_cli_args<I, S>(&mut self, args: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.apply_cli_args_with(
            args,
            &MapRegistry::builtin_default(),
            &ModeRegistry::builtin_default(),
        )
    }

    pub fn apply_cli_args_with<I, S>(
        &mut self,
        args: I,
        maps: &MapRegistry,
        modes: &ModeRegistry,
    ) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let owned: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
        let mut warnings = self.match_config.apply_cli_args_with(&owned, modes);

        for arg in &owned {
            let Some((flag, val)) = arg.split_once('=') else {
                continue;
            };
            match flag {
                "--port" => match val.parse::<u16>() {
                    Ok(p) if p >= 1 => self.port = p,
                    _ => warnings.push(format!(
                        "[ServerCfg] Invalid {arg}; expected 1..=65535, keeping {}.",
                        self.port
                    )),
                },
                "--max-players" => match val.parse::<u8>() {
                    Ok(n) if (MIN_SERVER_PLAYERS..=MAX_SERVER_PLAYERS).contains(&n) => {
                        self.max_players = n;
                    }
                    _ => warnings.push(format!(
                        "[ServerCfg] Invalid {arg}; expected {MIN_SERVER_PLAYERS}..={MAX_SERVER_PLAYERS}, keeping {}.",
                        self.max_players
                    )),
                },
                "--map" => match maps.find(val) {
                    Some(spec) => self.map_id = spec.id.clone(),
                    None => warnings.push(format!(
                        "[ServerCfg] Invalid {arg}; unknown map, keeping '{}'.",
                        self.map_id
                    )),
                },
                "--server-name" => {
                    let cleaned = clean_server_name_raw(val);
                    if cleaned.is_empty() {
                        warnings.push(format!(
                            "[ServerCfg] Invalid {arg}; name cannot be blank."
                        ));
                    } else {
                        self.server_name = cleaned;
                    }
                }
                "--ops-log" => {
                    self.ops_log_path = clean_optional_path(val);
                }
                "--demo-dir" => {
                    if let Some(clean) = clean_optional_path(val) {
                        self.demo_dir = clean;
                    }
                }
                "--auto-record-demos" => match parse_bool(val) {
                    Some(b) => self.auto_record_demos = b,
                    None => warnings.push(format!(
                        "[ServerCfg] Invalid {arg}; expected true/false."
                    )),
                },
                _ => {}
            }
        }

        *self = self.clone().sanitized_with(maps, modes);
        warnings
    }
}

pub fn parse_server_config_path_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_path_flag(args, "--server-config=")
}

pub fn parse_record_demo_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_path_flag(args, "--record-demo=")
}

pub fn parse_play_demo_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_path_flag(args, "--play-demo=")
}

fn parse_path_flag<I, S>(args: I, prefix: &str) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut found = None;
    for raw in args {
        if let Some(val) = raw.as_ref().strip_prefix(prefix) {
            found = clean_optional_path(val);
        }
    }
    found
}

/// Validated live match-rule mutation issued via admin console `set <key> <value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchRulePatch {
    ScoreLimit(i32),
    MatchDurationSec(u16),
    WarmupDurationSec(u16),
    CountdownDurationSec(u16),
    PostMatchDurationSec(u16),
    MinPlayers(u8),
}

impl MatchRulePatch {
    pub fn apply(self, cfg: &mut MatchConfig) {
        match self {
            Self::ScoreLimit(v) => cfg.score_limit = v,
            Self::MatchDurationSec(v) => cfg.match_duration_sec = v,
            Self::WarmupDurationSec(v) => cfg.warmup_duration_sec = v,
            Self::CountdownDurationSec(v) => cfg.countdown_duration_sec = v,
            Self::PostMatchDurationSec(v) => cfg.post_match_duration_sec = v,
            Self::MinPlayers(v) => cfg.min_players = v,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::ScoreLimit(v) => format!("score_limit={v}"),
            Self::MatchDurationSec(v) => format!("match_sec={v}"),
            Self::WarmupDurationSec(v) => format!("warmup_sec={v}"),
            Self::CountdownDurationSec(v) => format!("countdown_sec={v}"),
            Self::PostMatchDurationSec(v) => format!("postmatch_sec={v}"),
            Self::MinPlayers(v) => format!("min_players={v}"),
        }
    }
}

/// Structured server admin command parsed from stdin or `GameWorld::exec_server_command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminCommand {
    Help,
    Status,
    Kick { peer_id: i64, reason: String },
    Start,
    Restart,
    Map { map_id: String },
    Mode { mode_id: u8 },
    SetRule(MatchRulePatch),
    DemoStart { path: Option<String> },
    DemoStop,
    DemoStatus,
    Quit,
}

impl AdminCommand {
    pub fn parse(line: &str) -> Result<Self, String> {
        Self::parse_with(
            line,
            &MapRegistry::builtin_default(),
            &ModeRegistry::builtin_default(),
        )
    }

    pub fn parse_with(line: &str, maps: &MapRegistry, modes: &ModeRegistry) -> Result<Self, String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Err("Empty command. Type 'help' for available commands.".to_string());
        }
        let mut parts = trimmed.split_whitespace();
        let verb = parts.next().unwrap_or("").to_ascii_lowercase();
        match verb.as_str() {
            "help" | "?" => Ok(Self::Help),
            "status" => Ok(Self::Status),
            "start" | "forcestart" => Ok(Self::Start),
            "restart" => Ok(Self::Restart),
            "quit" | "shutdown" | "exit" => Ok(Self::Quit),
            "map" => {
                let valid_pipe = maps
                    .maps()
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join("|");
                let Some(raw_id) = parts.next() else {
                    return Err(format!("Usage: map <{valid_pipe}>"));
                };
                match maps.find(raw_id) {
                    Some(spec) => Ok(Self::Map {
                        map_id: spec.id.clone(),
                    }),
                    None => {
                        let valid_csv = maps
                            .maps()
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        Err(format!("Unknown map '{raw_id}'. Valid maps: {valid_csv}."))
                    }
                }
            }
            "mode" => {
                let valid_pipe = modes
                    .modes()
                    .iter()
                    .map(|m| m.slug.as_str())
                    .collect::<Vec<_>>()
                    .join("|");
                let Some(raw_mode) = parts.next() else {
                    return Err(format!("Usage: mode <{valid_pipe}>"));
                };
                match modes.parse_mode_id(raw_mode) {
                    Some(mode_id) => Ok(Self::Mode { mode_id }),
                    None => {
                        let valid_csv = modes
                            .modes()
                            .iter()
                            .map(|m| format!("{} ({})", m.slug, m.mode_id))
                            .collect::<Vec<_>>()
                            .join(", ");
                        Err(format!(
                            "Unknown mode '{raw_mode}'. Valid modes: {valid_csv}."
                        ))
                    }
                }
            }
            "kick" => {
                let Some(peer_raw) = parts.next() else {
                    return Err("Usage: kick <peer_id> [reason]".to_string());
                };
                let Ok(peer_id) = peer_raw.parse::<i64>() else {
                    return Err(format!("Invalid peer_id '{peer_raw}'; expected integer."));
                };
                if peer_id <= 1 {
                    return Err("Cannot kick server/host peer_id <= 1.".to_string());
                }
                let rest: Vec<&str> = parts.collect();
                let reason = if rest.is_empty() {
                    "Kicked by server admin.".to_string()
                } else {
                    rest.join(" ")
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(120)
                        .collect()
                };
                Ok(Self::Kick { peer_id, reason })
            }
            "set" => {
                let Some(key) = parts.next() else {
                    return Err(
                        "Usage: set <score_limit|match_sec|warmup_sec|countdown_sec|postmatch_sec|min_players> <value>"
                            .to_string(),
                    );
                };
                let Some(val) = parts.next() else {
                    return Err(format!("Missing value for rule '{key}'."));
                };
                let patch = match key.to_ascii_lowercase().as_str() {
                    "score_limit" => MatchRulePatch::ScoreLimit(parse_in_range(
                        val,
                        1..=9999,
                        "score_limit",
                    )?),
                    "match_sec" | "match_duration_sec" => MatchRulePatch::MatchDurationSec(
                        parse_in_range(val, 5..=3600, "match_sec")?,
                    ),
                    "warmup_sec" | "warmup_duration_sec" => MatchRulePatch::WarmupDurationSec(
                        parse_in_range(val, 1..=300, "warmup_sec")?,
                    ),
                    "countdown_sec" | "countdown_duration_sec" => {
                        MatchRulePatch::CountdownDurationSec(parse_in_range(
                            val,
                            1..=15,
                            "countdown_sec",
                        )?)
                    }
                    "postmatch_sec" | "post_match_duration_sec" => {
                        MatchRulePatch::PostMatchDurationSec(parse_in_range(
                            val,
                            1..=60,
                            "postmatch_sec",
                        )?)
                    }
                    "min_players" => MatchRulePatch::MinPlayers(parse_in_range(
                        val,
                        1..=16,
                        "min_players",
                    )?),
                    _ => {
                        return Err(format!(
                            "Unknown rule '{key}'. Valid keys: score_limit, match_sec, warmup_sec, countdown_sec, postmatch_sec, min_players."
                        ));
                    }
                };
                Ok(Self::SetRule(patch))
            }
            "demo" => {
                let Some(sub) = parts.next() else {
                    return Err("Usage: demo <start [path]|stop|status>".to_string());
                };
                match sub.to_ascii_lowercase().as_str() {
                    "start" => {
                        let rest: Vec<&str> = parts.collect();
                        let path = if rest.is_empty() {
                            None
                        } else {
                            clean_optional_path(&rest.join(" "))
                        };
                        Ok(Self::DemoStart { path })
                    }
                    "stop" => Ok(Self::DemoStop),
                    "status" => Ok(Self::DemoStatus),
                    _ => Err(format!(
                        "Unknown demo subcommand '{sub}'. Usage: demo <start [path]|stop|status>"
                    )),
                }
            }
            _ => Err(format!(
                "Unknown command '{verb}'. Type 'help' for available commands."
            )),
        }
    }

    pub fn help_text() -> &'static str {
        "Commands: help | status | kick <peer_id> [reason] | start | restart | map <id> | mode <ffa|tdm|control> | set <rule> <val> | demo <start [path]|stop|status> | quit"
    }
}

/// Structured operational event serialized as single-line JSON (JSONL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsLogEvent {
    ServerStarted {
        server_name: String,
        port: u16,
        max_players: u8,
        dedicated: bool,
    },
    MapChanged {
        map_id: String,
        mode_id: u8,
    },
    PeerJoined {
        peer_id: i64,
        name: String,
    },
    PeerRejected {
        peer_id: i64,
        reason: String,
    },
    PeerKicked {
        peer_id: i64,
        reason: String,
    },
    PeerLeft {
        peer_id: i64,
        name: String,
    },
    MatchPhaseChanged {
        phase: String,
        outcome: String,
    },
    Elimination {
        killer_id: i64,
        killer_name: String,
        victim_id: i64,
        victim_name: String,
        headshot: bool,
    },
    AdminCommand {
        command: String,
        result: String,
    },
    DemoStarted {
        path: String,
    },
    DemoStopped {
        path: String,
        frames: usize,
        bytes: usize,
    },
    ServerShutdown {
        reason: String,
    },
}

impl OpsLogEvent {
    pub fn to_jsonl(&self, uptime_ms: u64, tick: u32) -> String {
        let mut out = String::with_capacity(160);
        let _ = write!(out, "{{\"uptime_ms\":{uptime_ms},\"tick\":{tick},\"event\":");
        match self {
            Self::ServerStarted {
                server_name,
                port,
                max_players,
                dedicated,
            } => {
                out.push_str("\"server_started\",\"server_name\":");
                write_json_str(&mut out, server_name);
                let _ = write!(
                    out,
                    ",\"port\":{port},\"max_players\":{max_players},\"dedicated\":{dedicated}}}"
                );
            }
            Self::MapChanged { map_id, mode_id } => {
                out.push_str("\"map_changed\",\"map_id\":");
                write_json_str(&mut out, map_id);
                let _ = write!(out, ",\"mode_id\":{mode_id}}}");
            }
            Self::PeerJoined { peer_id, name } => {
                let _ = write!(out, "\"peer_joined\",\"peer_id\":{peer_id},\"name\":");
                write_json_str(&mut out, name);
                out.push('}');
            }
            Self::PeerRejected { peer_id, reason } => {
                let _ = write!(out, "\"peer_rejected\",\"peer_id\":{peer_id},\"reason\":");
                write_json_str(&mut out, reason);
                out.push('}');
            }
            Self::PeerKicked { peer_id, reason } => {
                let _ = write!(out, "\"peer_kicked\",\"peer_id\":{peer_id},\"reason\":");
                write_json_str(&mut out, reason);
                out.push('}');
            }
            Self::PeerLeft { peer_id, name } => {
                let _ = write!(out, "\"peer_left\",\"peer_id\":{peer_id},\"name\":");
                write_json_str(&mut out, name);
                out.push('}');
            }
            Self::MatchPhaseChanged { phase, outcome } => {
                out.push_str("\"match_phase_changed\",\"phase\":");
                write_json_str(&mut out, phase);
                out.push_str(",\"outcome\":");
                write_json_str(&mut out, outcome);
                out.push('}');
            }
            Self::Elimination {
                killer_id,
                killer_name,
                victim_id,
                victim_name,
                headshot,
            } => {
                let _ = write!(
                    out,
                    "\"elimination\",\"killer_id\":{killer_id},\"killer_name\":"
                );
                write_json_str(&mut out, killer_name);
                let _ = write!(out, ",\"victim_id\":{victim_id},\"victim_name\":");
                write_json_str(&mut out, victim_name);
                let _ = write!(out, ",\"headshot\":{headshot}}}");
            }
            Self::AdminCommand { command, result } => {
                out.push_str("\"admin_command\",\"command\":");
                write_json_str(&mut out, command);
                out.push_str(",\"result\":");
                write_json_str(&mut out, result);
                out.push('}');
            }
            Self::DemoStarted { path } => {
                out.push_str("\"demo_started\",\"path\":");
                write_json_str(&mut out, path);
                out.push('}');
            }
            Self::DemoStopped {
                path,
                frames,
                bytes,
            } => {
                out.push_str("\"demo_stopped\",\"path\":");
                write_json_str(&mut out, path);
                let _ = write!(out, ",\"frames\":{frames},\"bytes\":{bytes}}}");
            }
            Self::ServerShutdown { reason } => {
                out.push_str("\"server_shutdown\",\"reason\":");
                write_json_str(&mut out, reason);
                out.push('}');
            }
        }
        out
    }
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn sanitize_trimmed(raw: &str, max_chars: usize) -> String {
    raw.trim_matches(|c: char| c.is_control() || c.is_whitespace())
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

fn clean_server_name_raw(raw: &str) -> String {
    sanitize_trimmed(raw, MAX_SERVER_NAME_CHARS)
}

fn clean_server_name(raw: &str) -> String {
    let cleaned = clean_server_name_raw(raw);
    if cleaned.is_empty() {
        "Trigger Dedicated".to_string()
    } else {
        cleaned
    }
}

fn clean_optional_path(raw: &str) -> Option<String> {
    let cleaned = sanitize_trimmed(raw, MAX_PATH_CHARS);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn quote_cfg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out.push('"');
    out
}

fn unquote_cfg(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let mut out = String::with_capacity(raw.len() - 2);
        let mut chars = raw[1..raw.len() - 1].chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        raw.to_string()
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_clamped<T>(
    line_no: usize,
    key: &str,
    val: &str,
    min: T,
    max: T,
    slot: &mut T,
    warnings: &mut Vec<String>,
) where
    T: std::str::FromStr + Ord + Copy + std::fmt::Display,
{
    match val.parse::<T>() {
        Ok(n) => {
            let clamped = n.clamp(min, max);
            if clamped != n {
                warnings.push(format!(
                    "[ServerCfg] Line {line_no}: {key} '{val}' clamped to {clamped}."
                ));
            }
            *slot = clamped;
        }
        Err(_) => warnings.push(format!("[ServerCfg] Line {line_no}: invalid {key} '{val}'.")),
    }
}

fn parse_in_range<T>(
    val: &str,
    range: std::ops::RangeInclusive<T>,
    name: &str,
) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display,
{
    val.parse::<T>()
        .ok()
        .filter(|v| range.contains(v))
        .ok_or_else(|| format!("{name} must be in {}..={}.", range.start(), range.end()))
}
