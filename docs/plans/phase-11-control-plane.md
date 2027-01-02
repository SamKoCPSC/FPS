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
- **SHA-256** (FIPS 180-4) and **HMAC-SHA256** (RFC 2104) with constant-time comparison (`constant_time_eq`).
- **Signed Join Tickets (`JoinTicketClaims`)**:
  - Fields: `ticket_id`, `account_id`, `display_name`, `server_id`, `match_id`, `map_id`, `mode_id`, `team_hint` (`TeamId`), `is_guest` (`bool`), `iat_unix`, `exp_unix`.
  - Compact base64url-encoded payload + `.` + HMAC-SHA256 signature (`TRIGGER_TICKET_SECRET`), capped to `<= 512` bytes so it fits cleanly inside ENet `ClientMessage::Hello`.
  - Verified locally by `trigger_godot` dedicated servers inside **`PeerGuard::handle_hello`** with **`±30 s` clock-skew leeway** (deployment docs require NTP sync across hosts).
  - **Trust-boundary note**: In v1 self-hosted deployments, `TRIGGER_TICKET_SECRET` is a symmetric secret shared across game servers (meaning a compromised game server could forge tickets for another server). Forks running untrusted/community game servers should upgrade `JoinTicket` verification to asymmetric **Ed25519** (backend holds private key; game servers hold public key) or per-server HMAC keys.
- **No CSPRNG in `trigger_core`**: All randomness (salts, refresh tokens, `match_id`, `ticket_id`, per-server registration tokens) lives exclusively in `trigger_backend` using `getrandom`.

#### B. Control-Plane Domain Types (`crates/trigger_core/src/control_plane.rs`)
- `ServerPoolStatus`: `Idle`, `Reserved`, `InMatch`, `Draining`.
- `MatchAssignment`: `match_id`, `map_id`, `mode_id`, `expected_accounts: Vec<String>`, `assigned_at_unix`.
- `QueueState`: `Idle`, `Queued`, `Preparing` *(two-phase server confirmation in progress)*, `Matched`.
- `PlayerProfileStats`: `account_id`, `username`, `display_name`, `is_guest`, `wins`, `losses`, `abandons`, `kills`, `deaths`, `matches_played`, `recent_matches: Vec<RecentMatchSummary>`.
- `MatchResultReport` & `MatchParticipantResult`: `match_id`, `server_id`, `map_id`, `mode_id`, `winner_account_id`, `winner_team_id`, `duration_sec`, `ended_by_forfeit: bool`, `participants: Vec<MatchParticipantResult>` (where each participant includes `account_id`, `display_name`, `is_guest`, `team_id`, `kills`, `deaths`, `score`, `won`, `abandoned`).
- `PublicServerInfo`: `server_id`, `server_name`, `region`, `public_host`, `public_port`, `status`, `map_id`, `mode_id`, `player_count`, `max_players`, `protocol_version`, `weapon_content_hash_hex`, `requires_ticket`.

#### C. Protocol v12 & `PeerGuard::handle_hello` (`protocol.rs`, `peer_guard.rs`)
- Bump `PROTOCOL_VERSION` from **`11` → `12`** (preserving `weapon_content_hash: u64` from `main` @ `50e9744`).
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
- Extend **`PeerGuard::handle_hello`** (pure core, unit-testable) to accept an optional `TicketValidationContext { ticket_secret, server_id, expected_match_id, expected_accounts, allow_rejoin_in_match, now_unix }` and return `HandshakeResult::Accepted { display_name, account_id: Option<String>, team_hint: Option<TeamId>, is_guest: bool }`:
  - Validates `protocol_version`, `sim_tick_rate`, `weapon_content_hash`, and server capacity.
  - When ticket validation is active (`--require-ticket` or active `MatchAssignment`), verifies HMAC signature, `±30 s` skewed expiry, `server_id`, `match_id`, and (for matchmade assignments) `account_id ∈ expected_accounts`.
  - Binds the authoritative `account_id`, `display_name`, and `team_hint` from the signed ticket (ignoring untrusted client-claimed `player_name`).

