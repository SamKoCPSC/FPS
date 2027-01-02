use std::collections::HashMap;
use std::f32::consts::TAU;

use godot::classes::audio_stream_wav::Format as WavFormat;
use godot::classes::{
    AudioServer, AudioStream, AudioStreamPlayer, AudioStreamPlayer3D, AudioStreamWav, Node,
    ResourceLoader,
};
use godot::prelude::*;
use trigger_content::{GameContentBundle, SynthAudioFallback};
use trigger_core::{AbilityId, AudioConfig, StanceKind, WeaponId};

pub const BUS_MASTER: &str = "Master";
pub const BUS_SFX: &str = "SFX";
pub const BUS_UI: &str = "UI";
pub const BUS_MUSIC: &str = "Music";

const SAMPLE_RATE: i32 = 22_050;
const POOL_2D_VOICES: usize = 12;
const POOL_3D_VOICES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundCue {
    ShotRifle,
    ShotPistol,
    KnifeSlash,
    WeaponBash,
    ReloadStart,
    DryFire,
    HitBody,
    HitHeadshot,
    KillConfirm,
    DamageTaken,
    Footstep,
    SlideWhoosh,
    DashWhoosh,
    JumpPad,
    DiveLaunch,
    DiveLand,
    WallJump,
    WallRunStep,
    MantleClimb,
    UiClick,
}

impl SoundCue {
    pub const ALL: [Self; 20] = [
        Self::ShotRifle,
        Self::ShotPistol,
        Self::KnifeSlash,
        Self::WeaponBash,
        Self::ReloadStart,
        Self::DryFire,
        Self::HitBody,
        Self::HitHeadshot,
        Self::KillConfirm,
        Self::DamageTaken,
        Self::Footstep,
        Self::SlideWhoosh,
        Self::DashWhoosh,
        Self::JumpPad,
        Self::DiveLaunch,
        Self::DiveLand,
        Self::WallJump,
        Self::WallRunStep,
        Self::MantleClimb,
        Self::UiClick,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::ShotRifle => "shot_rifle",
            Self::ShotPistol => "shot_pistol",
            Self::KnifeSlash => "knife_slash",
            Self::WeaponBash => "weapon_bash",
            Self::ReloadStart => "reload_start",
            Self::DryFire => "dry_fire",
            Self::HitBody => "hit_body",
            Self::HitHeadshot => "hit_headshot",
            Self::KillConfirm => "kill_confirm",
            Self::DamageTaken => "damage_taken",
            Self::Footstep => "footstep",
            Self::SlideWhoosh => "slide_whoosh",
            Self::DashWhoosh => "dash_whoosh",
            Self::JumpPad => "jump_pad",
            Self::DiveLaunch => "dive_launch",
            Self::DiveLand => "dive_land",
            Self::WallJump => "wall_jump",
            Self::WallRunStep => "wall_run_step",
            Self::MantleClimb => "mantle_climb",
            Self::UiClick => "ui_click",
        }
    }

    pub const fn default_bus(self) -> &'static str {
        match self {
            Self::UiClick => BUS_UI,
            _ => BUS_SFX,
        }
    }
}

/// Ensures `Master`, `SFX`, `UI`, and `Music` buses exist on Godot's `AudioServer`.
pub fn ensure_audio_buses() {
    let mut server = AudioServer::singleton();
    for &bus_name in &[BUS_SFX, BUS_UI, BUS_MUSIC] {
        if server.get_bus_index(bus_name) < 0 {
            let idx = server.get_bus_count();
            server.add_bus();
            server.set_bus_name(idx, bus_name);
            server.set_bus_send(idx, BUS_MASTER);
        }
    }
}

/// Applies `AudioConfig` linear `[0.0, 1.0]` volumes live to Godot's `AudioServer` buses.
pub fn apply_audio_config(cfg: &AudioConfig) {
    ensure_audio_buses();
    let clean = cfg.sanitized();
    let mut server = AudioServer::singleton();
    let mappings = [
        (BUS_MASTER, clean.master_volume),
        (BUS_SFX, clean.sfx_volume),
        (BUS_UI, clean.ui_volume),
        (BUS_MUSIC, clean.music_volume),
    ];
    for (bus_name, linear) in mappings {
        let idx = server.get_bus_index(bus_name);
        if idx >= 0 {
            server.set_bus_volume_db(idx, AudioConfig::linear_to_db(linear));
            server.set_bus_mute(idx, linear <= 0.0001);
        }
    }
}

