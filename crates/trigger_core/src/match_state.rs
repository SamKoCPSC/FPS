use std::collections::{BTreeMap, HashMap};

use crate::map::ControlPointState;
use crate::weapon::{fnv1a_64, write_canon_f32, write_len_str};

pub type TeamId = u8;
pub const TEAM_FFA: TeamId = 0;
pub const TEAM_ALPHA: TeamId = 1;
pub const TEAM_BRAVO: TeamId = 2;
pub const MAX_TEAMS: usize = 2;
pub const MODE_FFA_DEATHMATCH: u8 = 0;
pub const MODE_TEAM_DEATHMATCH: u8 = 1;
pub const MODE_TEAM_CONTROL_POINT: u8 = 2;

pub const fn team_name(team_id: TeamId) -> &'static str {
    match team_id {
        TEAM_ALPHA => "ALPHA",
        TEAM_BRAVO => "BRAVO",
        _ => "FFA",
    }
}

pub const fn team_score_index(team_id: TeamId) -> Option<usize> {
    match team_id {
        TEAM_ALPHA => Some(0),
        TEAM_BRAVO => Some(1),
        _ => None,
    }
}

pub fn parse_mode_id(raw: &str) -> Option<u8> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "0" | "ffa" | "dm" | "deathmatch" => Some(MODE_FFA_DEATHMATCH),
        "1" | "tdm" | "team" | "team_deathmatch" => Some(MODE_TEAM_DEATHMATCH),
        "2" | "control" | "cp" | "koth" | "control_point" | "team_control_point" => {
            Some(MODE_TEAM_CONTROL_POINT)
        }
        _ => None,
    }
}

pub const fn mode_slug(mode_id: u8) -> &'static str {
    match mode_id {
        MODE_FFA_DEATHMATCH => "ffa",
        MODE_TEAM_DEATHMATCH => "tdm",
        MODE_TEAM_CONTROL_POINT => "control",
        _ => "ffa",
    }
}

pub const fn is_team_mode_id(mode_id: u8) -> bool {
    matches!(mode_id, MODE_TEAM_DEATHMATCH | MODE_TEAM_CONTROL_POINT)
}

/// Server-authoritative match lifecycle phase.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MatchPhase {
    #[default]
    Warmup = 0,
    Countdown = 1,
    Live = 2,
    PostMatch = 3,
}

impl MatchPhase {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Warmup),
            1 => Some(Self::Countdown),
            2 => Some(Self::Live),
            3 => Some(Self::PostMatch),
            _ => None,
        }
    }

    #[inline]
    pub const fn allows_movement(self) -> bool {
        matches!(self, Self::Warmup | Self::Live)
    }

    #[inline]
    pub const fn allows_combat(self) -> bool {
        matches!(self, Self::Warmup | Self::Live)
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Warmup => "WARMUP",
            Self::Countdown => "COUNTDOWN",
            Self::Live => "LIVE",
            Self::PostMatch => "POST-MATCH",
        }
    }
}

/// Whether a connected peer participates as a spawned combatant or observes as a spectator.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerRole {
    #[default]
    Active = 0,
    Spectator = 1,
}

impl PeerRole {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Active),
            1 => Some(Self::Spectator),
            _ => None,
        }
    }
}

/// Mode-agnostic match outcome supporting individual (FFA), team-based, and draw endings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MatchOutcome {
    #[default]
    None,
    PlayerWin { peer_id: i64 },
    TeamWin { team_id: TeamId },
    Draw,
}

/// Mode-neutral match rule configuration (parseable from dedicated server CLI flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchConfig {
    pub mode_id: u8,
    pub score_limit: i32,
    pub match_duration_sec: u16,
    pub warmup_duration_sec: u16,
    pub countdown_duration_sec: u16,
    pub post_match_duration_sec: u16,
    pub min_players: u8,
}

impl MatchConfig {
    pub const DEFAULT: Self = Self {
        mode_id: MODE_FFA_DEATHMATCH,
        score_limit: 10,
        match_duration_sec: 300,
        warmup_duration_sec: 15,
        countdown_duration_sec: 3,
        post_match_duration_sec: 8,
        min_players: 2,
    };

    pub fn from_cli_args<I, S>(args: I) -> (Self, Vec<String>)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut cfg = Self::DEFAULT;
        let warnings = cfg.apply_cli_args(args);
        (cfg, warnings)
    }

    pub fn apply_cli_args<I, S>(&mut self, args: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.apply_cli_args_with(args, &ModeRegistry::builtin_default())
    }

    pub fn apply_cli_args_with<I, S>(&mut self, args: I, modes: &ModeRegistry) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        fn parse_bounded<T>(
            arg: &str,
            val: &str,
            range: std::ops::RangeInclusive<T>,
            slot: &mut T,
            warnings: &mut Vec<String>,
        ) where
            T: std::str::FromStr + PartialOrd + std::fmt::Display,
        {
            match val.parse::<T>() {
                Ok(v) if range.contains(&v) => *slot = v,
                _ => warnings.push(format!(
                    "[Match] Invalid {arg}; expected {}..={}, keeping {}.",
                    range.start(),
                    range.end(),
                    *slot
                )),
            }
        }

        let mut warnings = Vec::new();
        for raw in args {
            let arg = raw.as_ref();
            let Some((flag, val)) = arg.split_once('=') else {
                continue;
            };
            match flag {
                "--mode" => match modes.parse_mode_id(val) {
                    Some(m) => self.mode_id = m,
                    None => {
                        let valid = modes
                            .modes()
                            .iter()
                            .map(|m| m.slug.as_str())
                            .collect::<Vec<_>>()
                            .join("|");
                        warnings.push(format!(
                            "[Match] Invalid {arg}; expected {valid}, keeping {}.",
                            modes.slug_for(self.mode_id)
                        ));
                    }
                },
                "--score-limit" => {
                    parse_bounded(arg, val, 1..=9999, &mut self.score_limit, &mut warnings);
                }
                "--match-sec" => {
                    parse_bounded(
                        arg,
                        val,
                        5..=3600,
                        &mut self.match_duration_sec,
                        &mut warnings,
                    );
                }
                "--warmup-sec" => {
                    parse_bounded(
                        arg,
                        val,
                        1..=300,
                        &mut self.warmup_duration_sec,
                        &mut warnings,
                    );
                }
                "--countdown-sec" => {
                    parse_bounded(
                        arg,
                        val,
                        1..=15,
                        &mut self.countdown_duration_sec,
                        &mut warnings,
                    );
                }
                "--postmatch-sec" => {
                    parse_bounded(
                        arg,
                        val,
                        1..=60,
                        &mut self.post_match_duration_sec,
                        &mut warnings,
                    );
                }
                "--min-players" => {
                    parse_bounded(arg, val, 1..=16, &mut self.min_players, &mut warnings);
                }
                _ => {}
            }
        }
        warnings
    }
}

