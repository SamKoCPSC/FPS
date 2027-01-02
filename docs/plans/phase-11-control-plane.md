# Phase 11 Design & Implementation Plan — Control Plane (`trigger_backend`)

> **Status**: Proposed Plan (awaiting review before implementation)  
> **Target Milestone**: Trigger Phase 11 — Accounts, Matchmaking & Dedicated Server Pool ([`docs/ROADMAP.md`](../ROADMAP.md))

---

## 1. Goals & Architectural Principles

Phase 11 introduces **`crates/trigger_backend`**, an optional, self-hostable control-plane service that connects Trigger desktop clients and headless dedicated servers for **accounts, persistent match statistics, matchmaking queues, signed join tickets, and a public server browser**, while preserving Trigger's core design invariants:

1. **Zero-dependency `trigger_core` remains the single source of truth**: Shared control-plane request/response schemas, pure-Rust cryptography (SHA-256, HMAC-SHA256, PBKDF2-HMAC-SHA256, HS256 JWT, signed Join Tickets), and Protocol v11 wire encoding live in `trigger_core` so `trigger_backend` and `trigger_godot` share identical types and ticket verification with zero drift.
2. **Offline / LAN / Host & Play remains first-class**: No mandatory login wall blocks the Home screen. Direct Connect (`IP:Port`) and local Host & Play continue working out of the box when no backend is running.
3. **Unopinionated Extension Traits**: Accounts (`AuthProvider`), persistence (`AccountStore` / `StatsStore`), and dedicated-server allocation (`ServerAllocator`) sit behind narrow Rust traits with working zero-config defaults so forks can swap in Argon2, Steam/EOS/OAuth, PostgreSQL, or cloud orchestrators (Agones/GameLift) without rewriting clients or game servers.
4. **Fast, Lean, Self-Contained Runtime**: `trigger_backend` uses a bounded multi-threaded Rust HTTP/1.1 JSON server (`std::net::TcpListener`) and system `libsqlite3` (WAL mode, parameterized queries) — avoiding heavy async dependency trees while exposing standard REST `/api/v1/...` JSON endpoints compatible with any HTTP client, `curl`, and Phase 12 `docker-compose.yml` health checks.

---

## 2. System Topology & End-to-End Flow

```text
┌───────────────────────────┐            HTTP/1.1 JSON            ┌─────────────────────────────┐
│   Trigger Client (Godot)  │ ◄─────────────────────────────────► │   trigger_backend (:8080)   │
│                           │  1. Register / Login / Guest (JWT)  │                             │
│ • Account/Profile Bar     │  2. Queue / Status / Server Browser │ • AuthProvider (PBKDF2/JWT) │
│ • Matchmaking Queue UI    │  3. Receives Signed Join Ticket     │ • AccountStore + StatsStore │
│ • Server Browser UI       │                                     │   (SQLite WAL / InMemory)   │
└─────────────┬─────────────┘                                     │ • ServerAllocator (WarmPool)│
              │                                                   └──────────────┬──────────────┘
              │ 4. ENet UDP ClientMessage::Hello (Protocol v11)                  │
              │    carrying `join_ticket`                                        │ 0. Periodic Heartbeats
              ▼                                                                  │    (`Idle` -> `Reserved`
┌───────────────────────────┐                                                    │     -> `InMatch` -> `Idle`)
│ Dedicated Server (Godot)  │ ◄──────────────────────────────────────────────────┘
│                           │  5. Receives `MatchAssignment` (map/mode/roster)
│ • Verifies HMAC JoinTicket│  6. Posts `MatchResultReport` on `PostMatch`
│ • Runs 64 Hz Simulation   │
└───────────────────────────┘
```

---

## 3. Detailed Component Design

### 3.1 `crates/trigger_core` Additions *(Zero External Dependencies)*

#### A. Pure-Rust Crypto & Tickets (`crates/trigger_core/src/auth_crypto.rs`)
- **SHA-256** (FIPS 180-4) and **HMAC-SHA256** (RFC 2104) with constant-time tag verification (`constant_time_eq`).
- **Password Hashing (`Pbkdf2Sha256`)**: PBKDF2-HMAC-SHA256 (`100,000` iterations, 16-byte CSPRNG salt, encoded as `$pbkdf2-sha256$100000$<salt_b64url>$<dk_b64url>`).
- **HS256 JWT (`JwtClaims`)**: `sub` (`account_id`), `name` (`display_name`), `guest` (`bool`), `iat`, `exp`. Signed/verified using `TRIGGER_JWT_SECRET` with strict algorithm check (`alg == "HS256"`), base64url no-pad encoding, and expiration validation.
- **Signed Join Tickets (`JoinTicketClaims`)**:
  - Fields: `ticket_id`, `account_id`, `display_name`, `server_id`, `match_id`, `map_id`, `mode_id`, `team_hint` (`u8`), `iat_unix`, `exp_unix`.
  - Compact base64url-encoded payload + `.` + HMAC-SHA256 signature (`TRIGGER_TICKET_SECRET`), capped to `<= 512` bytes so it fits cleanly inside ENet `ClientMessage::Hello`.
  - Verified directly by `trigger_godot` dedicated servers without needing a round-trip HTTP call on every player connect.

