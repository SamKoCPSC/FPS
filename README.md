# ArenaFPS — Competitive Multiplayer Skeleton (Godot 4.4 + C#)

A multiplayer-first competitive arena movement FPS built with **Godot 4.4 (.NET / C#)** and a pure C# simulation core (`ArenaFps.Core`). Open [docs/architecture.html](docs/architecture.html) in a browser for the interactive architecture and netcode walkthrough.

## What's Implemented (Milestone 1)

- **Authoritative 64 Hz ENet Multiplayer** (`NetworkManager`, `GameWorld`):
  - Single codebase supporting **Listen Server** (Host & Play), **Dedicated Server** (`--headless` or `--server`), and **Clients**.
  - Compact binary input commands (`PlayerInputCmd`) and world snapshots (`SnapshotCodec`).
- **Deterministic Arena Movement (`PMove`)**:
  - Quake/Source-style ground acceleration, ground friction, **air-strafing** (`AirAccelerate` + `AirSpeedCap`), and **bunny-hopping** (zero-friction jump ticks).
  - Shared identically by the authoritative server and client-side prediction.
- **Client-Side Prediction & Server Reconciliation (`ClientPredictionBuffer`)**:
  - Local client simulates immediately, buffers predicted frames, and replays unacknowledged inputs when server state diverges beyond 5 cm or 0.25 m/s.
- **Remote Entity Interpolation (`SnapshotInterpolator`)**:
  - Smooths remote players from a ~94 ms (6-tick) snapshot buffer with shortest-arc yaw interpolation.
- **Lag-Compensated Hitscan (`LagCompensationHistory`)**:
  - Server records a ring buffer of player capsule poses (up to 250 ms rewind cap), clips shots against static arena geometry, and performs analytic ray-vs-capsule intersection with headshot detection.
- **Greybox Arena & HUD**:
  - `48m x 48m` arena with center bridge, ramps, cover pillars, jump pads, spawn points, tracer beams, crosshair, speedometer (`m/s`), HP, K/D, tick counter, and killfeed.

## Project Layout

```text
├── project.godot                   # Godot 4.4 config (64 Hz physics, WASD/Space/LMB)
├── ArenaFps.csproj                 # Godot.NET.Sdk/4.4.1 project
├── ArenaFps.sln                    # Solution (Godot app + Core + Core Tests)
├── docs/
│   └── architecture.html           # Interactive 2D architecture & netcode guide (open in browser)
├── scenes/
│   ├── main.tscn                   # Root scene (NetworkManager + GameWorld + HUD)
│   ├── arena.tscn                  # Greybox arena with jump pads & spawn points
│   └── player.tscn                 # CharacterBody3D + capsule + 103 FOV camera
├── src/
│   ├── ArenaFps.Core/              # Pure C# simulation & netcode (zero Godot dependency)
│   │   ├── SimConfig.cs
│   │   ├── NetTypes.cs
│   │   ├── PMove.cs
│   │   ├── ClientPrediction.cs
│   │   ├── SnapshotInterpolator.cs
│   │   └── LagCompensation.cs
│   └── Godot/                      # Godot 4 C# glue scripts
│       ├── NetworkManager.cs
│       ├── GameWorld.cs
│       ├── PlayerController.cs
│       ├── JumpPad.cs
│       ├── HudController.cs
│       └── MathConv.cs
└── tests/
    └── ArenaFps.Core.Tests/        # Fast unit tests for PMove & netcode
```

## Prerequisites

- **Godot 4.4+ (.NET edition)**
- **.NET 8.0 SDK** (or newer)

## Running & Testing Locally

### 1. Build & Run Core Tests (CLI)
```bash
dotnet build ArenaFps.sln
dotnet run --project tests/ArenaFps.Core.Tests/ArenaFps.Core.Tests.csproj
```

### 2. Test Multiplayer in Godot 4.4 (.NET)
1. Open `project.godot` in **Godot 4.4 .NET**.
2. In Godot's **Debug → Customize Run Instances**, enable **2 instances** (so pressing **F5** opens two game windows side by side).
3. In Window 1, click **Host & Play (Listen Server)**.
4. In Window 2, keep `127.0.0.1` / `7777` and click **Join Server**.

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
1. **Weapon Arsenal & Projectiles** — Add rocket launcher (with rocket jumping!) and lightning/tracking beam alongside the railgun.
2. **Artificial Latency / Packet Loss Testing** — Add a debug net-simulator (artificial RTT + jitter) to stress-test prediction, reconciliation, and lag compensation locally.
3. **Match Loop & Scoreboard** — Warmup, timed frag-limit rounds, Tab scoreboard, hitmarkers, and sound effects.