impl Default for MatchConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Compact per-peer scoreboard row replicated over `ServerMessage::Scoreboard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreboardEntry {
    pub peer_id: i64,
    pub role: PeerRole,
    pub team_id: TeamId,
    pub is_ready: bool,
    pub is_alive: bool,
    pub score: i32,
    pub kills: u16,
    pub deaths: u16,
    pub ping_ms: u16,
}

impl ScoreboardEntry {
    pub const WIRE_SIZE: usize = 21;
}

/// Replicated match-level state snapshot sent over `ServerMessage::MatchState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MatchStateSnapshot {
    pub mode_id: u8,
    pub phase: MatchPhase,
    pub phase_ticks_remaining: u32,
    pub score_limit: i32,
    pub min_players: u8,
    pub outcome: MatchOutcome,
    pub team_scores: [i32; MAX_TEAMS],
    pub round_number: u16,
    pub objective_owner: TeamId,
    pub objective_capturing: TeamId,
    pub objective_progress: u8,
    pub objective_contested: bool,
}

/// Mode-agnostic gameplay events processed by `GameModeRules`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchEvent {
    Elimination {
        killer_id: i64,
        victim_id: i64,
        is_headshot: bool,
    },
    ObjectiveScored {
        peer_id: i64,
        team_id: TeamId,
        points: i32,
    },
    Tick,
}

/// Lifecycle transitions emitted by `MatchController` so the world layer can respawn/reset cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchTransition {
    None,
    EnteredCountdown,
    EnteredLive,
    EnteredPostMatch { outcome: MatchOutcome },
    ReturnedToWarmup,
}

/// Pluggable game-mode scoring and win-condition ruleset decoupled from `MatchController`.
pub trait GameModeRules {
    fn mode_id(&self) -> u8;
    fn mode_name(&self) -> &'static str;

    fn is_team_mode(&self) -> bool {
        false
    }

    fn friendly_fire(&self) -> bool {
        true
    }

    fn uses_control_point(&self) -> bool {
        false
    }

    fn control_point_capture_sec(&self) -> f32 {
        ControlPointState::CAPTURE_DURATION_SEC
    }

    fn on_event(
        &self,
        event: MatchEvent,
        peers: &mut BTreeMap<i64, ScoreboardEntry>,
        team_scores: &mut [i32; MAX_TEAMS],
        config: &MatchConfig,
    );

    fn evaluate_winner(
        &self,
        peers: &BTreeMap<i64, ScoreboardEntry>,
        team_scores: &[i32; MAX_TEAMS],
        config: &MatchConfig,
        time_expired: bool,
    ) -> MatchOutcome;
}

/// Baseline Free-For-All Deathmatch ruleset (+1 score per elimination, first to `score_limit`).
#[derive(Debug, Clone, Copy, Default)]
pub struct FfaDeathmatchRules;

impl GameModeRules for FfaDeathmatchRules {
    fn mode_id(&self) -> u8 {
        MODE_FFA_DEATHMATCH
    }

    fn mode_name(&self) -> &'static str {
        "FFA Deathmatch"
    }

    fn on_event(
        &self,
        event: MatchEvent,
        peers: &mut BTreeMap<i64, ScoreboardEntry>,
        _team_scores: &mut [i32; MAX_TEAMS],
        _config: &MatchConfig,
    ) {
        match event {
            MatchEvent::Elimination {
                killer_id,
                victim_id,
                ..
            } => {
                if let Some(victim) = peers.get_mut(&victim_id) {
                    victim.deaths = victim.deaths.saturating_add(1);
                }
                if killer_id != victim_id
                    && let Some(killer) = peers.get_mut(&killer_id)
                {
                    killer.kills = killer.kills.saturating_add(1);
                    killer.score = killer.score.saturating_add(1);
                }
            }
            MatchEvent::ObjectiveScored {
                peer_id, points, ..
            } => {
                if let Some(peer) = peers.get_mut(&peer_id) {
                    peer.score = peer.score.saturating_add(points);
                }
            }
            MatchEvent::Tick => {}
        }
    }

    fn evaluate_winner(
        &self,
        peers: &BTreeMap<i64, ScoreboardEntry>,
        _team_scores: &[i32; MAX_TEAMS],
        config: &MatchConfig,
        time_expired: bool,
    ) -> MatchOutcome {
        let mut active: Vec<ScoreboardEntry> = peers
            .values()
            .filter(|e| e.role == PeerRole::Active)
            .copied()
            .collect();
        if active.is_empty() {
            return if time_expired {
                MatchOutcome::Draw
            } else {
                MatchOutcome::None
            };
        }

        sort_scoreboard_entries(&mut active);

        let top = active[0];
        if !time_expired {
            return if top.score >= config.score_limit {
                MatchOutcome::PlayerWin {
                    peer_id: top.peer_id,
                }
            } else {
                MatchOutcome::None
            };
        }

        if active.len() >= 2 {
            let second = active[1];
            if top.score == second.score
                && top.kills == second.kills
                && top.deaths == second.deaths
            {
                return MatchOutcome::Draw;
            }
        }
        MatchOutcome::PlayerWin {
            peer_id: top.peer_id,
        }
    }
}

/// Helper shared by team-scored modes (`TeamDeathmatchRules`, `TeamControlPointRules`).
fn evaluate_team_winner(
    team_scores: &[i32; MAX_TEAMS],
    config: &MatchConfig,
    time_expired: bool,
) -> MatchOutcome {
    let alpha = team_scores[0];
    let bravo = team_scores[1];
    if !time_expired {
        if alpha >= config.score_limit && alpha > bravo {
            return MatchOutcome::TeamWin {
                team_id: TEAM_ALPHA,
            };
        }
        if bravo >= config.score_limit && bravo > alpha {
            return MatchOutcome::TeamWin {
                team_id: TEAM_BRAVO,
            };
        }
        return MatchOutcome::None;
    }

    if alpha > bravo {
        MatchOutcome::TeamWin {
            team_id: TEAM_ALPHA,
        }
    } else if bravo > alpha {
        MatchOutcome::TeamWin {
            team_id: TEAM_BRAVO,
        }
    } else {
        MatchOutcome::Draw
    }
}

/// Team Deathmatch ruleset (Alpha vs Bravo, +1 team point per opposing elimination, no friendly fire).
#[derive(Debug, Clone, Copy, Default)]
pub struct TeamDeathmatchRules;

impl GameModeRules for TeamDeathmatchRules {
    fn mode_id(&self) -> u8 {
        MODE_TEAM_DEATHMATCH
    }

