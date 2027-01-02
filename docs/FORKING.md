# Forking & Extending Trigger

**Trigger** is structured so forks can customize gameplay, content, presentation, and backend services by editing declarative TOML configs and attaching Godot assets—without rewriting netcode, prediction, or `scenes/player.tscn`.

---

## Architecture Boundary

- **`crates/trigger_core`** — Zero-dependency pure Rust. Owns all deterministic fixed-tick simulation, wire codecs (Protocol v12), prediction/reconciliation, lag compensation, parameterized match rules, `SimContentRegistry` (`SimConfig`, `WeaponRegistry`, `AbilityRegistry`, `CharacterRegistry`, `MapRegistry`, `ModeRegistry`), settings INI parsing, server ops, and `.afps` Demo v3 playback.
- **`crates/trigger_content`** — Pure Rust (`serde` + `toml`, no Godot dependency). Loads, merges, and validates the declarative TOML hierarchy under `config/` into a single `GameContentBundle` (`SimContentRegistry` + `MovementConfig` + weapon/ability/character presentation asset configs).
- **`crates/trigger_godot`** — Thin Godot 4.4 GDExtension (`cdylib`) runtime shell. `ContentStore` (first child of `Main` in `scenes/main.tscn`) loads `Arc<GameContentBundle>` once at startup, syncs Godot's physics tick rate to `sim.tick_rate`, and shares it with `NetworkManager`, `GameWorld`, `PlayerController`, `HudController`, `MenuShell`, `ViewmodelRig`, `FpAnimDriver`, `TpAnimDriver`, and `AudioRouter`.

**Golden rule for forks**: Keep gameplay rules and data specs in `trigger_core` and declarative tuning in `config/**/*.toml` so client prediction, authoritative servers, unit tests, and future backend services share one source of truth.

---

## Declarative Config Hierarchy (`config/`)

All gameplay and presentation registries load from `res://config/` by default (override the whole root with `--config-dir=<path>`, or target `--weapons-dir=<path>`, `--movement-config=<path>`, `--movement-preset=<preset>`). Unknown keys fail strictly at load time.

```text
config/
├── sim.toml                     # Tick rate, Quake/arena physics, player defaults, netcode budgets
├── movement.toml                # Movement preset + mechanic toggles & stance/parkour tuning
├── weapons/
│   ├── _defaults.toml           # Game-wide weapon defaults + default_loadout
│   ├── archetypes/<name>.toml   # Optional single-hop category templates
│   └── <slug>.toml              # Per-weapon sim + 1P/3P model & audio bindings
├── abilities/
│   ├── _defaults.toml           # Game-wide ability defaults
│   └── <slug>.toml              # Per-ability charges, cooldown, effect, audio & optional 3P clip
├── characters/
│   ├── _defaults.toml           # default_character + shared sim/rig/team-color defaults
│   └── <slug>.toml              # Per-character HP, speed/capsule scale, ability, loadout, 3P rig
├── modes/
│   ├── _defaults.toml           # default_mode, deterministic mode_order, shared rule/timer defaults
│   └── <slug>.toml              # Per-mode ruleset (ffa/tdm/control_point), scoring, timers, aliases
└── maps/
    ├── _defaults.toml           # default_map + default supported_modes & control-point dimensions
    └── <slug>.toml              # Per-map Godot scene_path, supported_modes, and control-point zone
```

### Multiplayer & Replay Sync (Protocol v12 / Demo v3)
- `SimContentRegistry::content_hash()` computes a single deterministic 64-bit hash over all simulation-affecting fields (`sim`, `weapons`, `abilities`, `characters`, `maps`, `modes`), deliberately **excluding** presentation/asset fields (`[assets.*]`, `display_name`, `tagline`, `scene_path`, team colors, audio cues).
- Protocol v12 `ClientMessage::Hello` and Demo v3 headers verify this combined `content_hash` and `tick_rate`, rejecting mismatched gameplay configs while allowing client-side model, animation, and audio mods.
- `MovementConfig` continues to be server-pushed inside `ServerMessage::Welcome` so clients predict with the server's active movement rules.

