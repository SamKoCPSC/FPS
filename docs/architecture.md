# ArenaFPS Architecture (Milestone 1 Scaffold)

This document explains the current codebase structure, 64 Hz simulation loop, netcode model, and intentional limitations of the Milestone 1 multiplayer skeleton.

## 1. Layering & Boundaries

The solution (`ArenaFps.sln`) splits pure simulation math from Godot engine glue:

- **`src/ArenaFps.Core/` (`net8.0`, zero Godot dependency)** — Deterministic movement (`PMove`), wire codecs (`NetTypes`), client prediction (`ClientPredictionBuffer`), remote smoothing (`SnapshotInterpolator`), lag-compensated hitscan (`LagCompensationHistory`), and shared constants (`SimConfig`). Uses `System.Numerics.Vector3` so it compiles and unit-tests cleanly outside Godot.
- **`src/Godot/` (`Godot.NET.Sdk/4.4.1`)** — Engine integration: ENet lifecycle (`NetworkManager`), authoritative tick orchestration and RPCs (`GameWorld`), player node controller (`PlayerController`), jump pad trigger (`JumpPad`), lobby/HUD (`HudController`), and vector conversions (`MathConv`).
- **`scenes/`** — Godot scene graph: `main.tscn` (root coordinator), `arena.tscn` (greybox level), and `player.tscn` (player capsule + camera).
- **`tests/ArenaFps.Core.Tests/`** — Fast CLI test suite (`CoreTests.cs`) exercising `ArenaFps.Core` directly.

## 2. Network Topology & RPC Contract

A single executable runs in three modes through `NetworkManager` (`ENetMultiplayerPeer`, default UDP port `7777`, max `16` peers):

- **Listen Server** — Host clicks **Host & Play**; spawns locally as peer `1` and simulates directly on the server tick without prediction replay.
- **Dedicated Server** — Auto-starts when launched with `--headless` or `--server` (optional `--port=1..65535`); runs simulation with no local player or HUD rendering.
- **Client** — Connects to `IP:Port`, predicts local movement, reconciles against server snapshots, and interpolates remote peers.

| RPC (`GameWorld`) | Direction | Mode | Transfer | Purpose |
| :--- | :--- | :--- | :--- | :--- |
| `SubmitClientInputRpc` | Client → Server | `AnyPeer` | `UnreliableOrdered` | 25-byte `PlayerInputCmd` per client tick |
| `ReceiveWorldSnapshotRpc` | Server → Clients | `Authority` | `UnreliableOrdered` | Full authoritative roster (`6 + 62*N` bytes) |
| `DespawnPlayerRpc` | Server → Clients | `Authority` | `Reliable` | Immediate peer cleanup on disconnect |
| `BroadcastShotFxRpc` | Server → All (`CallLocal`) | `Authority` | `Reliable` | Railgun tracer beam start/end/hit flag |
| `BroadcastKillfeedRpc` | Server → All (`CallLocal`) | `Authority` | `Reliable` | Join, leave, and frag messages |

## 3. 64 Hz Simulation Loop

`project.godot` fixes `_PhysicsProcess` at **64 Hz** (`TickDelta = 1/64 s ≈ 15.625 ms`).

```mermaid
flowchart LR
    subgraph Client ["Client"]
        C1["StepClientTick (64 Hz _PhysicsProcess)\n1. Reconcile buffered local snapshot\n2. Sample input & predict PMove\n3. Send PlayerInputCmd"]
        C2["_Process (Render FPS)\nAdvance render clock (~94 ms lag)\nInterpolate remote players"]
    end

    subgraph Server ["Authoritative Server (64 Hz _PhysicsProcess)"]
        S1["Pass 1: Movement & Respawns\nDequeue 1 input/peer, run PMove + MoveAndSlide\nCollect shots fired this tick"]
        S2["Pass 2: Record Lag-Comp Poses\nPush pre-damage capsules to ring buffer"]
        S3["Pass 3: Resolve Hitscan Shots\nClip vs world, rewind capsules, apply damage"]
        S4["Pass 4: Broadcast Snapshot\nEncode full roster & send"]
        S1 --> S2 --> S3 --> S4
    end

    C1 -- "SubmitClientInputRpc (25 B)" --> S1
    S4 -- "ReceiveWorldSnapshotRpc" --> C1
    S4 -- "ReceiveWorldSnapshotRpc" --> C2
    S3 -. "BroadcastShotFxRpc / Killfeed (Reliable)" .-> C2
```