    fn mode_name(&self) -> &'static str {
        "Team Deathmatch"
    }

    fn is_team_mode(&self) -> bool {
        true
    }

    fn friendly_fire(&self) -> bool {
        false
    }

    fn on_event(
        &self,
        event: MatchEvent,
        peers: &mut BTreeMap<i64, ScoreboardEntry>,
        team_scores: &mut [i32; MAX_TEAMS],
        _config: &MatchConfig,
    ) {
        match event {
            MatchEvent::Elimination {
                killer_id,
                victim_id,
                ..
            } => {
                let killer_team = peers.get(&killer_id).map(|p| p.team_id);
                let victim_team = peers.get(&victim_id).map(|p| p.team_id);
                if let Some(victim) = peers.get_mut(&victim_id) {
                    victim.deaths = victim.deaths.saturating_add(1);
                }
                if killer_id != victim_id
                    && let (Some(kt), Some(vt)) = (killer_team, victim_team)
                    && kt != vt
                    && let Some(idx) = team_score_index(kt)
                {
                    if let Some(killer) = peers.get_mut(&killer_id) {
                        killer.kills = killer.kills.saturating_add(1);
                        killer.score = killer.score.saturating_add(1);
                    }
                    team_scores[idx] = team_scores[idx].saturating_add(1);
                }
            }
            MatchEvent::ObjectiveScored {
                peer_id,
                team_id,
                points,
            } => {
                if let Some(peer) = peers.get_mut(&peer_id) {
                    peer.score = peer.score.saturating_add(points);
                }
                if let Some(idx) = team_score_index(team_id) {
                    team_scores[idx] = team_scores[idx].saturating_add(points);
                }
            }
            MatchEvent::Tick => {}
        }
    }

    fn evaluate_winner(
        &self,
        _peers: &BTreeMap<i64, ScoreboardEntry>,
        team_scores: &[i32; MAX_TEAMS],
        config: &MatchConfig,
        time_expired: bool,
    ) -> MatchOutcome {
        evaluate_team_winner(team_scores, config, time_expired)
    }
}

/// Team Control Point (King of the Hill) ruleset: capture & hold the control zone for team points.
#[derive(Debug, Clone, Copy, Default)]
pub struct TeamControlPointRules;

impl GameModeRules for TeamControlPointRules {
    fn mode_id(&self) -> u8 {
        MODE_TEAM_CONTROL_POINT
    }

    fn mode_name(&self) -> &'static str {
        "Team Control Point"
    }

    fn is_team_mode(&self) -> bool {
        true
    }

    fn friendly_fire(&self) -> bool {
        false
    }

    fn uses_control_point(&self) -> bool {
        true
    }

    fn on_event(
        &self,
        event: MatchEvent,
        peers: &mut BTreeMap<i64, ScoreboardEntry>,
        team_scores: &mut [i32; MAX_TEAMS],
        _config: &MatchConfig,
    ) {
        match event {
            MatchEvent::Elimination {
                killer_id,
                victim_id,
                ..
            } => {
                let killer_team = peers.get(&killer_id).map(|p| p.team_id);
                let victim_team = peers.get(&victim_id).map(|p| p.team_id);
                if let Some(victim) = peers.get_mut(&victim_id) {
                    victim.deaths = victim.deaths.saturating_add(1);
                }
                if killer_id != victim_id
                    && let (Some(kt), Some(vt)) = (killer_team, victim_team)
                    && kt != vt
                    && let Some(killer) = peers.get_mut(&killer_id)
                {
                    killer.kills = killer.kills.saturating_add(1);
                }
            }
            MatchEvent::ObjectiveScored {
                peer_id,
                team_id,
                points,
            } => {
                if peer_id != 0
                    && let Some(peer) = peers.get_mut(&peer_id)
                {
                    peer.score = peer.score.saturating_add(points);
                }
                if let Some(idx) = team_score_index(team_id) {
                    team_scores[idx] = team_scores[idx].saturating_add(points);
                }
            }
            MatchEvent::Tick => {}
        }
    }

    fn evaluate_winner(
        &self,
        _peers: &BTreeMap<i64, ScoreboardEntry>,
        team_scores: &[i32; MAX_TEAMS],
        config: &MatchConfig,
        time_expired: bool,
    ) -> MatchOutcome {
        evaluate_team_winner(team_scores, config, time_expired)
    }
}

pub const MAX_MODES_PER_REGISTRY: usize = 255;

/// Core simulation ruleset engine backing a TOML-defined [`ModeSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum RulesetKind {
    #[default]
    Ffa = 0,
    Tdm = 1,
    ControlPoint = 2,
}

impl RulesetKind {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn is_team_mode(self) -> bool {
        matches!(self, Self::Tdm | Self::ControlPoint)
    }

    #[inline]
    pub const fn uses_control_point(self) -> bool {
        matches!(self, Self::ControlPoint)
    }
}

/// Declarative specification of a playable or planned game mode inside [`ModeRegistry`].
#[derive(Debug, Clone, PartialEq)]
pub struct ModeSpec {
    pub mode_id: u8,
    pub slug: String,
    pub name: String,
    pub tagline: String,
    pub aliases: Vec<String>,
    pub ruleset: RulesetKind,
    pub playable: bool,
    pub friendly_fire: bool,
    pub kill_points: i32,
    pub headshot_bonus_points: i32,
    pub control_point_capture_sec: f32,
    pub default_config: MatchConfig,
}

impl ModeSpec {
    pub fn ffa() -> Self {
        Self {
            mode_id: MODE_FFA_DEATHMATCH,
            slug: "ffa".to_string(),
            name: "FFA Deathmatch".to_string(),
            tagline: "Free-for-all arena combat — first player to the score limit wins."
                .to_string(),
            aliases: vec!["dm".to_string(), "deathmatch".to_string()],
            ruleset: RulesetKind::Ffa,
            playable: true,
            friendly_fire: true,
            kill_points: 1,
            headshot_bonus_points: 0,
            control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            default_config: MatchConfig::DEFAULT,
        }
    }

    pub fn tdm() -> Self {
        Self {
            mode_id: MODE_TEAM_DEATHMATCH,
            slug: "tdm".to_string(),
            name: "Team Deathmatch".to_string(),
            tagline: "Alpha vs Bravo team combat — first team to the elimination limit wins."
                .to_string(),
            aliases: vec!["team".to_string(), "team_deathmatch".to_string()],
            ruleset: RulesetKind::Tdm,
            playable: true,
            friendly_fire: false,
            kill_points: 1,
            headshot_bonus_points: 0,
            control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            default_config: MatchConfig {
                mode_id: MODE_TEAM_DEATHMATCH,
                score_limit: 20,
                ..MatchConfig::DEFAULT
            },
        }
    }

