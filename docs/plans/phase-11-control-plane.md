# Phase 11 Design & Implementation Plan — Control Plane (`trigger_backend`)

> **Status**: Revised Plan (updated against `main` @ `50e9744` and PR #19 deployment review)  
> **Target Milestone**: Trigger Phase 11 — Accounts, Matchmaking & Dedicated Server Pool ([`docs/ROADMAP.md`](../ROADMAP.md))

---

## 1. Goals & Architectural Principles

Phase 11 introduces **`crates/trigger_backend`**, an optional, production-ready, self-hostable control-plane service that connects Trigger desktop clients and headless dedicated servers for **accounts, persistent match statistics, matchmaking queues, signed join tickets, and a public server browser**, while preserving Trigger's core design invariants:

1. **Zero-dependency `trigger_core` stays minimal & pure**: Only the wire protocol (Protocol v12), shared control-plane domain types, and pure-Rust **SHA-256 / HMAC-SHA256 join-ticket verification** live in `trigger_core`, so `trigger_godot` adds zero external crypto or HTTP crates and `PeerGuard::handle_hello` stays 100% pure and unit-testable.
2. **Vetted crates in `trigger_backend`**: Because the zero-dependency rule applies strictly to `trigger_core` (not workspace services — `trigger_content` already uses `serde`/`toml`), `trigger_backend` uses vetted ecosystem crates: `argon2` (**Argon2id**), `getrandom`, `rusqlite` (`features = ["bundled"]`), `serde` / `serde_json`, and `tiny_http` (with strict `Content-Length` / `Connection: close` / `Transfer-Encoding` rejection if any reverse-proxy parser hardening is needed).
3. **Working TLS from day one**: Client and dedicated-server HTTP calls run through Godot's built-in non-blocking **`HTTPRequest`** (native TLS via bundled mbedTLS + root CA store, zero Rust TLS deps). In production, `trigger_backend` binds loopback (`127.0.0.1:8080`) behind a TLS-terminating reverse proxy (**Caddy** or **nginx**).
4. **Offline / LAN / Host & Play remains first-class**: No mandatory login wall blocks the Home screen. Direct Connect (`IP:Port`) and local Host & Play continue working out of the box when no backend is running.
5. **Unopinionated Extension Traits**: Accounts (`AuthProvider`), persistence (`AccountStore` / `StatsStore`), and server allocation (`ServerAllocator`) sit behind narrow Rust traits with working defaults so forks can swap in Steam/EOS/OAuth, PostgreSQL, Ed25519 asymmetric tickets, or cloud orchestrators (Agones/GameLift) without rewriting clients or game servers.
6. **Single-instance v1 topology**: `trigger_backend` is explicitly designed as a **single-instance control plane** backed by SQLite WAL for v1 (horizontal multi-instance scaling is out of scope for v1 and enabled later by swapping `AccountStore`/`StatsStore` to PostgreSQL and moving queue/pool coordination to Redis/Postgres).

---

## 2. System Topology & End-to-End Flow

```text
┌───────────────────────────┐   HTTPS (Godot HTTPRequest)         ┌─────────────────────────────┐
│   Trigger Client (Godot)  │ ◄─────────────────────────────────► │   Caddy / nginx (TLS :443)  │
│                           │  1. Register / Login / Refresh /    └──────────────┬──────────────┘
│ • Account/Profile Bar     │     Guest (Access JWT + Refresh)                   │ HTTP (127.0.0.1:8080)
│ • Matchmaking Queue UI    │  2. Queue / Status Poll / Browser                  ▼
│ • Server Browser UI       │  3. Receives Signed Join Ticket     ┌─────────────────────────────┐
│ • user://auth.cfg         │     (only after server confirms     │   trigger_backend (Rust)    │
└─────────────┬─────────────┘      Reserved in Phase 2)           │                             │
              │                                                   │ • Argon2id + HS256 JWT +    │
              │ 4. ENet UDP ClientMessage::Hello (Protocol v12)   │   Refresh Tokens (SQLite)   │
              │    carrying `weapon_content_hash` + `join_ticket` │ • SQLite WAL (rusqlite      │
              ▼                                                   │   bundled): accounts,       │
┌───────────────────────────┐                                     │   refresh_tokens,           │
│ Dedicated Server (Godot)  │ ◄──── HTTPS (Godot HTTPRequest) ──► │   match_assignments,        │
│                           │  0. Register -> per-server token    │   matches, participants     │
│ • PeerGuard::handle_hello │  1. Heartbeat (~1s Idle, ~5s Busy)  │ • WarmPoolAllocator +       │
│   verifies HMAC ticket    │     Server confirms Reserved /      │   Matchmaker (version &     │
│ • switch_map_and_mode     │     InMatch / Draining; receives    │   content-hash matched)     │
│ • Per-account stats ledger│     MatchAssignment / cancel_match  └─────────────────────────────┘
│ • PostMatch kick -> Idle  │  6. Posts verified MatchResultReport
└───────────────────────────┘
```

*(Note: Polling via HTTP is a deliberate v1 simplicity choice over WebSockets; the `GET /api/v1/matchmaking/status` contract can be upgraded to SSE/WebSocket push in a later milestone without changing backend domain traits.)*

---

## 3. Detailed Component Design

### 3.1 `crates/trigger_core` Additions *(Zero External Dependencies)*

#### A. Pure-Rust Ticket & Digest Primitives (`crates/trigger_core/src/ticket_crypto.rs`)
- **SHA-256** (FIPS 180-4) and **HMAC-SHA256** (RFC 2104) with constant-time comparison (`constant_time_eq`). Also reused by `trigger_backend` for HS256 JWT signing/verification (with strict header check requiring `alg == "HS256"`).
- **Signed Join Tickets (`JoinTicketClaims`)**:
  - Fields: `ticket_id`, `kind` (`TicketKind::Matchmade` | `TicketKind::Lobby`), `account_id`, `display_name`, `server_id`, `match_id` *(non-empty for `Matchmade`, empty `""` for `Lobby`)*, `map_id`, `mode_id`, `team_hint` (`TeamId`), `is_guest` (`bool`), `iat_unix`, `exp_unix`.
  - Compact base64url-encoded payload + `.` + HMAC-SHA256 signature (`TRIGGER_TICKET_SECRET`), capped to `<= 512` bytes so it fits cleanly inside ENet `ClientMessage::Hello`.
  - Verified locally by `trigger_godot` dedicated servers inside **`PeerGuard::handle_hello`** with **`±30 s` clock-skew leeway** (deployment docs require NTP sync across hosts).
  - **Trust-boundary note**: In v1 self-hosted deployments, `TRIGGER_TICKET_SECRET` is a symmetric secret shared across game servers (meaning a compromised game server could forge tickets for another server). Forks running untrusted/community game servers should upgrade `JoinTicket` verification to asymmetric **Ed25519** (backend holds private key; game servers hold public key) or per-server HMAC keys.
- **No CSPRNG in `trigger_core`**: All randomness (salts, refresh tokens, `match_id`, `ticket_id`, per-server registration tokens) lives exclusively in `trigger_backend` using `getrandom`.

#### B. Control-Plane Domain Types (`crates/trigger_core/src/control_plane.rs`) & `MatchController` Hooks (`match_state.rs`)
- `ServerPoolStatus`: `Idle`, `Reserved`, `InMatch`, `Draining`.
- `MatchAssignment`: `match_id`, `map_id`, `mode_id`, `expected_accounts: Vec<String>`, `assigned_at_unix`.
- `QueueState`: `Idle`, `Queued`, `Preparing` *(two-phase server confirmation in progress)*, `Matched`, `InMatchRejoin` *(active match available to rejoin)*.
- `PlayerProfileStats`: `account_id`, `username`, `display_name`, `is_guest`, `wins`, `losses`, `abandons`, `kills`, `deaths`, `matches_played`, `recent_matches: Vec<RecentMatchSummary>`.
- `MatchResultReport` & `MatchParticipantResult`: `match_id`, `server_id`, `map_id`, `mode_id`, `winner_account_id`, `winner_team_id`, `duration_sec`, `end_reason` (`ScoreLimit` | `TimeLimit` | `Forfeit`), `participants: Vec<MatchParticipantResult>` (where each participant includes `account_id`, `display_name`, `is_guest`, `team_id`, `kills`, `deaths`, `score`, `won`, `abandoned`).
- `PublicServerInfo`: `server_id`, `server_name`, `region`, `public_host`, `public_port`, `status`, `map_id`, `mode_id`, `player_count`, `max_players`, `protocol_version`, `weapon_content_hash_hex`, `requires_ticket`.
- **`MatchController` Additions (`crates/trigger_core/src/match_state.rs`)**:
  - Add `MatchEndReason { ScoreLimit, TimeLimit, Forfeit }` to `MatchTransition::EnteredPostMatch { outcome, reason }`.
  - Add **reconnect grace-slot support** (`set_pending_reconnect_slots(usize)` consulted by `check_population_transition`) so a disconnect in a `Live` 1v1 (`mm_min_players = 2`) holds the match open for `reconnect_grace_sec` (default `30 s` on matchmade servers) instead of immediately triggering `PostMatch` forfeit.
  - Add **`MatchController::restore_peer_stats(&mut self, peer_id, kills, deaths, score)`** so a rejoining player's replicated scoreboard row and `score_limit` winner checks immediately reflect their ledger stats rather than resetting to zero.

#### C. Protocol v12 & `PeerGuard::handle_hello` (`protocol.rs`, `peer_guard.rs`)
- Bump `PROTOCOL_VERSION` from **`11` → `12`** (preserving `weapon_content_hash: u64` from `main` @ `50e9744`). *(Release note: bumping `PROTOCOL_VERSION` to `12` makes pre-Phase-11 `.afps` v11 demo recordings incompatible — see [`demo.rs:462`](../../crates/trigger_core/src/demo.rs#L462).)*
- Extend `ClientMessage::Hello`:
  ```rust
  ClientMessage::Hello {
      protocol_version: u16,
      sim_tick_rate: u16,
      weapon_content_hash: u64,
      player_name: String,
      join_ticket: String, // Empty in open LAN / direct-connect mode; <= 512 ASCII bytes
  }
  ```
- Enforce `MAX_JOIN_TICKET_BYTES = 512` and printable ASCII validation during binary decode.
- Extend **`PeerGuard::handle_hello`** (pure core, unit-testable) to accept an optional `TicketValidationContext { ticket_secret, server_id, expected_match_id, expected_accounts, allow_lobby_tickets, now_unix }` and return `HandshakeResult::Accepted { display_name, account_id: Option<String>, team_hint: Option<TeamId>, is_guest: bool }`:
  - Validates `protocol_version`, `sim_tick_rate`, `weapon_content_hash`, and server capacity.
  - For active matchmade assignments: requires `kind == TicketKind::Matchmade`, valid HMAC signature, `±30 s` skewed expiry, matching `server_id` and `match_id`, and `account_id ∈ expected_accounts`.
  - For open public lobbies (`--public-lobby` + `--require-ticket`, no active matchmade assignment): accepts `kind == TicketKind::Lobby` with empty `match_id` and matching `server_id` (rejected whenever a matchmade assignment is active).
  - Binds the authoritative `account_id`, `display_name`, and `team_hint` from the signed ticket (ignoring untrusted client-claimed `player_name`).

#### D. Server & Client Config Extensions
- `ServerConfig` ([`crates/trigger_core/src/server_ops.rs`](../../crates/trigger_core/src/server_ops.rs)): add optional `[control_plane]` fields and env/CLI overrides:
  - `--backend-url=<https://...>` / `TRIGGER_BACKEND_URL` (default `None` — standalone/LAN open mode)
  - `--backend-ca-file=<path.pem>` / `TRIGGER_BACKEND_CA_FILE` (optional trusted CA bundle for dev/self-signed TLS proxies; certificate verification is never disabled)
  - `TRIGGER_BACKEND_SECRET` / `TRIGGER_BACKEND_SECRET_FILE` (bootstrap registration secret; **env or `*_FILE` strongly recommended over CLI flags** so secrets do not leak in `ps` / `/proc`)
  - `TRIGGER_TICKET_SECRET` / `TRIGGER_TICKET_SECRET_FILE` (join-ticket verification secret)
  - `--public-host=<ip_or_dns>` (required in non-loopback production unless request source IP is globally routable)
  - `--public-port=<u16>` (defaults to `--port`; required when NAT or Docker publishes UDP on a different external port than the container listen port)
  - `--region=<slug>` (default `local`)
  - `--server-id=<id>` (stable per-server ID; generated if omitted)
  - `--require-ticket` (requires signed join ticket on `Hello` even outside matchmaker assignments)
  - `--public-lobby` (lists server in public Server Browser when `Idle`/open)
- `UserSettings` ([`crates/trigger_core/src/settings.rs`](../../crates/trigger_core/src/settings.rs)):
  - Add persisted `backend_url: String` (defaulting to build/export-time `TRIGGER_DEFAULT_BACKEND_URL` if set, otherwise `http://127.0.0.1:8080`, sanitized to `http://` or `https://`), plus optional `--backend-ca-file=<path.pem>` CLI/env override for dev/test TLS CAs.
  - **Separate auth token storage**: access + refresh tokens for registered accounts are persisted in **`user://auth.cfg`** (never in `user://settings.cfg`) and wiped completely on Sign Out. Guest session tokens stay in memory only.

---

### 3.2 New Crate: `crates/trigger_backend`

Added to root [`Cargo.toml`](../../Cargo.toml) as both a library (`src/lib.rs`) and binary (`src/main.rs`).

#### A. Dependencies (Vetted Crates)
- `trigger_core = { path = "../trigger_core" }`
- `argon2` (**Argon2id**, OWASP-recommended parameters)
- `getrandom` (portable OS CSPRNG across Linux/macOS/Windows)
- `rusqlite = { version = "...", features = ["bundled"] }` (self-contained SQLite, zero external `libsqlite3` requirement in Docker)
- `serde`, `serde_json`
- `tiny_http` (lean synchronous HTTP/1.1 server with bounded worker pool + strict body size/timeout caps)

#### B. Pluggable Extension Traits
```rust
pub trait AccountStore: Send + Sync {
    fn create_account(&self, new: NewAccount) -> Result<AccountRecord, StoreError>;
    fn find_by_username(&self, username_lower: &str) -> Result<Option<AccountRecord>, StoreError>;
    fn find_by_id(&self, account_id: &str) -> Result<Option<AccountRecord>, StoreError>;
    fn store_refresh_token(&self, token: RefreshTokenRecord) -> Result<(), StoreError>;
    fn consume_refresh_token(&self, token_hash: &str, now_unix: u64) -> Result<RefreshConsumeOutcome, StoreError>;
    fn revoke_refresh_token(&self, token_hash: &str) -> Result<(), StoreError>;
    fn revoke_refresh_family(&self, family_id: &str) -> Result<(), StoreError>;
    fn revoke_refresh_tokens_for_account(&self, account_id: &str) -> Result<(), StoreError>;
}

pub trait StatsStore: Send + Sync {
    fn create_match_assignment(&self, assignment: &PersistedAssignment) -> Result<(), StoreError>;
    fn update_assignment_state(&self, match_id: &str, state: AssignmentState) -> Result<(), StoreError>;
    fn get_assignment(&self, match_id: &str) -> Result<Option<PersistedAssignment>, StoreError>;
    fn record_match_result(&self, report: &MatchResultReport) -> Result<RecordResultOutcome, StoreError>;
    fn get_profile_stats(&self, account_id: &str, recent_limit: usize) -> Result<Option<PlayerProfileStats>, StoreError>;
    fn ping(&self) -> Result<(), StoreError>;
}

pub trait AuthProvider: Send + Sync {
    fn register(&self, req: RegisterRequest) -> Result<AuthSession, AuthError>;
    fn login(&self, req: LoginRequest) -> Result<AuthSession, AuthError>;
    fn refresh(&self, refresh_token: &str) -> Result<AuthSession, AuthError>;
    fn logout(&self, account_id: &str, refresh_token: Option<&str>, all_sessions: bool) -> Result<(), AuthError>;
    fn create_guest(&self, display_name: Option<&str>) -> Result<AuthSession, AuthError>;
    fn refresh_guest(&self, guest_refresh_token: &str) -> Result<AuthSession, AuthError>;
    fn verify_access_token(&self, bearer_token: &str) -> Result<JwtClaims, AuthError>;
}

pub trait ServerAllocator: Send + Sync {
    fn register_server(&self, req: ServerRegisterRequest, peer_ip: &str, now_unix: u64) -> Result<ServerRegisterResponse, AllocError>;
    fn authenticate_server(&self, server_id: &str, server_token: &str) -> bool;
    fn heartbeat(&self, req: ServerHeartbeatRequest, peer_ip: &str, now_unix: u64) -> ServerHeartbeatResponse;
    fn list_public_servers(&self, now_unix: u64) -> Vec<PublicServerInfo>;
    fn get_public_server(&self, server_id: &str, now_unix: u64) -> Option<PublicServerInfo>;
    fn reserve_idle_server(
        &self,
        mode_id: u8,
        region: &str,
        protocol_version: u16,
        weapon_content_hash: u64,
        expected_accounts: Vec<String>,
        now_unix: u64,
    ) -> Option<PendingAllocation>;
    fn cancel_match_no_show(&self, match_id: &str, server_id: &str, present_accounts: &[String], no_show_accounts: &[String], now_unix: u64) -> bool;
    fn confirm_or_cancel_stale_allocations(&self, now_unix: u64);
    fn complete_match(&self, match_id: &str, server_id: &str) -> bool;
}
```

#### C. Persistence — SQLite WAL (`SqliteStore`, `rusqlite` bundled)
- Runs `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;` on startup.
- Tables (idempotent schema migrations on startup):
  - `accounts (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, display_name TEXT NOT NULL, password_hash TEXT NOT NULL, created_at INTEGER NOT NULL)` — **registered accounts only**; Guests are **stateless** (signed HS256 JWT + signed stateless guest refresh token kept in client memory only, zero DB rows, IP rate-limited).
  - `refresh_tokens (token_hash TEXT PRIMARY KEY, family_id TEXT NOT NULL, account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, expires_at INTEGER NOT NULL, rotated_at INTEGER, revoked INTEGER NOT NULL DEFAULT 0)` — opaque CSPRNG refresh tokens stored as SHA-256 hashes, rotated on refresh. **Reuse detection**: if an already-rotated/revoked token is presented again, revoke the entire `family_id` immediately and return `401`.
  - `registered_servers (server_id TEXT PRIMARY KEY, token_hash TEXT NOT NULL, registered_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL)` — persists per-server registration token hashes across backend restarts so in-flight matches can still submit heartbeats and `MatchResultReport` without `401`.
  - `match_assignments (match_id TEXT PRIMARY KEY, server_id TEXT NOT NULL, map_id TEXT NOT NULL, mode_id INTEGER NOT NULL, expected_accounts_json TEXT NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)` — persists every backend-issued match across backend restarts (`Pending` → `Reserved` → `InMatch` → `Finalized` | `Cancelled` | `Unreported`).
  - `matches (id TEXT PRIMARY KEY REFERENCES match_assignments(match_id), server_id TEXT NOT NULL, map_id TEXT NOT NULL, mode_id INTEGER NOT NULL, winner_account_id TEXT, winner_team_id INTEGER NOT NULL, duration_sec INTEGER NOT NULL, end_reason TEXT NOT NULL, finished_at INTEGER NOT NULL)`
  - `match_participants (match_id TEXT NOT NULL REFERENCES matches(id), account_id TEXT NOT NULL, display_name TEXT NOT NULL, is_guest INTEGER NOT NULL, team_id INTEGER NOT NULL, kills INTEGER NOT NULL, deaths INTEGER NOT NULL, score INTEGER NOT NULL, won INTEGER NOT NULL, abandoned INTEGER NOT NULL, PRIMARY KEY (match_id, account_id))`
- **Match Result Validation, Anti-Farming & Idempotency**:
  - `POST /api/v1/matches/{match_id}/result` checks that `match_id` exists in `match_assignments`, is not already `Finalized`/`Cancelled`/`Unreported`, `report.server_id == assignment.server_id`, and every participant `account_id` is in `assignment.expected_accounts`.
  - Duplicate posts for an already-finalized `match_id` return `200 OK` (idempotent no-op) without double-counting stats; unknown `match_id`, mismatched `server_id`, or unissued participants return `403`/`404`/`400`.
  - Only **backend-issued matchmade matches** record persistent profile stats (public server-browser lobbies do not record stats).
  - **Forfeit anti-farming rule**: When `end_reason == Forfeit`, the backend records **`abandoned = 1` (counts as a loss) for the leaver(s) only** and **awards no standard win** to remaining players (so queueing with a guest alt and quitting at any timestamp can never farm wins).
  - **Unreported assignment cleanup**: If a server heartbeats `Idle` with no `active_match_id` while its SQLite `match_assignments` row is still `InMatch` (e.g., result delivery timed out after the 2-minute retry window), the backend marks the assignment `Unreported` (no stats written) and emits a structured warning log.
- **SQLite Backup & Shutdown**:
  - Document online WAL-safe backups (`sqlite3 trigger_backend.db ".backup /backups/trigger_backend.db"` or container volume snapshots).
  - Handle `SIGINT`/`SIGTERM` gracefully: stop accepting new HTTP requests, drain in-flight handlers, and run `PRAGMA wal_checkpoint(TRUNCATE)`.

#### D. Two-Phase Matchmaking, Warm Server Pool & Lifecycle State Machine
1. **Server Registration, Address Validation & Per-Server Session Token**:
   - Dedicated server calls `POST /api/v1/servers/register` with bootstrap `X-Trigger-Server-Secret` + `server_id` + advertised `public_host`/`public_port` + `protocol_version` + `weapon_content_hash`.
   - **Public address validation**: If `public_host` is omitted, the backend only falls back to the request source IP if it is a **globally routable public IP** (rejecting loopback, RFC 1918 `10/8`/`172.16/12`/`192.168/16`, link-local, ULA, and CGNAT whenever the backend is bound to a non-loopback address, returning `400 Bad Request` instructing the operator to set `--public-host`). Loopback fallback is permitted only when the backend itself is bound to loopback for local dev.
   - Backend binds `server_id` to a newly minted CSPRNG `server_token` (stored SHA-256 hashed in SQLite `registered_servers`, preventing another caller with the bootstrap secret from hijacking a live `server_id` until its heartbeat expires or it drains cleanly, while surviving backend restarts) and returns `{ server_token }`. Subsequent heartbeats and match results authenticate with `X-Trigger-Server-Id` + `X-Trigger-Server-Token`.
2. **Version & Content-Hash Filtering**:
   - Heartbeats and `POST /api/v1/matchmaking/queue` both include `protocol_version` and `weapon_content_hash_hex`.
   - Matchmaker only pairs players and allocates `Idle` servers whose `(protocol_version, weapon_content_hash_hex)` match identically.
   - Server Browser returns compatibility metadata so clients disable/tag incompatible servers before attempting ENet connect.
3. **Matchmaker Group Sizing & Two-Phase Allocation (Eliminates Pre-Assignment Connect Races)**:
   - Idle servers heartbeat every **`1 s`**; busy servers (`Reserved`/`InMatch`/`Draining`) heartbeat every **`5 s`** (and immediately on state transitions).
   - **Group sizing**: Once `queued.len() >= mm_min_players` (default `2`) for a compatible `(mode_id, region, protocol_version, weapon_content_hash)`, wait a configurable short fill window (`mm_fill_wait_sec = 3 s`, `0 s` in tests) to collect extra peers, then select **`min(queued.len(), mode_max_players, server.max_players)`** players (FIFO, prioritizing players returned from a cancelled no-show match).
   - **Phase 1 (`Pending` / Client sees `Preparing`)**: Matchmaker selects an `Idle` server with **`player_count == 0`** (never picks a `Draining` or occupied server), inserts a `Pending` row into `match_assignments` (SQLite), and holds the players in `QueueState::Preparing`.
   - **Phase 2 (`Reserved` / Client sees `Matched`)**: On the server's next heartbeat (~1 s), the server receives `MatchAssignment`, calls `switch_map_and_mode`, arms ticket enforcement, and confirms `status = Reserved, active_match_id = match_id`. Only upon this confirmation does the backend update `match_assignments.state = Reserved`, mint per-player signed `TicketKind::Matchmade` Join Tickets (`ttl = 90 s`), and return `QueueState::Matched` to clients!
4. **Server-Authoritative Lifecycle, Match-Start Deadline, Reconnect Grace & Post-Match Teardown**:
   - **Server is source of truth** for its own status (`Idle` / `Reserved` / `InMatch` / `Draining`).
   - Dedicated server transitions `Reserved → InMatch` on the **first authenticated ticketed player connect** (not waiting for `Live`).
   - **Reservation & Match-Start Deadlines**:
     - Unconfirmed `Pending` expires after `10 s`; `Reserved` with zero connects expires after `45 s` (backend marks `Cancelled`, emits `cancel_match_id` in heartbeat, re-queues polling players).
     - **Match-start deadline (`60 s` from `Reserved`)**: If one or more players connected (`InMatch`, Warmup) but `Live` has not been reached within `60 s` because a matched player never showed up, the server cancels the match via `POST /api/v1/matches/{match_id}/cancel` (recording no stats), kicks present peers (`"Match cancelled — player failed to connect."`), backend returns present players to the front of the queue with priority and logs no-shows, and server reports `Idle` once `player_count == 0`.
   - **Live Reconnect Grace & Active-Match Rejoin**:
     - When a player disconnects during `Live`, the server holds their slot open for **`reconnect_grace_sec = 30 s`** (updating `MatchController::set_pending_reconnect_slots`) so 1v1 matches do **not** terminate immediately on a brief disconnect.
     - Polling `GET /api/v1/matchmaking/status` while their `match_id` is still `InMatch` returns `QueueState::InMatchRejoin` with a fresh 90 s Join Ticket so the player can reconnect (even after the original ticket expired). Guest sessions use an in-memory-only stateless refresh token (`POST /api/v1/auth/guest/refresh`) so a guest playing past 1 h keeps the same `account_id` and can still rejoin.
     - Only after the 30 s grace window expires is the player marked `abandoned = true` and `check_population_transition` allowed to trigger a `Forfeit` if `active < min_players`.
   - **Queue Liveness TTL**: Queued players who stop polling `/matchmaking/status` for **`> 10 s`** (e.g., client crash) are automatically evicted from the queue before they can reserve a server. Uncollected `Matched` entries whose ticket expires without connect are cleaned up and remaining peers returned to queue.
   - **Post-Match Ordering & Draining**:
     - As soon as **`MatchTransition::EnteredPostMatch { outcome, reason }`** fires (start of `PostMatch`, when results are final), the server begins posting `MatchResultReport` with **exponential backoff for up to 2 minutes** (kept in memory until acknowledged `2xx` or the 2-minute cap expires).
     - When `PostMatch` finishes (handling **`MatchTransition::ReturnedToWarmup`** immediately before broadcasting a new warmup state, or once all peers disconnect), the server **kicks all remaining peers** (`"Match finished — returning to lobby."`), waits until `player_count == 0` **and** result delivery is acknowledged (or the 2-minute retry window ends), then clears active match state and reports `Idle` (or exits cleanly if `Draining` was triggered via the stdin admin command `drain`).

#### E. HTTP/1.1 REST Surface (`/api/v1/...`)

| Method & Path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | None | Liveness probe (`200 OK`) |
| `GET /readyz` | None | Readiness probe (verifies SQLite writable + secrets configured; `200` or `503`) |
| `POST /api/v1/auth/register` | None *(IP rate-limited)* | Register persistent account (`Argon2id` hash) → HS256 access JWT (1 h) + refresh token (30 d) |
| `POST /api/v1/auth/login` | None *(IP rate-limited)* | Authenticate account → access JWT + refresh token |
| `POST /api/v1/auth/refresh` | Refresh token *(IP rate-limited)* | Rotate refresh token → fresh access JWT + new refresh token (reuse revokes entire token family) |
| `POST /api/v1/auth/logout` | Bearer JWT | Revoke presented refresh token (or all sessions if `all_sessions: true`) |
| `POST /api/v1/auth/guest` | None *(IP rate-limited)* | Issue stateless guest access JWT (1 h) + stateless guest refresh token (24 h, in-memory only, zero DB row) |
| `POST /api/v1/auth/guest/refresh` | Guest refresh token *(IP rate-limited)* | Re-issue fresh 1 h guest access JWT preserving the same `account_id` for active-match rejoin |
| `GET /api/v1/profile/me` | Bearer JWT | Fetch profile, `wins`, `losses`, `abandons`, `kills`, `deaths`, recent matches |
| `POST /api/v1/matchmaking/queue` | Bearer JWT | Join queue (`mode_id`, `region`, `protocol_version`, `weapon_content_hash_hex`) |
| `GET /api/v1/matchmaking/status` | Bearer JWT | Poll state (`Idle` / `Queued` / `Preparing` / `Matched` / `InMatchRejoin` + join ticket) |
| `DELETE /api/v1/matchmaking/queue` | Bearer JWT | Leave matchmaking queue |
| `GET /api/v1/servers` | None | List healthy public servers (with `protocol_version` & `weapon_content_hash_hex`) |
| `POST /api/v1/servers/{server_id}/join` | Bearer JWT | Issue short-lived `TicketKind::Lobby` Join Ticket (`match_id = ""`) for open/public Server Browser lobby |
| `POST /api/v1/servers/register` | `X-Trigger-Server-Secret` | Register dedicated server, validate routable `public_host`, bind `server_id`, return `server_token` |
| `POST /api/v1/servers/heartbeat` | `X-Trigger-Server-Id` + `X-Trigger-Server-Token` | Report pool status, confirm `Reserved`/`InMatch`, receive `MatchAssignment` or `cancel_match_id` |
| `POST /api/v1/matches/{match_id}/cancel` | `X-Trigger-Server-Id` + `X-Trigger-Server-Token` | Cancel match on 60 s no-show start deadline (no stats; priority-requeues present players) |
| `POST /api/v1/matches/{match_id}/result` | `X-Trigger-Server-Id` + `X-Trigger-Server-Token` | Submit verified per-account `MatchResultReport` → persist stats |

#### F. Security, HTTP Limits, Rate-Limiting & Fail-Closed Configuration
- **Fail-closed startup**: Default bind is **`127.0.0.1:8080`**. If bound to any non-loopback address (`0.0.0.0`, LAN IP, etc.), `trigger_backend` **refuses to start** unless `TRIGGER_JWT_SECRET`, `TRIGGER_TICKET_SECRET`, and `TRIGGER_BACKEND_SECRET` (or their `*_FILE` variants) are all explicitly provided and `>= 32` bytes.
- **Secrets via env or `*_FILE`**: `TRIGGER_JWT_SECRET` / `TRIGGER_JWT_SECRET_FILE`, `TRIGGER_TICKET_SECRET` / `TRIGGER_TICKET_SECRET_FILE`, `TRIGGER_BACKEND_SECRET` / `TRIGGER_BACKEND_SECRET_FILE`.
- **HS256 JWT Implementation**: `trigger_backend` builds/verifies HS256 JWTs reusing `trigger_core::ticket_crypto` HMAC-SHA256 + base64url primitives, strictly asserting `header.alg == "HS256"` before verifying signature and expiry.
- **HTTP Request Limits**: Enforce **`8 KiB` max headers**, **`64 KiB` max request body** (strictly bounded via `request.as_reader().take(65_537)` returning `413 Payload Too Large`), **reject `Transfer-Encoding`** (`400`/`501`) to avoid proxy request smuggling, and document that slow-client / header timeouts are enforced at Caddy/nginx (plus `5 s` socket timeouts where applicable).
- **Reverse-Proxy IP Rate Limiting & Argon2 Semaphore**:
  - Per-IP sliding-window rate limiter on `/api/v1/auth/*` (returning `429 Too Many Requests`), trusting `X-Forwarded-For` **only** when the TCP peer IP is in `--trusted-proxies` (default `127.0.0.1,::1`).
  - Dedicated bounded **Argon2 concurrency semaphore** (e.g., max 4 concurrent password hashes) separate from HTTP worker threads so login floods return `429`/`503` immediately instead of starving `/healthz`, `/servers/heartbeat`, or `/matchmaking/status`.
- **Structured JSONL Logging**: Emit structured JSON logs for requests, auth events, allocations, cancellations, `Unreported` matches, and match results (matching Trigger's server ops JSONL style).

---

### 3.3 `crates/trigger_godot` Dedicated Server & Client Integration

#### A. Non-Blocking TLS HTTP Bridge via Godot `HTTPRequest` (`crates/trigger_godot/src/backend_http.rs`)
- Wraps Godot's native `HTTPRequest` nodes (non-blocking, full TLS `https://` support via Godot's bundled mbedTLS + root certificates, zero Rust TLS crate overhead) for both client UI calls and dedicated-server heartbeats/result posts.
- Supports optional **`--backend-ca-file=<path.pem>`** (`TLSOptions::client_with_ca_bundle(X509Certificate)`) for dev/test self-signed or Caddy `tls internal` CAs without ever disabling certificate verification.
- Dedicated server maintains a tiny pool of `HTTPRequest` children (registration/heartbeat + result/cancel upload) so heartbeats never block result posts or the 64 Hz physics loop.

#### B. Dedicated Server Control-Plane Bridge (`game_world.rs`, `network_manager.rs`)
- On startup (when `--backend-url` is configured):
  - Calls `POST /api/v1/servers/register` to acquire its per-server `server_token`, then sends heartbeats (`1 s` while `Idle`, `5 s` while `Reserved`/`InMatch`/`Draining`).
- On receiving a `MatchAssignment`:
  - Calls **`switch_map_and_mode(&assignment.map_id, assignment.mode_id)`** ([`game_world.rs:3555`](../../crates/trigger_godot/src/game_world.rs#L3555)), arms `TicketValidationContext` for `PeerGuard::handle_hello`, starts the `60 s` match-start deadline timer, initializes an empty per-`account_id` match ledger, sets server status to `Reserved`, and immediately sends a confirmation heartbeat (completing Phase 2 of two-phase allocation).
- On receiving `cancel_match_id` (or when the `60 s` match-start deadline fires before `Live`):
  - If triggered locally by the `60 s` no-show deadline, posts `POST /api/v1/matches/{match_id}/cancel` with present vs. no-show accounts.
  - Clears assignment, kicks any connected peers with an explanatory reason, and returns to `Idle` once `player_count == 0`.
- On ENet `ClientMessage::Hello`:
  - Delegates validation directly to **`PeerGuard::handle_hello`** (Protocol v12, `weapon_content_hash`, and HMAC ticket verification for `TicketKind::Matchmade` or `TicketKind::Lobby`).
  - **Account Deduplication**: If `account_id` is already connected on an older `peer_id`, kicks the stale peer (`"Signed in from another connection."`) and binds the new peer cleanly.
  - **Team Assignment & Stat Restoration**: Uses **`MatchController::add_peer_with_team(peer_id, PeerRole::Active, team_hint)`** ([`match_state.rs:901`](../../crates/trigger_core/src/match_state.rs#L901)) when a ticket carries a team hint (falling back to `add_peer_auto_team` in open mode). If the account is rejoining an active match, cancels its reconnect grace timer and calls **`MatchController::restore_peer_stats(peer_id, kills, deaths, score)`** so scoreboard rows and `score_limit` checks match the ledger.
  - Transitions server status `Reserved → InMatch` on the **first authenticated ticketed connect**.
- **Per-`account_id` Match Ledger & Reconnect Grace Window**:
  - Tracks `{ account_id, display_name, is_guest, team_id, kills, deaths, score, currently_connected, disconnect_deadline_unix, abandoned }` across the entire match independently of `MatchController::remove_peer`.
  - On disconnect during `Live`, sets `disconnect_deadline_unix = now + reconnect_grace_sec` (`30 s`) and updates `MatchController::set_pending_reconnect_slots(...)` so low-pop/1v1 matches remain live during the grace window. When the timer expires without rejoin, marks `abandoned = true`, decrements pending reconnect slots, and triggers `check_population_transition()` (producing `MatchEndReason::Forfeit` if `active < min_players`).
- **Post-Match Teardown & Graceful Draining**:
  - Immediately when **`MatchTransition::EnteredPostMatch { outcome, reason }`** fires on a matchmade server, freezes the final per-account `MatchResultReport` in memory and begins delivering it with **exponential backoff for up to 2 minutes** until acknowledged (`2xx`) or the window expires.
  - On **`MatchTransition::ReturnedToWarmup`** (end of `PostMatch` timer) — intercepted before broadcasting a new warmup state — or once all peers disconnect, kicks all remaining peers (`"Match finished — returning to lobby."`). Only once `player_count == 0` **and** result delivery finishes (acked or 2-minute timeout) does the server clear active match state and report `Idle` (or exit cleanly if `Draining`).
  - **Primary drain trigger**: existing stdin server-ops command **`drain`** sets `ServerPoolStatus::Draining` (OS `SIGTERM` hook added only if verified safe under Godot 4.4 headless; Phase 12 Compose docs will specify `stop_grace_period` > max match duration).

#### C. Client UI Shell (`ui_state.rs`, `menu_shell.rs`, `hud_controller.rs`, `settings_store.rs`)
- **Token Persistence (`user://auth.cfg`)**: Stores registered account `{ access_token, refresh_token, account_id, username, display_name }` separately from `user://settings.cfg`; automatically refreshes expired access tokens via `POST /api/v1/auth/refresh` on startup/401, and wipes `user://auth.cfg` on Sign Out (sending `POST /api/v1/auth/logout` for the current refresh token, plus an optional "Sign Out Everywhere" button). Guest access + guest refresh tokens remain **in memory only**.
- **Plaintext `http://` Credential Guard**: Before sending `register` or `login` credentials over a non-loopback `http://` backend URL, the Sign-In/Register modal displays an explicit plaintext-HTTP warning and refuses submission unless the user confirms or switches to `https://`.
- **Home Screen Account / Profile Bar & Rejoin Banner** *(non-blocking — no forced login wall)*:
  - Signed out: compact status + **Play as Guest** and **Sign In / Register** buttons.
  - Signed in: `display_name` (+ `[GUEST]` badge if guest), persistent **`W/L` and `K/D`** stats (for registered accounts), **Refresh**, and **Sign Out** (+ **Sign Out Everywhere**).
  - **Rejoin Match Banner/Button**: Whenever signed in and `/matchmaking/status` returns `QueueState::InMatchRejoin` (e.g. after an unexpected disconnect), both Home and Play screens surface a prominent **"Rejoin Match"** button that immediately connects with the re-issued Join Ticket.
  - **Sign In / Register Modal**: Sign In / Register toggle (`username`, `password`, optional `display_name`) with inline error/rate-limit feedback.
- **Play Screen — 4 Clean Workflows**:
  1. **Matchmaking Queue**: pick Mode + Region → **Find Match** (auto-signs in as Guest if signed out) → polls `/matchmaking/status` every `1.5 s` showing `Searching (queued: N, Xs)` → `Match Found — Preparing server...` → on `Matched`, passes `join_ticket` to `NetworkManager` and auto-connects to `public_host:public_port`!
  2. **Server Browser**: **Refresh Servers** (`GET /api/v1/servers`) listing name, region, map, mode, players, status, and compatibility badge (incompatible `protocol_version` / `weapon_content_hash` greyed out). Clicking **[JOIN]** calls `POST /api/v1/servers/{server_id}/join` when `requires_ticket = true` (or connects directly if open).
  3. **Host Local Match**: existing map/mode/port Host & Play unchanged.
  4. **Direct Connect**: existing `IP:Port` join unchanged.
- **Backend URL Setting**: Configurable in `Settings → Controls` / `user://settings.cfg` / `--backend-url=...` (defaulting to build-time `TRIGGER_DEFAULT_BACKEND_URL` or `http://127.0.0.1:8080`).

---

## 4. Implementation Breakdown (Vertical TDD Units)

1. **Unit 1 — `trigger_core` Ticket Crypto, Schemas, Protocol v12, `PeerGuard` & `MatchController` Hooks**:
   - Add `ticket_crypto.rs` (SHA-256, HMAC-SHA256, constant-time verify, `JoinTicketClaims` with `TicketKind::Matchmade`/`Lobby` sign/verify with `±30 s` skew) and `control_plane.rs`.
   - Extend `MatchController` (`match_state.rs`): `MatchEndReason { ScoreLimit, TimeLimit, Forfeit }`, `set_pending_reconnect_slots`, and `restore_peer_stats`.
   - Bump `PROTOCOL_VERSION = 12` preserving `weapon_content_hash: u64` + adding `join_ticket: String` (noting `.afps` v11 demo incompatibility).
   - Wire ticket validation directly into `PeerGuard::handle_hello`.
   - Extend `ServerConfig` (`--backend-url`, `--backend-ca-file`, `--public-host`, `--public-port`, `--region`, `--server-id`, `--require-ticket`, `--public-lobby`, `*_FILE` secrets) & `UserSettings` (`backend_url`).
   - Unit tests: RFC SHA-256/HMAC vectors, `Matchmade` vs `Lobby` ticket enforcement, reconnect grace keeping 1v1 alive, `restore_peer_stats`, `MatchEndReason::Forfeit`, Protocol v12 round-trip, `PeerGuard::handle_hello`, and config parsing.
2. **Unit 2 — `crates/trigger_backend` Service & SQLite WAL Store**:
   - Create `crates/trigger_backend` (`traits.rs`, `sqlite_store.rs`, `memory_store.rs`, `auth.rs`, `allocator.rs`, `matchmaker.rs`, `rate_limit.rs`, `http_server.rs`, `main.rs`).
   - Implement Argon2id + HS256 JWT (1 h, strict `alg == "HS256"`) + rotating SHA-256 refresh tokens (30 d, single-token logout + reuse family revocation), stateless Guest JWT + in-memory refresh, fail-closed non-loopback secret & `public_host` checks + `*_FILE`, `8 KiB` header / `64 KiB` `.take()` body / `Transfer-Encoding` rejection, per-server registration tokens (`registered_servers`), group-sized two-phase allocation (`match_assignments`), `10 s` queue TTL, `cancel_match_id`, `POST /matches/{id}/cancel` priority requeue, `Forfeit` anti-farming rule, `Unreported` cleanup, `Draining`, `/healthz` + `/readyz`, JSONL logs, and `SIGTERM` WAL checkpoint.
   - Integration tests covering every REST route, SQLite persistence across restarts, refresh-token reuse revocation, non-routable `public_host` rejection, forfeit anti-farming, `Unreported` cleanup, queue TTL, version-hash mismatch filtering, rate-limiting (`429`), and fail-closed startup.
3. **Unit 3 — `trigger_godot` `HTTPRequest` Bridge & Client UI**:
   - Add non-blocking `backend_http.rs` using Godot `HTTPRequest` (native TLS + `--backend-ca-file` trusted CA bundle).
   - Wire dedicated server registration, heartbeats, `switch_map_and_mode`, `60 s` match-start deadline, `cancel_match_id`, `add_peer_with_team`, `restore_peer_stats`, account dedupe, `30 s` reconnect grace + per-account result ledger, `EnteredPostMatch` 2-minute exponential-backoff result upload, `ReturnedToWarmup` peer kick → `Idle`, and stdin `drain` command.
   - Wire `user://auth.cfg` token storage + auto-refresh, plaintext-HTTP credential guard, Home Account/Profile Bar, **"Rejoin Match"** banner/button, Sign-In/Register modal, Play Matchmaking Queue (`Searching` → `Preparing` → `Matched` → auto-connect), and Server Browser (with compatibility gating + `/servers/{id}/join`).
   - Update [`docs/FORKING.md`](../FORKING.md) covering `trigger_backend` traits, Caddy/nginx TLS proxy setup, SQLite WAL backups, NTP requirement, `drain` + Docker `stop_grace_period`, and Ed25519 ticket upgrade path.

---

## 5. Verification Plan

1. **Automated Rust Gate**:
   - `cargo test --workspace` (all `trigger_core`, `trigger_content`, and `trigger_backend` unit + HTTP integration tests green).
   - `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings).
   - `cargo build --workspace` (`trigger_backend` binary + `libtrigger_godot.so`).
2. **Independent Code Review Loop**:
   - `fd-simplify` + skeptical adversarial `fd-review` auditing Argon2id/JWT/refresh-token-family/HMAC-ticket security, SQLite parameterization & WAL lifecycle, two-phase allocation & reconnect-grace state machines, HTTP body/header limits, rate limiting, and Godot `HTTPRequest` non-blocking safety.
3. **Live Multi-Process Deployment-Realistic Verification (`fd-verify`)**:
   - **TLS Reverse Proxy with Custom CA**: Run `trigger_backend` bound to `127.0.0.1` behind a local TLS proxy (Caddy `tls internal` or local CA proxy) and pass `--backend-ca-file=<ca.pem>` to verify client + server `HTTPRequest` succeed over `https://` with full certificate verification enabled (and reject untrusted CAs).
   - **Remapped Public UDP Port**: Verify a dedicated server with `--port=17791 --public-port=<remapped>` advertises `public_host:public_port` cleanly through heartbeats, Server Browser, and join tickets.
   - **Full E2E Matchmaking Loop**: Boot `trigger_backend` (SQLite file) + headless dedicated server (`--require-ticket`) + 2 rendered Godot 4.4.1 clients (`1280×720`, OpenGL3):
     1. Client 1 registers a persistent account; Client 2 signs in as Guest (verify zero Guest row written in `accounts`).
     2. Server Browser lists the live `Idle` server with compatible version badge; test `/servers/{id}/join` `TicketKind::Lobby` ticket issuance.
     3. Both queue into Matchmaking → verify two-phase `Queued → Preparing → Matched` → auto-connect with signed join tickets → verify `add_peer_with_team` in TDM.
     4. Play to win condition → verify `EnteredPostMatch` posts `MatchResultReport`, `ReturnedToWarmup` kicks peers back to lobby, server returns to `Idle` (`player_count == 0`), Client 1's profile updates (`1W / 0L`, `1K / 0D`), and stats persist across `trigger_backend` restart.
   - **Failure, Rejoin & Resilience Cases**:
     - **1v1 disconnect & rejoin within grace**: Player disconnects mid-1v1 after scoring → match stays `Live` during `30 s` grace → clicks **"Rejoin Match"** → `restore_peer_stats` restores kills/deaths/score → match continues normally with zero abandon.
     - **Match-start no-show deadline**: 1 of 2 matched players connects, other never connects → after `60 s` deadline, server cancels match (no stats), kicks present player, priority-requeues them, and returns to `Idle`.
     - **Player rage-quit past grace**: Player disconnects and stays gone past `30 s` grace → `MatchEndReason::Forfeit`, leaver recorded as `abandoned = true` (loss), remaining player awarded no farmable forfeit win.
     - **`kill -9` dedicated server mid-match**: Server reaped after heartbeat timeout, stale assignment cleaned up, no corrupt stats written.
     - **Kill queued client mid-queue**: Queue entry evicted after `10 s` poll TTL without reserving a server.
     - **Restart `trigger_backend` mid-match / during result upload**: Exponential backoff retries deliver `MatchResultReport` once backend is back up; persisted SQLite `match_assignments` + `registered_servers` accept it without `401`.
     - **Duplicate ticket connect**: Second client connects with same `account_id` ticket → server dedupes by replacing/kicking stale peer.
     - **Graceful drain**: Stdin `drain` command transitions server to `Draining`, finishes active match + result delivery, then exits cleanly.
   - **Abuse Cases**:
     - `POST /api/v1/matches/{fake_id}/result` or wrong `server_id` or unissued participant → `403`/`404`/`400`.
     - Reusing a rotated refresh token → revokes entire token family and returns `401`.
     - Brute-force login flood → `429 Too Many Requests` without starving `/healthz` or `/servers/heartbeat`.
     - Starting `trigger_backend --bind=0.0.0.0:8080` without explicit secrets → refuses to start; registering with omitted/non-routable `public_host` on non-loopback backend → `400 Bad Request`.
     - Oversized `> 64 KiB` body → `413 Payload Too Large`; `Transfer-Encoding` header → rejected.
   - **Visual Proof**: Capture crisp `1280×720` screenshots of Home Account/Profile Bar, **"Rejoin Match"** banner, Sign-In/Register modal, Play Matchmaking Queue (`Searching` / `Preparing`), Server Browser (with compatibility badge), and updated Post-Match Profile stats.