#### B. Control-Plane Schemas (`crates/trigger_core/src/control_plane.rs`)
- `ServerPoolStatus`: `Idle`, `Reserved`, `InMatch`.
- `PlayerProfileStats`: `account_id`, `username`, `display_name`, `is_guest`, `wins`, `losses`, `kills`, `deaths`, `matches_played`, `recent_matches: Vec<RecentMatchSummary>`.
- `MatchAssignment`: `match_id`, `map_id`, `mode_id`, `expected_accounts: Vec<String>`, `assigned_at_unix`.
- `ServerHeartbeatRequest` / `ServerHeartbeatResponse`: reports `server_id`, `server_name`, `public_host`, `port`, `region`, `status`, `map_id`, `mode_id`, `player_count`, `max_players`, `public_lobby`; returns `ok` + optional `MatchAssignment`.
- `MatchResultReport` & `MatchParticipantResult`: `match_id`, `server_id`, `map_id`, `mode_id`, `winner_account_id`, `winner_team_id`, `duration_sec`, `participants: Vec<MatchParticipantResult>`.
- `PublicServerInfo`: read-only projection exposed by `GET /api/v1/servers` (never leaks internal secrets).
- `QueueStatusResponse`: `state` (`Idle`, `Queued`, `Matched`), `mode_id`, `region`, `queued_players`, `wait_sec`, plus optional `MatchedServerTicket { match_id, server_id, host, port, map_id, mode_id, join_ticket }`.

#### C. Protocol v11 (`crates/trigger_core/src/protocol.rs`)
- Bump `PROTOCOL_VERSION` from `10` to `11`.
- Extend `ClientMessage::Hello`:
  ```rust
  ClientMessage::Hello {
      protocol_version: u16,
      sim_tick_rate: u16,
      player_name: String,
      join_ticket: String, // Empty in open LAN / direct-connect mode; <= 512 bytes
  }
  ```
- Enforce strict bounds (`MAX_JOIN_TICKET_BYTES = 512`) and ASCII token validation during decode.

#### D. Server & Client Config Extensions
- `ServerConfig` ([`crates/trigger_core/src/server_ops.rs`](../../crates/trigger_core/src/server_ops.rs)): add optional `[control_plane]` fields and CLI overrides:
  - `--backend-url=<url>` (default `None` — open/standalone mode)
  - `--backend-secret=<token>` (authenticates server heartbeats & match result posts; also readable from `TRIGGER_BACKEND_SECRET`)
  - `--ticket-secret=<secret>` (shared HMAC secret for join ticket verification; also readable from `TRIGGER_TICKET_SECRET`)
  - `--public-host=<ip_or_dns>` (advertised connect address, default `127.0.0.1`)
  - `--region=<slug>` (default `local`)
  - `--server-id=<id>` (auto-generated if omitted)
  - `--require-ticket` (forces signed join ticket verification even without a live match assignment)
  - `--public-lobby` (lists server in public Server Browser when idle/open)
- `UserSettings` ([`crates/trigger_core/src/settings.rs`](../../crates/trigger_core/src/settings.rs)): add persisted `backend_url: String` (default `http://127.0.0.1:8080`, sanitized to `http://` or `https://`).

---

### 3.2 New Crate: `crates/trigger_backend`

Added to root [`Cargo.toml`](../../Cargo.toml) workspace members as both a library (`src/lib.rs`, for integration tests & fork embedding) and binary (`src/main.rs`, `trigger_backend`).