    pub fn control() -> Self {
        Self {
            mode_id: MODE_TEAM_CONTROL_POINT,
            slug: "control".to_string(),
            name: "Team Control Point".to_string(),
            tagline: "Alpha vs Bravo — capture and hold the central zone to score objective points."
                .to_string(),
            aliases: vec![
                "cp".to_string(),
                "koth".to_string(),
                "control_point".to_string(),
                "team_control_point".to_string(),
            ],
            ruleset: RulesetKind::ControlPoint,
            playable: true,
            friendly_fire: false,
            kill_points: 0,
            headshot_bonus_points: 0,
            control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            default_config: MatchConfig {
                mode_id: MODE_TEAM_CONTROL_POINT,
                score_limit: 60,
                ..MatchConfig::DEFAULT
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeRegistryError {
    EmptyRegistry,
    TooManyModes { max: usize, actual: usize },
    InvalidSlug(String),
    DuplicateSlug(String),
    DuplicateAlias(String),
    UnknownDefaultMode(String),
    UnknownOrderedMode(String),
    InvalidSpec { slug: String, reason: &'static str },
}

impl std::fmt::Display for ModeRegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyRegistry => write!(f, "mode registry must contain at least one mode"),
            Self::TooManyModes { max, actual } => {
                write!(f, "mode registry has {actual} entries (maximum is {max})")
            }
            Self::InvalidSlug(s) => write!(f, "invalid mode slug `{s}`"),
            Self::DuplicateSlug(s) => write!(f, "duplicate mode slug `{s}`"),
            Self::DuplicateAlias(a) => write!(f, "duplicate mode alias `{a}`"),
            Self::UnknownDefaultMode(s) => write!(f, "default_mode `{s}` is not registered"),
            Self::UnknownOrderedMode(s) => write!(f, "mode_order entry `{s}` is not registered"),
            Self::InvalidSpec { slug, reason } => write!(f, "invalid mode spec `{slug}`: {reason}"),
        }
    }
}

impl std::error::Error for ModeRegistryError {}

#[derive(Debug, Clone, PartialEq)]
pub struct ModeRegistry {
    modes: Vec<ModeSpec>,
    token_to_id: HashMap<String, u8>,
    default_mode_id: u8,
    content_hash: u64,
}

fn is_valid_mode_slug(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 32
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !raw.bytes().all(|b| b.is_ascii_digit())
}

impl ModeRegistry {
    pub fn new(
        modes: Vec<ModeSpec>,
        default_slug: &str,
        mode_order: &[String],
    ) -> Result<Self, ModeRegistryError> {
        if modes.is_empty() {
            return Err(ModeRegistryError::EmptyRegistry);
        }
        if modes.len() > MAX_MODES_PER_REGISTRY {
            return Err(ModeRegistryError::TooManyModes {
                max: MAX_MODES_PER_REGISTRY,
                actual: modes.len(),
            });
        }

        let mut by_slug: HashMap<String, ModeSpec> = HashMap::with_capacity(modes.len());
        for spec in modes {
            if !is_valid_mode_slug(&spec.slug) {
                return Err(ModeRegistryError::InvalidSlug(spec.slug));
            }
            if spec.name.trim().is_empty() {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "name must not be empty",
                });
            }
            if spec.kill_points < 0 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "kill_points must be >= 0",
                });
            }
            if spec.headshot_bonus_points < 0 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "headshot_bonus_points must be >= 0",
                });
            }
            if !spec.control_point_capture_sec.is_finite() || spec.control_point_capture_sec < 0.1 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "control_point_capture_sec must be finite and >= 0.1",
                });
            }
            let cfg = spec.default_config;
            if cfg.score_limit < 1 || cfg.score_limit > 9999 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.score_limit must be in 1..=9999",
                });
            }
            if cfg.match_duration_sec < 5 || cfg.match_duration_sec > 3600 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.match_duration_sec must be in 5..=3600",
                });
            }
            if cfg.warmup_duration_sec < 1 || cfg.warmup_duration_sec > 300 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.warmup_duration_sec must be in 1..=300",
                });
            }
            if cfg.countdown_duration_sec < 1 || cfg.countdown_duration_sec > 15 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.countdown_duration_sec must be in 1..=15",
                });
            }
            if cfg.post_match_duration_sec < 1 || cfg.post_match_duration_sec > 60 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.post_match_duration_sec must be in 1..=60",
                });
            }
            if cfg.min_players < 1 || cfg.min_players > 16 {
                return Err(ModeRegistryError::InvalidSpec {
                    slug: spec.slug,
                    reason: "default_config.min_players must be in 1..=16",
                });
            }
            let slug = spec.slug.clone();
            if by_slug.insert(slug.clone(), spec).is_some() {
                return Err(ModeRegistryError::DuplicateSlug(slug));
            }
        }

        let mut ordered = Vec::with_capacity(by_slug.len());
        let mut seen_order = HashMap::with_capacity(mode_order.len());
        for raw_slug in mode_order {
            let slug = raw_slug.trim().to_ascii_lowercase();
            if seen_order.insert(slug.clone(), ()).is_some() {
                return Err(ModeRegistryError::DuplicateSlug(slug));
            }
            let Some(spec) = by_slug.remove(&slug) else {
                return Err(ModeRegistryError::UnknownOrderedMode(raw_slug.clone()));
            };
            ordered.push(spec);
        }

        let mut remaining: Vec<ModeSpec> = by_slug.into_values().collect();
        remaining.sort_by(|a, b| a.slug.cmp(&b.slug));
        ordered.extend(remaining);

        let mut token_to_id = HashMap::with_capacity(ordered.len() * 2);
        let mut default_mode_id = None;
        let default_key = default_slug.trim().to_ascii_lowercase();

        for (idx, spec) in ordered.iter_mut().enumerate() {
            let mode_id = idx as u8;
            spec.mode_id = mode_id;
            spec.default_config.mode_id = mode_id;
            if spec.slug == default_key {
                default_mode_id = Some(mode_id);
            }
            if token_to_id.insert(spec.slug.clone(), mode_id).is_some() {
                return Err(ModeRegistryError::DuplicateSlug(spec.slug.clone()));
            }
        }

        for spec in &mut ordered {
            let mode_id = spec.mode_id;
            let mut normalized_aliases = Vec::with_capacity(spec.aliases.len());
            for alias_raw in &spec.aliases {
                let alias = alias_raw.trim().to_ascii_lowercase();
                if !is_valid_mode_slug(&alias) {
                    return Err(ModeRegistryError::InvalidSlug(alias_raw.clone()));
                }
                if token_to_id.insert(alias.clone(), mode_id).is_some() {
                    return Err(ModeRegistryError::DuplicateAlias(alias));
                }
                normalized_aliases.push(alias);
            }
            spec.aliases = normalized_aliases;
        }

        let Some(default_mode_id) = default_mode_id else {
            return Err(ModeRegistryError::UnknownDefaultMode(
                default_slug.to_string(),
            ));
        };

        let mut registry = Self {
            modes: ordered,
            token_to_id,
            default_mode_id,
            content_hash: 0,
        };
        registry.content_hash = fnv1a_64(&registry.canonical_sim_bytes());
        Ok(registry)
    }

    pub fn builtin_default() -> Self {
        let order = vec![
            "ffa".to_string(),
            "tdm".to_string(),
            "control".to_string(),
        ];
        Self::new(
            vec![ModeSpec::ffa(), ModeSpec::tdm(), ModeSpec::control()],
            "ffa",
            &order,
        )
        .expect("built-in modes must form a valid ModeRegistry")
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.modes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.modes.is_empty()
    }

    #[inline]
    pub fn modes(&self) -> &[ModeSpec] {
        &self.modes
    }

    #[inline]
    pub fn find_by_id(&self, mode_id: u8) -> Option<&ModeSpec> {
        self.modes.get(usize::from(mode_id))
    }

    #[inline]
    pub fn default_mode(&self) -> &ModeSpec {
        &self.modes[usize::from(self.default_mode_id)]
    }

    #[inline]
    pub fn default_mode_id(&self) -> u8 {
        self.default_mode_id
    }

    pub fn find_by_token(&self, raw: &str) -> Option<&ModeSpec> {
        let trimmed = raw.trim().to_ascii_lowercase();
        if let Ok(num) = trimmed.parse::<u8>() {
            return self.find_by_id(num);
        }
        self.token_to_id
            .get(&trimmed)
            .and_then(|&id| self.find_by_id(id))
    }

    pub fn parse_mode_id(&self, raw: &str) -> Option<u8> {
        self.find_by_token(raw).map(|m| m.mode_id)
    }

    pub fn slug_for(&self, mode_id: u8) -> &str {
        self.find_by_id(mode_id)
            .map_or(self.default_mode().slug.as_str(), |m| m.slug.as_str())
    }

    pub fn is_team_mode(&self, mode_id: u8) -> bool {
        self.find_by_id(mode_id)
            .is_some_and(|m| m.ruleset.is_team_mode())
    }

    pub fn uses_control_point(&self, mode_id: u8) -> bool {
        self.find_by_id(mode_id)
            .is_some_and(|m| m.ruleset.uses_control_point())
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn write_canonical_sim_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"trigger.modes.v1\0");
        out.push(self.default_mode_id);
        out.extend_from_slice(&(self.modes.len() as u32).to_le_bytes());
        for spec in &self.modes {
            out.push(spec.mode_id);
            write_len_str(out, &spec.slug);
            let ruleset_tag = match spec.ruleset {
                RulesetKind::Ffa => 0u8,
                RulesetKind::Tdm => 1u8,
                RulesetKind::ControlPoint => 2u8,
            };
            out.push(ruleset_tag);
            out.push(u8::from(spec.playable));
            out.push(u8::from(spec.friendly_fire));
            out.extend_from_slice(&spec.kill_points.to_le_bytes());
            out.extend_from_slice(&spec.headshot_bonus_points.to_le_bytes());
            write_canon_f32(out, spec.control_point_capture_sec);
            out.extend_from_slice(&spec.default_config.score_limit.to_le_bytes());
            out.extend_from_slice(&spec.default_config.match_duration_sec.to_le_bytes());
            out.extend_from_slice(&spec.default_config.warmup_duration_sec.to_le_bytes());
            out.extend_from_slice(&spec.default_config.countdown_duration_sec.to_le_bytes());
            out.extend_from_slice(&spec.default_config.post_match_duration_sec.to_le_bytes());
            out.push(spec.default_config.min_players);
        }
    }

    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_canonical_sim_bytes(&mut out);
        out
    }
}