---

## Extension Points Available Today

### 1. Adding or Tuning a Weapon (`config/weapons/`)
Weapons load dynamically from `config/weapons/` (override with `--config-dir` or `--weapons-dir=<path>`):
1. **3-layer TOML hierarchy**:
   - `config/weapons/_defaults.toml` — Game-wide defaults (`[defaults.sim.*]`, `[defaults.assets.*]`) and fallback `default_loadout`.
   - `config/weapons/archetypes/<name>.toml` — Optional shared category template referenced via `extends = "archetypes/<name>"` (single hop only).
   - `config/weapons/<slug>.toml` — Per-weapon overrides (`[sim.mobility]`, `[sim.handling]`, `[sim.fire]`, `[sim.ballistics]`, `[sim.spread]`, `[sim.recoil]`, `[sim.reload]`) and presentation bindings (`[assets.viewmodel]`, `[assets.tp_attach]`, `[assets.audio]`).
   - Enum sections (`[sim.fire]` mode, `[sim.spread]` kind, `[sim.recoil]` kind) merge field-by-field when the variant matches the parent layer, and swap atomically when a child changes `mode` or `kind`.
2. **Attach 1P/3P models & audio**:
   - Export a `.glb` under `assets/weapons/<slug>/` containing the required Asset Contract `Node3D` anchors (`Muzzle`, `EjectPort`, `IronSightAim`, `OpticMount`, `LeftHandGrip`, `RightHandGrip`, `MagWell`) and point `[assets.viewmodel].scene` at it.
   - Omit `[assets.viewmodel.clay_material]` on textured PBR models so their authored materials stay intact (built-in clay blockouts opt in explicitly).
   - Drop `assets/audio/<shot_cue>.wav` or `.ogg` to override the procedural fallback configured by `[assets.audio].fallback_synth`.
   - Wire `WeaponId` values are assigned in deterministic sorted-slug order (`0..N`).

### 2. Adding or Tuning an Ability (`config/abilities/`)
Drop a new `<slug>.toml` under `config/abilities/` inheriting from `_defaults.toml`:
- Configure `[sim]` (`max_charges`, `cooldown_sec`, `cast_sec`, `active_sec`, `interrupts_reload`, `interrupts_ads`, `usable_in_air`) and `[sim.effect]` (`kind = "dash_impulse"` with `horizontal_speed`/`upward_boost`, `kind = "speed_boost"` with `speed_multiplier`, or `kind = "custom"`).
- Configure `[assets]` (`audio_cue` loaded from `res://assets/audio/<cue>.wav`/`.ogg`, optional `anim_clip` triggered on the 3P rig).
- Reference the ability slug from any character's `[sim].ability`.

### 3. Adding Characters & Swapping 3P Rigs (`config/characters/`)
Characters are data-driven—`scenes/player.tscn` contains no static character mesh; `PlayerController` mounts the character's 3P rig dynamically at spawn:
- Set `default_character` and shared defaults in `config/characters/_defaults.toml`.
- Add `<slug>.toml` files with `[sim]` (`max_health`, `move_speed_scale`, `capsule_scale`, `ability`, `loadout`), `[assets.tp_rig]` (`scene`, `chest_bone`, `weapon_socket_bone`, `team_armor_material_match`, `team_armor_fallback_surface`), and `[assets.team_colors]` (`alpha`, `bravo`).
- `CharacterId(u8)` is assigned in deterministic sorted-slug order and replicated on the wire via delta snapshots (`MASK_CHARACTER`), scaling both physics/lag-compensation hitboxes and 3P visuals automatically.

### 4. Adding Maps (`config/maps/`)
Drop a new `<map_id>.toml` in `config/maps/` (inheriting defaults from `_defaults.toml`) with `display_name`, `tagline`, `scene_path` (`res://scenes/<your_map>.tscn`), `supported_modes` (mode slugs), and optional `[control_point]` (`center`, `radius`, `height`):
- Author your `.tscn` with optional `SpawnPoints`, `Team1Spawns`, `Team2Spawns`, and `ControlPoint` marker nodes.
- The Play menu, `server.cfg`, `--map=<id>`, admin `map <id>`, and Replay metadata discover new maps automatically.

