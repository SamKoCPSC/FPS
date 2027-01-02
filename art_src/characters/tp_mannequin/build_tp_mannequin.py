#!/usr/bin/env python3
"""Reproducible headless Blender 4.x builder for Trigger's 3P clay humanoid mannequin.

Run headless:
    blender --background --factory-startup --python-exit-code 1 \
      --python art_src/characters/tp_mannequin/build_tp_mannequin.py

Design & Asset Contract:
    - Aesthetic: Option C minimalist matte clay mannequin matching FP arms
      (`Mat_Clay_Body`), accented with modular team-color armor plates
      (`Mat_Team_Armor` on chest/shoulder/helmet/shin trim for runtime team-color
      material overrides) and a dark metallic tactical visor (`Mat_Visor_Dark`).
    - Dimensions: Standing height exactly 1.80 m (feet at Z=0.0, crown at Z=1.80),
      matching Trigger's authoritative `CapsuleShape3D` (radius=0.40, height=1.80).
    - Coordinate convention (1 Blender unit = 1 meter):
        +X = Right, +Y = Forward (-> -Z in Godot 4.4), +Z = Up (-> +Y in Godot 4.4).
    - Required skeleton (`TP_Mannequin_Rig`):
        Root, Hips, Spine, Chest, Neck, Head,
        UpperArm_L/R, Forearm_L/R, Hand_L/R, WeaponSocket_R,
        Thigh_L/R, Shin_L/R, Foot_L/R.
    - Required NLA animation clips (16):
        Idle, Run, Sprint, Crouch_Idle, Crouch_Walk, Slide,
        Prone_Idle, Prone_Crawl, Supine_Idle, Supine_Crawl,
        Dive, WallRun_L, WallRun_R, Mantle, Jump_Air, Death.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Iterable

import bmesh
import bpy
from mathutils import Euler, Matrix, Quaternion, Vector

REPO_ROOT = Path(__file__).resolve().parents[3]
BLEND_DIR = REPO_ROOT / "art_src" / "characters" / "tp_mannequin"
OUT_DIR = REPO_ROOT / "assets" / "characters" / "tp_mannequin"
BLEND_OUT = BLEND_DIR / "tp_mannequin.blend"
GLB_OUT = OUT_DIR / "tp_mannequin.glb"

MAT_CLAY_IDX = 0
MAT_TEAM_IDX = 1
MAT_VISOR_IDX = 2


def clear_scene() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)


def make_collection(name: str, parent: bpy.types.Collection) -> bpy.types.Collection:
    col = bpy.data.collections.new(name)
    parent.children.link(col)
    return col


def make_materials() -> tuple[bpy.types.Material, bpy.types.Material, bpy.types.Material]:
    # 1. Neutral warm-grey matte clay (identical palette to FP arms)
    clay = bpy.data.materials.new(name="Mat_Clay_Body")
    clay.use_nodes = True
    clay.use_backface_culling = True
    bsdf = next(n for n in clay.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf.inputs["Base Color"].default_value = (0.48, 0.46, 0.43, 1.0)
    bsdf.inputs["Metallic"].default_value = 0.0
    bsdf.inputs["Roughness"].default_value = 0.72

    # 2. Modular team armor plate accent (overridden per-team at runtime in Godot)
    team = bpy.data.materials.new(name="Mat_Team_Armor")
    team.use_nodes = True
    team.use_backface_culling = True
    bsdf_t = next(n for n in team.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf_t.inputs["Base Color"].default_value = (0.20, 0.56, 0.90, 1.0)
    bsdf_t.inputs["Metallic"].default_value = 0.15
    bsdf_t.inputs["Roughness"].default_value = 0.48

    # 3. Sleek dark tactical helmet visor
    visor = bpy.data.materials.new(name="Mat_Visor_Dark")
    visor.use_nodes = True
    visor.use_backface_culling = True
    bsdf_v = next(n for n in visor.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf_v.inputs["Base Color"].default_value = (0.06, 0.08, 0.12, 1.0)
    bsdf_v.inputs["Metallic"].default_value = 0.65
    bsdf_v.inputs["Roughness"].default_value = 0.18

    return clay, team, visor


def frame_from_y_and_up(y_dir: Vector, up_hint: Vector) -> Matrix:
    y = y_dir.normalized()
    z_proj = up_hint - y * up_hint.dot(y)
    if z_proj.length < 1e-5:
        fallback = Vector((1.0, 0.0, 0.0)) if abs(y.z) > 0.9 else Vector((0.0, 0.0, 1.0))
        z_proj = fallback - y * fallback.dot(y)
    z = z_proj.normalized()
    x = y.cross(z).normalized()
    z = x.cross(y).normalized()
    return Matrix(
        (
            (x.x, y.x, z.x, 0.0),
            (x.y, y.y, z.y, 0.0),
            (x.z, y.z, z.z, 0.0),
            (0.0, 0.0, 0.0, 1.0),
        )
    )


def ensure_outward_shell_normals(bm: bmesh.types.BMesh) -> None:
    bm.faces.ensure_lookup_table()
    visited: set[int] = set()
    for seed in bm.faces:
        if seed.index in visited:
            continue
        shell: list[bmesh.types.BMFace] = []
        stack = [seed]
        visited.add(seed.index)
        while stack:
            f = stack.pop()
            shell.append(f)
            for e in f.edges:
                for nf in e.link_faces:
                    if nf.index not in visited:
                        visited.add(nf.index)
                        stack.append(nf)
        bmesh.ops.recalc_face_normals(bm, faces=shell)
        vol6 = 0.0
        for f in shell:
            verts = [v.co for v in f.verts]
            v0 = verts[0]
            for k in range(1, len(verts) - 1):
                vol6 += v0.dot(verts[k].cross(verts[k + 1]))
        if vol6 < 0.0:
            bmesh.ops.reverse_faces(bm, faces=shell)


def add_lofted_shell(
    bm: bmesh.types.BMesh,
    xform: Matrix,
    rings_spec: list[tuple[float, float, float, float, float]],
    segments: int,
    tag_layer: bmesh.types.BMLayerItem,
    group_id: int,
    mat_idx: int,
) -> None:
    """Closed manifold sculpted mannequin shell along local +Y."""
    rings: list[list[bmesh.types.BMVert]] = []
    for y_pos, rx, rz, ox, oz in rings_spec:
        ring: list[bmesh.types.BMVert] = []
        for i in range(segments):
            a = (2.0 * math.pi * i) / segments
            ca, sa = math.cos(a), math.sin(a)
            lx = ox + rx * math.copysign(abs(ca) ** 0.85, ca)
            lz = oz + rz * math.copysign(abs(sa) ** 0.85, sa)
            v = bm.verts.new(xform @ Vector((lx, y_pos, lz)))
            v[tag_layer] = group_id
            ring.append(v)
        rings.append(ring)

    created_faces: list[bmesh.types.BMFace] = []
    created_faces.append(bm.faces.new(rings[0]))
    created_faces.append(bm.faces.new(list(reversed(rings[-1]))))
    for r in range(len(rings) - 1):
        r0, r1 = rings[r], rings[r + 1]
        for i in range(segments):
            j = (i + 1) % segments
            created_faces.append(bm.faces.new((r0[j], r0[i], r1[i], r1[j])))
    for f in created_faces:
        f.material_index = mat_idx


def add_sphere(
    bm: bmesh.types.BMesh,
    center: Vector,
    radii: tuple[float, float, float],
    rot_mat: Matrix,
    tag_layer: bmesh.types.BMLayerItem,
    group_id: int,
    mat_idx: int,
    segments: int = 12,
    rings: int = 8,
) -> None:
    mat = (
        Matrix.Translation(center)
        @ rot_mat
        @ Matrix.Diagonal((radii[0], radii[1], radii[2], 1.0))
    )
    prev_face_count = len(bm.faces)
    res = bmesh.ops.create_uvsphere(bm, u_segments=segments, v_segments=rings, radius=1.0, matrix=mat)
    for v in res["verts"]:
        v[tag_layer] = group_id
    bm.faces.ensure_lookup_table()
    for f in bm.faces[prev_face_count:]:
        f.material_index = mat_idx


def add_box(
    bm: bmesh.types.BMesh,
    center: Vector,
    size_xyz: tuple[float, float, float],
    rot_mat: Matrix,
    tag_layer: bmesh.types.BMLayerItem,
    group_id: int,
    mat_idx: int,
) -> None:
    mat = (
        Matrix.Translation(center)
        @ rot_mat
        @ Matrix.Diagonal((size_xyz[0], size_xyz[1], size_xyz[2], 1.0))
    )
    prev_face_count = len(bm.faces)
    res = bmesh.ops.create_cube(bm, size=1.0, matrix=mat)
    for v in res["verts"]:
        v[tag_layer] = group_id
    bm.faces.ensure_lookup_table()
    for f in bm.faces[prev_face_count:]:
        f.material_index = mat_idx


def armature_delta_to_pose(
    arm_obj: bpy.types.Object,
    bone_name: str,
    loc_arm: tuple[float, float, float] = (0.0, 0.0, 0.0),
    euler_deg_arm: tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> tuple[Vector, Quaternion]:
    """Convert armature-space translation & XYZ Euler rotation delta into PoseBone local space."""
    bone = arm_obj.data.bones[bone_name]
    rest_rot = bone.matrix_local.to_3x3()
    rest_inv = rest_rot.inverted()

    loc_local = rest_inv @ Vector(loc_arm)
    rx, ry, rz = (math.radians(a) for a in euler_deg_arm)
    rot_arm_mat = Euler((rx, ry, rz), "XYZ").to_matrix()
    rot_local_mat = rest_inv @ rot_arm_mat @ rest_rot
    return loc_local, rot_local_mat.to_quaternion()


def reset_pose(arm_obj: bpy.types.Object) -> None:
    for pb in arm_obj.pose.bones:
        pb.rotation_mode = "QUATERNION"
        pb.location = Vector((0.0, 0.0, 0.0))
        pb.rotation_quaternion = Quaternion((1.0, 0.0, 0.0, 0.0))
        pb.scale = Vector((1.0, 1.0, 1.0))


def push_clip(
    arm_obj: bpy.types.Object,
    clip_name: str,
    frame_end: int,
    keyframes: Iterable[tuple[int, dict[str, tuple[tuple[float, float, float], tuple[float, float, float]]]]],
) -> None:
    action = bpy.data.actions.new(name=clip_name)
    arm_obj.animation_data.action = action
    reset_pose(arm_obj)

    for frame, bone_map in keyframes:
        for bname, (loc_arm, rot_deg_arm) in bone_map.items():
            pb = arm_obj.pose.bones.get(bname)
            if pb is None:
                continue
            pb.rotation_mode = "QUATERNION"
            loc_local, rot_local = armature_delta_to_pose(arm_obj, bname, loc_arm, rot_deg_arm)
            pb.location = loc_local
            pb.rotation_quaternion = rot_local
            pb.keyframe_insert(data_path="location", frame=frame)
            pb.keyframe_insert(data_path="rotation_quaternion", frame=frame)

    for fc in action.fcurves:
        for kp in fc.keyframe_points:
            kp.interpolation = "BEZIER"
            kp.handle_left_type = "AUTO_CLAMPED"
            kp.handle_right_type = "AUTO_CLAMPED"

    track = arm_obj.animation_data.nla_tracks.new()
    track.name = clip_name
    strip = track.strips.new(clip_name, 1, action)
    strip.action_frame_start = 1
    strip.action_frame_end = frame_end
    arm_obj.animation_data.action = None
    reset_pose(arm_obj)


def author_tp_clips(arm_obj: bpy.types.Object) -> list[str]:
    """Author all 10 locomotion, stance, and death clips for the 3P clay mannequin."""
    scene = bpy.context.scene
    scene.render.fps = 30
    scene.frame_start = 1

    arm_obj.animation_data_create()
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")

    z0 = (0.0, 0.0, 0.0)
    authored: list[str] = []

    # Shared combat-ready upper-body pose (right arm aiming forward, left arm supporting).
    # In Blender (+X right, +Y forward, +Z up), positive X rotation leans the torso backward
    # and lifts a hanging limb forward (+Y); negative X leans forward and swings limbs back (-Y).
    ready_arms = {
        "UpperArm_R": (z0, (62.0, -8.0, 12.0)),
        "Forearm_R": (z0, (24.0, 0.0, 18.0)),
        "Hand_R": (z0, (-8.0, 0.0, 0.0)),
        "UpperArm_L": (z0, (68.0, 10.0, -24.0)),
        "Forearm_L": (z0, (28.0, 0.0, -28.0)),
        "Hand_L": (z0, (-6.0, 0.0, 0.0)),
    }

    # 1. Idle (60f = 2.0s breathing combat stance)
    idle_keys = []
    for f in (1, 16, 31, 46, 61):
        t = ((f - 1) / 60.0) * math.tau
        bob = math.sin(t) * 0.012
        pose = {
            "Hips": ((0.0, 0.0, bob - 0.015), (-3.0, 0.0, -8.0)),
            "Spine": (z0, (-4.0 + math.sin(t) * 1.2, 0.0, 4.0)),
            "Chest": (z0, (-2.0, 0.0, 4.0)),
            "Head": (z0, (4.0, 0.0, 0.0)),
            "Thigh_L": (z0, (8.0, 0.0, 4.0)),
            "Shin_L": (z0, (-12.0, 0.0, 0.0)),
            "Foot_L": (z0, (4.0, 0.0, 0.0)),
            "Thigh_R": (z0, (-6.0, 0.0, -4.0)),
            "Shin_R": (z0, (-8.0, 0.0, 0.0)),
            "Foot_R": (z0, (12.0, 0.0, 0.0)),
        }
        pose.update(ready_arms)
        idle_keys.append((f, pose))
    push_clip(arm_obj, "Idle", 61, idle_keys)
    authored.append("Idle")

    # 2. Run (24f = 0.80s rhythmic forward stride with combat-ready arms)
    run_keys = []
    for f in (1, 7, 13, 19, 25):
        t = ((f - 1) / 24.0) * math.tau
        s = math.sin(t)
        c = math.cos(t)
        bob = -0.030 + abs(c) * 0.040
        thigh_l = s * 36.0
        shin_l = -max(0.0, -c) * 48.0 - 12.0
        thigh_r = -s * 36.0
        shin_r = -max(0.0, c) * 48.0 - 12.0
        pose = {
            "Hips": ((0.0, 0.0, bob), (-10.0, s * 3.0, -s * 8.0)),
            "Spine": (z0, (-6.0, 0.0, s * 5.0)),
            "Chest": (z0, (-4.0, 0.0, s * 4.0)),
            "Head": (z0, (12.0, 0.0, -s * 3.0)),
            "Thigh_L": (z0, (thigh_l, 0.0, 0.0)),
            "Shin_L": (z0, (shin_l, 0.0, 0.0)),
            "Foot_L": (z0, (-thigh_l * 0.35, 0.0, 0.0)),
            "Thigh_R": (z0, (thigh_r, 0.0, 0.0)),
            "Shin_R": (z0, (shin_r, 0.0, 0.0)),
            "Foot_R": (z0, (-thigh_r * 0.35, 0.0, 0.0)),
            "UpperArm_R": (z0, (56.0 - s * 6.0, -8.0, 12.0)),
            "Forearm_R": (z0, (26.0, 0.0, 20.0)),
            "UpperArm_L": (z0, (62.0 + s * 6.0, 10.0, -24.0)),
            "Forearm_L": (z0, (30.0, 0.0, -28.0)),
        }
        run_keys.append((f, pose))
    push_clip(arm_obj, "Run", 25, run_keys)
    authored.append("Run")

    # 3. Sprint (20f = 0.67s deeper forward lean & weapon tucked across chest)
    sprint_keys = []
    for f in (1, 6, 11, 16, 21):
        t = ((f - 1) / 20.0) * math.tau
        s = math.sin(t)
        c = math.cos(t)
        bob = -0.055 + abs(c) * 0.055
        thigh_l = s * 48.0
        shin_l = -max(0.0, -c) * 62.0 - 16.0
        thigh_r = -s * 48.0
        shin_r = -max(0.0, c) * 62.0 - 16.0
        pose = {
            "Hips": ((0.0, 0.0, bob), (-18.0, s * 4.5, -s * 12.0)),
            "Spine": (z0, (-10.0, 0.0, s * 8.0)),
            "Chest": (z0, (-6.0, 0.0, s * 6.0)),
            "Head": (z0, (24.0, 0.0, -s * 5.0)),
            "Thigh_L": (z0, (thigh_l, 0.0, 0.0)),
            "Shin_L": (z0, (shin_l, 0.0, 0.0)),
            "Foot_L": (z0, (-thigh_l * 0.35, 0.0, 0.0)),
            "Thigh_R": (z0, (thigh_r, 0.0, 0.0)),
            "Shin_R": (z0, (shin_r, 0.0, 0.0)),
            "Foot_R": (z0, (-thigh_r * 0.35, 0.0, 0.0)),
            "UpperArm_R": (z0, (38.0 - s * 10.0, -14.0, 26.0)),
            "Forearm_R": (z0, (36.0, 0.0, 32.0)),
            "UpperArm_L": (z0, (44.0 + s * 10.0, 14.0, -34.0)),
            "Forearm_L": (z0, (36.0, 0.0, -34.0)),
        }
        sprint_keys.append((f, pose))
    push_clip(arm_obj, "Sprint", 21, sprint_keys)
    authored.append("Sprint")

    # 4. Crouch_Idle (60f = 2.0s compact crouched tactical stance, ~1.25m tall)
    crouch_idle_keys = []
    for f in (1, 31, 61):
        bob = 0.010 if f == 31 else 0.0
        pose = {
            "Hips": ((0.0, -0.04, -0.40 + bob), (-14.0, 0.0, -10.0)),
            "Spine": (z0, (-10.0, 0.0, 5.0)),
            "Chest": (z0, (-6.0, 0.0, 5.0)),
            "Head": (z0, (22.0, 0.0, 0.0)),
            "Thigh_L": (z0, (74.0, 0.0, 8.0)),
            "Shin_L": (z0, (-96.0, 0.0, 0.0)),
            "Foot_L": (z0, (28.0, 0.0, 0.0)),
            "Thigh_R": (z0, (48.0, 0.0, -8.0)),
            "Shin_R": (z0, (-104.0, 0.0, 0.0)),
            "Foot_R": (z0, (54.0, 0.0, 0.0)),
        }
        pose.update(ready_arms)
        crouch_idle_keys.append((f, pose))
    push_clip(arm_obj, "Crouch_Idle", 61, crouch_idle_keys)
    authored.append("Crouch_Idle")

    # 5. Crouch_Walk (28f = 0.93s crouched stalk stride)
    crouch_walk_keys = []
    for f in (1, 8, 15, 22, 29):
        t = ((f - 1) / 28.0) * math.tau
        s = math.sin(t)
        c = math.cos(t)
        bob = -0.39 + abs(c) * 0.025
        pose = {
            "Hips": ((0.0, -0.03, bob), (-16.0, s * 2.5, -s * 6.0)),
            "Spine": (z0, (-10.0, 0.0, s * 4.0)),
            "Chest": (z0, (-5.0, 0.0, s * 3.0)),
            "Head": (z0, (24.0, 0.0, 0.0)),
            "Thigh_L": (z0, (66.0 + s * 24.0, 0.0, 4.0)),
            "Shin_L": (z0, (-92.0 - max(0.0, -c) * 20.0, 0.0, 0.0)),
            "Foot_L": (z0, (26.0, 0.0, 0.0)),
            "Thigh_R": (z0, (66.0 - s * 24.0, 0.0, -4.0)),
            "Shin_R": (z0, (-92.0 - max(0.0, c) * 20.0, 0.0, 0.0)),
            "Foot_R": (z0, (26.0, 0.0, 0.0)),
        }
        pose.update(ready_arms)
        crouch_walk_keys.append((f, pose))
    push_clip(arm_obj, "Crouch_Walk", 29, crouch_walk_keys)
    authored.append("Crouch_Walk")

    # 6. Slide (24f = 0.80s unmistakable low knee-slide, torso reclined back, right leg straight forward)
    slide_keys = []
    for f in (1, 13, 25):
        jiggle = 0.008 if f == 13 else 0.0
        pose = {
            "Hips": ((0.0, -0.10, -0.64 + jiggle), (36.0, 0.0, -14.0)),
            "Spine": (z0, (-14.0, 0.0, 8.0)),
            "Chest": (z0, (-12.0, 0.0, 8.0)),
            "Head": (z0, (-12.0, 0.0, 4.0)),
            # Right leg extended forward in baseball-slide silhouette
            "Thigh_R": (z0, (48.0, 0.0, -6.0)),
            "Shin_R": (z0, (-12.0, 0.0, 0.0)),
            "Foot_R": (z0, (-18.0, 0.0, 0.0)),
            # Left knee tucked underneath body
            "Thigh_L": (z0, (26.0, -16.0, 18.0)),
            "Shin_L": (z0, (-108.0, 0.0, 0.0)),
            "Foot_L": (z0, (20.0, 0.0, 0.0)),
            "UpperArm_R": (z0, (48.0, -10.0, 14.0)),
            "Forearm_R": (z0, (28.0, 0.0, 18.0)),
            "UpperArm_L": (z0, (54.0, 12.0, -24.0)),
            "Forearm_L": (z0, (32.0, 0.0, -26.0)),
        }
        slide_keys.append((f, pose))
    push_clip(arm_obj, "Slide", 25, slide_keys)
    authored.append("Slide")

    # 7. Prone_Idle (60f = 2.0s flat belly-down tactical prone, ~0.55m high, head & weapon braced forward)
    prone_idle_keys = []
    for f in (1, 31, 61):
        breath = 0.008 if f == 31 else 0.0
        pose = {
            # Hips pitch forward -82 deg (torso extends horizontally toward +Y, legs extend toward -Y!)
            "Hips": ((0.0, -0.18, -0.78 + breath), (-82.0, 0.0, 0.0)),
            "Spine": (z0, (10.0, 0.0, 0.0)),
            "Chest": (z0, (18.0, 0.0, 0.0)),
            "Neck": (z0, (22.0, 0.0, 0.0)),
            "Head": (z0, (32.0, 0.0, 0.0)),
            # Legs stretched flat behind (-Y)
            "Thigh_L": (z0, (-8.0, -6.0, 0.0)),
            "Shin_L": (z0, (-10.0, 0.0, 0.0)),
            "Foot_L": (z0, (-55.0, 0.0, 0.0)),
            "Thigh_R": (z0, (-8.0, 6.0, 0.0)),
            "Shin_R": (z0, (-10.0, 0.0, 0.0)),
            "Foot_R": (z0, (-55.0, 0.0, 0.0)),
            # Elbows braced on ground holding weapon straight ahead
            "UpperArm_R": (z0, (118.0, -14.0, 14.0)),
            "Forearm_R": (z0, (24.0, 0.0, 20.0)),
            "UpperArm_L": (z0, (122.0, 14.0, -24.0)),
            "Forearm_L": (z0, (26.0, 0.0, -28.0)),
        }
        prone_idle_keys.append((f, pose))
    push_clip(arm_obj, "Prone_Idle", 61, prone_idle_keys)
    authored.append("Prone_Idle")

    # 8. Prone_Crawl (32f = 1.07s alternating army-crawl leg drive + torso shimmy)
    prone_crawl_keys = []
    for f in (1, 9, 17, 25, 33):
        t = ((f - 1) / 32.0) * math.tau
        s = math.sin(t)
        pose = {
            "Hips": ((s * 0.025, -0.18, -0.78), (-82.0, s * 6.0, s * 5.0)),
            "Spine": (z0, (10.0, -s * 4.0, -s * 4.0)),
            "Chest": (z0, (18.0, -s * 4.0, -s * 4.0)),
            "Neck": (z0, (22.0, 0.0, 0.0)),
            "Head": (z0, (32.0, 0.0, 0.0)),
            "Thigh_L": (z0, (-8.0 + max(0.0, s) * 28.0, -14.0, 0.0)),
            "Shin_L": (z0, (-12.0 - max(0.0, s) * 34.0, 0.0, 0.0)),
            "Foot_L": (z0, (-55.0, 0.0, 0.0)),
            "Thigh_R": (z0, (-8.0 + max(0.0, -s) * 28.0, 14.0, 0.0)),
            "Shin_R": (z0, (-12.0 - max(0.0, -s) * 34.0, 0.0, 0.0)),
            "Foot_R": (z0, (-55.0, 0.0, 0.0)),
            "UpperArm_R": (z0, (118.0 + s * 10.0, -14.0, 14.0)),
            "Forearm_R": (z0, (24.0, 0.0, 20.0)),
            "UpperArm_L": (z0, (122.0 - s * 10.0, 14.0, -24.0)),
            "Forearm_L": (z0, (26.0, 0.0, -28.0)),
        }
        prone_crawl_keys.append((f, pose))
    push_clip(arm_obj, "Prone_Crawl", 33, prone_crawl_keys)
    authored.append("Prone_Crawl")

    # 9. Jump_Air (30f = 1.0s athletic mid-air knee tuck)
    jump_keys = []
    for f in (1, 16, 31):
        drift = 0.015 if f == 16 else 0.0
        pose = {
            "Hips": ((0.0, 0.0, 0.04 + drift), (-12.0, 0.0, -6.0)),
            "Spine": (z0, (-6.0, 0.0, 3.0)),
            "Chest": (z0, (-4.0, 0.0, 3.0)),
            "Head": (z0, (14.0, 0.0, 0.0)),
            "Thigh_L": (z0, (46.0, 0.0, 4.0)),
            "Shin_L": (z0, (-64.0, 0.0, 0.0)),
            "Foot_L": (z0, (-22.0, 0.0, 0.0)),
            "Thigh_R": (z0, (24.0, 0.0, -4.0)),
            "Shin_R": (z0, (-42.0, 0.0, 0.0)),
            "Foot_R": (z0, (-26.0, 0.0, 0.0)),
        }
        pose.update(ready_arms)
        jump_keys.append((f, pose))
    push_clip(arm_obj, "Jump_Air", 31, jump_keys)
    authored.append("Jump_Air")

    # 10. Death (24f = 0.80s collapse backward onto arena floor)
    death_keys = [
        (1, {"Hips": (z0, z0), "Spine": (z0, z0), "Chest": (z0, z0), "Head": (z0, z0)}),
        (
            8,
            {
                "Hips": ((0.0, -0.08, -0.26), (26.0, 6.0, 10.0)),
                "Spine": (z0, (12.0, 0.0, 4.0)),
                "Chest": (z0, (10.0, 0.0, 4.0)),
                "Head": (z0, (18.0, 8.0, 0.0)),
                "Thigh_L": (z0, (16.0, -8.0, 0.0)),
                "Shin_L": (z0, (-34.0, 0.0, 0.0)),
                "Thigh_R": (z0, (10.0, 8.0, 0.0)),
                "Shin_R": (z0, (-24.0, 0.0, 0.0)),
                "UpperArm_R": (z0, (22.0, 18.0, -10.0)),
                "UpperArm_L": (z0, (20.0, -20.0, 12.0)),
            },
        ),
        (
            18,
            {
                "Hips": ((0.04, -0.30, -0.78), (84.0, 10.0, 14.0)),
                "Spine": (z0, (6.0, 0.0, 0.0)),
                "Chest": (z0, (4.0, 0.0, 0.0)),
                "Head": (z0, (12.0, 14.0, -8.0)),
                "Thigh_L": (z0, (-6.0, -12.0, 0.0)),
                "Shin_L": (z0, (-14.0, 0.0, 0.0)),
                "Thigh_R": (z0, (4.0, 16.0, 0.0)),
                "Shin_R": (z0, (-10.0, 0.0, 0.0)),
                "UpperArm_R": (z0, (-8.0, 42.0, -18.0)),
                "Forearm_R": (z0, (14.0, 0.0, 10.0)),
                "UpperArm_L": (z0, (10.0, -38.0, 22.0)),
                "Forearm_L": (z0, (16.0, 0.0, -10.0)),
            },
        ),
        (
            24,
            {
                "Hips": ((0.04, -0.32, -0.80), (88.0, 10.0, 14.0)),
                "Spine": (z0, (2.0, 0.0, 0.0)),
                "Chest": (z0, (2.0, 0.0, 0.0)),
                "Head": (z0, (8.0, 16.0, -10.0)),
                "Thigh_L": (z0, (-4.0, -14.0, 0.0)),
                "Shin_L": (z0, (-8.0, 0.0, 0.0)),
                "Thigh_R": (z0, (2.0, 18.0, 0.0)),
                "Shin_R": (z0, (-6.0, 0.0, 0.0)),
                "UpperArm_R": (z0, (-10.0, 46.0, -20.0)),
                "Forearm_R": (z0, (12.0, 0.0, 10.0)),
                "UpperArm_L": (z0, (8.0, -42.0, 24.0)),
                "Forearm_L": (z0, (14.0, 0.0, -10.0)),
            },
        ),
    ]
    push_clip(arm_obj, "Death", 24, death_keys)
    authored.append("Death")

    # 11. Supine_Idle (48f = 1.60s lying on back, feet forward +Y, torso propped aiming ahead)
    supine_idle_keys = []
    for f in (1, 13, 25, 37, 49):
        t = ((f - 1) / 48.0) * math.tau
        breath = math.sin(t) * 1.6
        pose = {
            "Hips": ((0.0, -0.06, -0.78), (78.0, 0.0, 0.0)),
            "Spine": (z0, (-12.0 + breath * 0.4, 0.0, 0.0)),
            "Chest": (z0, (-18.0 + breath * 0.6, 0.0, 0.0)),
            "Head": (z0, (-34.0, 0.0, 0.0)),
            "Thigh_L": (z0, (18.0, -7.0, 4.0)),
            "Shin_L": (z0, (-36.0, 0.0, 0.0)),
            "Foot_L": (z0, (14.0, 0.0, 0.0)),
            "Thigh_R": (z0, (14.0, 7.0, -4.0)),
            "Shin_R": (z0, (-28.0, 0.0, 0.0)),
            "Foot_R": (z0, (12.0, 0.0, 0.0)),
            "UpperArm_R": (z0, (22.0, -6.0, 12.0)),
            "Forearm_R": (z0, (22.0, 0.0, 18.0)),
            "Hand_R": (z0, (-8.0, 0.0, 0.0)),
            "UpperArm_L": (z0, (28.0, 8.0, -24.0)),
            "Forearm_L": (z0, (24.0, 0.0, -26.0)),
            "Hand_L": (z0, (-6.0, 0.0, 0.0)),
        }
        supine_idle_keys.append((f, pose))
    push_clip(arm_obj, "Supine_Idle", 49, supine_idle_keys)
    authored.append("Supine_Idle")

    # 12. Supine_Crawl (32f = 1.07s rhythmic heel-push back-scoot crawl while aiming)
    supine_crawl_keys = []
    for idx, f in enumerate((1, 9, 17, 25, 33)):
        s = math.sin((idx / 4.0) * math.tau)
        c = math.cos((idx / 4.0) * math.tau)
        pose = {
            "Hips": ((s * 0.03, -0.06 + c * 0.02, -0.78), (78.0, s * 5.0, s * 4.0)),
            "Spine": (z0, (-12.0, -s * 3.0, 0.0)),
            "Chest": (z0, (-18.0, -s * 2.0, 0.0)),
            "Head": (z0, (-34.0, 0.0, 0.0)),
            "Thigh_L": (z0, (22.0 + s * 16.0, -8.0, 4.0)),
            "Shin_L": (z0, (-44.0 - s * 18.0, 0.0, 0.0)),
            "Foot_L": (z0, (16.0, 0.0, 0.0)),
            "Thigh_R": (z0, (22.0 - s * 16.0, 8.0, -4.0)),
            "Shin_R": (z0, (-44.0 + s * 18.0, 0.0, 0.0)),
            "Foot_R": (z0, (16.0, 0.0, 0.0)),
            "UpperArm_R": (z0, (22.0, -6.0, 12.0)),
            "Forearm_R": (z0, (22.0, 0.0, 18.0)),
            "Hand_R": (z0, (-8.0, 0.0, 0.0)),
            "UpperArm_L": (z0, (28.0, 8.0, -24.0)),
            "Forearm_L": (z0, (24.0, 0.0, -26.0)),
            "Hand_L": (z0, (-6.0, 0.0, 0.0)),
        }
        supine_crawl_keys.append((f, pose))
    push_clip(arm_obj, "Supine_Crawl", 33, supine_crawl_keys)
    authored.append("Supine_Crawl")

    # 13. Dive (24f = 0.80s airborne outstretched horizontal tactical dive)
    dive_keys = []
    for f in (1, 13, 25):
        arc = 3.0 if f == 13 else 0.0
        pose = {
            "Hips": ((0.0, 0.0, -0.34), (-76.0 + arc, 0.0, 0.0)),
            "Spine": (z0, (12.0, 0.0, 0.0)),
            "Chest": (z0, (14.0, 0.0, 0.0)),
            "Head": (z0, (44.0, 0.0, 0.0)),
            "Thigh_L": (z0, (-12.0, -5.0, 0.0)),
            "Shin_L": (z0, (-18.0, 0.0, 0.0)),
            "Foot_L": (z0, (-28.0, 0.0, 0.0)),
            "Thigh_R": (z0, (-8.0, 5.0, 0.0)),
            "Shin_R": (z0, (-12.0, 0.0, 0.0)),
            "Foot_R": (z0, (-26.0, 0.0, 0.0)),
            "UpperArm_R": (z0, (128.0, -6.0, 10.0)),
            "Forearm_R": (z0, (22.0, 0.0, 18.0)),
            "Hand_R": (z0, (-8.0, 0.0, 0.0)),
            "UpperArm_L": (z0, (132.0, 8.0, -20.0)),
            "Forearm_L": (z0, (24.0, 0.0, -24.0)),
            "Hand_L": (z0, (-6.0, 0.0, 0.0)),
        }
        dive_keys.append((f, pose))
    push_clip(arm_obj, "Dive", 25, dive_keys)
    authored.append("Dive")

    # 14 & 15. WallRun_L / WallRun_R (20f = 0.67s leaned wall-stride tilted away from wall)
    for clip_name, roll_sgn in (("WallRun_L", 1.0), ("WallRun_R", -1.0)):
        wr_keys = []
        for idx, f in enumerate((1, 6, 11, 16, 21)):
            ph = (idx / 4.0) * math.tau
            s = math.sin(ph)
            c = math.cos(ph)
            pose = {
                "Hips": ((roll_sgn * 0.06, 0.0, 0.02 + abs(c) * 0.03), (-16.0, roll_sgn * 16.0, -6.0)),
                "Spine": (z0, (-6.0, roll_sgn * 4.0, 3.0)),
                "Chest": (z0, (-4.0, -roll_sgn * 4.0, 3.0)),
                "Head": (z0, (16.0, -roll_sgn * 10.0, 0.0)),
                "Thigh_L": (z0, (18.0 + s * 38.0, roll_sgn * 8.0, 0.0)),
                "Shin_L": (z0, (-34.0 - max(0.0, -s) * 44.0, 0.0, 0.0)),
                "Foot_L": (z0, (-12.0, 0.0, 0.0)),
                "Thigh_R": (z0, (18.0 - s * 38.0, roll_sgn * 8.0, 0.0)),
                "Shin_R": (z0, (-34.0 - max(0.0, s) * 44.0, 0.0, 0.0)),
                "Foot_R": (z0, (-12.0, 0.0, 0.0)),
            }
            pose.update(ready_arms)
            wr_keys.append((f, pose))
        push_clip(arm_obj, clip_name, 21, wr_keys)
        authored.append(clip_name)

    # 16. Mantle (16f = 0.53s athletic ledge reach, pull-up, and vault over)
    mantle_keys = [
        (
            1,
            {
                "Hips": ((0.0, -0.06, -0.10), (-18.0, 0.0, 0.0)),
                "Spine": (z0, (-10.0, 0.0, 0.0)),
                "Chest": (z0, (-8.0, 0.0, 0.0)),
                "Head": (z0, (24.0, 0.0, 0.0)),
                "Thigh_L": (z0, (42.0, 0.0, 4.0)),
                "Shin_L": (z0, (-62.0, 0.0, 0.0)),
                "Foot_L": (z0, (-18.0, 0.0, 0.0)),
                "Thigh_R": (z0, (20.0, 0.0, -4.0)),
                "Shin_R": (z0, (-38.0, 0.0, 0.0)),
                "Foot_R": (z0, (-16.0, 0.0, 0.0)),
                "UpperArm_R": (z0, (132.0, -10.0, 8.0)),
                "Forearm_R": (z0, (28.0, 0.0, 10.0)),
                "Hand_R": (z0, (-12.0, 0.0, 0.0)),
                "UpperArm_L": (z0, (136.0, 10.0, -8.0)),
                "Forearm_L": (z0, (30.0, 0.0, -10.0)),
                "Hand_L": (z0, (-12.0, 0.0, 0.0)),
            },
        ),
        (
            8,
            {
                "Hips": ((0.0, 0.04, 0.02), (-26.0, 0.0, 0.0)),
                "Spine": (z0, (-12.0, 0.0, 0.0)),
                "Chest": (z0, (-10.0, 0.0, 0.0)),
                "Head": (z0, (32.0, 0.0, 0.0)),
                "Thigh_L": (z0, (76.0, 0.0, 6.0)),
                "Shin_L": (z0, (-94.0, 0.0, 0.0)),
                "Foot_L": (z0, (-12.0, 0.0, 0.0)),
                "Thigh_R": (z0, (48.0, 0.0, -6.0)),
                "Shin_R": (z0, (-72.0, 0.0, 0.0)),
                "Foot_R": (z0, (-14.0, 0.0, 0.0)),
                "UpperArm_R": (z0, (66.0, -12.0, 12.0)),
                "Forearm_R": (z0, (46.0, 0.0, 16.0)),
                "Hand_R": (z0, (-18.0, 0.0, 0.0)),
                "UpperArm_L": (z0, (72.0, 12.0, -14.0)),
                "Forearm_L": (z0, (48.0, 0.0, -16.0)),
                "Hand_L": (z0, (-18.0, 0.0, 0.0)),
            },
        ),
        (
            16,
            {
                "Hips": ((0.0, 0.0, -0.04), (-8.0, 0.0, -6.0)),
                "Spine": (z0, (-4.0, 0.0, 3.0)),
                "Chest": (z0, (-2.0, 0.0, 3.0)),
                "Head": (z0, (8.0, 0.0, 0.0)),
                "Thigh_L": (z0, (14.0, 0.0, 4.0)),
                "Shin_L": (z0, (-20.0, 0.0, 0.0)),
                "Foot_L": (z0, (6.0, 0.0, 0.0)),
                "Thigh_R": (z0, (10.0, 0.0, -4.0)),
                "Shin_R": (z0, (-14.0, 0.0, 0.0)),
                "Foot_R": (z0, (4.0, 0.0, 0.0)),
                **ready_arms,
            },
        ),
    ]
    push_clip(arm_obj, "Mantle", 16, mantle_keys)
    authored.append("Mantle")

    bpy.ops.object.mode_set(mode="OBJECT")
    return authored


def build_tp_mannequin() -> None:
    clear_scene()
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0

    col_asset = make_collection("COL_Asset", scene.collection)
    col_geo = make_collection("COL_Geo", col_asset)
    col_rig = make_collection("COL_Rig", col_asset)

    clay_mat, team_mat, visor_mat = make_materials()

    # =========================================================================
    # 1. Exact 1.80 m Humanoid Proportions (Feet Z=0.00 -> Crown Z=1.80)
    # =========================================================================
    z_foot = 0.075
    z_knee = 0.49
    z_hip = 0.94
    z_spine_top = 1.15
    z_chest_top = 1.44
    z_neck_top = 1.54
    z_head_top = 1.78

    hip_x = 0.105
    sh_x = 0.215
    sh_z = 1.40
    el_z = 1.11
    wr_z = 0.85
    hand_z = 0.74

    # Bone specification: (name, head, tail, parent, up_hint)
    bones_spec: list[tuple[str, Vector, Vector, str | None, Vector]] = [
        ("Root", Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.16, 0.0)), None, Vector((0.0, 0.0, 1.0))),
        ("Hips", Vector((0.0, 0.0, z_hip)), Vector((0.0, 0.0, z_hip + 0.10)), "Root", Vector((0.0, 1.0, 0.0))),
        ("Spine", Vector((0.0, 0.0, z_hip + 0.06)), Vector((0.0, 0.0, z_spine_top)), "Hips", Vector((0.0, 1.0, 0.0))),
        ("Chest", Vector((0.0, 0.0, z_spine_top)), Vector((0.0, 0.0, z_chest_top)), "Spine", Vector((0.0, 1.0, 0.0))),
        ("Neck", Vector((0.0, 0.0, z_chest_top)), Vector((0.0, 0.0, z_neck_top)), "Chest", Vector((0.0, 1.0, 0.0))),
        ("Head", Vector((0.0, 0.0, z_neck_top)), Vector((0.0, 0.0, z_head_top)), "Neck", Vector((0.0, 1.0, 0.0))),
        # Left arm (hanging rest pose, raised cleanly in combat clips)
        ("UpperArm_L", Vector((-sh_x, 0.0, sh_z)), Vector((-sh_x - 0.02, 0.0, el_z)), "Chest", Vector((0.0, 1.0, 0.0))),
        ("Forearm_L", Vector((-sh_x - 0.02, 0.0, el_z)), Vector((-sh_x - 0.02, 0.02, wr_z)), "UpperArm_L", Vector((0.0, 1.0, 0.0))),
        ("Hand_L", Vector((-sh_x - 0.02, 0.02, wr_z)), Vector((-sh_x - 0.02, 0.03, hand_z)), "Forearm_L", Vector((0.0, 1.0, 0.0))),
        # Right arm + WeaponSocket_R (oriented +Y forward in combat pose when Hand_R aims forward)
        ("UpperArm_R", Vector((sh_x, 0.0, sh_z)), Vector((sh_x + 0.02, 0.0, el_z)), "Chest", Vector((0.0, 1.0, 0.0))),
        ("Forearm_R", Vector((sh_x + 0.02, 0.0, el_z)), Vector((sh_x + 0.02, 0.02, wr_z)), "UpperArm_R", Vector((0.0, 1.0, 0.0))),
        ("Hand_R", Vector((sh_x + 0.02, 0.02, wr_z)), Vector((sh_x + 0.02, 0.03, hand_z)), "Forearm_R", Vector((0.0, 1.0, 0.0))),
        (
            "WeaponSocket_R",
            Vector((sh_x + 0.02, 0.04, wr_z - 0.05)),
            Vector((sh_x + 0.02, 0.16, wr_z - 0.05)),
            "Hand_R",
            Vector((0.0, 0.0, 1.0)),
        ),
        # Left leg
        ("Thigh_L", Vector((-hip_x, 0.0, z_hip)), Vector((-hip_x, 0.01, z_knee)), "Hips", Vector((0.0, 1.0, 0.0))),
        ("Shin_L", Vector((-hip_x, 0.01, z_knee)), Vector((-hip_x, -0.01, z_foot)), "Thigh_L", Vector((0.0, 1.0, 0.0))),
        ("Foot_L", Vector((-hip_x, -0.01, z_foot)), Vector((-hip_x, 0.14, 0.025)), "Shin_L", Vector((0.0, 0.0, 1.0))),
        # Right leg
        ("Thigh_R", Vector((hip_x, 0.0, z_hip)), Vector((hip_x, 0.01, z_knee)), "Hips", Vector((0.0, 1.0, 0.0))),
        ("Shin_R", Vector((hip_x, 0.01, z_knee)), Vector((hip_x, -0.01, z_foot)), "Thigh_R", Vector((0.0, 1.0, 0.0))),
        ("Foot_R", Vector((hip_x, -0.01, z_foot)), Vector((hip_x, 0.14, 0.025)), "Shin_R", Vector((0.0, 0.0, 1.0))),
    ]

    bone_names = [b[0] for b in bones_spec]
    gid = {name: i for i, name in enumerate(bone_names)}

    # =========================================================================
    # 2. Build Armature (`TP_Mannequin_Rig`)
    # =========================================================================
    arm_data = bpy.data.armatures.new("TP_Mannequin_Rig")
    arm_obj = bpy.data.objects.new("TP_Mannequin_Rig", arm_data)
    col_rig.objects.link(arm_obj)
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="EDIT")

    ebones: dict[str, bpy.types.EditBone] = {}
    for bname, head, tail, parent_name, up_hint in bones_spec:
        eb = arm_data.edit_bones.new(bname)
        eb.head = head
        eb.tail = tail
        eb.align_roll(up_hint)
        if parent_name is not None:
            eb.parent = ebones[parent_name]
            eb.use_connect = (eb.head - ebones[parent_name].tail).length < 1e-4
        ebones[bname] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    # =========================================================================
    # 3. Sculpt Option C Clay Mannequin + Team Armor Plates + Dark Visor
    # =========================================================================
    bm = bmesh.new()
    grp_layer = bm.verts.layers.int.new("bone_group_id")
    ident = Matrix.Identity(4)

    # Helper to build a limb loft from head -> tail
    def add_limb_segment(
        p0: Vector,
        p1: Vector,
        radii_stations: list[tuple[float, float, float]],
        group_name: str,
        mat_idx: int = MAT_CLAY_IDX,
        segments: int = 12,
    ) -> None:
        vec = p1 - p0
        length = vec.length
        rot = frame_from_y_and_up(vec, Vector((0.0, 1.0, 0.0)))
        xform = Matrix.Translation(p0) @ rot
        rings = [(frac * length, rx, rz, 0.0, 0.0) for frac, rx, rz in radii_stations]
        add_lofted_shell(bm, xform, rings, segments, grp_layer, gid[group_name], mat_idx)

    # Pelvis / Hips clay core + tactical belt band
    add_limb_segment(
        Vector((0.0, 0.0, z_hip - 0.07)),
        Vector((0.0, 0.0, z_hip + 0.08)),
        [(0.0, 0.145, 0.105), (0.35, 0.165, 0.120), (0.75, 0.155, 0.115), (1.0, 0.135, 0.100)],
        "Hips",
        MAT_CLAY_IDX,
    )
    add_box(
        bm,
        Vector((0.0, 0.0, z_hip + 0.04)),
        (0.325, 0.235, 0.055),
        ident,
        grp_layer,
        gid["Hips"],
        MAT_TEAM_IDX,
    )

    # Waist / Spine abdomen
    add_limb_segment(
        Vector((0.0, 0.0, z_hip + 0.06)),
        Vector((0.0, 0.0, z_spine_top + 0.02)),
        [(0.0, 0.132, 0.100), (0.50, 0.140, 0.108), (1.0, 0.152, 0.116)],
        "Spine",
        MAT_CLAY_IDX,
    )

    # Torso / Chest clay shell + prominent front/back Team Armor vest plates
    add_limb_segment(
        Vector((0.0, 0.0, z_spine_top)),
        Vector((0.0, 0.0, z_chest_top + 0.02)),
        [(0.0, 0.150, 0.114), (0.35, 0.185, 0.132), (0.78, 0.198, 0.126), (1.0, 0.145, 0.095)],
        "Chest",
        MAT_CLAY_IDX,
        segments=14,
    )
    # Front team chest plate (angled cleanly across sternum)
    add_box(
        bm,
        Vector((0.0, 0.118, 1.305)),
        (0.285, 0.052, 0.215),
        Euler((math.radians(-6.0), 0.0, 0.0), "XYZ").to_matrix().to_4x4(),
        grp_layer,
        gid["Chest"],
        MAT_TEAM_IDX,
    )
    # Rear team back plate / pack
    add_box(
        bm,
        Vector((0.0, -0.118, 1.305)),
        (0.255, 0.056, 0.220),
        Euler((math.radians(4.0), 0.0, 0.0), "XYZ").to_matrix().to_4x4(),
        grp_layer,
        gid["Chest"],
        MAT_TEAM_IDX,
    )

    # Neck cylinder
    add_limb_segment(
        Vector((0.0, 0.0, z_chest_top)),
        Vector((0.0, 0.0, z_neck_top + 0.02)),
        [(0.0, 0.062, 0.062), (0.5, 0.056, 0.056), (1.0, 0.058, 0.058)],
        "Neck",
        MAT_CLAY_IDX,
        segments=10,
    )

    # Sculpted tactical mannequin Head (crown reaches exactly Z=1.80m!)
    head_center = Vector((0.0, 0.005, 1.675))
    add_sphere(
        bm,
        head_center,
        (0.104, 0.118, 0.125),  # top = 1.675 + 0.125 = 1.800 m exact!
        ident,
        grp_layer,
        gid["Head"],
        MAT_CLAY_IDX,
        segments=16,
        rings=10,
    )
    # Helmet crest team-color stripe on top/back of head
    add_box(
        bm,
        Vector((0.0, -0.015, 1.765)),
        (0.068, 0.165, 0.042),
        Euler((math.radians(-8.0), 0.0, 0.0), "XYZ").to_matrix().to_4x4(),
        grp_layer,
        gid["Head"],
        MAT_TEAM_IDX,
    )
    # Sleek dark wrap-around visor on front face (+Y)
    add_box(
        bm,
        Vector((0.0, 0.098, 1.685)),
        (0.175, 0.052, 0.064),
        ident,
        grp_layer,
        gid["Head"],
        MAT_VISOR_IDX,
    )

    # Arms (Left & Right) with team shoulder pauldrons
    for side, sgn in (("L", -1.0), ("R", 1.0)):
        sh = Vector((sgn * sh_x, 0.0, sh_z))
        el = Vector((sgn * (sh_x + 0.02), 0.0, el_z))
        wr = Vector((sgn * (sh_x + 0.02), 0.02, wr_z))
        ha = Vector((sgn * (sh_x + 0.02), 0.03, hand_z))

        # Shoulder ball + team pauldron cap
        add_sphere(bm, sh, (0.062, 0.062, 0.064), ident, grp_layer, gid[f"UpperArm_{side}"], MAT_CLAY_IDX, 10, 6)
        add_box(
            bm,
            sh + Vector((sgn * 0.032, 0.0, 0.020)),
            (0.055, 0.115, 0.105),
            Euler((0.0, math.radians(sgn * 18.0), 0.0), "XYZ").to_matrix().to_4x4(),
            grp_layer,
            gid[f"UpperArm_{side}"],
            MAT_TEAM_IDX,
        )
        # Upper arm clay shell
        add_limb_segment(
            sh,
            el,
            [(0.06, 0.052, 0.054), (0.45, 0.048, 0.050), (0.94, 0.040, 0.040)],
            f"UpperArm_{side}",
            MAT_CLAY_IDX,
        )
        # Elbow ball + forearm clay shell
        add_sphere(bm, el, (0.038, 0.038, 0.038), ident, grp_layer, gid[f"Forearm_{side}"], MAT_CLAY_IDX, 10, 6)
        add_limb_segment(
            el,
            wr,
            [(0.06, 0.042, 0.042), (0.45, 0.038, 0.036), (0.95, 0.029, 0.027)],
            f"Forearm_{side}",
            MAT_CLAY_IDX,
        )
        # Hand mitten/glove silhouette
        add_sphere(bm, wr, (0.028, 0.026, 0.026), ident, grp_layer, gid[f"Hand_{side}"], MAT_CLAY_IDX, 8, 6)
        add_limb_segment(
            wr,
            ha,
            [(0.05, 0.034, 0.024), (0.60, 0.038, 0.024), (1.0, 0.030, 0.018)],
            f"Hand_{side}",
            MAT_CLAY_IDX,
            segments=10,
        )

    # Legs (Left & Right) with team knee/shin guards
    for side, sgn in (("L", -1.0), ("R", 1.0)):
        hip_p = Vector((sgn * hip_x, 0.0, z_hip))
        knee_p = Vector((sgn * hip_x, 0.01, z_knee))
        ankle_p = Vector((sgn * hip_x, -0.01, z_foot))

        add_sphere(bm, hip_p, (0.078, 0.078, 0.078), ident, grp_layer, gid[f"Thigh_{side}"], MAT_CLAY_IDX, 10, 6)
        add_limb_segment(
            hip_p,
            knee_p,
            [(0.05, 0.076, 0.080), (0.48, 0.068, 0.072), (0.94, 0.054, 0.056)],
            f"Thigh_{side}",
            MAT_CLAY_IDX,
        )
        # Knee ball + team knee pad
        add_sphere(bm, knee_p, (0.052, 0.052, 0.052), ident, grp_layer, gid[f"Shin_{side}"], MAT_CLAY_IDX, 10, 6)
        add_box(
            bm,
            knee_p + Vector((0.0, 0.048, 0.005)),
            (0.082, 0.036, 0.095),
            ident,
            grp_layer,
            gid[f"Shin_{side}"],
            MAT_TEAM_IDX,
        )
        # Shin clay shell
        add_limb_segment(
            knee_p,
            ankle_p,
            [(0.06, 0.054, 0.056), (0.42, 0.050, 0.054), (0.94, 0.038, 0.040)],
            f"Shin_{side}",
            MAT_CLAY_IDX,
        )
        # Boot (sole touches Z=0.000 exact!)
        add_box(
            bm,
            Vector((sgn * hip_x, 0.045, 0.040)),
            (0.096, 0.235, 0.080),
            ident,
            grp_layer,
            gid[f"Foot_{side}"],
            MAT_CLAY_IDX,
        )

    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    ensure_outward_shell_normals(bm)
    bm.verts.ensure_lookup_table()
    vert_groups = [v[grp_layer] for v in bm.verts]

    mesh_data = bpy.data.meshes.new("TP_Mannequin_Mesh")
    bm.to_mesh(mesh_data)
    bm.free()

    # Smooth shading & clean box-projected UVs
    for poly in mesh_data.polygons:
        poly.use_smooth = True
    uv_layer = mesh_data.uv_layers.new(name="UVMap")
    for poly in mesh_data.polygons:
        for li in poly.loop_indices:
            v = mesh_data.vertices[mesh_data.loops[li].vertex_index].co
            uv_layer.data[li].uv = (v.x * 0.5 + 0.5, v.z * 0.5)

    mesh_obj = bpy.data.objects.new("TP_Mannequin_Mesh", mesh_data)
    mesh_obj.data.materials.append(clay_mat)
    mesh_obj.data.materials.append(team_mat)
    mesh_obj.data.materials.append(visor_mat)
    col_geo.objects.link(mesh_obj)

    vgroups = [mesh_obj.vertex_groups.new(name=bname) for bname in bone_names]
    for v_idx, g_idx in enumerate(vert_groups):
        vgroups[g_idx].add([v_idx], 1.0, "REPLACE")

    mesh_obj.parent = arm_obj
    arm_mod = mesh_obj.modifiers.new(name="Armature", type="ARMATURE")
    arm_mod.object = arm_obj

    # =========================================================================
    # 4. Author All 10 Locomotion, Stance & Death Clips
    # =========================================================================
    clips = author_tp_clips(arm_obj)

    # Validate exact standing height and non-empty geometry
    zs = [v.co.z for v in mesh_data.vertices]
    min_z, max_z = min(zs), max(zs)
    height = max_z - min_z
    assert abs(min_z) < 0.005, f"Expected feet near Z=0, got min_z={min_z:.4f}"
    assert 1.78 <= height <= 1.82, f"Expected ~1.80m standing height, got {height:.4f}"

    # =========================================================================
    # 5. Save .blend (no .blend1) and Export .glb
    # =========================================================================
    BLEND_DIR.mkdir(parents=True, exist_ok=True)
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(BLEND_OUT))

    bpy.ops.export_scene.gltf(
        filepath=str(GLB_OUT),
        export_format="GLB",
        export_yup=True,
        export_apply=False,
        export_texcoords=True,
        export_normals=True,
        export_materials="EXPORT",
        export_skins=True,
        export_animations=True,
        export_animation_mode="NLA_TRACKS",
        export_nla_strips=True,
        export_def_bones=False,
        use_selection=False,
    )
    print(
        f"[build_tp_mannequin] Exported {GLB_OUT} "
        f"(height={height:.3f}m, bones={len(bone_names)}, verts={len(mesh_data.vertices)}, "
        f"polys={len(mesh_data.polygons)}, clips={len(clips)}: {', '.join(clips)})"
    )


if __name__ == "__main__":
    build_tp_mannequin()