/// Zero-allocation parameterized ruleset executing any TOML-configured mode backed by
/// [`RulesetKind::Ffa`], [`RulesetKind::Tdm`], or [`RulesetKind::ControlPoint`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuiltinRules {
    pub mode_id: u8,
    pub ruleset: RulesetKind,
    pub friendly_fire: bool,
    pub kill_points: i32,
    pub headshot_bonus_points: i32,
    pub control_point_capture_sec: f32,
}

impl Default for BuiltinRules {
    fn default() -> Self {
        Self::from_mode_spec(&ModeSpec::ffa())
    }
}

impl BuiltinRules {
    pub fn from_mode_spec(spec: &ModeSpec) -> Self {
        Self {
            mode_id: spec.mode_id,
            ruleset: spec.ruleset,
            friendly_fire: spec.friendly_fire,
            kill_points: spec.kill_points,
            headshot_bonus_points: spec.headshot_bonus_points,
            control_point_capture_sec: spec.control_point_capture_sec,
        }
    }

    pub const fn from_mode_id(mode_id: u8) -> Option<Self> {
        match mode_id {
            MODE_FFA_DEATHMATCH => Some(Self {
                mode_id: MODE_FFA_DEATHMATCH,
                ruleset: RulesetKind::Ffa,
                friendly_fire: true,
                kill_points: 1,
                headshot_bonus_points: 0,
                control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            }),
            MODE_TEAM_DEATHMATCH => Some(Self {
                mode_id: MODE_TEAM_DEATHMATCH,
                ruleset: RulesetKind::Tdm,
                friendly_fire: false,
                kill_points: 1,
                headshot_bonus_points: 0,
                control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            }),
            MODE_TEAM_CONTROL_POINT => Some(Self {
                mode_id: MODE_TEAM_CONTROL_POINT,
                ruleset: RulesetKind::ControlPoint,
                friendly_fire: false,
                kill_points: 0,
                headshot_bonus_points: 0,
                control_point_capture_sec: ControlPointState::CAPTURE_DURATION_SEC,
            }),
            _ => None,
        }
    }
}

impl GameModeRules for BuiltinRules {
    fn mode_id(&self) -> u8 {
        self.mode_id
    }

    fn mode_name(&self) -> &'static str {
        match self.ruleset {
            RulesetKind::Ffa => "FFA Deathmatch",
            RulesetKind::Tdm => "Team Deathmatch",
            RulesetKind::ControlPoint => "Team Control Point",
        }
    }

    fn is_team_mode(&self) -> bool {
        self.ruleset.is_team_mode()
    }

    fn friendly_fire(&self) -> bool {
        self.friendly_fire
    }

    fn uses_control_point(&self) -> bool {
        self.ruleset.uses_control_point()
    }

    fn control_point_capture_sec(&self) -> f32 {
        self.control_point_capture_sec
    }

    fn on_event(
        &self,
        event: MatchEvent,
        peers: &mut BTreeMap<i64, ScoreboardEntry>,
        team_scores: &mut [i32; MAX_TEAMS],
        _config: &MatchConfig,
    ) {
        match event {
            MatchEvent::Elimination {
                killer_id,
                victim_id,
                is_headshot,
            } => {
                let killer_team = peers.get(&killer_id).map(|p| p.team_id);
                let victim_team = peers.get(&victim_id).map(|p| p.team_id);
                if let Some(victim) = peers.get_mut(&victim_id) {
                    victim.deaths = victim.deaths.saturating_add(1);
                }
                if killer_id == victim_id {
                    return;
                }
                let valid_enemy_kill = match self.ruleset {
                    RulesetKind::Ffa => true,
                    RulesetKind::Tdm | RulesetKind::ControlPoint => {
                        matches!((killer_team, victim_team), (Some(kt), Some(vt)) if kt != vt)
                    }
                };
                if !valid_enemy_kill {
                    return;
                }
                let pts = self
                    .kill_points
                    .saturating_add(if is_headshot { self.headshot_bonus_points } else { 0 });
                if let Some(killer) = peers.get_mut(&killer_id) {
                    killer.kills = killer.kills.saturating_add(1);
                    if self.ruleset != RulesetKind::ControlPoint {
                        killer.score = killer.score.saturating_add(pts);
                    }
                }
                if self.ruleset == RulesetKind::Tdm
                    && let Some(kt) = killer_team
                    && let Some(idx) = team_score_index(kt)
                {
                    team_scores[idx] = team_scores[idx].saturating_add(pts);
                }
            }
            MatchEvent::ObjectiveScored {
                peer_id,
                team_id,
                points,
            } => {
                if peer_id != 0
                    && let Some(peer) = peers.get_mut(&peer_id)
                {
                    peer.score = peer.score.saturating_add(points);
                }
                if self.ruleset.is_team_mode()
                    && let Some(idx) = team_score_index(team_id)
                {
                    team_scores[idx] = team_scores[idx].saturating_add(points);
                }
            }
            MatchEvent::Tick => {}
        }
    }

    fn evaluate_winner(
        &self,
        peers: &BTreeMap<i64, ScoreboardEntry>,
        team_scores: &[i32; MAX_TEAMS],
        config: &MatchConfig,
        time_expired: bool,
    ) -> MatchOutcome {
        match self.ruleset {
            RulesetKind::Ffa => {
                FfaDeathmatchRules.evaluate_winner(peers, team_scores, config, time_expired)
            }
            RulesetKind::Tdm | RulesetKind::ControlPoint => {
                evaluate_team_winner(team_scores, config, time_expired)
            }
        }
    }
}