#### D. Server & Client Config Extensions
- `ServerConfig` ([`crates/trigger_core/src/server_ops.rs`](../../crates/trigger_core/src/server_ops.rs)): add optional `[control_plane]` fields and env/CLI overrides:
  - `--backend-url=<https://...>` / `TRIGGER_BACKEND_URL` (default `None` — standalone/LAN open mode)
  - `TRIGGER_BACKEND_SECRET` / `TRIGGER_BACKEND_SECRET_FILE` (bootstrap registration secret; **env or `*_FILE` strongly recommended over CLI flags** so secrets do not leak in `ps` / `/proc`)
  - `TRIGGER_TICKET_SECRET` / `TRIGGER_TICKET_SECRET_FILE` (join-ticket verification secret)
  - `--public-host=<ip_or_dns>` (optional; if omitted, backend falls back to heartbeat source IP and logs a loud warning)
  - `--public-port=<u16>` (defaults to `--port`; required when NAT or Docker publishes UDP on a different external port than the container listen port)
  - `--region=<slug>` (default `local`)
  - `--server-id=<id>` (stable per-server ID; generated if omitted)
  - `--require-ticket` (requires signed join ticket on `Hello` even outside matchmaker assignments)
  - `--public-lobby` (lists server in public Server Browser when `Idle`/open)
