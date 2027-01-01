# Trigger — Open Multiplayer FPS Base (Godot 4.4 + Rust)

**Trigger** is a barebones, playable, deployable, and forkable competitive multiplayer FPS base built with **Godot 4.4** and **Rust (`godot-rust` / `gdext`)** backed by a zero-dependency simulation core (`trigger_core`).

- **Roadmap (Phases 7–12)**: [docs/ROADMAP.md](docs/ROADMAP.md)
- **Forking & Extension Guide**: [docs/FORKING.md](docs/FORKING.md)
- **Interactive Architecture Walkthrough**: open [docs/architecture.html](docs/architecture.html) in a browser

## Implemented Systems

- **Authoritative 64 Hz ENet Multiplayer (`NetworkManager`, `GameWorld`, `PeerGuard`)**:
  - Single build supporting **Listen Server** (Host & Play), **Dedicated Server** (`--headless --server`), and **Clients**.
  - Protocol v5 quantized delta snapshots (`SnapshotHistory`), redundant input bundles, adaptive clock sync, server jitter buffer, deterministic network simulator (`--net-lag-ms` / `--net-loss`), `F3` Netgraph, and `PeerGuard` anti-cheat (handshake timeout, rate limit, speedhack strikes).
- **Deterministic Movement & Lag-Compensated Sub-Tick Hitscan (`PMove`, `LagCompensationHistory`)**:
  - Quake/Source-style ground acceleration, friction, air-strafing, bunny-hopping, and jump pads shared verbatim between server authority and client prediction/reconciliation (`ClientPredictionBuffer`).
  - Sub-tick fractional shot timestamps (`fire_frac` / `view_frac`) with duel tie-breaking and rewound capsule hitboxes.
- **Extensible Weapon Handling Framework & Viewmodel Rig (`WeaponSpec`, `WeaponState`, `ViewmodelRig`)**:
  - Data-driven `WeaponSpec` covering mobility (hip/ADS/firing/sprint speeds), handling (draw, ADS, sprint-to-fire), fire modes (`FullAuto` / `SemiAuto` / `Burst`), distance falloff, spread/bloom, kick-and-spring recoil with centerspeed recovery, and tactical/empty reloads.
  - Reference `ACR 6.8` clay blockout + rigged FP mannequin arms (`BoneAttachment3D` `WeaponSocket` + `Idle_Rifle`), anchor-aligned iron-sight ADS, Hold/Toggle ADS, and ADS sensitivity scaling.
- **Mode-Agnostic Match Lifecycle & UI Shell (`MatchController`, `UiRouter`, `SettingsStore`, `MenuShell`)**:
  - Pluggable `GameModeRules`, `Warmup -> Countdown -> Live -> PostMatch` phases, `Tab` scoreboard, and spectator camera.
  - Out-of-game menus (Home, Play, Replays, Pause, Settings), persistent `user://settings.cfg`, full Video/Display settings (FOV, Window Mode, Resolution, Render Scale, MSAA 3D, VSync, FPS Cap), dynamic crosshair editor, and keybind rebinding.
- **Dedicated Server Ops & `.afps` Match Replays (`ServerConfig`, `DemoPlayer`)**:
  - `server.cfg` INI + CLI overrides, stdin admin console, JSONL ops logging, and binary `.afps` demo recording, playback, speed control, and seeking.

## Project Layout

```text
├── Cargo.toml                      # Rust workspace (trigger_core + trigger_godot)
├── trigger.gdextension             # GDExtension manifest (Linux / Windows / macOS)
├── project.godot                   # Godot 4.4 project config (64 Hz physics)
├── docs/
│   ├── ROADMAP.md                  # Trigger FPS Base roadmap (Phases 7–12)
│   ├── FORKING.md                  # Extension contracts for forks
│   └── architecture.html           # Interactive 2D architecture & netcode guide
├── art_src/                        # Blender source scripts & .blend assets (ACR 6.8, FP arms)
├── assets/                         # Exported .glb models & viewmodel clay shader
├── scenes/
│   ├── main.tscn                   # Root scene (SettingsStore, NetworkManager, GameWorld, HudController)
│   ├── arena.tscn                  # Greybox reference arena with JumpPads & spawns
│   └── player.tscn                 # PlayerController capsule, FP arms, and ACR 6.8 viewmodel
└── crates/
    ├── trigger_core/               # Zero-dependency pure Rust simulation, codecs, rules & unit tests
    └── trigger_godot/              # Godot 4.4 cdylib GDExtension runtime (`godot = "0.5.6"`)
```

## Prerequisites

- **Rust toolchain** (`rustc` / `cargo`, Rust 2024 edition)
- **Godot 4.4+** (standard edition — no `.NET` build required)

## Running & Testing Locally

### 1. Build GDExtension & Run Core Tests
```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### 2. Import Godot Assets / Refresh GDExtension Cache
Run once on a fresh clone (or after pulling extension changes so `.godot/extension_list.cfg` points to `res://trigger.gdextension`):
```bash
godot --headless --path . --import
```

### 3. Test Multiplayer in Godot 4.4
1. Open `project.godot` in **Godot 4.4**.
2. In **Debug → Customize Run Instances**, enable **2 instances** and press **F5**.
3. In Window 1, go to **Play → Host & Play (Listen Server)**.
4. In Window 2, keep `127.0.0.1` / `7777` and click **Join Server**.

### 4. Run a Headless Dedicated Server
```bash
godot --headless --path . -- --server --port=7777
```

## Default Controls
- `W A S D` — Move / Air-strafe
- `Shift` — Sprint
- `Space` — Jump / Bunny-hop
- `Left Click` — Fire (`ACR 6.8`)
- `Right Click` — Aim Down Sights (Hold or Toggle in **Settings → Controls**)
- `R` — Reload
- `Tab` — Scoreboard
- `F3` / `F4` / `M` — Netgraph / Ready / Spectate
- `Esc` — Pause Menu / Settings