### Server Tick (`GameWorld.StepServerTick`)
1. **Movement & Respawns** — If listen server, peer `1` samples local input directly while alive. Dead players have their input queues cleared and count down `RespawnDelayTicks` (`128` ticks = `2.0 s`). Alive players dequeue 1 command from `_serverInputQueues` (capped at `8`; falls back to an idle command if empty), run `PlayerController.SimulateMovementTick`, and queue fire events when `FireCooldownTicks == 0` (`28` ticks ≈ `0.44 s`).
2. **Lag-Comp Capture** — Records all players' pre-damage `CapsulePose` entries into `LagCompensationHistory` before any shots resolve. This ensures listen-server host shots hit current-tick poses and mutual same-tick shots are independent of dictionary iteration order.
3. **Hitscan Resolution (`HandleServerShot`)** — Casts a ray from eye height (`1.55 m`, max `150 m`) against static arena geometry (layer `1`) to find wall occlusion distance, then calls `LagCompensationHistory.RewindAndRaycast` at `ClientViewTick` (or `_serverTick` for host) clamped to `MaxRewindTicks` (`16` ticks = `250 ms`). Confirmed hits apply `45` body damage or `100` headshot damage (`hitY - feetY >= 1.35 m`), zero velocity on death, clear the victim's input queue, and broadcast reliable tracer/killfeed RPCs.
4. **Snapshot Broadcast** — Serializes every connected player's post-combat state and broadcasts `ReceiveWorldSnapshotRpc`.

### Client Tick (`GameWorld.StepClientTick` & `_Process`)
- **Deferred Physics Reconciliation** — ENet RPCs arrive during `_Process` (render framerate), where calling `CharacterBody3D.MoveAndSlide()` would integrate with render delta instead of `1/64 s`. `ReceiveWorldSnapshotRpc` buffers the latest local snapshot in `_pendingLocalSnapshot`; `StepClientTick` consumes and reconciles it inside `_PhysicsProcess`.
- **Dead-Time Suppression** — While `!localPlayer.IsAlive`, the client stops sampling, predicting, and sending input RPCs so stale commands do not build up queue latency across respawns.
- **Ghost Pruning** — Because `DespawnPlayerRpc` (`Reliable`) and `ReceiveWorldSnapshotRpc` (`UnreliableOrdered`) travel on separate ENet channels, `ReceiveWorldSnapshotRpc` removes any peer in `_players` missing from the latest authoritative snapshot roster.
- **Remote Render Clock (`_Process`)** — Tracks `_remoteRenderTick` at `InterpDelayTicks` (`6` ticks ≈ `94 ms`) behind `_latestReceivedServerTick`, gently pulling toward the target to absorb network jitter while keeping remote motion smooth at any display refresh rate.

## 4. Core Subsystems (`src/ArenaFps.Core/`)