/// Reads the live decibel gain of a named bus for diagnostics & verification.
pub fn read_bus_volume_db(bus_name: &str) -> f32 {
    ensure_audio_buses();
    let server = AudioServer::singleton();
    let idx = server.get_bus_index(bus_name);
    if idx >= 0 {
        server.get_bus_volume_db(idx)
    } else {
        -80.0
    }
}

/// Tracks horizontal distance traveled while grounded to trigger rhythmic footstep cues.
#[derive(Default)]
pub struct FootstepCadence {
    dist_accum: f32,
}

impl FootstepCadence {
    pub fn reset(&mut self) {
        self.dist_accum = 0.0;
    }

    /// Returns `true` when a footstep or wall-run boot tap should trigger this frame.
    pub fn step(&mut self, dt: f32, horiz_speed: f32, is_grounded: bool, stance: StanceKind) -> bool {
        let stride_m = match stance {
            StanceKind::WallRunning if horiz_speed >= 2.0 => 1.95,
            StanceKind::Standing if is_grounded && horiz_speed >= 0.75 => {
                if horiz_speed > 8.2 {
                    2.55
                } else {
                    2.15
                }
            }
            StanceKind::Crouching if is_grounded && horiz_speed >= 0.75 => 1.65,
            StanceKind::Prone | StanceKind::Supine if is_grounded && horiz_speed >= 0.75 => 1.15,
            _ => {
                self.dist_accum = 0.0;
                return false;
            }
        };
        self.dist_accum += horiz_speed * dt.clamp(0.0, 0.05);
        if self.dist_accum >= stride_m {
            self.dist_accum -= stride_m;
            true
        } else {
            false
        }
    }
}

/// Procedural placeholder & path-override audio router with pooled 2D & 3D voices.
///
/// Checks `res://assets/audio/<cue_slug>.wav` / `.ogg` first so forks can drop in bespoke
/// recordings with zero Rust edits; otherwise synthesizes crisp 16-bit PCM `AudioStreamWav`
/// buffers at startup.
pub struct AudioRouter {
    streams: HashMap<SoundCue, Gd<AudioStream>>,
    weapon_streams: HashMap<WeaponId, (String, Option<Gd<AudioStream>>)>,
    ability_streams: HashMap<AbilityId, (String, Option<Gd<AudioStream>>)>,
    pool_2d: Vec<Gd<AudioStreamPlayer>>,
    pool_3d: Vec<Gd<AudioStreamPlayer3D>>,
    cursor_2d: usize,
    cursor_3d: usize,
    rng_state: u32,
    played_count: u64,
    last_cue: String,
    is_headless: bool,
}

impl Default for AudioRouter {
    fn default() -> Self {
        Self {
            streams: HashMap::new(),
            weapon_streams: HashMap::new(),
            ability_streams: HashMap::new(),
            pool_2d: Vec::new(),
            pool_3d: Vec::new(),
            cursor_2d: 0,
            cursor_3d: 0,
            rng_state: 0x5A17_9C3D,
            played_count: 0,
            last_cue: String::new(),
            is_headless: false,
        }
    }
}

impl AudioRouter {
    pub fn initialize(&mut self, parent: &mut Gd<Node>, is_headless: bool) {
        self.is_headless = is_headless;
        ensure_audio_buses();

        // Load optional override files or synthesize procedural PCM placeholder cues
        self.streams.clear();
        for cue in SoundCue::ALL {
            let stream = load_override_stream_by_slug(cue.slug())
                .unwrap_or_else(|| synthesize_cue_wav(cue).upcast::<AudioStream>());
            self.streams.insert(cue, stream);
        }

        if is_headless {
            return;
        }

        let mut container = Node::new_alloc();
        container.set_name("AudioPool");
        parent.add_child(&container);

        self.pool_2d.clear();
        for i in 0..POOL_2D_VOICES {
            let mut p = AudioStreamPlayer::new_alloc();
            p.set_name(&format!("Voice2D_{i}"));
            p.set_bus(BUS_SFX);
            container.add_child(&p);
            self.pool_2d.push(p);
        }

        self.pool_3d.clear();
        for i in 0..POOL_3D_VOICES {
            let mut p = AudioStreamPlayer3D::new_alloc();
            p.set_name(&format!("Voice3D_{i}"));
            p.set_bus(BUS_SFX);
            p.set_unit_size(6.5);
            p.set_max_distance(58.0);
            container.add_child(&p);
            self.pool_3d.push(p);
        }
    }

