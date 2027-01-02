use std::collections::HashMap;

use godot::classes::animation::LoopMode;
use godot::classes::AnimationPlayer;
use godot::prelude::*;
use trigger_core::{WeaponId, WeaponPhase, WeaponState};

pub const FP_REQUIRED_CLIPS: &[&str] = &[
    "Idle",
    "Fire",
    "Reload_Tac",
    "Reload_Empty",
    "Draw",
    "Holster",
    "Sprint",
    "WeaponBash",
    "Dash",
];

/// Contract-driven first-person skeletal animation driver layered underneath
/// procedural `ViewmodelRig` ADS alignment, sway, and recoil springs.
#[derive(Default)]
pub struct FpAnimDriver {
    players: HashMap<WeaponId, Gd<AnimationPlayer>>,
    active_weapon: WeaponId,
    current_clip: &'static str,
    oneshot_remaining: f32,
    last_phase_tag: u8,
}

impl FpAnimDriver {
    pub fn register_weapon_player(
        &mut self,
        weapon_id: WeaponId,
        player: Gd<AnimationPlayer>,
        arms_name: &str,
    ) {
        for &clip in FP_REQUIRED_CLIPS {
            if let Some(mut anim) = player.get_animation(clip) {
                let looping = matches!(clip, "Idle" | "Sprint");
                anim.set_loop_mode(if looping {
                    LoopMode::LINEAR
                } else {
                    LoopMode::NONE
                });
            } else {
                godot_warn!(
                    "[FpAnim] Missing Asset Contract clip `{clip}` on {arms_name} AnimationPlayer."
                );
            }
        }
        self.players.insert(weapon_id, player);
    }

    pub fn has_clips_for(&self, weapon_id: WeaponId) -> bool {
        self.players
            .get(&weapon_id)
            .is_some_and(|p| p.has_animation("Idle"))
    }

    pub fn set_active_weapon(&mut self, weapon_id: WeaponId, play_draw: bool, draw_sec: f32) {
        self.active_weapon = weapon_id;
        self.oneshot_remaining = 0.0;
        if play_draw && draw_sec > 0.02 {
            self.last_phase_tag = 1;
            self.play_scaled_oneshot("Draw", draw_sec, 0.05);
        } else {
            self.last_phase_tag = 0;
            self.play_clip("Idle", 0.06, 1.0, false);
        }
    }

    pub fn trigger_fire(&mut self) {
        self.play_clip("Fire", 0.03, 1.0, true);
        self.oneshot_remaining = self.clip_length("Fire").clamp(0.12, 0.45);
    }

    pub fn trigger_bash(&mut self) {
        self.play_clip("WeaponBash", 0.04, 1.0, true);
        self.oneshot_remaining = self.clip_length("WeaponBash").clamp(0.24, 0.55);
    }

    pub fn trigger_dash(&mut self) {
        // Don't stomp active reload or melee bash with a subtle dash tuck
        if matches!(
            self.current_clip,
            "Reload_Tac" | "Reload_Empty" | "WeaponBash" | "Holster"
        ) {
            return;
        }
        self.play_clip("Dash", 0.05, 1.0, true);
        self.oneshot_remaining = self.clip_length("Dash").clamp(0.20, 0.40);
    }

    pub fn reset(&mut self) {
        self.oneshot_remaining = 0.0;
        self.last_phase_tag = 0;
        self.play_clip("Idle", 0.05, 1.0, true);
    }

    pub fn current_clip(&self) -> &'static str {
        if self.current_clip.is_empty() {
            "Idle"
        } else {
            self.current_clip
        }
    }

    pub fn update(&mut self, dt: f32, weapon: &WeaponState, is_alive: bool) {
        if !is_alive {
            return;
        }
        if weapon.weapon_id != self.active_weapon {
            self.active_weapon = weapon.weapon_id;
            self.oneshot_remaining = 0.0;
            self.last_phase_tag = 0;
        }
        let dt = dt.clamp(0.0, 0.05);
        self.oneshot_remaining = (self.oneshot_remaining - dt).max(0.0);

        let spec = weapon.spec();
        let phase_tag = match weapon.phase {
            WeaponPhase::Equipping { .. } => 1,
            WeaponPhase::Holstering { .. } => 2,
            WeaponPhase::Reloading {
                is_empty: false, ..
            } => 3,
            WeaponPhase::Reloading { is_empty: true, .. } => 4,
            WeaponPhase::Ready => 5,
        };

        // Trigger phase-driven skeletal clips on transition edges
        if phase_tag != self.last_phase_tag {
            self.last_phase_tag = phase_tag;
            match weapon.phase {
                WeaponPhase::Equipping { .. } => {
                    self.oneshot_remaining = 0.0;
                    self.play_scaled_oneshot("Draw", spec.handling.draw_sec, 0.05);
                    return;
                }
                WeaponPhase::Holstering { .. } => {
                    self.oneshot_remaining = 0.0;
                    self.play_scaled_oneshot("Holster", spec.handling.holster_sec, 0.05);
                    return;
                }
                WeaponPhase::Reloading { is_empty, .. } => {
                    self.oneshot_remaining = 0.0;
                    let (clip, dur) = if is_empty {
                        ("Reload_Empty", spec.reload.empty_reload_sec)
                    } else {
                        ("Reload_Tac", spec.reload.tactical_reload_sec)
                    };
                    self.play_scaled_oneshot(clip, dur, 0.08);
                    return;
                }
                WeaponPhase::Ready => {}
            }
        }

        // Hold active non-Ready phase clip (Draw/Holster/Reload) or active one-shot impulse
        if !matches!(weapon.phase, WeaponPhase::Ready) || self.oneshot_remaining > 0.0 {
            return;
        }

        // Steady locomotion layer: Sprint vs Idle
        let desired = if weapon.is_sprinting && weapon.ads_alpha < 0.25 {
            "Sprint"
        } else {
            "Idle"
        };
        if self.current_clip != desired {
            self.play_clip(desired, 0.14, 1.0, false);
        }
    }

    fn clip_length(&self, clip: &str) -> f32 {
        self.players
            .get(&self.active_weapon)
            .and_then(|p| p.get_animation(clip))
            .map(|a| a.get_length())
            .unwrap_or(0.35)
    }

    fn play_scaled_oneshot(&mut self, clip: &'static str, target_sec: f32, blend: f64) {
        let len = self.clip_length(clip);
        let speed = if target_sec > 0.05 && len > 0.05 {
            (len / target_sec).clamp(0.4, 3.0)
        } else {
            1.0
        };
        self.play_clip(clip, blend, speed, true);
    }

    fn play_clip(&mut self, clip: &'static str, blend: f64, speed: f32, restart: bool) {
        let Some(player) = self.players.get_mut(&self.active_weapon) else {
            self.current_clip = clip;
            return;
        };
        if !player.is_inside_tree() || !player.has_animation(clip) {
            self.current_clip = clip;
            return;
        }
        // Only rewind when re-triggering the exact same active clip; calling `stop()` before
        // switching clips would clear Godot's blend state and disable crossfading.
        let same_clip = self.current_clip == clip;
        if restart && same_clip {
            player.seek_ex(0.0).update(true).done();
        }
        player
            .play_ex()
            .name(clip)
            .custom_blend(if same_clip { 0.0 } else { blend })
            .custom_speed(speed)
            .done();
        self.current_clip = clip;
    }
}