/// Authoritative match state machine coordinating phases, ready-up, roles, scores, and resets.
pub struct MatchController<R: GameModeRules = BuiltinRules> {
    config: MatchConfig,
    rules: R,
    tick_rate: u32,
    phase: MatchPhase,
    phase_ticks_remaining: u32,
    outcome: MatchOutcome,
    team_scores: [i32; MAX_TEAMS],
    control_point: ControlPointState,
    round_number: u16,
    forced_min_players: bool,
    peers: BTreeMap<i64, ScoreboardEntry>,
}

impl MatchController<FfaDeathmatchRules> {
    pub fn new_ffa(config: MatchConfig, tick_rate: u32) -> Self {
        Self::with_rules(config, FfaDeathmatchRules, tick_rate)
    }
}

impl MatchController<BuiltinRules> {
    pub fn for_mode(config: MatchConfig, tick_rate: u32) -> Self {
        let rules = BuiltinRules::from_mode_id(config.mode_id).unwrap_or_default();
        Self::with_rules(config, rules, tick_rate)
    }

    pub fn for_mode_spec(config: MatchConfig, spec: &ModeSpec, tick_rate: u32) -> Self {
        Self::with_rules(config, BuiltinRules::from_mode_spec(spec), tick_rate)
    }

    pub fn for_mode_with_registry(
        config: MatchConfig,
        modes: &ModeRegistry,
        tick_rate: u32,
    ) -> Self {
        let spec = modes
            .find_by_id(config.mode_id)
            .unwrap_or_else(|| modes.default_mode());
        Self::for_mode_spec(config, spec, tick_rate)
    }

    /// Switches to another built-in mode while preserving connected peers (re-balancing teams cleanly).
    pub fn switch_mode(&mut self, mode_id: u8, score_limit_override: Option<i32>) -> bool {
        let Some(rules) = BuiltinRules::from_mode_id(mode_id) else {
            return false;
        };
        self.apply_rules_switch(rules, score_limit_override);
        true
    }

    /// Switches to any mode registered in [`ModeRegistry`].
    pub fn switch_mode_with_registry(
        &mut self,
        mode_id: u8,
        score_limit_override: Option<i32>,
        modes: &ModeRegistry,
    ) -> bool {
        let Some(spec) = modes.find_by_id(mode_id) else {
            return false;
        };
        self.apply_rules_switch(BuiltinRules::from_mode_spec(spec), score_limit_override);
        true
    }

    fn apply_rules_switch(&mut self, rules: BuiltinRules, score_limit_override: Option<i32>) {
        self.rules = rules;
        self.config.mode_id = rules.mode_id();
        if let Some(limit) = score_limit_override {
            self.config.score_limit = limit.clamp(1, 9999);
        }
        let peer_ids: Vec<(i64, PeerRole)> =
            self.peers.iter().map(|(&id, e)| (id, e.role)).collect();
        self.peers.clear();
        for (id, role) in peer_ids {
            self.add_peer_auto_team(id, role);
        }
        self.enter_warmup();
    }
}

impl<R: GameModeRules> MatchController<R> {
    pub fn with_rules(mut config: MatchConfig, rules: R, tick_rate: u32) -> Self {
        config.mode_id = rules.mode_id();
        config.min_players = config.min_players.max(1);
        let tick_rate = tick_rate.max(1);
        let warmup_ticks = u32::from(config.warmup_duration_sec) * tick_rate;
        Self {
            config,
            rules,
            tick_rate,
            phase: MatchPhase::Warmup,
            phase_ticks_remaining: warmup_ticks,
            outcome: MatchOutcome::None,
            team_scores: [0; MAX_TEAMS],
            control_point: ControlPointState::default(),
            round_number: 0,
            forced_min_players: false,
            peers: BTreeMap::new(),
        }
    }

    pub fn config(&self) -> MatchConfig {
        self.config
    }

    pub fn phase(&self) -> MatchPhase {
        self.phase
    }