- `UserSettings` ([`crates/trigger_core/src/settings.rs`](../../crates/trigger_core/src/settings.rs)):
  - Add persisted `backend_url: String` (defaulting to build/export-time `TRIGGER_DEFAULT_BACKEND_URL` if set, otherwise `http://127.0.0.1:8080`, sanitized to `http://` or `https://`).
  - **Separate auth token storage**: access + refresh tokens are persisted in **`user://auth.cfg`** (never in `user://settings.cfg`) and wiped completely on Sign Out.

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
    fn consume_refresh_token(&self, token_hash: &str, now_unix: u64) -> Result<Option<RefreshTokenRecord>, StoreError>;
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
    fn logout(&self, account_id: &str) -> Result<(), AuthError>;
    fn create_guest(&self, display_name: Option<&str>) -> Result<AuthSession, AuthError>;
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
    fn confirm_or_cancel_stale_allocations(&self, now_unix: u64);
    fn complete_match(&self, match_id: &str, server_id: &str) -> bool;
}
```

#### C. Persistence — SQLite WAL (`SqliteStore`, `rusqlite` bundled)
- Runs `PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;` on startup.
- Tables (idempotent schema migrations on startup):
  - `accounts (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, display_name TEXT NOT NULL, password_hash TEXT NOT NULL, created_at INTEGER NOT NULL)` — **registered accounts only**; Guests are **stateless** (signed JWT only, zero DB rows, rate-limited).
  - `refresh_tokens (token_hash TEXT PRIMARY KEY, account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, expires_at INTEGER NOT NULL, revoked INTEGER NOT NULL DEFAULT 0)` — opaque CSPRNG refresh tokens stored as SHA-256 hashes, rotated on refresh and revoked on logout.
  - `registered_servers (server_id TEXT PRIMARY KEY, token_hash TEXT NOT NULL, registered_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL)` — persists per-server registration token hashes across backend restarts so in-flight matches can still submit heartbeats and `MatchResultReport` without `401`.
  - `match_assignments (match_id TEXT PRIMARY KEY, server_id TEXT NOT NULL, map_id TEXT NOT NULL, mode_id INTEGER NOT NULL, expected_accounts_json TEXT NOT NULL, state TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)` — persists every backend-issued match across backend restarts (`Pending` → `Reserved` → `InMatch` → `Finalized` | `Cancelled`).
  - `matches (id TEXT PRIMARY KEY REFERENCES match_assignments(match_id), server_id TEXT NOT NULL, map_id TEXT NOT NULL, mode_id INTEGER NOT NULL, winner_account_id TEXT, winner_team_id INTEGER NOT NULL, duration_sec INTEGER NOT NULL, ended_by_forfeit INTEGER NOT NULL, finished_at INTEGER NOT NULL)`
  - `match_participants (match_id TEXT NOT NULL REFERENCES matches(id), account_id TEXT NOT NULL, display_name TEXT NOT NULL, is_guest INTEGER NOT NULL, team_id INTEGER NOT NULL, kills INTEGER NOT NULL, deaths INTEGER NOT NULL, score INTEGER NOT NULL, won INTEGER NOT NULL, abandoned INTEGER NOT NULL, PRIMARY KEY (match_id, account_id))`
- **Match Result Validation & Idempotency**:
  - `POST /api/v1/matches/{match_id}/result` checks that `match_id` exists in `match_assignments`, is not already `Finalized`/`Cancelled`, `report.server_id == assignment.server_id`, and every participant `account_id` is in `assignment.expected_accounts`.
  - Duplicate posts for an already-finalized `match_id` return `200 OK` (idempotent no-op) without double-counting stats; unknown `match_id`, mismatched `server_id`, or unissued participants return `403`/`404`/`400`.
  - Only **backend-issued matchmade matches** record persistent profile stats (public server-browser lobbies do not record stats).
  - If `duration_sec < min_valid_match_sec` (default `15 s`) and `ended_by_forfeit == true`, the leaver still receives `abandoned = 1` (counted as a loss), while remaining players are not awarded farmable forfeit wins.
- **SQLite Backup & Shutdown**:
  - Document online WAL-safe backups (`sqlite3 trigger_backend.db ".backup /backups/trigger_backend.db"` or container volume snapshots).
  - Handle `SIGINT`/`SIGTERM` gracefully: stop accepting new HTTP requests, drain in-flight handlers, and run `PRAGMA wal_checkpoint(TRUNCATE)`.

#### D. Two-Phase Matchmaking, Warm Server Pool & Lifecycle State Machine
1. **Server Registration & Per-Server Session Token**:
   - Dedicated server calls `POST /api/v1/servers/register` with bootstrap `X-Trigger-Server-Secret` + `server_id` + advertised `public_host`/`public_port` + `protocol_version` + `weapon_content_hash`.
   - Backend binds `server_id` to a newly minted CSPRNG `server_token` (stored SHA-256 hashed in SQLite `registered_servers`, preventing another caller with the bootstrap secret from hijacking a live `server_id` until its heartbeat expires or it drains cleanly, while surviving backend restarts) and returns `{ server_token }`. Subsequent heartbeats and match results authenticate with `X-Trigger-Server-Id` + `X-Trigger-Server-Token`.
2. **Version & Content-Hash Filtering**:
   - Heartbeats and `POST /api/v1/matchmaking/queue` both include `protocol_version` and `weapon_content_hash_hex`.
   - Matchmaker only pairs players and allocates `Idle` servers whose `(protocol_version, weapon_content_hash_hex)` match identically.
   - Server Browser returns compatibility metadata so clients disable/tag incompatible servers before attempting ENet connect.
3. **Two-Phase Allocation (Eliminates Pre-Assignment Connect Races)**:
   - Idle servers heartbeat every **`1 s`**; busy servers (`Reserved`/`InMatch`/`Draining`) heartbeat every **`5 s`** (and immediately on state transitions).
   - **Phase 1 (`Pending` / Client sees `Preparing`)**: When `queued.len() >= mm_min_players` (default `2`) for a compatible `(mode_id, region, protocol_version, weapon_content_hash)`, matchmaker selects an `Idle` server with **`player_count == 0`** (never picks a `Draining` or occupied server), inserts a `Pending` row into `match_assignments` (SQLite), and holds the players in `QueueState::Preparing`.
   - **Phase 2 (`Reserved` / Client sees `Matched`)**: On the server's next heartbeat (~1 s), the server receives `MatchAssignment`, calls `switch_map_and_mode`, arms ticket enforcement, and confirms `status = Reserved, active_match_id = match_id`. Only upon this confirmation does the backend update `match_assignments.state = Reserved`, mint per-player signed Join Tickets (`ttl = 90 s`), and return `QueueState::Matched` to clients!
4. **Server-Authoritative Lifecycle, Cancelation & Rejoin**:
   - **Server is source of truth** for its own status (`Idle` / `Reserved` / `InMatch` / `Draining`).
   - Dedicated server transitions `Reserved → InMatch` on the **first authenticated ticketed player connect** (not waiting for `Live`).
   - If a `Pending`/`Reserved` assignment expires (e.g., `10 s` unconfirmed `Pending` or `45 s` `Reserved` with zero connects), the backend marks it `Cancelled`, emits `cancel_match_id` in the server's next heartbeat response, and re-queues any still-polling players cleanly.
   - **Active-Match Rejoin**: If a player disconnects mid-match, polling `GET /api/v1/matchmaking/status` while their `match_id` is still `InMatch` re-issues a fresh 90 s Join Ticket so they can reconnect without hitting expiry.
   - **Queue Liveness TTL**: Queued players who stop polling `/matchmaking/status` for **`> 10 s`** (e.g., client crash) are automatically evicted from the queue before they can reserve a server. Uncollected `Matched` entries whose ticket expires without connect are cleaned up and remaining peers returned to queue.
   - **Post-Match Teardown & Draining**: On a matchmade server, once `PostMatch` ends, the server **posts `MatchResultReport`**, then **kicks all connected peers** with `"Match finished — returning to lobby."`, clears active match state, and **only when `player_count == 0`** reports `Idle` (or exits cleanly if `Draining` was requested via `SIGTERM` / admin command).

#### E. HTTP/1.1 REST Surface (`/api/v1/...`)

| Method & Path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | None | Liveness probe (`200 OK`) |
| `GET /readyz` | None | Readiness probe (verifies SQLite writable + secrets configured; `200` or `503`) |
| `POST /api/v1/auth/register` | None *(IP rate-limited)* | Register persistent account (`Argon2id` hash) → access JWT (1 h) + refresh token (30 d) |
| `POST /api/v1/auth/login` | None *(IP rate-limited)* | Authenticate account → access JWT + refresh token |
| `POST /api/v1/auth/refresh` | Refresh token *(IP rate-limited)* | Rotate refresh token → fresh access JWT + new refresh token |
| `POST /api/v1/auth/logout` | Bearer JWT | Revoke all refresh tokens for account |
| `POST /api/v1/auth/guest` | None *(IP rate-limited)* | Issue stateless guest access JWT (1 h, `is_guest = true`, zero DB row) |
| `GET /api/v1/profile/me` | Bearer JWT | Fetch profile, `wins`, `losses`, `abandons`, `kills`, `deaths`, recent matches |
| `POST /api/v1/matchmaking/queue` | Bearer JWT | Join queue (`mode_id`, `region`, `protocol_version`, `weapon_content_hash_hex`) |
| `GET /api/v1/matchmaking/status` | Bearer JWT | Poll state (`Idle` / `Queued` / `Preparing` / `Matched` + join ticket, or active-match rejoin ticket) |
| `DELETE /api/v1/matchmaking/queue` | Bearer JWT | Leave matchmaking queue |
| `GET /api/v1/servers` | None | List healthy public servers (with `protocol_version` & `weapon_content_hash_hex`) |
| `POST /api/v1/servers/{server_id}/join` | Bearer JWT | Issue short-lived lobby Join Ticket for joining an open/public Server Browser lobby |
| `POST /api/v1/servers/register` | `X-Trigger-Server-Secret` | Register dedicated server, bind `server_id`, return per-server `server_token` |
| `POST /api/v1/servers/heartbeat` | `X-Trigger-Server-Id` + `X-Trigger-Server-Token` | Report pool status, confirm `Reserved`/`InMatch`, receive `MatchAssignment` or `cancel_match_id` |
| `POST /api/v1/matches/{match_id}/result` | `X-Trigger-Server-Id` + `X-Trigger-Server-Token` | Submit verified per-account `MatchResultReport` → persist stats |

#### F. Security, Rate-Limiting & Fail-Closed Configuration
- **Fail-closed startup**: Default bind is **`127.0.0.1:8080`**. If bound to any non-loopback address (`0.0.0.0`, LAN IP, etc.), `trigger_backend` **refuses to start** unless `TRIGGER_JWT_SECRET`, `TRIGGER_TICKET_SECRET`, and `TRIGGER_BACKEND_SECRET` (or their `*_FILE` variants) are all explicitly provided and `>= 32` bytes. (On loopback dev mode, explicit secrets or dev-mode env flags are still required for multi-process ticket verification, with clear startup logs.)
- **Secrets via env or `*_FILE`**: `TRIGGER_JWT_SECRET` / `TRIGGER_JWT_SECRET_FILE`, `TRIGGER_TICKET_SECRET` / `TRIGGER_TICKET_SECRET_FILE`, `TRIGGER_BACKEND_SECRET` / `TRIGGER_BACKEND_SECRET_FILE`.
- **Reverse-Proxy IP Rate Limiting & Argon2 Semaphore**:
  - Per-IP sliding-window rate limiter on `/api/v1/auth/*` (returning `429 Too Many Requests`), trusting `X-Forwarded-For` **only** when the TCP peer IP is in `--trusted-proxies` (default `127.0.0.1,::1`).
  - Dedicated bounded **Argon2 concurrency semaphore** (e.g., max 4 concurrent password hashes) separate from HTTP worker threads so login floods return `429`/`503` immediately instead of starving `/healthz`, `/servers/heartbeat`, or `/matchmaking/status`.
- **Structured JSONL Logging**: Emit structured JSON logs for requests, auth events, allocations, cancellations, and match results (matching Trigger's server ops JSONL style).

---

### 3.3 `crates/trigger_godot` Dedicated Server & Client Integration

#### A. Non-Blocking TLS HTTP Bridge via Godot `HTTPRequest` (`crates/trigger_godot/src/backend_http.rs`)
- Wraps Godot's native `HTTPRequest` nodes (non-blocking, full TLS `https://` support via Godot's bundled mbedTLS + root certificates, zero Rust TLS crate overhead) for both client UI calls and dedicated-server heartbeats/result posts.
- Dedicated server maintains a tiny pool of `HTTPRequest` children (registration/heartbeat + result upload) so heartbeats never block result posts or the 64 Hz physics loop.

#### B. Dedicated Server Control-Plane Bridge (`game_world.rs`, `network_manager.rs`)
- On startup (when `--backend-url` is configured):
  - Calls `POST /api/v1/servers/register` to acquire its per-server `server_token`, then sends heartbeats (`1 s` while `Idle`, `5 s` while `Reserved`/`InMatch`/`Draining`).
- On receiving a `MatchAssignment`:
  - Calls **`switch_map_and_mode(&assignment.map_id, assignment.mode_id)`** ([`game_world.rs:3555`](../../crates/trigger_godot/src/game_world.rs#L3555)), arms `TicketValidationContext` for `PeerGuard::handle_hello`, initializes an empty per-`account_id` match ledger, sets server status to `Reserved`, and immediately sends a confirmation heartbeat (completing Phase 2 of two-phase allocation).
- On receiving `cancel_match_id`:
  - If matching the current `Reserved` assignment, clears assignment, kicks any stray peers, and returns to `Idle`.
- On ENet `ClientMessage::Hello`:
  - Delegates validation directly to **`PeerGuard::handle_hello`** (Protocol v12, `weapon_content_hash`, and HMAC ticket verification).
  - **Account Deduplication**: If `account_id` is already connected on an older `peer_id`, kicks the stale peer (`"Signed in from another connection."`) and binds the new peer cleanly.
  - **Team Assignment**: Uses **`MatchController::add_peer_with_team(peer_id, PeerRole::Active, team_hint)`** ([`match_state.rs:901`](../../crates/trigger_core/src/match_state.rs#L901)) when a ticket carries a team hint, falling back to `add_peer_auto_team` in open mode.
  - Transitions server status `Reserved → InMatch` on the **first authenticated ticketed connect**.
- **Per-`account_id` Match Ledger (Survives Disconnects & Rejoins)**:
  - Tracks `{ account_id, display_name, is_guest, team_id, kills, deaths, score, currently_connected, ever_abandoned }` across the entire match independently of `MatchController::remove_peer`.
  - If a player reconnects with a fresh rejoin ticket, their ledger entry restores seamlessly onto the new `peer_id`.
  - Players disconnected at match end are reported with `abandoned = true` (counted as a loss).
- **Post-Match Teardown & Graceful Draining**:
  - When `PostMatch` starts on a matchmade server, posts `MatchResultReport` once (retried up to 3× on transient 5xx/timeout; idempotent on backend).
  - When `PostMatch` timer finishes (or all peers disconnect), kicks all remaining peers (`"Match finished — returning to lobby."`), resets active match state, and reports `Idle` only once `player_count == 0` (or exits cleanly if `Draining`).

#### C. Client UI Shell (`ui_state.rs`, `menu_shell.rs`, `hud_controller.rs`, `settings_store.rs`)
- **Token Persistence (`user://auth.cfg`)**: Stores `{ access_token, refresh_token, account_id, username, display_name, is_guest }` separately from `user://settings.cfg`; automatically refreshes expired access tokens via `POST /api/v1/auth/refresh` on startup/401, and wipes `user://auth.cfg` on Sign Out.
- **Home Screen Account / Profile Bar** *(non-blocking — no forced login wall)*:
  - Signed out: compact status + **Play as Guest** and **Sign In / Register** buttons.
  - Signed in: `display_name` (+ `[GUEST]` badge if guest), persistent **`W/L` and `K/D`** stats (for registered accounts), **Refresh**, and **Sign Out**.
  - **Sign In / Register Modal**: Sign In / Register toggle (`username`, `password`, optional `display_name`) with inline error/rate-limit feedback.
- **Play Screen — 4 Clean Workflows**:
  1. **Matchmaking Queue**: pick Mode + Region → **Find Match** (auto-signs in as Guest if signed out) → polls `/matchmaking/status` every `1.5 s` showing `Searching (queued: N, Xs)` → `Match Found — Preparing server...` → on `Matched`, passes `join_ticket` to `NetworkManager` and auto-connects to `public_host:public_port`!
  2. **Server Browser**: **Refresh Servers** (`GET /api/v1/servers`) listing name, region, map, mode, players, status, and compatibility badge (incompatible `protocol_version` / `weapon_content_hash` greyed out). Clicking **[JOIN]** calls `POST /api/v1/servers/{server_id}/join` when `requires_ticket = true` (or connects directly if open).
  3. **Host Local Match**: existing map/mode/port Host & Play unchanged.
  4. **Direct Connect**: existing `IP:Port` join unchanged.
- **Backend URL Setting**: Configurable in `Settings → Controls` / `user://settings.cfg` / `--backend-url=...` (defaulting to build-time `TRIGGER_DEFAULT_BACKEND_URL` or `http://127.0.0.1:8080`).

---

## 4. Implementation Breakdown (Vertical TDD Units)

1. **Unit 1 — `trigger_core` Ticket Crypto, Schemas, Protocol v12 & `PeerGuard`**:
   - Add `ticket_crypto.rs` (SHA-256, HMAC-SHA256, constant-time verify, `JoinTicketClaims` sign/verify with `±30 s` skew) and `control_plane.rs`.
   - Bump `PROTOCOL_VERSION = 12` preserving `weapon_content_hash: u64` + adding `join_ticket: String`.
   - Wire ticket validation directly into `PeerGuard::handle_hello`.
   - Extend `ServerConfig` (`--backend-url`, `--public-host`, `--public-port`, `--region`, `--server-id`, `--require-ticket`, `--public-lobby`, `*_FILE` secrets) & `UserSettings` (`backend_url`).
   - Unit tests: RFC SHA-256/HMAC vectors, ticket expiry/skew/tamper/server-mismatch/match-mismatch rejection, Protocol v12 round-trip, `PeerGuard::handle_hello` ticket enforcement, and config parsing.
2. **Unit 2 — `crates/trigger_backend` Service & SQLite WAL Store**:
   - Create `crates/trigger_backend` (`traits.rs`, `sqlite_store.rs`, `memory_store.rs`, `auth.rs`, `allocator.rs`, `matchmaker.rs`, `rate_limit.rs`, `http_server.rs`, `main.rs`).
   - Implement Argon2id + HS256 JWT (1 h) + rotating SHA-256 refresh tokens (30 d), stateless Guest tokens, fail-closed non-loopback secret checks + `*_FILE`, per-server registration tokens, two-phase allocation with SQLite `match_assignments`, queue poll TTL (`10 s`), `cancel_match_id`, `Draining` status, `/healthz` + `/readyz`, JSONL logs, and `SIGTERM` WAL checkpoint.
   - Integration tests covering every REST route, SQLite persistence across restarts, idempotent/validated result submission, stale server reaping, queue TTL cleanup, version-hash mismatch filtering, rate-limiting (`429`), and fail-closed startup.
3. **Unit 3 — `trigger_godot` `HTTPRequest` Bridge & Client UI**:
   - Add non-blocking `backend_http.rs` using Godot `HTTPRequest` (native TLS).
   - Wire dedicated server registration, heartbeats, `switch_map_and_mode` assignment handling, `cancel_match_id`, `add_peer_with_team`, account dedupe, per-account result ledger (including leavers/abandons), `PostMatch` result upload + peer kick → `Idle`, and `Draining`.
   - Wire `user://auth.cfg` token storage + auto-refresh, Home Account/Profile Bar, Sign-In/Register modal, Play Matchmaking Queue (`Searching` → `Preparing` → `Matched` → auto-connect), and Server Browser (with compatibility gating + `/servers/{id}/join`).
   - Update [`docs/FORKING.md`](../FORKING.md) covering `trigger_backend` traits, Caddy/nginx TLS proxy setup, SQLite WAL backups, NTP requirement, and Ed25519 ticket upgrade path.

---

## 5. Verification Plan

1. **Automated Rust Gate**:
   - `cargo test --workspace` (all `trigger_core`, `trigger_content`, and `trigger_backend` unit + HTTP integration tests green).
   - `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings).
   - `cargo build --workspace` (`trigger_backend` binary + `libtrigger_godot.so`).
2. **Independent Code Review Loop**:
   - `fd-simplify` + skeptical adversarial `fd-review` auditing Argon2id/JWT/refresh-token/HMAC-ticket security, SQLite parameterization & WAL lifecycle, two-phase allocation races, rate limiting, and Godot `HTTPRequest` non-blocking safety.
3. **Live Multi-Process Deployment-Realistic Verification (`fd-verify`)**:
   - **TLS Reverse Proxy**: Run `trigger_backend` bound to `127.0.0.1` behind a local TLS proxy (Caddy/stunnel or self-signed TLS proxy test) and verify client + server `HTTPRequest` work over `https://` as well as loopback `http://`.
   - **Remapped Public UDP Port**: Verify a dedicated server with `--port=17791 --public-port=<remapped>` advertises `public_host:public_port` cleanly through heartbeats, Server Browser, and join tickets.
   - **Full E2E Matchmaking Loop**: Boot `trigger_backend` (SQLite file) + headless dedicated server (`--require-ticket`) + 2 rendered Godot 4.4.1 clients (`1280×720`, OpenGL3):
     1. Client 1 registers a persistent account; Client 2 signs in as Guest (verify zero Guest row written in `accounts`).
     2. Server Browser lists the live `Idle` server with compatible version badge; test `/servers/{id}/join` ticket issuance.
     3. Both queue into Matchmaking → verify two-phase `Queued → Preparing → Matched` → auto-connect with signed join tickets → verify `add_peer_with_team` in TDM.
     4. Play to win condition → verify `PostMatch` posts `MatchResultReport`, kicks peers back to lobby, server returns to `Idle` (`player_count == 0`), Client 1's profile updates (`1W / 0L`, `1K / 0D`), and stats persist across `trigger_backend` restart.
   - **Failure & Resilience Cases**:
     - `kill -9` dedicated server mid-match → server reaped after heartbeat timeout, stale assignment cleaned up, no corrupt stats written.
     - Kill queued client mid-queue → queue entry evicted after `10 s` poll TTL without reserving a server.
     - Restart `trigger_backend` mid-match → persisted SQLite `match_assignments` row survives restart and accepts the server's final `MatchResultReport`.
     - Player rage-quits mid-match → per-account ledger reports `abandoned = true` and records a loss.
     - Second client connects with same `account_id` ticket → server dedupes by replacing/kicking the stale peer; active-match rejoin via `/matchmaking/status` succeeds after initial ticket expiry.
   - **Abuse Cases**:
     - `POST /api/v1/matches/{fake_id}/result` or wrong `server_id` or unissued participant → `403`/`404`/`400`.
     - Brute-force login flood → `429 Too Many Requests` without starving `/healthz` or `/servers/heartbeat`.
     - Starting `trigger_backend --bind=0.0.0.0:8080` without explicit secrets → refuses to start with non-zero exit code.
   - **Visual Proof**: Capture crisp `1280×720` screenshots of Home Account/Profile Bar, Sign-In/Register modal, Play Matchmaking Queue (`Searching` / `Preparing`), Server Browser (with compatibility badge), and updated Post-Match Profile stats.
