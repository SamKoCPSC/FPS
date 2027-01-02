use std::collections::HashMap;

use godot::classes::animation::LoopMode;
use godot::classes::{
    AnimationPlayer, BoneAttachment3D, MeshInstance3D, Node, Node3D, PackedScene, Skeleton3D,
    StandardMaterial3D,
};
use godot::prelude::*;
use trigger_content::{CharacterAssetConfig, GameContentBundle};
use trigger_core::{StanceKind, WeaponId};

use crate::player_controller::find_first_descendant;

pub const TP_REQUIRED_CLIPS: &[&str] = &[
    "Idle",
    "Run",
    "Sprint",
    "Crouch_Idle",
    "Crouch_Walk",
    "Slide",
    "Prone_Idle",
    "Prone_Crawl",
    "Jump_Air",
    "Death",
    "Supine_Idle",
    "Supine_Crawl",
    "Dive",
    "WallRun_L",
    "WallRun_R",
    "Mantle",
];

/// Drives Trigger's rigged 3P humanoid character for remote players.
///
/// Selects locomotion/stance/death clips from pose state, applies per-team armor material
/// overrides, mounts forward-aligned 3P weapon meshes on the configured weapon socket bone,
/// and composes additive chest aim pitch & lateral lean strictly post-animation.
#[derive(Default)]
pub struct TpAnimDriver {
    root: Option<Gd<Node3D>>,
    skeleton: Option<Gd<Skeleton3D>>,
    anim_player: Option<Gd<AnimationPlayer>>,
    body_mesh: Option<Gd<MeshInstance3D>>,
    team_surface_idx: Option<i32>,
    team_fallback_surface: i32,
    weapon_socket: Option<Gd<BoneAttachment3D>>,
    tp_weapons: HashMap<WeaponId, Gd<Node3D>>,
    active_weapon: WeaponId,
    current_clip: &'static str,
    ability_clip_remaining: f32,
    was_alive: bool,
    spine_bone_idx: i32,
    desired_chest_pitch: f32,
    desired_chest_lean: f32,
}

impl TpAnimDriver {
    pub fn bind_from_root(
        &mut self,
        root: Gd<Node3D>,
        mount_weapons: bool,
        initial_weapon: WeaponId,
        character_assets: &CharacterAssetConfig,
        content: &GameContentBundle,
    ) {
        let root_node = root.clone().upcast::<Node>();
        let skeleton = find_first_descendant::<Skeleton3D>(&root_node);
        let mut anim_player = find_first_descendant::<AnimationPlayer>(&root_node);
        let body_mesh = find_first_descendant::<MeshInstance3D>(&root_node);

        if let Some(player) = &mut anim_player {
            for &clip in TP_REQUIRED_CLIPS {
                if let Some(mut anim) = player.get_animation(clip) {
                    let looping = !matches!(clip, "Death" | "Mantle");
                    anim.set_loop_mode(if looping {
                        LoopMode::LINEAR
                    } else {
                        LoopMode::NONE
                    });
                } else {
                    godot_warn!("[TpAnim] Missing 3P mannequin clip `{clip}`.");
                }
            }
        }

        // Locate the surface index bound to the configured team-armor material name
        let armor_match = character_assets.tp_rig.team_armor_material_match.as_str();
        let mut team_surface_idx = None;
        if let Some(mesh_inst) = &body_mesh
            && let Some(mesh) = mesh_inst.get_mesh()
        {
            for idx in 0..mesh.get_surface_count() {
                if let Some(mat) = mesh.surface_get_material(idx)
                    && mat.get_name().to_string().contains(armor_match)
                {
                    team_surface_idx = Some(idx);
                    break;
                }
            }
        }

        let mut spine_bone_idx = -1;
        let mut weapon_socket = None;
        let mut tp_weapons = HashMap::new();

        if let Some(mut skel) = skeleton.clone() {
            spine_bone_idx = skel.find_bone(character_assets.tp_rig.chest_bone.as_str());
            let socket_bone = character_assets.tp_rig.weapon_socket_bone.as_str();
            if mount_weapons && skel.find_bone(socket_bone) >= 0 {
                let mut socket = BoneAttachment3D::new_alloc();
                socket.set_name("TpWeaponSocket");
                socket.set_bone_name(socket_bone);
                skel.add_child(&socket);

                // Mount lightweight 3P weapon props onto the socket bone from `GameContentBundle`.
                for spec in content.sim.weapons.specs() {
                    let wid = spec.id;
                    let assets = content.weapon_assets_or_default(wid);
                    let path = assets.tp_attach.resolved_scene(&assets.viewmodel);
                    if let Ok(packed) = try_load::<PackedScene>(path)
                        && let Some(inst) = packed.instantiate()
                        && let Ok(mut wnode) = inst.try_cast::<Node3D>()
                    {
                        wnode.set_name(&format!("TpWeapon_{}", spec.slug));
                        let off = assets.tp_attach.offset;
                        let rot = assets.tp_attach.rotation_deg;
                        wnode.set_position(Vector3::new(off[0], off[1], off[2]));
                        wnode.set_rotation_degrees(Vector3::new(rot[0], rot[1], rot[2]));
                        wnode.set_scale(Vector3::splat(assets.tp_attach.scale));
                        wnode.set_visible(wid == initial_weapon);
                        socket.add_child(&wnode);
                        tp_weapons.insert(wid, wnode);
                    }
                }
                weapon_socket = Some(socket);
            }
        }

        self.root = Some(root);
        self.skeleton = skeleton;
        self.anim_player = anim_player;
        self.body_mesh = body_mesh;
        self.team_surface_idx = team_surface_idx;
        self.team_fallback_surface = character_assets.tp_rig.team_armor_fallback_surface;
        self.weapon_socket = weapon_socket;
        self.tp_weapons = tp_weapons;
        self.active_weapon = initial_weapon;
        self.ability_clip_remaining = 0.0;
        self.was_alive = true;
        self.spine_bone_idx = spine_bone_idx;
        self.desired_chest_pitch = 0.0;
        self.desired_chest_lean = 0.0;
        self.play_clip("Idle", 0.0, true);
    }