    pub fn mode_name(&self) -> &'static str {
        self.rules.mode_name()
    }

    pub fn is_team_mode(&self) -> bool {
        self.rules.is_team_mode()
    }

    pub fn uses_control_point(&self) -> bool {
        self.rules.uses_control_point()
    }

    pub fn control_point(&self) -> ControlPointState {
        self.control_point
    }

    pub fn active_peer_count(&self) -> usize {
        self.peers
            .values()
            .filter(|e| e.role == PeerRole::Active)
            .count()
    }

    pub fn ready_peer_count(&self) -> usize {
        self.peers
            .values()
            .filter(|e| e.role == PeerRole::Active && e.is_ready)
            .count()
    }

    pub fn peer(&self, peer_id: i64) -> Option<&ScoreboardEntry> {
        self.peers.get(&peer_id)
    }

    pub fn peer_role(&self, peer_id: i64) -> Option<PeerRole> {
        self.peers.get(&peer_id).map(|p| p.role)
    }

    pub fn peer_team(&self, peer_id: i64) -> TeamId {
        self.peers.get(&peer_id).map_or(TEAM_FFA, |p| p.team_id)
    }

    pub fn can_damage(&self, attacker_id: i64, victim_id: i64) -> bool {
        if attacker_id == victim_id {
            return false;
        }
        if !self.rules.is_team_mode() || self.rules.friendly_fire() {
            return true;
        }
        let Some(attacker) = self.peers.get(&attacker_id) else {
            return false;
        };
        let Some(victim) = self.peers.get(&victim_id) else {
            return false;
        };
        attacker.team_id != victim.team_id
    }

    pub fn assign_balanced_team(&self) -> TeamId {
        if !self.rules.is_team_mode() {
            return TEAM_FFA;
        }
        let alpha = self
            .peers
            .values()
            .filter(|e| e.role == PeerRole::Active && e.team_id == TEAM_ALPHA)
            .count();
        let bravo = self
            .peers
            .values()
            .filter(|e| e.role == PeerRole::Active && e.team_id == TEAM_BRAVO)
            .count();
        if alpha <= bravo {
            TEAM_ALPHA
        } else {
            TEAM_BRAVO
        }
    }

    pub fn add_peer(&mut self, peer_id: i64, role: PeerRole) {
        self.add_peer_with_team(peer_id, role, TEAM_FFA);
    }

    pub fn add_peer_auto_team(&mut self, peer_id: i64, role: PeerRole) -> TeamId {
        let team = if role == PeerRole::Active {
            self.assign_balanced_team()
        } else {
            TEAM_FFA
        };
        self.add_peer_with_team(peer_id, role, team);
        team
    }

    pub fn add_peer_with_team(&mut self, peer_id: i64, role: PeerRole, team_id: TeamId) {
        self.peers.insert(
            peer_id,
            ScoreboardEntry {
                peer_id,
                role,
                team_id,
                is_ready: false,
                is_alive: role == PeerRole::Active,
                score: 0,
                kills: 0,
                deaths: 0,
                ping_ms: 0,
            },
        );
    }

    pub fn remove_peer(&mut self, peer_id: i64) -> MatchTransition {
        self.peers.remove(&peer_id);
        self.check_population_transition()
    }

    pub fn set_peer_role(&mut self, peer_id: i64, role: PeerRole) -> (bool, MatchTransition) {
        let Some(current_role) = self.peers.get(&peer_id).map(|e| e.role) else {
            return (false, MatchTransition::None);
        };
        if current_role == role {
            return (false, MatchTransition::None);
        }
        let next_team = if role == PeerRole::Spectator {
            TEAM_FFA
        } else if self.rules.is_team_mode() {
            self.assign_balanced_team()
        } else {
            TEAM_FFA
        };
        if let Some(entry) = self.peers.get_mut(&peer_id) {
            entry.role = role;
            entry.is_ready = false;
            entry.is_alive = role == PeerRole::Active;
            entry.team_id = next_team;
        }
        let transition = self.check_population_transition();
        (true, transition)
    }

    pub fn set_peer_ready(&mut self, peer_id: i64, ready: bool) -> bool {
        if self.phase != MatchPhase::Warmup {
            return false;
        }
        let Some(entry) = self.peers.get_mut(&peer_id) else {
            return false;
        };
        if entry.role != PeerRole::Active || entry.is_ready == ready {
            return false;
        }
        entry.is_ready = ready;
        true
    }

    pub fn set_peer_alive(&mut self, peer_id: i64, alive: bool) {
        if let Some(entry) = self.peers.get_mut(&peer_id) {
            entry.is_alive = entry.role == PeerRole::Active && alive;
        }
    }

    pub fn set_peer_ping(&mut self, peer_id: i64, ping_ms: u16) {
        if let Some(entry) = self.peers.get_mut(&peer_id) {
            entry.ping_ms = ping_ms;
        }
    }

    pub fn step_control_point(
        &mut self,
        alpha_on: usize,
        bravo_on: usize,
        scorer_peer_id: i64,
    ) -> MatchTransition {
        if self.phase != MatchPhase::Live || !self.rules.uses_control_point() {
            return MatchTransition::None;
        }
        if let Some(team_id) = self.control_point.step_tick_with_duration(
            alpha_on,
            bravo_on,
            self.tick_rate,
            self.rules.control_point_capture_sec(),
        ) {
            return self.record_event(MatchEvent::ObjectiveScored {
                peer_id: scorer_peer_id,
                team_id,
                points: 1,
            });
        }
        MatchTransition::None
    }

    pub fn record_event(&mut self, event: MatchEvent) -> MatchTransition {
        if self.phase != MatchPhase::Live {
            return MatchTransition::None;
        }
        self.rules
            .on_event(event, &mut self.peers, &mut self.team_scores, &self.config);
        let outcome =
            self.rules
                .evaluate_winner(&self.peers, &self.team_scores, &self.config, false);
        if outcome != MatchOutcome::None {
            return self.enter_post_match(outcome);
        }
        MatchTransition::None
    }

    pub fn step_tick(&mut self) -> MatchTransition {
        let min_players = usize::from(self.config.min_players);
        let active = self.active_peer_count();

        match self.phase {
            MatchPhase::Warmup => {
                if active < min_players {
                    self.phase_ticks_remaining = self.phase_ticks(self.config.warmup_duration_sec);
                    return MatchTransition::None;
                }
                let all_ready = self.ready_peer_count() == active;
                if all_ready || self.phase_ticks_remaining <= 1 {
                    return self.enter_countdown();
                }
                self.phase_ticks_remaining -= 1;
                MatchTransition::None
            }
            MatchPhase::Countdown => {
                if active < self.effective_min_players() {
                    return self.enter_warmup();
                }
                if self.phase_ticks_remaining <= 1 {
                    self.phase = MatchPhase::Live;
                    self.phase_ticks_remaining = self.phase_ticks(self.config.match_duration_sec);
                    self.outcome = MatchOutcome::None;
                    return MatchTransition::EnteredLive;
                }
                self.phase_ticks_remaining -= 1;
                MatchTransition::None
            }
            MatchPhase::Live => {
                let pop = self.check_population_transition();
                if pop != MatchTransition::None {
                    return pop;
                }
                let tick_res = self.record_event(MatchEvent::Tick);
                if tick_res != MatchTransition::None {
                    return tick_res;
                }
                if self.phase_ticks_remaining <= 1 {
                    let outcome = self.rules.evaluate_winner(
                        &self.peers,
                        &self.team_scores,
                        &self.config,
                        true,
                    );
                    return self.enter_post_match(outcome);
                }
                self.phase_ticks_remaining -= 1;
                MatchTransition::None
            }
            MatchPhase::PostMatch => {
                if self.phase_ticks_remaining <= 1 {
                    return self.enter_warmup();
                }
                self.phase_ticks_remaining -= 1;
                MatchTransition::None
            }
        }
    }

    pub fn snapshot(&self) -> MatchStateSnapshot {
        MatchStateSnapshot {
            mode_id: self.config.mode_id,
            phase: self.phase,
            phase_ticks_remaining: self.phase_ticks_remaining,
            score_limit: self.config.score_limit,
            min_players: self.config.min_players,
            outcome: self.outcome,
            team_scores: self.team_scores,
            round_number: self.round_number,
            objective_owner: self.control_point.owner_team,
            objective_capturing: self.control_point.capturing_team,
            objective_progress: self.control_point.progress_pct,
            objective_contested: self.control_point.contested,
        }
    }

    pub fn sorted_scoreboard(&self) -> Vec<ScoreboardEntry> {
        let mut rows: Vec<ScoreboardEntry> = self.peers.values().copied().collect();
        sort_scoreboard_entries(&mut rows);
        rows
    }

    pub fn reset_all(&mut self) {
        self.peers.clear();
        self.phase = MatchPhase::Warmup;
        self.phase_ticks_remaining = self.phase_ticks(self.config.warmup_duration_sec);
        self.outcome = MatchOutcome::None;
        self.team_scores = [0; MAX_TEAMS];
        self.control_point.reset();
        self.round_number = 0;
        self.forced_min_players = false;
    }

    fn effective_min_players(&self) -> usize {
        if self.forced_min_players {
            1
        } else {
            usize::from(self.config.min_players)
        }
    }

    fn check_population_transition(&mut self) -> MatchTransition {
        let min_players = self.effective_min_players();
        let active = self.active_peer_count();
        match self.phase {
            MatchPhase::Countdown if active < min_players => self.enter_warmup(),
            MatchPhase::Live if active == 0 => self.enter_warmup(),
            MatchPhase::Live if active < min_players && min_players >= 2 => {
                let outcome =
                    self.rules
                        .evaluate_winner(&self.peers, &self.team_scores, &self.config, true);
                self.enter_post_match(outcome)
            }
            _ => MatchTransition::None,
        }
    }

    fn enter_countdown(&mut self) -> MatchTransition {
        self.reset_peer_scores();
        self.team_scores = [0; MAX_TEAMS];
        self.control_point.reset();
        self.outcome = MatchOutcome::None;
        self.round_number = self.round_number.wrapping_add(1).max(1);
        self.phase = MatchPhase::Countdown;
        self.phase_ticks_remaining = self.phase_ticks(self.config.countdown_duration_sec);
        MatchTransition::EnteredCountdown
    }

    fn enter_post_match(&mut self, outcome: MatchOutcome) -> MatchTransition {
        self.phase = MatchPhase::PostMatch;
        self.phase_ticks_remaining = self.phase_ticks(self.config.post_match_duration_sec);
        self.outcome = outcome;
        MatchTransition::EnteredPostMatch { outcome }
    }

    fn enter_warmup(&mut self) -> MatchTransition {
        self.reset_peer_scores();
        self.team_scores = [0; MAX_TEAMS];
        self.control_point.reset();
        self.outcome = MatchOutcome::None;
        self.forced_min_players = false;
        self.phase = MatchPhase::Warmup;
        self.phase_ticks_remaining = self.phase_ticks(self.config.warmup_duration_sec);
        MatchTransition::ReturnedToWarmup
    }

    fn reset_peer_scores(&mut self) {
        for entry in self.peers.values_mut() {
            entry.score = 0;
            entry.kills = 0;
            entry.deaths = 0;
            entry.is_ready = false;
            entry.is_alive = entry.role == PeerRole::Active;
        }
    }

    fn phase_ticks(&self, secs: u16) -> u32 {
        u32::from(secs) * self.tick_rate
    }

    pub fn force_start(&mut self) -> MatchTransition {
        if self.active_peer_count() == 0 {
            return MatchTransition::None;
        }
        self.forced_min_players = true;
        self.enter_countdown()
    }

    pub fn force_restart(&mut self) -> MatchTransition {
        self.enter_warmup()
    }

    pub fn update_config(&mut self, mut cfg: MatchConfig) {
        cfg.mode_id = self.rules.mode_id();
        cfg.min_players = cfg.min_players.max(1);
        self.config = cfg;
    }
}