#### A. Pluggable Extension Traits
```rust
pub trait AccountStore: Send + Sync {
    fn create_account(&self, new: NewAccount) -> Result<AccountRecord, StoreError>;
    fn find_by_username(&self, username_lower: &str) -> Result<Option<AccountRecord>, StoreError>;
    fn find_by_id(&self, account_id: &str) -> Result<Option<AccountRecord>, StoreError>;
}

pub trait StatsStore: Send + Sync {
    fn record_match_result(&self, report: &MatchResultReport) -> Result<(), StoreError>;
    fn get_profile_stats(&self, account_id: &str, recent_limit: usize) -> Result<Option<PlayerProfileStats>, StoreError>;
}

pub trait AuthProvider: Send + Sync {
    fn register(&self, req: RegisterRequest) -> Result<AuthSession, AuthError>;
    fn login(&self, req: LoginRequest) -> Result<AuthSession, AuthError>;
    fn create_guest(&self, display_name: Option<&str>) -> Result<AuthSession, AuthError>;
    fn verify_token(&self, bearer_token: &str) -> Result<JwtClaims, AuthError>;
}

pub trait ServerAllocator: Send + Sync {
    fn heartbeat(&self, req: ServerHeartbeatRequest, now_unix: u64) -> ServerHeartbeatResponse;
    fn list_public_servers(&self, now_unix: u64) -> Vec<PublicServerInfo>;
    fn allocate_idle_server(
        &self,
        mode_id: u8,
        region: &str,
        expected_accounts: Vec<String>,
        now_unix: u64,
    ) -> Option<AllocatedServer>;
    fn complete_match(&self, match_id: &str, server_id: &str) -> bool;
}
```

#### B. Persistence — SQLite Default (`SqliteStore`)
- Thin, safe FFI wrapper over system `libsqlite3` using WAL journal mode (`PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;`) and strictly parameterized `sqlite3_bind_*` queries (zero string interpolation).
- Schema (migrated idempotently on startup):
  - `accounts (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, display_name TEXT NOT NULL, password_hash TEXT NOT NULL, is_guest INTEGER NOT NULL, created_at INTEGER NOT NULL)`
  - `matches (id TEXT PRIMARY KEY, server_id TEXT NOT NULL, map_id TEXT NOT NULL, mode_id INTEGER NOT NULL, winner_account_id TEXT, winner_team_id INTEGER NOT NULL, duration_sec INTEGER NOT NULL, finished_at INTEGER NOT NULL)`
  - `match_participants (match_id TEXT NOT NULL, account_id TEXT NOT NULL, display_name TEXT NOT NULL, team_id INTEGER NOT NULL, kills INTEGER NOT NULL, deaths INTEGER NOT NULL, score INTEGER NOT NULL, won INTEGER NOT NULL, PRIMARY KEY (match_id, account_id))`
- Idempotent match result submission (`INSERT OR IGNORE` / duplicate `match_id` guard) so retried server result posts never double-count player W/L or K/D.
- `InMemoryStore` implementing the exact same traits for fast isolated unit tests.

#### C. Matchmaker & Warm Dedicated Server Pool (`WarmPoolAllocator` + `Matchmaker`)
- **Stale server reaping**: Dedicated servers must heartbeat every `5 s`; servers silent for `> 15 s` are evicted from the active pool and browser list.
- **Reservation expiry**: Reserved servers whose match does not transition to `InMatch` within `45 s` automatically revert to `Idle` so abandoned queues never leak capacity.
- **Queue matching**: Groups queued accounts by `(mode_id, region)` (where `region == "any"` matches any healthy idle server). Once `queued.len() >= mm_min_players` (CLI `--mm-min-players`, default **`2`**), reserves an `Idle` server, selects a compatible map from `REGISTERED_MAPS`, generates `match_id`, assigns balanced teams for team modes (`TEAM_ALPHA` / `TEAM_BRAVO`), and mints per-player short-lived signed **Join Tickets** (`ttl = 90 s`).

#### D. HTTP/1.1 REST Surface (`/api/v1/...`)

| Method & Path | Auth | Purpose |
| --- | --- | --- |
| `GET /health` | None | Liveness probe + active server/queue counts (`docker-compose` ready) |
| `POST /api/v1/auth/register` | None | Register persistent account (`username`, `password`, `display_name`) → JWT + profile |
| `POST /api/v1/auth/login` | None | Authenticate existing account → JWT + profile |
| `POST /api/v1/auth/guest` | None | One-click Guest session (`display_name` optional) → signed guest JWT |
| `GET /api/v1/profile/me` | Bearer JWT | Fetch current player profile, `W/L`, `K/D`, and recent matches |
| `POST /api/v1/matchmaking/queue` | Bearer JWT | Enter matchmaking queue (`mode_id`, `region`) |
| `GET /api/v1/matchmaking/status` | Bearer JWT | Poll queue state (`Idle` / `Queued` / `Matched` + signed join ticket) |
| `DELETE /api/v1/matchmaking/queue` | Bearer JWT | Leave matchmaking queue |
| `GET /api/v1/servers` | None | List healthy heartbeating public servers for Server Browser |
| `POST /api/v1/servers/heartbeat` | `X-Trigger-Server-Secret` | Dedicated server registration, status update, and `MatchAssignment` poll |
| `POST /api/v1/matches/{match_id}/result` | `X-Trigger-Server-Secret` | Submit final `PostMatch` scoreboard → persist W/L & K/D, release server |