    pub fn is_bound(&self) -> bool {
        self.root.is_some()
    }

    pub fn set_visible(&mut self, visible: bool) {
        if let Some(root) = &mut self.root {
            root.set_visible(visible);
        }
    }

    pub fn apply_team_color(&mut self, color: Color) {
        let Some(mesh_inst) = &mut self.body_mesh else {
            return;
        };
        let surface_idx = self.team_surface_idx.unwrap_or(self.team_fallback_surface);
        let mut mat = StandardMaterial3D::new_gd();
        mat.set_albedo(color);
        mat.set_roughness(0.46);
        mat.set_metallic(0.18);
        mesh_inst.set_surface_override_material(surface_idx, &mat);
    }

    pub fn play_ability_clip(&mut self, clip: &str) {
        if let Some(player) = &mut self.anim_player
            && player.has_animation(clip)
        {
            // Never mutate `LoopMode` on shared `.glb` `Animation` resources; gate resumption
            // via an explicit one-shot timer seeded from the clip's authored length.
            let duration = player
                .get_animation(clip)
                .map_or(0.35, |anim| anim.get_length().clamp(0.1, 2.0));
            player.play_ex().name(clip).custom_blend(0.08).done();
            self.ability_clip_remaining = duration;
        }
    }

    pub fn step_ability_oneshot(&mut self, dt: f32) {
        if self.ability_clip_remaining > 0.0 {
            self.ability_clip_remaining = (self.ability_clip_remaining - dt).max(0.0);
            if self.ability_clip_remaining == 0.0 {
                // Force the next `update_pose` call to re-trigger the current locomotion clip.
                self.current_clip = "";
            }
        }
    }

    pub fn set_weapon(&mut self, weapon_id: WeaponId) {
        if weapon_id == self.active_weapon {
            return;
        }
        self.active_weapon = weapon_id;
        for (&wid, node) in &mut self.tp_weapons {
            node.set_visible(wid == weapon_id);
        }
    }

