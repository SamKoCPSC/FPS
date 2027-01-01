# Trigger — Open Multiplayer FPS Base Roadmap

**Trigger** is a barebones, playable, deployable, and forkable competitive multiplayer FPS base built on **Godot 4.4 + Rust (`gdext`)**.

Its goal is to give any developer forking the repository a working end-to-end foundation out of the box—dedicated servers, accounts, matchmaking, map selection, menus, full settings, weapons, abilities, and animation hooks—while staying **unopinionated** about the final game's art style, genre (arena, tactical, hero, or movement shooter), or cloud/storefront vendor.

---

## Core Design Principles

1. **Playable & Deployable Out of the Box**: Running `docker compose up` spins up the control plane (`trigger_backend`) and 1..N headless Linux dedicated game servers (`trigger_godot`). Desktop clients (Linux/Windows/macOS) can sign in, queue into matchmaking (or use custom lobbies / server browser), load the selected map, spawn, fight, and win a match.
2. **Pure-Rust Simulation Core (`trigger_core`)**: All authoritative simulation, wire codecs, prediction, lag compensation, rules, weapon/ability specs, and shared control-plane schemas live in a **zero-dependency** pure-Rust crate shared across client, dedicated server, and backend services.
3. **Unopinionated Extension Boundaries**: Every gameplay or infrastructure domain is backed by a small trait or data registry with **one working reference default**—no vendor lock-in and no sprawling framework boilerplate.
4. **Minimal Reference Content Slice**: Ship just enough graybox/clay content to prove every single system end-to-end:
   - **2 graybox maps** (proving map registry, selection, and server-driven map transitions).
   - **2 weapons** — primary rifle (`ACR 6.8`) + secondary sidearm (proving multi-slot loadouts and weapon swapping).
   - **1 simple reference ability** (proving cooldown/activation/prediction hooks for abilities).
   - **2 game modes** — Free-For-All Deathmatch + 1 Team/Objective mode (proving `GameModeRules` extensibility and team spawns/scoring).

---

## Target Architecture Overview

```text
┌────────────────────────────────────────────────────────────────────────────┐
│                        Trigger Workspace (v1.0)                            │
├──────────────────────────┬──────────────────────────┬──────────────────────┤
│ crates/trigger_core      │ crates/trigger_godot     │ crates/trigger_backend│
│ (Zero-dep pure Rust)     │ (Godot 4.4 GDExtension)  │ (Rust HTTP/WS service)│
│                          │                          │                      │
│ • 64 Hz PMove & physics  │ • Client & Dedicated Srv │ • Pluggable Auth     │
│ • Wire Protocol & Deltas │ • ENet UDP Transport     │   (Argon2 + JWT +    │
│ • Prediction & Lag Comp  │ • MapLoader & Scene Swap │    Guest mode)       │
│ • Sub-Tick Hitscan       │ • AnimationDriver (FP/3P)│ • Player Profile &   │
│ • Weapon & Ability Specs │ • Audio/VFX Event Hooks  │   Basic Match Stats  │
│ • Pluggable GameModeRules│ • UI Shell, Menus & HUD  │ • Matchmaking Queue  │
│ • Map & Mode Registries  │ • Full Settings Storage  │ • Warm Dedicated Srv │
│ • .afps Demo Codec       │ • Backend HTTP/WS Client │   Pool & Join Tickets│
│ • Shared Auth/MM Schemas │                          │ • SQLite (default) / │
│                          │                          │   PostgreSQL storage │
└──────────────────────────┴──────────────────────────┴──────────────────────┘
```

### Pluggable Extension Points (For Forks)

| Domain | Extension Surface | Default Reference Implementation |
| --- | --- | --- |
| **Maps** | `MapRegistry` + `MapSpec` (id, scene path, supported modes, spawn tags) | 2 graybox arenas (`arena_bridge`, `arena_courtyard`) |
| **Game Modes** | `GameModeRules` trait + `ModeRegistry` | FFA Deathmatch + Team Control/TDM |
| **Weapons** | `WeaponSpec` registry (`Mobility`, `Handling`, `Fire`, `Ballistics`, `Spread`, `Recoil`, `Reload`) | `ACR 6.8` (full-auto AR) + `Sidearm` (semi-auto pistol) |
| **Abilities** | `AbilitySpec` + deterministic `AbilityState` hooks | 1 lightweight reference ability (e.g., tactical dash or stim) |
| **Animations** | Contract-driven `AnimationPlayer` / `AnimationTree` clip names + procedural `ViewmodelRig` layer | Keyframed clay FP mannequin arms + 3P mannequin body |
| **Audio & VFX** | Event-driven `CombatFeedbackRouter` (fire, reload, hit, headshot, kill, footstep, damage dir) | Placeholder procedural/bundled SFX & muzzle/tracer/hitmarker VFX |
| **Accounts / Auth** | `AuthProvider` trait (login, guest session, token verify, profile) | Self-hosted Argon2 + JWT + Guest login (swappable for Steam/EOS/OAuth) |
| **Persistence** | `AccountStore` / `StatsStore` traits | SQLite single-file default; PostgreSQL via `docker-compose.yml` |
| **Server Fleet** | `ServerAllocator` trait | Warm pool of self-hosted heartbeating Godot dedicated servers |