/// Canonical scoreboard sort: Active players first (`score desc`, `kills desc`, `deaths asc`,
/// `peer_id asc`), followed by Spectators (`peer_id asc`).
pub fn sort_scoreboard_entries(entries: &mut [ScoreboardEntry]) {
    entries.sort_by(|a, b| {
        (a.role as u8)
            .cmp(&(b.role as u8))
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| b.kills.cmp(&a.kills))
            .then_with(|| a.deaths.cmp(&b.deaths))
            .then_with(|| a.peer_id.cmp(&b.peer_id))
    });
}

/// Server-authoritative smoothed RTT tracker derived from snapshot `server_tick` send timestamps
/// and each peer's advancing `acked_server_tick` (un-spoofable, zero extra wire fields).
pub struct ServerRttTracker {
    sent_ring: [(u32, u64); 256],
    peer_last_acked: HashMap<i64, u32>,
    peer_rtt_ms: HashMap<i64, f64>,
}

impl ServerRttTracker {
    pub fn new() -> Self {
        Self {
            sent_ring: [(0, 0); 256],
            peer_last_acked: HashMap::new(),
            peer_rtt_ms: HashMap::new(),
        }
    }

    pub fn record_snapshot_sent(&mut self, server_tick: u32, now_ms: u64) {
        if server_tick == 0 {
            return;
        }
        let slot = (server_tick as usize) % self.sent_ring.len();
        self.sent_ring[slot] = (server_tick, now_ms);
    }

    pub fn observe_ack(&mut self, peer_id: i64, acked_server_tick: u32, now_ms: u64) -> Option<u16> {
        if acked_server_tick == 0 {
            return None;
        }
        if self
            .peer_last_acked
            .get(&peer_id)
            .is_some_and(|&last| acked_server_tick <= last)
        {
            return None;
        }

        let slot = (acked_server_tick as usize) % self.sent_ring.len();
        let (recorded_tick, sent_ms) = self.sent_ring[slot];
        if recorded_tick != acked_server_tick || now_ms < sent_ms {
            return None;
        }
        self.peer_last_acked.insert(peer_id, acked_server_tick);

        let sample = now_ms.saturating_sub(sent_ms).min(9999) as f64;
        let smoothed = match self.peer_rtt_ms.get_mut(&peer_id) {
            Some(prev) => {
                *prev = *prev * 0.85 + sample * 0.15;
                *prev
            }
            None => {
                self.peer_rtt_ms.insert(peer_id, sample);
                sample
            }
        };
        Some(smoothed.round().clamp(0.0, 9999.0) as u16)
    }

    pub fn ping_ms(&self, peer_id: i64) -> u16 {
        self.peer_rtt_ms
            .get(&peer_id)
            .map_or(0, |&v| v.round().clamp(0.0, 9999.0) as u16)
    }

    pub fn remove_peer(&mut self, peer_id: i64) {
        self.peer_last_acked.remove(&peer_id);
        self.peer_rtt_ms.remove(&peer_id);
    }

    pub fn clear(&mut self) {
        self.sent_ring.fill((0, 0));
        self.peer_last_acked.clear();
        self.peer_rtt_ms.clear();
    }
}

impl Default for ServerRttTracker {
    fn default() -> Self {
        Self::new()
    }
}