    /// Loads per-weapon shot audio streams from `[assets.audio]` in `GameContentBundle`.
    /// Checks `res://assets/audio/<shot_cue>.{wav,ogg}` (or a direct `res://...` path) first,
    /// falling back to the configured procedural PCM synthesizer when no audio asset exists.
    pub fn load_weapon_cues(&mut self, bundle: &GameContentBundle) {
        self.weapon_streams.clear();
        for spec in bundle.sim.weapons.specs() {
            let Some(assets) = bundle.weapon_assets_for(spec.id) else {
                continue;
            };
            let cue_slug = assets
                .audio
                .shot_cue
                .as_deref()
                .unwrap_or(spec.slug.as_str());
            let stream = load_override_stream_by_slug(cue_slug).or_else(|| {
                let synth_cue = match assets.audio.fallback_synth {
                    SynthAudioFallback::Rifle => Some(SoundCue::ShotRifle),
                    SynthAudioFallback::Pistol => Some(SoundCue::ShotPistol),
                    SynthAudioFallback::Knife => Some(SoundCue::KnifeSlash),
                    SynthAudioFallback::None => None,
                }?;
                self.streams
                    .get(&synth_cue)
                    .cloned()
                    .or_else(|| Some(synthesize_cue_wav(synth_cue).upcast::<AudioStream>()))
            });
            self.weapon_streams
                .insert(spec.id, (cue_slug.to_string(), stream));
        }
    }

    /// Loads per-ability audio streams from `[assets]` in `GameContentBundle`, falling back
    /// to `SoundCue::DashWhoosh` when no audio asset file is present.
    pub fn load_ability_cues(&mut self, bundle: &GameContentBundle) {
        self.ability_streams.clear();
        for spec in bundle.sim.abilities.specs() {
            let cue_slug = bundle
                .ability_assets_for(spec.id)
                .and_then(|a| a.audio_cue.as_deref())
                .unwrap_or(SoundCue::DashWhoosh.slug());
            let stream = load_override_stream_by_slug(cue_slug).or_else(|| {
                self.streams
                    .get(&SoundCue::DashWhoosh)
                    .cloned()
                    .or_else(|| {
                        Some(synthesize_cue_wav(SoundCue::DashWhoosh).upcast::<AudioStream>())
                    })
            });
            self.ability_streams
                .insert(spec.id, (cue_slug.to_string(), stream));
        }
    }

    pub fn cue_count(&self) -> usize {
        self.streams.len()
    }

    pub fn played_count(&self) -> u64 {
        self.played_count
    }

    pub fn last_cue(&self) -> &str {
        &self.last_cue
    }

    pub fn play_2d(&mut self, cue: SoundCue, volume_db: f32, pitch_jitter: f32) {
        self.played_count = self.played_count.saturating_add(1);
        self.last_cue = cue.slug().to_string();
        let Some(stream) = self.streams.get(&cue).cloned() else {
            return;
        };
        self.play_stream_2d(&stream, cue.default_bus(), volume_db, pitch_jitter);
    }

    pub fn play_3d(
        &mut self,
        cue: SoundCue,
        world_pos: Vector3,
        volume_db: f32,
        pitch_jitter: f32,
    ) {
        self.played_count = self.played_count.saturating_add(1);
        self.last_cue = cue.slug().to_string();
        let Some(stream) = self.streams.get(&cue).cloned() else {
            return;
        };
        self.play_stream_3d(&stream, world_pos, volume_db, pitch_jitter);
    }

    pub fn play_weapon_shot_2d(&mut self, weapon_id: WeaponId, volume_db: f32, pitch_jitter: f32) {
        let Some((cue_name, stream)) = self.weapon_streams.get(&weapon_id).cloned() else {
            self.play_2d(SoundCue::ShotRifle, volume_db, pitch_jitter);
            return;
        };
        self.played_count = self.played_count.saturating_add(1);
        self.last_cue = cue_name;
        if let Some(stream) = stream {
            self.play_stream_2d(&stream, BUS_SFX, volume_db, pitch_jitter);
        }
    }