---

## Completed Foundation (Phases 0–6)

All phases below are implemented, verified end-to-end, reviewed, and merged on `main`:

- **Milestone 1 (PR #1)**: 64 Hz deterministic `PMove`, ENet UDP client/server, client-side prediction & reconciliation, remote entity interpolation, lag-compensated hitscan, and graybox arena.
- **Phase 1 — Netcode Resilience (PR #2)**: Clock sync, redundant input bundles, server input jitter buffer, deterministic network simulator (`--net-lag-ms`/`--net-loss`), and `F3` Netgraph.
- **Phase 2 — Protocol & Anti-Cheat (PR #3)**: Quantized delta snapshots, `PeerGuard` (handshake timeout, rate limit, speedhack strikes), `NetTransport` abstraction, and player names.
- **Phase 2.5 — Sub-Tick Shooting (PR #4)**: Fractional sub-tick shot timestamps (`fire_frac` / `view_frac`) and sub-tick duel tie-breaking.
- **Phase 3 — Match Lifecycle & Spectator (PR #5)**: Mode-agnostic `GameModeRules`, `Warmup -> Countdown -> Live -> PostMatch` state machine, `Tab` scoreboard, and spectator camera.
- **Phase 4 — UI Shell & Persistent Settings (PR #6)**: `UiRouter`, Home / Play / Settings / Pause screens, `user://settings.cfg`, dynamic crosshair, and full keybind rebinding.
- **Phase 5 — Server Ops & Match Demos (PR #7)**: Dedicated `server.cfg`, stdin admin console, JSONL ops logs, binary `.afps` match recording/playback/seeking, and interactive `docs/architecture.html`.
- **Viewmodel Blockouts (PR #8 & PR #10)**: Blender-authored ACR 6.8 clay rifle with Asset Contract anchors (`IronSightAim`, `Muzzle`, grips, `MagWell`) + rigged FP mannequin arms (`BoneAttachment3D` `WeaponSocket` + `Idle_Rifle`).
- **Phase 6 — Extensible Weapon Handling Framework (PR #9)**: Comprehensive data-driven `WeaponSpec` & `WeaponState`, CoD-like `ACR 6.8`, Protocol v5 conditional weapon deltas, full `WeaponState` rollback, Hold/Toggle ADS + ADS sensitivity scale, and procedural `ViewmodelRig`.

---

## Roadmap to Trigger v1.0 (Phases 7–12)

### Phase 7 — Rebrand to Trigger & Forkability Foundation
Cleanly transition the repository identity before adding new crates, maps, and backend services so every subsequent system lands under final naming.
- Rename workspace crates: `arena_fps_core` -> `trigger_core`, `arena_fps_godot` -> `trigger_godot`, GDExtension manifest -> `trigger.gdextension`, Godot project title -> `Trigger`, and refresh `README.md` + `docs/architecture.html` (and GitHub repo rename `SamKoCPSC/FPS` -> `SamKoCPSC/Trigger`).
- Establish `docs/FORKING.md` documenting Trigger's extension contracts (how to add a map, mode, weapon, ability, or swap auth/storage).
- Complete **Full Video & Display Settings** (`UserSettings` + `Settings -> Video`: window mode, resolution, VSync, FPS cap, render scale) so the client settings menu covers Video, Controls, Crosshair, and Audio cleanly.

### Phase 8 — Map Registry, Selection & Server-Driven Map Switching
Decouple level loading from the hardcoded `arena.tscn` scene and support multi-map play + team modes.
- **`MapRegistry` & `MapSpec`** in `trigger_core` (map ID, display name, scene path, supported `ModeId`s, spawn tag metadata).
- **2nd graybox reference map** (`arena_courtyard.tscn`) + **2nd reference game mode** (Team Deathmatch or Control Point) built on `GameModeRules` with team assignment & team-tagged spawn points.
- **Server-driven map switching**: protocol handshake & `MapChange` message so dedicated servers can rotate maps (or load a matchmaker/lobby-chosen map) and clients seamlessly swap map scenes without dropping the ENet connection.
- **Map & Mode selection** in Custom Lobby / Host UI and admin console (`map <id>`, `mode <id>`).

### Phase 9 — Loadouts, Weapon Swapping & Generic Ability Framework
Prove multi-weapon inventories and genre-agnostic abilities inside the existing 64 Hz predicted/reconciled loop.
- **Multi-slot Loadout & Weapon Swapping**: `LoadoutState` (primary + secondary slots), weapon switch input (`1`/`2`/scroll/quick-swap), holster + draw timing, and wire-efficient active slot replication.
- **2nd Reference Weapon**: Semi-auto sidearm (`WeaponSpec` entry + simple graybox/clay blockout) exercising `FireMode::SemiAuto`, faster ADS/draw/strafe mobility, and distinct damage falloff.
- **Generic Ability Framework (`AbilitySpec` / `AbilityState`)**:
  - Data-driven cooldowns, charges, cast/active duration, and interrupt rules simulated deterministically in `trigger_core` alongside `PMove` and `WeaponState`.
  - **1 reference ability** (e.g., short-cooldown tactical dash or stim) proving client prediction, server authority, rollback safety, HUD cooldown indicator, and rebindable input.

### Phase 10 — Animation, Audio & Combat Feedback Framework
Turn raw simulation state into crisp, responsive first-person and third-person presentation via clean, replaceable contracts.
- **Contract-Driven Animation Framework**:
  - **FP Viewmodel Driver**: maps `WeaponState` / `AbilityState` events to `AnimationPlayer` / `AnimationTree` clips (`Idle_Rifle`, `Fire`, `Reload_Tac`, `Reload_Empty`, `Draw`, `Holster`, `Sprint`, `Ability_Cast`) with keyframed clips authored for the clay FP mannequin arms + ACR 6.8, layered cleanly beneath procedural `ViewmodelRig` ADS/sway/recoil.
  - **3P Character Rig Driver**: basic rigged clay 3P mannequin body replacing the bare capsule mesh for remote players, driven by interpolated velocity, grounded/air state, aim pitch, fire, reload, and death events.
- **Audio Bus Mixer & Spatial SFX Hooks**:
  - `Settings -> Audio` (Master, SFX, UI, Music buses persisted in `user://settings.cfg`).
  - `AudioRouter` wired to combat/movement events with clean placeholder SFX (gunfire, reload, dry-fire, hitmarker, headshot dink, kill confirm, footsteps, jump pad).
- **Combat Feedback VFX Hooks**:
  - Muzzle flash at `Muzzle` anchor, crisp bullet tracer streaks, HUD hitmarker (body vs. headshot) + directional damage arc indicator.

### Phase 11 — Control Plane: Accounts, Matchmaking & Dedicated Server Pool
Add `crates/trigger_backend` (pure Rust HTTP/WebSocket control plane sharing `trigger_core` schemas) so players can sign in, queue, and get routed onto live dedicated servers.
- **Pluggable Accounts & Identity (`AuthProvider`)**:
  - Default self-hosted auth: register/login (Argon2 password hashing + signed JWT access/refresh tokens) plus one-click **Guest mode** for frictionless local dev and testing.
  - Persistent player profile (display name, basic W/L, kills/deaths, recent match history) via `AccountStore` trait (**SQLite** default zero-config; **PostgreSQL** supported for production).
- **Warm Dedicated Server Pool (`ServerAllocator`)**:
  - Headless Godot dedicated servers register with `trigger_backend` via authenticated heartbeats (region, capacity, status `Idle`/`Reserved`/`InMatch`, current map/mode).
  - Matchmaker reserves an idle server, assigns map/mode + expected player roster, and issues short-lived **signed join tickets** (`host:port + match_token`).
  - Dedicated server verifies the join ticket on ENet `Hello` (with optional open/local direct-connect mode preserved for LAN & dev testing) and posts final match results back to `trigger_backend` on `PostMatch`.
- **Client UI Integration**:
  - Sign-in / Guest screen, Profile/Stats badge, **Matchmaking Queue** flow (select mode/region -> Searching -> Match Found -> Auto-Connect -> Post-Match Return to Lobby), plus **Custom Lobby & Server Browser** listing public/open servers.

### Phase 12 — Containerized Deployment & Trigger v1.0 Release
Package the entire stack so any developer can fork, build, and deploy a working multiplayer FPS in minutes.
- **Containerization**:
  - Multi-stage `Dockerfile.backend` (minimal Linux image for `trigger_backend`).
  - Multi-stage `Dockerfile.server` (headless Godot 4.4 + compiled release `libtrigger_godot.so` dedicated server).
  - Root `docker-compose.yml` launching `trigger_backend` (+ optional `postgres` profile) and a scalable pool of dedicated game servers (`--scale gameserver=2`) ready for local testing or VPS/cloud deployment.
- **Client Export Presets & CI**:
  - Reproducible Godot export presets for Linux, Windows, and macOS desktop clients + GitHub Actions CI verifying `cargo clippy`, `cargo test`, headless physics tests, and backend integration tests.
- **End-to-End Deployability Smoke Test**:
  - Prove the full loop from a fresh `docker compose up`: 2 clients register/sign in -> queue into matchmaking -> receive signed join tickets -> connect to allocated dedicated server -> load map, swap weapons, use ability, play to win condition -> match stats persisted -> server returns to `Idle` pool cleanly.
- Finalize `docs/FORKING.md`, `docs/DEPLOYMENT.md`, and refreshed `docs/architecture.html` for **Trigger v1.0**.
