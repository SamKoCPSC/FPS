# Forking & Extending Trigger

**Trigger** is structured so forks can customize gameplay, content, presentation, and backend services by extending small data registries and traits—without rewriting netcode, prediction, or engine plumbing.

---

## Architecture Boundary

- **`crates/trigger_core`** — Zero-dependency pure Rust. Owns all deterministic 64 Hz simulation, wire codecs, prediction/reconciliation, lag compensation, match rules, `WeaponRegistry`/`WeaponSpec`, settings INI parsing, server ops, and `.afps` demo playback.
- **`crates/trigger_content`** — Pure Rust (`serde` + `toml`, no Godot dependency). Loads, merges, and validates the declarative TOML configs under `config/` (`config/movement.toml` and `config/weapons/`) into `trigger_core` simulation structs plus presentation asset metadata (`WeaponContentBundle`).
- **`crates/trigger_godot`** — Thin Godot 4.4 GDExtension (`cdylib`) runtime shell. Binds `trigger_core` and `trigger_content` into `GameWorld`, `PlayerController`, `NetworkManager`, `SettingsStore`, `HudController`, `MenuShell`, `ViewmodelRig`, `FpAnimDriver`, `TpAnimDriver`, and `AudioRouter`.

**Golden rule for forks**: Keep gameplay rules and data specs in `trigger_core` and declarative tuning in `config/*.toml` so client prediction, authoritative servers, unit tests, and future backend services share one source of truth.

---

## Extension Points Available Today

### 1. Adding or Tuning a Weapon (`config/weapons/`)
Weapons are loaded dynamically at startup from `config/weapons/` (override with `--weapons-dir=<path>`)—no Rust or `scenes/player.tscn` edits required:
1. **Use the 3-layer TOML hierarchy** (unknown keys fail loudly at load time):
   - `config/weapons/_defaults.toml` — Game-wide defaults (`[defaults.sim.*]`, `[defaults.assets.*]`) and starting `default_loadout = ["assault_rifle", "pistol", "knife"]`.
   - `config/weapons/archetypes/<name>.toml` — Optional shared category template referenced via `extends = "archetypes/<name>"` (single hop only; archetypes cannot extend other archetypes).
   - `config/weapons/<slug>.toml` — Per-weapon overrides (`[sim.mobility]`, `[sim.handling]`, `[sim.fire]`, `[sim.ballistics]`, `[sim.spread]`, `[sim.recoil]`, `[sim.reload]`) and presentation bindings (`[assets.viewmodel]`, `[assets.tp_attach]`, `[assets.audio]`).
   - Enum sections (`[sim.fire]` mode, `[sim.spread]` kind, `[sim.recoil]` kind) merge field-by-field when the variant matches the parent layer, and swap atomically when a child changes `mode` or `kind`.
2. **Attach 1P/3P models & audio**:
   - Export a `.glb` under `assets/weapons/<slug>/` containing the required Asset Contract `Node3D` anchors (`Muzzle`, `EjectPort`, `IronSightAim`, `OpticMount`, `LeftHandGrip`, `RightHandGrip`, `MagWell`) and point `[assets.viewmodel].scene` at it.
   - Omit `[assets.viewmodel.clay_material]` on textured PBR models so their authored materials stay intact (the built-in clay blockouts opt into `clay_material` explicitly).
   - Drop `assets/audio/<shot_cue>.wav` or `.ogg` to override the procedural fallback configured by `[assets.audio].fallback_synth`.
   - `PlayerController`, `ViewmodelRig`, `TpAnimDriver`, and `AudioRouter` bind every weapon in `WeaponContentBundle` dynamically.
3. **Multiplayer & demo compatibility**:
   - Wire `WeaponId` values are assigned in deterministic sorted-slug order (`0..N`), and `WeaponRegistry::content_hash()` hashes `[sim.*]` + `default_loadout` (excluding `[assets.*]`).
   - Protocol v11 `ClientMessage::Hello` and Demo v2 headers reject mismatched simulation configs while allowing client-side skin/model/audio mods.

### 2. Adding a Game Mode
1. **Implement `GameModeRules`** in `crates/trigger_core/src/match_state.rs`:
   - Implement `mode_id`, `mode_name`, `on_event`, and `evaluate_winner` (scoreboard ordering uses `sort_scoreboard_entries`), and configure defaults via `MatchConfig`.
   - Assign a unique `mode_id: u8` and register its UI metadata in `REGISTERED_MODES` (`crates/trigger_core/src/ui_state.rs`).
2. **Wire mode instantiation** by constructing `MatchController::with_rules(cfg, rules)` (see `MatchController::new_ffa` in `crates/trigger_godot/src/game_world.rs`).
3. **Unit-test lifecycle invariants** (`Warmup -> Countdown -> Live -> PostMatch`) directly in `trigger_core` without launching Godot.

### 3. Tuning Movement & Physics (`config/movement.toml`)
- **Declarative movement profile**: Edit `config/movement.toml` to pick a built-in preset under `[profile]` (`sandbox` [default — all mechanics], `tactical`, `arena`, or `classic`) and override any mechanic toggle under `[features]` (`allow_sprint`, `allow_omni_sprint`, `allow_crouch`, `allow_slide`, `allow_downhill_slide`, `allow_dive`, `allow_prone`, `allow_supine`, `allow_auto_supine`, `allow_lean`, `allow_wall_jump`, `allow_wall_run`, `allow_mantle`, `allow_coyote_time`, `allow_jump_buffer`, `max_air_jumps`) or fine-tune `[jump]`, `[slide]`, `[dive]`, `[supine]`, `[wall]`, `[mantle]`, `[lean]`, and `[melee]` parameters. Unknown keys fail strictly at load time.
- **CLI overrides**: Launch servers or local test sessions with `--movement-config=<path>` (alias `--movement-cfg=<path>`) and/or `--movement-preset=<sandbox|tactical|arena|classic>`.
- **Server-authoritative sync**: On handshake, the server transmits its active `MovementConfig` inside Protocol v11 `ServerMessage::Welcome` so all clients predict using the exact same rules as the server.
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