    pub fn play_weapon_shot_3d(
        &mut self,
        weapon_id: WeaponId,
        world_pos: Vector3,
        volume_db: f32,
        pitch_jitter: f32,
    ) {
        let Some((cue_name, stream)) = self.weapon_streams.get(&weapon_id).cloned() else {
            self.play_3d(SoundCue::ShotRifle, world_pos, volume_db, pitch_jitter);
            return;
        };
        self.played_count = self.played_count.saturating_add(1);
        self.last_cue = cue_name;
        if let Some(stream) = stream {
            self.play_stream_3d(&stream, world_pos, volume_db, pitch_jitter);
        }
    }

    pub fn play_ability_2d(&mut self, ability_id: AbilityId, volume_db: f32, pitch_jitter: f32) {
        let Some((cue_name, stream)) = self.ability_streams.get(&ability_id).cloned() else {
            self.play_2d(SoundCue::DashWhoosh, volume_db, pitch_jitter);
            return;
        };
        self.played_count = self.played_count.saturating_add(1);
        self.last_cue = cue_name;
        if let Some(stream) = stream {
            self.play_stream_2d(&stream, BUS_SFX, volume_db, pitch_jitter);
        }
    }

    fn play_stream_2d(
        &mut self,
        stream: &Gd<AudioStream>,
        bus: &str,
        volume_db: f32,
        pitch_jitter: f32,
    ) {
        if self.is_headless || self.pool_2d.is_empty() {
            return;
        }
        let pitch = 1.0 + self.next_jitter(pitch_jitter);
        let idx = self.cursor_2d % self.pool_2d.len();
        self.cursor_2d = self.cursor_2d.wrapping_add(1);
        let p = &mut self.pool_2d[idx];
        if !p.is_inside_tree() {
            return;
        }
        p.set_bus(bus);
        p.set_stream(stream);
        p.set_volume_db(volume_db);
        p.set_pitch_scale(pitch.clamp(0.65, 1.50));
        p.play();
    }

    fn play_stream_3d(
        &mut self,
        stream: &Gd<AudioStream>,
        world_pos: Vector3,
        volume_db: f32,
        pitch_jitter: f32,
    ) {
        if self.is_headless || self.pool_3d.is_empty() {
            return;
        }
        let pitch = 1.0 + self.next_jitter(pitch_jitter);
        let idx = self.cursor_3d % self.pool_3d.len();
        self.cursor_3d = self.cursor_3d.wrapping_add(1);
        let p = &mut self.pool_3d[idx];
        if !p.is_inside_tree() {
            return;
        }
        p.set_bus(BUS_SFX);
        p.set_global_position(world_pos);
        p.set_stream(stream);
        p.set_volume_db(volume_db);
        p.set_pitch_scale(pitch.clamp(0.65, 1.50));
        p.play();
    }

    fn next_jitter(&mut self, max_amp: f32) -> f32 {
        if max_amp <= 0.0001 {
            return 0.0;
        }
        // Fast deterministic xorshift32
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        let norm = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
        norm * max_amp
    }
}

fn load_override_stream_by_slug(slug: &str) -> Option<Gd<AudioStream>> {
    let mut loader = ResourceLoader::singleton();
    if slug.starts_with("res://") {
        if loader.exists(slug)
            && let Ok(stream) = try_load::<AudioStream>(slug)
        {
            return Some(stream);
        }
        return None;
    }
    for ext in ["wav", "ogg"] {
        let path = format!("res://assets/audio/{slug}.{ext}");
        if loader.exists(&path)
            && let Ok(stream) = try_load::<AudioStream>(&path)
        {
            return Some(stream);
        }
    }
    None
}

fn synthesize_cue_wav(cue: SoundCue) -> Gd<AudioStreamWav> {
    let samples = generate_pcm_samples(cue);
    let mut bytes = PackedByteArray::new();
    bytes.resize(samples.len() * 2);
    let slice = bytes.as_mut_slice();
    for (i, &s) in samples.iter().enumerate() {
        let q = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
        let [lo, hi] = q.to_le_bytes();
        slice[i * 2] = lo;
        slice[i * 2 + 1] = hi;
    }

    let mut wav = AudioStreamWav::new_gd();
    wav.set_format(WavFormat::FORMAT_16_BITS);
    wav.set_mix_rate(SAMPLE_RATE);
    wav.set_stereo(false);
    wav.set_data(&bytes);
    wav
}

fn synth(dur_sec: f32, mut sample_fn: impl FnMut(f32) -> f32) -> Vec<f32> {
    let sr = SAMPLE_RATE as f32;
    let n = (sr * dur_sec) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(sample_fn(i as f32 / sr));
    }
    out
}

