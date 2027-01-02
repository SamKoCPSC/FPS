use std::collections::HashMap;

use godot::classes::animation::LoopMode;
use godot::classes::{
    AnimationPlayer, BoneAttachment3D, MeshInstance3D, Node, Node3D, PackedScene, Skeleton3D,
    StandardMaterial3D,
};
use godot::prelude::*;
use trigger_core::{StanceKind, WeaponId};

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
/// Selects locomotion/stance/death clips purely from `InterpolatedPose` state, applies
/// per-team armor material overrides to `Mat_Team_Armor`, and mounts 3P weapon meshes on
/// `WeaponSocket_R` so remote silhouettes and 3P muzzle flashes match the player's loadout.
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
}

impl TpAnimDriver {
    pub fn bind_from_root(&mut self, root: Gd<Node3D>) {
        let root_node = root.clone().upcast::<Node>();
        let skeleton = find_first::<Skeleton3D>(&root_node);
        let mut anim_player = find_first::<AnimationPlayer>(&root_node);
        let body_mesh = find_first::<MeshInstance3D>(&root_node);

        if let Some(player) = &mut anim_player {
            for &clip in TP_REQUIRED_CLIPS {
                if let Some(mut anim) = player.get_animation(clip) {
                    let looping = clip != "Death";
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
            if skel.find_bone("WeaponSocket_R") >= 0 {
                let mut socket = BoneAttachment3D::new_alloc();
                socket.set_name("TpWeaponSocket");
                socket.set_bone_name("WeaponSocket_R");
                skel.add_child(&socket);

                // Mount lightweight 3P weapon props onto the right-hand socket
                for &(wid, path) in TP_WEAPON_SCENES {
                    if let Ok(packed) = try_load::<PackedScene>(path)
                        && let Some(inst) = packed.instantiate()
                        && let Ok(mut wnode) = inst.try_cast::<Node3D>()
                    {
                        wnode.set_name(&format!("TpWeapon_{}", wid.spec().name));
                        // WeaponSocket_R points along right hand; orient weapon barrel forward (-Z)
                        let (offset, rot_deg, scale) = match wid {
                            WeaponId::AssaultRifle => (
                                Vector3::new(0.0, 0.04, 0.02),
                                Vector3::new(-85.0, 0.0, 0.0),
                                0.92,
                            ),
                            WeaponId::Pistol => (
                                Vector3::new(0.0, 0.03, 0.02),
                                Vector3::new(-85.0, 0.0, 0.0),
                                0.95,
                            ),
                            WeaponId::Knife => (
                                Vector3::new(0.0, 0.02, 0.02),
                                Vector3::new(-80.0, 0.0, 0.0),
                                0.95,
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

    pub fn update_pose(
        &mut self,
        is_alive: bool,
        is_grounded: bool,
        stance: StanceKind,
        horiz_speed: f32,
        pitch: f32,
        weapon_id: WeaponId,
    ) {
        if !self.is_bound() {
            return;
        }
        self.set_weapon(weapon_id);

        if !is_alive {
            if self.was_alive || self.current_clip != "Death" {
                self.was_alive = false;
                self.clear_aim_override();
                self.play_clip("Death", 0.08, true);
            }
            return;
        }

        let respawned = !self.was_alive;
        self.was_alive = true;

        let desired = select_tp_clip(is_grounded, stance, horiz_speed);
        if respawned || self.current_clip != desired {
            self.play_clip(desired, if respawned { 0.0 } else { 0.12 }, respawned);
        }

        // Subtle additive pitch aim tilt on Chest bone (clamped so mannequin stays grounded)
        if let Some(skel) = &mut self.skeleton
            && self.spine_bone_idx >= 0
            && stance != StanceKind::Prone
        {
            let clamped = (pitch * 0.35).clamp(-0.42, 0.42);
            let q = Quaternion::from_axis_angle(Vector3::RIGHT, clamped);
            skel.set_bone_pose_rotation(self.spine_bone_idx, q);
        }
    }

    fn clear_aim_override(&mut self) {
        if let Some(skel) = &mut self.skeleton
            && self.spine_bone_idx >= 0
        {
            skel.reset_bone_pose(self.spine_bone_idx);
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
        if restart {
            player.stop();
        }
        player.play_ex().name(clip).custom_blend(blend).done();
        self.current_clip = clip;
    }
}

pub fn select_tp_clip(is_grounded: bool, stance: StanceKind, horiz_speed: f32) -> &'static str {
    match stance {
        StanceKind::Sliding => "Slide",
        StanceKind::Prone => {
            if horiz_speed > 0.35 {
                "Prone_Crawl"
            } else {
                "Prone_Idle"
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

fn find_first<T: Inherits<Node>>(node: &Gd<Node>) -> Option<Gd<T>> {
    if let Ok(found) = node.clone().try_cast::<T>() {
        return Some(found);
    }
    for child in node.get_children().iter_shared() {
        if let Some(found) = find_first::<T>(&child) {
            return Some(found);
        }
    }
    None
}