    pub fn current_clip(&self) -> &'static str {
        if self.current_clip.is_empty() {
            "Idle"
        } else {
            self.current_clip
        }
    }

    pub fn muzzle_world_position(&self) -> Option<Vector3> {
        if let Some(wnode) = self.tp_weapons.get(&self.active_weapon)
            && wnode.is_inside_tree()
        {
            if let Some(muzzle) = wnode.try_get_node_as::<Node3D>("Muzzle")
                && muzzle.is_inside_tree()
            {
                return Some(muzzle.get_global_position());
            }
            return Some(wnode.get_global_position());
        }
        self.weapon_socket
            .as_ref()
            .filter(|s| s.is_inside_tree())
            .map(|s| s.get_global_position())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_pose(
        &mut self,
        is_alive: bool,
        is_grounded: bool,
        stance: StanceKind,
        horiz_speed: f32,
        pitch: f32,
        lean_amount: f32,
        wall_run_side: i8,
        weapon_id: WeaponId,
    ) {
        if !self.is_bound() {
            return;
        }
        self.set_weapon(weapon_id);

        if !is_alive {
            self.ability_clip_remaining = 0.0;
            self.desired_chest_pitch = 0.0;
            self.desired_chest_lean = 0.0;
            if self.was_alive || self.current_clip != "Death" {
                self.was_alive = false;
                self.play_clip("Death", 0.08, true);
            }
            return;
        }

        let respawned = !self.was_alive;
        self.was_alive = true;
        if respawned {
            self.ability_clip_remaining = 0.0;
        }

        if self.ability_clip_remaining <= 0.0 {
            let desired = select_tp_clip(is_grounded, stance, horiz_speed, wall_run_side);
            if respawned || self.current_clip != desired {
                self.play_clip(desired, if respawned { 0.0 } else { 0.12 }, respawned);
            }
        }

        self.desired_chest_pitch = if stance.is_low_prone() || stance == StanceKind::Diving || stance == StanceKind::Mantling {
            0.0
        } else {
            (pitch * 0.35).clamp(-0.42, 0.42)
        };
        self.desired_chest_lean = if stance.allows_lean() {
            lean_amount.clamp(-1.0, 1.0) * 0.28
        } else {
            0.0
        };
    }

    /// Composes additive `Chest` aim pitch & lateral lean strictly AFTER `AnimationPlayer`
    /// evaluates the clip (called from `PlayerController::process` at `process_priority = 10`).
    /// `Chest` rest-pose local `+X` aligns with world `-X` (left) and local `+Z` aligns with
    /// world `-Z` (forward), so `-desired_chest_pitch` around local `+X` pitches upward on
    /// `pitch > 0`, and `+desired_chest_lean` around local `+Z` tilts the torso right on `lean > 0`.
    pub fn apply_post_anim_aim_pitch(&mut self) {
        if !self.was_alive
            || (self.desired_chest_pitch.abs() < 1e-4 && self.desired_chest_lean.abs() < 1e-4)
        {
            return;
        }
        if !self.anim_player.as_ref().is_some_and(|p| p.is_playing()) {
            return;
        }
        if let Some(skel) = &mut self.skeleton
            && self.spine_bone_idx >= 0
            && skel.is_inside_tree()
        {
            let animated = skel.get_bone_pose_rotation(self.spine_bone_idx);
            let pitch_q = Quaternion::from_axis_angle(Vector3::RIGHT, -self.desired_chest_pitch);
            let lean_q = Quaternion::from_axis_angle(Vector3::BACK, self.desired_chest_lean);
            skel.set_bone_pose_rotation(self.spine_bone_idx, animated * pitch_q * lean_q);
        }
    }

    fn play_clip(&mut self, clip: &'static str, blend: f64, restart: bool) {
        let Some(player) = &mut self.anim_player else {
            self.current_clip = clip;
            return;
        };
        if !player.is_inside_tree() || !player.has_animation(clip) {
            self.current_clip = clip;
            return;
        }
        let same_clip = self.current_clip == clip;
        if restart && same_clip {
            player.seek_ex(0.0).update(true).done();
        }
        player
            .play_ex()
            .name(clip)
            .custom_blend(if same_clip { 0.0 } else { blend })
            .done();
        self.current_clip = clip;
    }
}

pub fn select_tp_clip(
    is_grounded: bool,
    stance: StanceKind,
    horiz_speed: f32,
    wall_run_side: i8,
) -> &'static str {
    match stance {
        StanceKind::Sliding => "Slide",
        StanceKind::Diving => "Dive",
        StanceKind::Mantling => "Mantle",
        StanceKind::WallRunning => {
            if wall_run_side < 0 {
                "WallRun_L"
            } else {
                "WallRun_R"
            }
        }
        StanceKind::Prone => {
            if horiz_speed > 0.35 {
                "Prone_Crawl"
            } else {
                "Prone_Idle"
            }
        }
        StanceKind::Supine => {
            if horiz_speed > 0.35 {
                "Supine_Crawl"
            } else {
                "Supine_Idle"
            }
        }
        StanceKind::Crouching => {
            if !is_grounded {
                "Jump_Air"
            } else if horiz_speed > 0.35 {
                "Crouch_Walk"
            } else {
                "Crouch_Idle"
            }
        }
        StanceKind::Standing => {
            if !is_grounded {
                "Jump_Air"
            } else if horiz_speed > 8.2 {
                "Sprint"
            } else if horiz_speed > 0.45 {
                "Run"
            } else {
                "Idle"
            }
        }
    }
}
