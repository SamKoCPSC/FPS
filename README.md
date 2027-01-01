# ArenaFPS — Competitive Multiplayer Skeleton (Godot 4.4 + Rust)

A multiplayer-first competitive arena movement FPS built with **Godot 4.4** and **Rust (`godot-rust` / `gdext`)** backed by a zero-dependency simulation core (`arena_fps_core`). Open [docs/architecture.html](docs/architecture.html) in a browser for the interactive architecture and netcode walkthrough, and see [docs/ROADMAP.md](docs/ROADMAP.md) for the **Trigger** FPS Base roadmap (Phases 7–12).

## What's Implemented (Milestone 1)

- **Authoritative 64 Hz ENet Multiplayer** (`NetworkManager`, `GameWorld`):
  - Single build supporting **Listen Server** (Host & Play), **Dedicated Server** (`--headless` or `--server`), and **Clients**.
  - Compact binary wire codecs (`PlayerInputCmd`: 25 B, `SnapshotCodec`: `6 + 62*N` B) with strict `Result<T, DecodeError>` boundary validation.
- **Deterministic Arena Movement (`PMove`)**:
  - Quake/Source-style ground acceleration, ground friction, **air-strafing** (`air_accelerate` + `air_speed_cap`), and **bunny-hopping** (zero-friction jump ticks preserving jump-pad upward launch velocity).
  - Shared identically by the authoritative server and client-side prediction.
- **Client-Side Prediction & Server Reconciliation (`ClientPredictionBuffer`)**:
  - Local client simulates immediately, buffers predicted frames, and replays unacknowledged inputs inside `_physics_process` when server state diverges beyond `5 cm` or `0.25 m/s`.
- **Remote Entity Interpolation (`SnapshotInterpolator`)**:
  - Smooths remote players from a `~94 ms` (6-tick) snapshot buffer with shortest-arc yaw wrapping and non-streaking respawn snaps.
- **Lag-Compensated Hitscan (`LagCompensationHistory`)**:
  - Server records a 64-slot ring buffer of player capsule poses (clamped to `250 ms` max rewind), clips shots against static arena geometry, and performs analytic ray-vs-capsule intersection with headshot detection.
- **Strong Rust Domain Modeling**:
  - `ControlMode`, `LifeState`, `SessionState`, `ReconcileOutcome`, and `DecodeError` enums make invalid states unrepresentable and keep hot loops allocation-light with zero GC pauses.
- **Greybox Arena & HUD**:
  - `48m x 48m` arena with center bridge, ramps, cover pillars, jump pads, spawn points, tracer beams, crosshair, speedometer (`m/s`), HP, K/D, tick counter, and killfeed.

## Project Layout

```text
├── Cargo.toml                      # Rust workspace (arena_fps_core + arena_fps_godot)
├── arena_fps.gdextension           # GDExtension manifest (Linux / Windows / macOS)
├── project.godot                   # Standard Godot 4.4 config (64 Hz physics, WASD/Space/LMB)
├── docs/
│   └── architecture.html           # Interactive 2D architecture & netcode guide (open in browser)
├── scenes/
│   ├── main.tscn                   # Root scene (NetworkManager + GameWorld + HudController)
│   ├── arena.tscn                  # Greybox arena with JumpPad triggers & spawn points
│   └── player.tscn                 # PlayerController capsule + 103 FOV camera
└── crates/
    ├── arena_fps_core/             # Pure Rust simulation, netcode & unit tests (zero Godot dep)
    │   └── src/
    │       ├── lib.rs              # Exports + unit test suite (`cargo test`)
    │       ├── vec3.rs
    │       ├── config.rs
    │       ├── net_types.rs
    │       ├── pmove.rs
    │       ├── prediction.rs
    │       ├── interpolation.rs
    │       └── lag_comp.rs
    └── arena_fps_godot/            # cdylib GDExtension binding (`godot = "0.5.6"`, `api-4-4`)
        └── src/
            ├── lib.rs
            ├── conv.rs
            ├── network_manager.rs
            ├── game_world.rs
            ├── player_controller.rs
            ├── jump_pad.rs
            └── hud_controller.rs
```

## Prerequisites

- **Rust toolchain** (`rustc` / `cargo`, 1.94+ / Rust 2024 edition)
- **Godot 4.4+** (standard edition — no `.NET` build required)

## Running & Testing Locally

### 1. Build GDExtension & Run Core Tests (CLI)
```bash
cargo build --workspace
cargo test --workspace
```

### 2. Test Multiplayer in Godot 4.4
1. Run `cargo build --workspace` so `target/debug/libarena_fps_godot.*` (or `.dll`/`.dylib`) exists.
2. Open `project.godot` in **Godot 4.4**.
3. In Godot's **Debug → Customize Run Instances**, enable **2 instances** (so pressing **F5** opens two game windows side by side).
4. In Window 1, click **Host & Play (Listen Server)**.
5. In Window 2, keep `127.0.0.1` / `7777` and click **Join Server**.

### 3. Run a Headless Dedicated Server (Optional)
```bash
godot --headless --path . -- --server --port=7777
```

## Controls
- `W A S D` — Move / Air-strafe
- `Space` — Jump / Bunny-hop (hold or time on landing to keep speed)
- `Left Click` — Fire hitscan railgun (45 body / 100 headshot)
- `Esc` — Toggle mouse capture

## Suggested Next Milestones
1. **WAN Netcode Hardening** — Built-in RTT/jitter/packet-loss simulator, redundant input bundling, client send-clock pacing, and client-side shot prediction.
2. **Weapon Arsenal & Projectiles** — Rocket launcher (with rocket jumping) and lightning/tracking beam alongside the railgun.
3. **Match Loop & Scoreboard** — Warmup, timed frag-limit rounds, Tab scoreboard, hitmarkers, and sound effects.
