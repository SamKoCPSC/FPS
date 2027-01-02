# Forking & Extending Trigger

**Trigger** is structured so forks can customize gameplay, content, presentation, and backend services by extending small data registries and traits—without rewriting netcode, prediction, or engine plumbing.

---

## Architecture Boundary

- **`crates/trigger_core`** — Zero-dependency pure Rust. Owns all deterministic 64 Hz simulation, wire codecs, prediction/reconciliation, lag compensation, match rules, weapon specs, settings INI parsing, server ops, and `.afps` demo playback.
- **`crates/trigger_godot`** — Thin Godot 4.4 GDExtension (`cdylib`) runtime shell. Binds `trigger_core` into `GameWorld`, `PlayerController`, `NetworkManager`, `SettingsStore`, `HudController`, `MenuShell`, and `ViewmodelRig`.

**Golden rule for forks**: Keep gameplay rules and data specs in `trigger_core` so client prediction, authoritative servers, unit tests, and future backend services share one source of truth.

---

## Extension Points Available Today

### 1. Adding or Tuning a Weapon
1. **Define the weapon spec** in `crates/trigger_core/src/weapon.rs`:
   - Add a variant to `WeaponId` and update its wire discriminant (`try_from_u8` / `as_u8`).
   - Add a `pub const` `WeaponSpec` entry configuring every active subsystem:
     - `MobilityConfig` (base/ADS/firing move & strafe speeds, sprint speed)
     - `HandlingConfig` (draw time, ADS enter/exit times, sprint-to-fire delay, ADS FOV scale, ADS eye relief)
     - `FireConfig` (`FullAuto`, `SemiAuto`, or `Burst { count, burst_interval_ticks, cooldown_ticks }`, RPM)
     - `BallisticsConfig` (`BallisticsKind::Hitscan`, base damage, headshot multiplier, distance falloff)
     - `SpreadModel` (`Fixed` or `Bloom` with hip/ADS/move/air/per-shot bloom & decay)
     - `RecoilModel` (`None`, `KickAndSpring` with pitch/yaw kick, drift, and centerspeed, or `Pattern`)
     - `ReloadConfig` (mag size, starting reserve, tactical & empty reload durations)
   - Map the new `WeaponId` variant inside `WeaponId::spec()`.
2. **Author the 3D viewmodel asset** (see `art_src/weapons/acr_68/build_acr_68.py` as reference):
   - Export a `.glb` under `assets/weapons/<weapon_id>/` containing the required Asset Contract `Node3D` anchors:
     `Muzzle`, `EjectPort`, `IronSightAim`, `OpticMount`, `LeftHandGrip`, `RightHandGrip`, `MagWell`.
   - `ViewmodelRig::bind_from_pivot` (`crates/trigger_godot/src/viewmodel_rig.rs`) automatically aligns ADS iron sights from `IronSightAim` and reads muzzle origins from `Muzzle`.
3. **Add unit tests** in `crates/trigger_core/src/lib.rs` validating fire cadence, reload timing, mobility factors, and snapshot round-trip.

### 2. Adding a Game Mode
1. **Implement `GameModeRules`** in `crates/trigger_core/src/match_state.rs`:
   - Implement `mode_id`, `mode_name`, `on_event`, and `evaluate_winner` (scoreboard ordering uses `sort_scoreboard_entries`), and configure defaults via `MatchConfig`.
   - Assign a unique `mode_id: u8` and register its UI metadata in `REGISTERED_MODES` (`crates/trigger_core/src/ui_state.rs`).
2. **Wire mode instantiation** by constructing `MatchController::with_rules(cfg, rules)` (see `MatchController::new_ffa` in `crates/trigger_godot/src/game_world.rs`).
3. **Unit-test lifecycle invariants** (`Warmup -> Countdown -> Live -> PostMatch`) directly in `trigger_core` without launching Godot.

### 3. Tuning Movement & Physics (`config/movement.cfg`)
- **Declarative movement profile**: Edit `config/movement.cfg` to pick a built-in preset (`sandbox` [default — all mechanics], `tactical`, `arena`, or `classic`) and toggle any locomotion mechanic individually (`allow_sprint`, `allow_omni_sprint`, `allow_crouch`, `allow_slide`, `allow_downhill_slide`, `allow_dive`, `allow_prone`, `allow_supine`, `allow_auto_supine`, `allow_lean`, `allow_wall_jump`, `allow_wall_run`, `allow_mantle`, `allow_coyote_time`, `allow_jump_buffer`, `max_air_jumps`) or fine-tune speeds, heights, cooldowns, lean offsets, and quick-melee stats.
- **CLI overrides**: Launch servers or local test sessions with `--movement-cfg=<path>` and/or `--movement-preset=<sandbox|tactical|arena|classic>`.
- **Server-authoritative sync**: On handshake, the server transmits its active `MovementConfig` inside Protocol v10 `ServerMessage::Welcome` so all clients predict using the exact same rules as the server.
- **Core physics baseline**: Adjust foundational Quake/Source constants (`max_ground_speed`, `ground_accelerate`, `air_accelerate`, `air_speed_cap`, `gravity`, `jump_velocity`, `tick_rate`) in `SimConfig::DEFAULT` (`crates/trigger_core/src/config.rs`). Per-weapon movement multipliers flow automatically into `PMove::step_velocity_with_movement` (`crates/trigger_core/src/pmove.rs`).

### 4. Adding Settings or Rebindable Actions
1. **Core schema**: Add fields to `UserSettings` (and/or variants to `KeybindAction`) in `crates/trigger_core/src/settings.rs` with strict clamping in `sanitized()`, INI serialization in `to_cfg_string()`, and backward-compatible parsing in `from_cfg_str()`.
2. **Godot runtime**: Expose getters and `set_and_save_from_dict` keys in `crates/trigger_godot/src/settings_store.rs` and apply live engine changes inside `apply_engine_settings()`.
3. **UI controls**: Add widgets to the appropriate tab in `crates/trigger_godot/src/menu_shell.rs` (`Controls`, `Crosshair`, `Video & HUD`, `Keybinds`).

### 5. Dedicated Server Ops & Match Replays
- Configure dedicated servers via `server.cfg` (`crates/trigger_core/src/server_ops.rs`) or CLI flags (`--server --port=7777 --server-config=... --record-demo=...`).
- Manage live servers over stdin (`help`, `status`, `kick`, `start`, `restart`, `set`, `demo`, `quit`) and inspect structured JSONL ops logs.
- Replay `.afps` recordings from the **Replays** menu or `--play-demo=<path>`.

---

## Upcoming Extension Contracts (Phases 8–12)

See [docs/ROADMAP.md](ROADMAP.md) for the full plan as each new boundary lands:
- **Phase 8 — `MapRegistry` & `MapSpec`**: Pluggable map list, mode compatibility, team spawn tags, and server-driven map transitions.
- **Phase 9 — `LoadoutState` & `AbilitySpec`**: Multi-slot weapon swapping + deterministic ability cooldown/activation hooks.
- **Phase 10 — `AnimationDriver` & `CombatFeedbackRouter`**: Contract-driven FP/3P animation clips layered with `ViewmodelRig`, plus Audio bus mixer & VFX hooks.
- **Phase 11 — `trigger_backend` Traits**: Swappable `AuthProvider` (default Argon2/JWT/Guest), `AccountStore` (SQLite default / PostgreSQL), and `ServerAllocator` (warm dedicated server pool + signed join tickets).
- **Phase 12 — Deployment Packaging**: `Dockerfile.backend`, `Dockerfile.server`, `docker-compose.yml`, and desktop export presets.