#### E. Security Guardrails
- Bounded HTTP request headers (`<= 8 KiB`), body size (`<= 64 KiB`), and socket read/write timeouts (`5 s`), plus a fixed worker thread cap (prevents slowloris / unbounded thread spawning).
- Constant-time comparison on `X-Trigger-Server-Secret`, JWT HMAC signatures, and PBKDF2 password hashes.
- Strict username validation (`3..=20` ASCII alphanumeric/`_`/`-`), password minimum length (`>= 8` chars), and sanitized `display_name` (`<= 16` chars).
- Guest accounts cannot overwrite persistent usernames; join tickets are single-match scoped (`server_id`, `match_id`, `exp_unix`) and reject replays after expiry or mismatch.

#### F. Backend CLI & Environment Configuration
- `--bind=0.0.0.0:8080` (`TRIGGER_BIND`)
- `--db-path=./trigger_backend.db` (`TRIGGER_DB_PATH`, or `:memory:` for ephemeral dev/tests)
- `--jwt-secret=...` (`TRIGGER_JWT_SECRET`, auto-generated dev fallback with warning if unset)
- `--ticket-secret=...` (`TRIGGER_TICKET_SECRET`, auto-generated dev fallback with warning if unset)
- `--server-secret=...` (`TRIGGER_BACKEND_SECRET`, auto-generated dev fallback with warning if unset)
- `--mm-min-players=2` (`TRIGGER_MM_MIN_PLAYERS`)

---

### 3.3 `crates/trigger_godot` Dedicated Server & Client Integration

#### A. Non-Blocking HTTP Client (`crates/trigger_godot/src/backend_client.rs`)
- Lightweight pure-Rust HTTP/1.1 client over `std::net::TcpStream` executing requests on dedicated background worker threads and returning typed results via `std::sync::mpsc` channels polled safely on Godot's main loop — **zero main-thread or 64 Hz physics stalls**.

#### B. Dedicated Server Control-Plane Bridge (`game_world.rs` + `network_manager.rs`)
- When `--backend-url` is configured on a dedicated server:
  - Sends heartbeat every `5 s` (and immediately on `Idle`/`InMatch` state changes).
  - On receiving a `MatchAssignment`: switches map/mode via existing `apply_server_map_change` / `MatchController::for_mode`, records active `match_id` and expected account roster, sets pool status to `Reserved`, and enables join-ticket enforcement for that match.
  - On ENet `ClientMessage::Hello`:
    - If ticket verification is active (`--require-ticket` or active `MatchAssignment`), validates `join_ticket` with `verify_join_ticket(ticket, ticket_secret, now_unix, server_id, expected_match_id)`. Rejects missing/invalid/expired/wrong-server/wrong-match tickets cleanly with `Welcome { accepted: false, reason }`.
    - Binds the authenticated `account_id` and authoritative `display_name` (and `team_hint` if assigned) to `sender_id`.
    - Transitions pool status `Reserved → InMatch` once players connect and match enters `Live`.
  - On `PostMatch`: posts `MatchResultReport` (with per-peer `account_id`, kills, deaths, score, winner) to `POST /api/v1/matches/{match_id}/result` once per match, then resets to `Idle` once post-match completes / players disconnect.

#### C. Client UI Shell (`ui_state.rs`, `menu_shell.rs`, `hud_controller.rs`, `settings_store.rs`)
- **Home Screen Account / Profile Bar** *(non-blocking — no forced login wall)*:
  - Signed out: shows compact status + **Play as Guest** and **Sign In / Register** buttons.
  - Signed in: shows `display_name` (+ `[GUEST]` tag if guest), persistent **`W/L` and `K/D`** badge, **Refresh Profile**, and **Sign Out**.
  - **Sign In / Register Modal**: tabs/toggle for Sign In vs. Register (`username`, `password`, optional `display_name`) with inline error/status feedback.
