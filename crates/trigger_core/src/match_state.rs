use std::collections::{BTreeMap, HashMap};

pub type TeamId = u8;
pub const TEAM_FFA: TeamId = 0;
pub const MAX_TEAMS: usize = 2;
pub const MODE_FFA_DEATHMATCH: u8 = 0;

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

/// Authoritative match state machine coordinating phases, ready-up, roles, scores, and resets.
pub struct MatchController<R: GameModeRules = FfaDeathmatchRules> {
    config: MatchConfig,
    rules: R,
    tick_rate: u32,
    phase: MatchPhase,
    phase_ticks_remaining: u32,
    outcome: MatchOutcome,
    team_scores: [i32; MAX_TEAMS],
    round_number: u16,
    forced_min_players: bool,
    peers: BTreeMap<i64, ScoreboardEntry>,
}

impl MatchController<FfaDeathmatchRules> {
    pub fn new_ffa(config: MatchConfig, tick_rate: u32) -> Self {
        Self::with_rules(config, FfaDeathmatchRules, tick_rate)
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

    pub fn add_peer(&mut self, peer_id: i64, role: PeerRole) {
        self.add_peer_with_team(peer_id, role, TEAM_FFA);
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
        let Some(entry) = self.peers.get_mut(&peer_id) else {
            return (false, MatchTransition::None);
        };
        if entry.role == role {
            return (false, MatchTransition::None);
        }
        entry.role = role;
        entry.is_ready = false;
        entry.is_alive = role == PeerRole::Active;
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
