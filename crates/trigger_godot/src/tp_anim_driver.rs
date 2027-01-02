use std::collections::HashMap;

use godot::classes::animation::LoopMode;
use godot::classes::{
    AnimationPlayer, BoneAttachment3D, MeshInstance3D, Node, Node3D, PackedScene, Skeleton3D,
    StandardMaterial3D,
};
use godot::prelude::*;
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

const TP_WEAPON_SCENES: &[(WeaponId, &str)] = &[
    (
        WeaponId::AssaultRifle,
        "res://assets/weapons/assault_rifle/assault_rifle_blockout.glb",
    ),
    (
        WeaponId::Pistol,
        "res://assets/weapons/pistol/pistol_blockout.glb",
    ),
    (
        WeaponId::Knife,
        "res://assets/weapons/knife/knife_blockout.glb",
    ),
];

/// Drives Trigger's 1.80 m rigged 3P clay humanoid mannequin for remote players.
///
/// Selects locomotion/stance/death clips from pose state, applies per-team armor material
/// overrides to `Mat_Team_Armor`, mounts forward-aligned 3P weapon meshes on `WeaponSocket_R`,
/// and composes additive `Chest` aim pitch & lateral lean strictly post-animation.
#[derive(Default)]
pub struct TpAnimDriver {
    root: Option<Gd<Node3D>>,
    skeleton: Option<Gd<Skeleton3D>>,
    anim_player: Option<Gd<AnimationPlayer>>,
    body_mesh: Option<Gd<MeshInstance3D>>,
    team_surface_idx: Option<i32>,
    weapon_socket: Option<Gd<BoneAttachment3D>>,
    tp_weapons: HashMap<WeaponId, Gd<Node3D>>,
    active_weapon: WeaponId,
    current_clip: &'static str,
    was_alive: bool,
    spine_bone_idx: i32,
    desired_chest_pitch: f32,
    desired_chest_lean: f32,
}

impl TpAnimDriver {
    pub fn bind_from_root(&mut self, root: Gd<Node3D>, mount_weapons: bool) {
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

        // Locate the surface index bound to `Mat_Team_Armor` for clean runtime team recoloring
        let mut team_surface_idx = None;
        if let Some(mesh_inst) = &body_mesh
            && let Some(mesh) = mesh_inst.get_mesh()
        {
            for idx in 0..mesh.get_surface_count() {
                if let Some(mat) = mesh.surface_get_material(idx)
                    && mat.get_name().to_string().contains("Team_Armor")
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
            spine_bone_idx = skel.find_bone("Chest");
            if mount_weapons && skel.find_bone("WeaponSocket_R") >= 0 {
                let mut socket = BoneAttachment3D::new_alloc();
                socket.set_name("TpWeaponSocket");
                socket.set_bone_name("WeaponSocket_R");
                skel.add_child(&socket);

                // Mount lightweight 3P weapon props onto `WeaponSocket_R`.
                // `WeaponSocket_R` in standing `Idle` combat pose already points forward; applying
                // the exact inverse combat basis `(13.3, -23.5, -27.1)` aligns weapon `-Z` barrel
                // level straight ahead `(0, 0, -1)` and receiver `+Y` upright `(0, 1, 0)`.
                for &(wid, path) in TP_WEAPON_SCENES {
                    if let Ok(packed) = try_load::<PackedScene>(path)
                        && let Some(inst) = packed.instantiate()
                        && let Ok(mut wnode) = inst.try_cast::<Node3D>()
                    {
                        wnode.set_name(&format!("TpWeapon_{}", wid.spec().name));
                        let (offset, rot_deg, scale) = match wid {
                            WeaponId::AssaultRifle => (
                                Vector3::new(0.01, 0.03, 0.08),
                                Vector3::new(13.3, -23.5, -27.1),
                                0.94,
                            ),
                            WeaponId::Pistol => (
                                Vector3::new(0.0, 0.04, 0.04),
                                Vector3::new(13.3, -23.5, -27.1),
                                0.96,
                            ),
                            WeaponId::Knife => (
                                Vector3::new(0.0, 0.02, 0.03),
                                Vector3::new(13.3, -23.5, -27.1),
                                0.96,
                            ),
                        };
                        wnode.set_position(offset);
                        wnode.set_rotation_degrees(rot_deg);
                        wnode.set_scale(Vector3::splat(scale));
                        wnode.set_visible(wid == WeaponId::AssaultRifle);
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
        self.weapon_socket = weapon_socket;
        self.tp_weapons = tp_weapons;
        self.active_weapon = WeaponId::AssaultRifle;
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
        let surface_idx = self.team_surface_idx.unwrap_or(1);
        let mut mat = StandardMaterial3D::new_gd();
        mat.set_albedo(color);
        mat.set_roughness(0.46);
        mat.set_metallic(0.18);
        mesh_inst.set_surface_override_material(surface_idx, &mat);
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

        let desired = select_tp_clip(is_grounded, stance, horiz_speed, wall_run_side);
        if respawned || self.current_clip != desired {
            self.play_clip(desired, if respawned { 0.0 } else { 0.12 }, respawned);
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