- **Play Screen — 4 Clean Workflows**:
  1. **Matchmaking Queue**: pick Mode + Region → **Find Match** (auto-signs in as Guest if currently signed out) → live `Searching... (queued: N, elapsed: Xs)` + **Cancel** → on `Matched`, automatically sets join ticket on `NetworkManager` and connects to `host:port`!
  2. **Server Browser**: **Refresh Servers** button + scrollable server list (`Name | Region | Map | Mode | Players | Status | [JOIN]`) with one-click join.
  3. **Host Local Match**: existing map/mode/port Host & Play preserved unchanged.
  4. **Direct Connect**: existing `IP:Port` join preserved unchanged.
- **Backend URL Setting**: configurable in `Settings → Controls` (or `user://settings.cfg` `backend_url = ...` / `--backend-url=...` CLI override) so clients can point at local dev or deployed `trigger_backend` instances effortlessly.

---

## 4. Implementation Breakdown (Vertical TDD Units)

1. **Unit 1 — `trigger_core` Crypto, Schemas, Protocol v11 & Config**:
   - Add `auth_crypto.rs` (SHA-256, HMAC-SHA256, PBKDF2-HMAC-SHA256, HS256 JWT, Join Tickets) and `control_plane.rs` (shared structs + JSON codecs).
   - Bump `PROTOCOL_VERSION = 11` (`ClientMessage::Hello { join_ticket }`), extend `ServerConfig` & `UserSettings`.
   - Unit tests covering RFC test vectors, PBKDF2 verification, JWT expiry/tamper rejection, join ticket verification, Protocol v11 round-trip, and `ServerConfig`/`UserSettings` parsing.
2. **Unit 2 — `crates/trigger_backend` Service & SQLite Store**:
   - Create `crates/trigger_backend` workspace crate (`traits.rs`, `sqlite_store.rs`, `memory_store.rs`, `auth.rs`, `allocator.rs`, `matchmaker.rs`, `http_server.rs`, `main.rs`).
   - Integration tests covering all `/api/v1/...` routes, SQLite persistence across restarts, duplicate match result idempotency, stale server reaping, reservation timeout, and invalid auth/secret rejection (`401`/`403`/`400`).
3. **Unit 3 — `trigger_godot` Dedicated Server Bridge & Client UI**:
   - Add non-blocking `backend_client.rs`.
   - Wire dedicated server heartbeats, `MatchAssignment` map/mode switching, ENet `Hello` join-ticket verification, and `PostMatch` result submission in `game_world.rs` / `network_manager.rs`.
   - Wire Account/Profile Bar, Sign-In/Register modal, Matchmaking Queue, and Server Browser into `ui_state.rs`, `menu_shell.rs`, `hud_controller.rs`, and `settings_store.rs`.
   - Update [`docs/FORKING.md`](../FORKING.md) with `trigger_backend` trait swap & deployment instructions.

---

## 5. Verification Plan

1. **Automated Rust Gate**:
   - `cargo test --workspace` (all `trigger_core` + `trigger_backend` unit and HTTP integration tests green).
   - `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings).
   - `cargo build --workspace` (builds `trigger_backend` binary and `libtrigger_godot.so`).
2. **Independent Code Review Loop**:
   - `fd-simplify` + skeptical adversarial `fd-review` auditing cryptography, constant-time checks, SQLite parameterization, HTTP request bounds, ticket replay/expiry, thread-safety, and Godot main-thread non-blocking guarantees.
3. **Live End-to-End Multi-Process Verification (`fd-verify`)**:
   - Boot real `trigger_backend` (backed by a temporary SQLite DB) + 1 headless Godot dedicated server (`--server --backend-url=... --require-ticket`) + 2 rendered Godot 4.4.1 clients (`1280×720`, OpenGL3).
   - Prove the complete loop live:
     1. Client 1 registers a persistent account; Client 2 signs in as Guest (and/or registers a second account).
     2. Both verify the live dedicated server appears in the **Server Browser** (`Idle`).
     3. Both queue into **Matchmaking** (`FFA Deathmatch`), transition `Queued → Matched`, receive signed join tickets, and **auto-connect** to the dedicated server.
     4. Verify an unauthorized/tampered ticket is rejected by the dedicated server (`Welcome { accepted: false }`).
     5. Play to win condition (`score_limit = 1`) → verify `PostMatch` posts results to `trigger_backend` → verify Client 1's persistent profile badge updates (`1W / 0L`, `1K / 0D`) and persists across a `trigger_backend` restart → verify dedicated server returns to `Idle`.
   - Capture crisp `1280×720` visual proof screenshots of the Home Account/Profile Bar, Sign-In/Register modal, Play Matchmaking Queue (`Searching` / `Match Found`), Server Browser, and Post-Match updated Profile stats.