- **Arena Movement (`PMove.cs`)** — Right-handed Y-up, `-Z` forward (matching Godot). Grounded movement applies friction (`GroundFriction = 6.0`, `StopSpeed = 2.5`) then accelerates up to `MaxGroundSpeed = 9.0 m/s` (`GroundAccelerate = 12.0`). Airborne movement applies `Gravity = 20.0 m/s²` and projects velocity onto wish direction capped at `AirSpeedCap = 1.25 m/s` (`AirAccelerate = 35.0`), producing Quake-style air-strafing. Holding Jump on a grounded tick skips friction and sets `velocity.Y = Max(velocity.Y, 8.2)`, preserving bunny-hop horizontal speed and jump-pad vertical launches (`16.0 m/s`).
- **Prediction & Reconciliation (`ClientPrediction.cs`)** — Buffers up to `128` `(Input, Position, Velocity)` frames. On acknowledgment at `LastProcessedInputTick`, triggers rollback + replay if position diverges `> 0.05 m`, velocity diverges `> 0.25 m/s`, or the acked frame is missing (e.g., server ran an idle tick). Replay seeds tick `0` with `snapshot.IsGrounded` and preserves recent mouse `Yaw`/`Pitch` across replay. Respawns (including skipped dead snapshots detected via `Deaths` change) snap directly and clear prediction history.
- **Snapshot Interpolation (`SnapshotInterpolator.cs`)** — Stores up to `32` strictly increasing snapshots per remote peer, lerps position/velocity/pitch with shortest-arc yaw wrapping, and carries `IsAlive` in `InterpolatedPose` so remote visibility matches the delayed timeline. Transitions from `!a.IsAlive && b.IsAlive` snap straight to spawn pose instead of streaking across the arena.
- **Lag Compensation (`LagCompensation.cs`)** — 64-slot ring buffer storing per-tick `CapsulePose[]`. Performs analytic ray-vs-vertical-capsule intersection (infinite cylinder clipped to `[bottomSphereY, topSphereY]` plus top/bottom sphere caps), skipping the shooter and dead targets and returning the closest hit before wall occlusion.
- **Wire Codecs & Validation (`NetTypes.cs`)** — All untrusted packets are validated at the decode boundary:
  - `PlayerInputCmd` (`25` bytes): `TryFromBytes` enforces exact length, `float.IsFinite` on all floats, clamps `MoveRight`/`MoveForward` to `[-1, 1]` and `Pitch` to `±1.54 rad`, and masks unknown button bits.
  - World Snapshot (`6 + 62*N` bytes): `TryDecodeWorldSnapshot` enforces exact byte length matching the `ushort` player count and verifies finiteness on all floats.

## 5. Scenes & Collision Layers

- **`scenes/main.tscn`** — Root node wiring `NetworkManager`, `GameWorld` (with `Arena`, `Players`, and `Fx` containers), and `HudController`.
- **`scenes/arena.tscn`** — `48m x 48m` enclosed greybox floor, perimeter walls, center bridge (`Y = 4.0`, top `4.4 m`), two `25°` approach ramps, four cover pillars, two glowing `JumpPad` triggers (`LaunchSpeed = 16.0 m/s`), and four corner `Marker3D` spawn points.
- **`scenes/player.tscn`** — `CharacterBody3D` with `CapsuleShape3D` (`r = 0.4 m`, `h = 1.8 m`, feet at origin `Y = 0`), `Head` pivot at `Y = 1.55 m`, `103°` FOV `Camera3D`, and hidden-in-first-person body/visor meshes tinted per peer ID.
- **Collision layers**:
  - **Layer 1**: Static world geometry (`Floor`, walls, bridge, ramps, pillars) — collided by players (`mask = 1`) and hitscan wall rays (`mask = 1`).
  - **Layer 2**: Player `CharacterBody3D` capsules — detected by `JumpPad` `Area3D` triggers (`layer = 0, mask = 2`). Players do not currently collide with each other.

## 6. Known Limitations (Deferred Beyond Milestone 1)

This scaffold prioritizes a clean, testable competitive architecture over production WAN hardening. Intentional gaps for upcoming milestones:

1. **No redundant input bundling or client clock pacing** — Sending 1 input per UDP packet means any dropped packet causes a server idle tick and micro-stutter on real internet links.
2. **No client-side weapon/tracer prediction** — Local shot tracers currently wait for `BroadcastShotFxRpc` round-trip.
3. **Signal-driven jump pads** — `JumpPad` uses Godot's `Area3D.BodyEntered`, which does not re-evaluate deterministically during prediction replay.
4. **Uncompressed full snapshots** — Every tick sends full `float32` state for every peer without delta compression or quantization.
5. **No input-rate anti-cheat budget or built-in lag simulator** — Server caps queue depth at `8` but does not enforce tick-rate budgets or simulate latency/jitter/loss locally yet.