fn generate_pcm_samples(cue: SoundCue) -> Vec<f32> {
    let mut noise_state: u32 = 0x1357_2468 ^ (cue as u32).wrapping_mul(0x9E37_79B1);
    let mut next_noise = || -> f32 {
        noise_state = noise_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((noise_state >> 9) as f32 / ((1u32 << 23) as f32)) * 2.0 - 1.0
    };

    match cue {
        SoundCue::ShotRifle => {
            let mut lp = 0.0f32;
            synth(0.16, |t| {
                let snap = (-t * 48.0).exp() * next_noise();
                lp += 0.35 * (next_noise() - lp);
                let tail = (-t * 17.0).exp() * lp * 0.72;
                let punch_f = 185.0 * (-t * 28.0).exp() + 52.0;
                let punch = (TAU * punch_f * t).sin() * (-t * 26.0).exp() * 0.65;
                ((snap * 0.85 + tail + punch) * 0.75).tanh()
            })
        }
        SoundCue::ShotPistol => synth(0.12, |t| {
            let crack = (-t * 62.0).exp() * next_noise() * 0.90;
            let pop_f = 280.0 * (-t * 38.0).exp() + 95.0;
            let pop = (TAU * pop_f * t).sin() * (-t * 34.0).exp() * 0.55;
            ((crack + pop) * 0.80).tanh()
        }),
        SoundCue::KnifeSlash => {
            let mut prev = 0.0f32;
            synth(0.15, |t| {
                let env = (t / 0.025).min(1.0) * (-t * 22.0).exp();
                let raw = next_noise();
                let hp = raw - prev * 0.72;
                prev = raw;
                let ring = (TAU * (1200.0 - 450.0 * t / 0.15) * t).sin() * 0.18;
                (hp * 0.55 + ring) * env * 0.72
            })
        }
        SoundCue::WeaponBash => {
            let mut lp = 0.0f32;
            synth(0.14, |t| {
                lp += 0.18 * (next_noise() - lp);
                let thud_f = 135.0 * (-t * 22.0).exp() + 45.0;
                let thud = (TAU * thud_f * t).sin() * (-t * 24.0).exp() * 0.85;
                let whoosh = lp * (-t * 18.0).exp() * 0.45;
                ((thud + whoosh) * 0.85).tanh()
            })
        }
        SoundCue::ReloadStart => synth(0.18, |t| {
            let c1 = (-t * 95.0).exp() * ((TAU * 1450.0 * t).sin() * 0.5 + next_noise() * 0.5);
            let t2 = (t - 0.075).max(0.0);
            let c2 = if t >= 0.075 {
                (-t2 * 85.0).exp() * ((TAU * 980.0 * t2).sin() * 0.55 + next_noise() * 0.45)
            } else {
                0.0
            };
            (c1 * 0.55 + c2 * 0.65).clamp(-0.9, 0.9)
        }),
        SoundCue::DryFire => synth(0.055, |t| {
            let env = (-t * 140.0).exp();
            let click = (TAU * 2200.0 * t).sin() * 0.45 + next_noise() * 0.55;
            click * env * 0.65
        }),
        SoundCue::HitBody => synth(0.065, |t| {
            let env = (-t * 85.0).exp();
            let tick = (TAU * 1650.0 * t).sin() * 0.65 + (TAU * 820.0 * t).sin() * 0.35;
            tick * env * 0.72
        }),
        SoundCue::HitHeadshot => synth(0.13, |t| {
            let env = (-t * 32.0).exp();
            let dink = (TAU * 2420.0 * t).sin() * 0.55
                + (TAU * 3680.0 * t).sin() * 0.35
                + (TAU * 1210.0 * t).sin() * 0.25;
            (dink * env * 0.80).clamp(-0.95, 0.95)
        }),
        SoundCue::KillConfirm => synth(0.20, |t| {
            let note1 = (TAU * 880.0 * t).sin() * (-t * 28.0).exp() * 0.45;
            let t2 = (t - 0.045).max(0.0);
            let note2 = if t >= 0.045 {
                ((TAU * 1318.5 * t2).sin() * 0.55 + (TAU * 1760.0 * t2).sin() * 0.30)
                    * (-t2 * 18.0).exp()
            } else {
                0.0
            };
            (note1 + note2).clamp(-0.9, 0.9)
        }),
        SoundCue::DamageTaken => {
            let mut lp = 0.0f32;
            synth(0.13, |t| {
                lp += 0.22 * (next_noise() - lp);
                let thump = (TAU * (110.0 - 45.0 * t / 0.13) * t).sin() * (-t * 26.0).exp();
                ((thump * 0.78 + lp * (-t * 32.0).exp() * 0.45) * 0.85).tanh()
            })
        }
        SoundCue::Footstep => {
            let mut lp = 0.0f32;
            synth(0.075, |t| {
                lp += 0.20 * (next_noise() - lp);
                let step = (TAU * 92.0 * t).sin() * (-t * 52.0).exp() * 0.55
                    + lp * (-t * 42.0).exp() * 0.45;
                step * 0.52
            })
        }
        SoundCue::SlideWhoosh => {
            let mut lp = 0.0f32;
            synth(0.34, |t| {
                let env = (t / 0.035).min(1.0) * (-t * 6.5).exp();
                lp += 0.16 * (next_noise() - lp);
                lp * env * 0.68
            })
        }
        SoundCue::DashWhoosh => {
            let mut lp = 0.0f32;
            synth(0.22, |t| {
                let env = (t / 0.02).min(1.0) * (-t * 12.0).exp();
                lp += 0.28 * (next_noise() - lp);
                let sweep = (TAU * (440.0 + 360.0 * (-t * 14.0).exp()) * t).sin() * 0.24;
                (lp * 0.68 + sweep) * env * 0.78
            })
        }
        SoundCue::JumpPad => synth(0.26, |t| {
            let freq = 220.0 + 680.0 * (t / 0.26).powf(0.75);
            let env = (t / 0.015).min(1.0) * (-t * 8.5).exp();
            let tone = (TAU * freq * t).sin() * 0.65 + (TAU * freq * 1.5 * t).sin() * 0.22;
            tone * env * 0.72
        }),
        SoundCue::DiveLaunch => {
            let mut lp = 0.0f32;
            synth(0.24, |t| {
                let env = (t / 0.025).min(1.0) * (-t * 10.5).exp();
                lp += 0.22 * (next_noise() - lp);
                let sweep = (TAU * (260.0 + 220.0 * (-t * 11.0).exp()) * t).sin() * 0.30;
                (lp * 0.72 + sweep) * env * 0.76
            })
        }
        SoundCue::DiveLand => {
            let mut lp = 0.0f32;
            synth(0.20, |t| {
                lp += 0.14 * (next_noise() - lp);
                let thud = (TAU * (85.0 - 38.0 * (t / 0.20)) * t).sin() * (-t * 22.0).exp() * 0.85;
                let scuff = lp * (-t * 16.0).exp() * 0.48;
                ((thud + scuff) * 0.90).tanh()
            })
        }
        SoundCue::WallJump => {
            let mut lp = 0.0f32;
            synth(0.14, |t| {
                lp += 0.28 * (next_noise() - lp);
                let slap = (TAU * (190.0 + 140.0 * (-t * 28.0).exp()) * t).sin()
                    * (-t * 32.0).exp()
                    * 0.70;
                let push = lp * (-t * 24.0).exp() * 0.55;
                ((slap + push) * 0.88).tanh()
            })
        }
        SoundCue::WallRunStep => {
            let mut lp = 0.0f32;
            synth(0.065, |t| {
                lp += 0.26 * (next_noise() - lp);
                let tap = (TAU * 135.0 * t).sin() * (-t * 62.0).exp() * 0.55
                    + lp * (-t * 50.0).exp() * 0.45;
                tap * 0.56
            })
        }
        SoundCue::MantleClimb => {
            let mut lp = 0.0f32;
            synth(0.26, |t| {
                lp += 0.18 * (next_noise() - lp);
                let grab = (-t * 48.0).exp() * ((TAU * 160.0 * t).sin() * 0.50 + lp * 0.50);
                let t2 = (t - 0.11).max(0.0);
                let heave = if t >= 0.11 {
                    (-t2 * 24.0).exp() * ((TAU * 120.0 * t2).sin() * 0.45 + lp * 0.55)
                } else {
                    0.0
                };
                ((grab * 0.65 + heave * 0.70) * 0.85).tanh()
            })
        }
        SoundCue::UiClick => synth(0.035, |t| {
            let env = (-t * 155.0).exp();
            (TAU * 1320.0 * t).sin() * env * 0.48
        }),
    }
}