### 5. Adding or Tuning Game Modes (`config/modes/`)
1. **Declarative variants (no Rust needed)**: Drop `<slug>.toml` in `config/modes/` picking `ruleset = "ffa" | "tdm" | "control_point"` and tuning `[rules]` (`friendly_fire`, `kill_points`, `headshot_bonus_points`, `control_point_capture_sec`), `[defaults]` (`score_limit`, `match_duration_sec`, `warmup_duration_sec`, `countdown_duration_sec`, `post_match_duration_sec`, `min_players`), `aliases`, and `playable`.
   - `mode_order` in `_defaults.toml` pins wire IDs `0, 1, 2, ...`; any extra mode files are appended in sorted slug order.
2. **Custom Rust rulesets**: For wholly new objective state machines, implement `GameModeRules` in `crates/trigger_core/src/match_state.rs` and construct `MatchController::with_rules(cfg, rules)`.

### 6. Tuning Core Simulation & Movement (`config/sim.toml` & `config/movement.toml`)
- **Core physics & netcode (`config/sim.toml`)**: Edit `[tick]` (`tick_rate`), `[physics]` (`max_ground_speed`, `ground_accelerate`, `ground_friction`, `stop_speed`, `air_accelerate`, `air_speed_cap`, `gravity`, `jump_velocity`, `max_pitch_rad`), `[player]` (`player_height`, `headshot_height_threshold`, `max_health`, `respawn_delay_ticks`), and `[netcode]` (interpolation, input buffer, clock sync, rewind, and reconciliation thresholds). `ContentStore` automatically aligns Godot's `physics_ticks_per_second` to `tick_rate`, and `NetworkManager` scales `PeerGuard`'s anti-speedhack tick budget accordingly.
- **Movement profile (`config/movement.toml`)**: Pick a built-in preset under `[profile]` (`sandbox`, `tactical`, `arena`, or `classic`), toggle mechanics under `[features]`, or fine-tune `[jump]`, `[slide]`, `[dive]`, `[supine]`, `[wall]`, `[mantle]`, `[lean]`, and `[melee]`. Override at launch with `--movement-config=<path>` / `--movement-preset=<preset>`.

### 7. Adding Settings or Rebindable Actions
1. **Core schema**: Add fields to `UserSettings` (and/or variants to `KeybindAction`) in `crates/trigger_core/src/settings.rs` with strict clamping in `sanitized()`, INI serialization in `to_cfg_string()`, and backward-compatible parsing in `from_cfg_str()`.
2. **Godot runtime**: Expose getters and `set_and_save_from_dict` keys in `crates/trigger_godot/src/settings_store.rs` and apply live engine changes inside `apply_engine_settings()`.
3. **UI controls**: Add widgets to the appropriate tab in `crates/trigger_godot/src/menu_shell.rs` (`Controls`, `Crosshair`, `Video & HUD`, `Keybinds`).

### 8. Dedicated Server Ops & Match Replays
- Configure dedicated servers via `server.cfg` (`crates/trigger_core/src/server_ops.rs`) or CLI flags (`--server --port=7777 --config-dir=... --server-config=... --map=... --mode=... --record-demo=...`).
- Manage live servers over stdin (`help`, `status`, `kick`, `start`, `restart`, `set`, `map`, `mode`, `demo`, `quit`) and inspect structured JSONL ops logs.
- Replay `.afps` recordings from the **Replays** menu or `--play-demo=<path>`.

---

## Upcoming Extension Contracts (Phases 11–12)

See [docs/ROADMAP.md](ROADMAP.md) for the full plan as each new boundary lands:
- **Phase 11 — `trigger_backend` Traits**: Swappable `AuthProvider` (default Argon2/JWT/Guest), `AccountStore` (SQLite default / PostgreSQL), and `ServerAllocator` (warm dedicated server pool + signed join tickets).
- **Phase 12 — Deployment Packaging**: `Dockerfile.backend`, `Dockerfile.server`, `docker-compose.yml`, and desktop export presets.
