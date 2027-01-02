#!/usr/bin/env python3
"""Reproducible headless Blender 4.x builder for Trigger's `Pistol` and `Knife` FP arm rigs.

Reuses the exact articulated 38-bone mannequin mesh & skeleton from `fp_arms_rifle.glb`
so AssaultRifle, Pistol, and Knife share 100% consistent character hands and arms while each
weapon gets its own tailored grip rest pose and looping idle animation clip (`Idle_Pistol`,
`Idle_Knife`).
"""

from __future__ import annotations

import argparse
import math
import sys
from pathlib import Path

import bpy
from mathutils import Euler, Matrix, Quaternion, Vector


def solve_two_bone_ik(
    shoulder: Vector,
    target_wrist: Vector,
    len_upper: float,
    len_fore: float,
    pole_hint: Vector,
) -> tuple[Vector, Vector]:
    """Return exact (elbow_pos, clamped_wrist_pos) for a 2-bone limb in armature space."""
    to_target = target_wrist - shoulder
    dist = to_target.length
    min_reach = abs(len_upper - len_fore) + 0.015
    max_reach = (len_upper + len_fore) - 0.006
    if dist < 1e-5:
        fwd = Vector((0.0, 1.0, 0.0))
        dist = min_reach
    else:
        fwd = to_target.normalized()
        dist = max(min_reach, min(max_reach, dist))

    wrist = shoulder + fwd * dist

    # Project pole_hint perpendicular to fwd to define the bend plane
    pole_vec = pole_hint - shoulder
    bend_dir = pole_vec - fwd * pole_vec.dot(fwd)
    if bend_dir.length < 1e-5:
        bend_dir = Vector((0.0, 0.0, -1.0))
        bend_dir = bend_dir - fwd * bend_dir.dot(fwd)
    bend_dir.normalize()

    cos_a = (len_upper * len_upper + dist * dist - len_fore * len_fore) / (2.0 * len_upper * dist)
    cos_a = max(-1.0, min(1.0, cos_a))
    sin_a = math.sqrt(max(0.0, 1.0 - cos_a * cos_a))

    elbow = shoulder + fwd * (len_upper * cos_a) + bend_dir * (len_upper * sin_a)
    return elbow, wrist


def set_pose_bone_world_matrix(
    arm_obj: bpy.types.Object, pb: bpy.types.PoseBone, world_mat: Matrix
) -> None:
    """Set a PoseBone's matrix cleanly in armature space (works for parented chains)."""
    arm_mat = arm_obj.matrix_world.inverted() @ world_mat
    pb.matrix = arm_mat
    bpy.context.view_layer.update()


def aim_bone_matrix(head: Vector, tail: Vector, up_hint: Vector) -> Matrix:
    """Build a right-handed Blender bone matrix with +Y along (tail - head) and +Z toward up_hint."""
    y_axis = (tail - head).normalized()
    z_proj = up_hint - y_axis * up_hint.dot(y_axis)
    if z_proj.length < 1e-5:
        fallback = Vector((1.0, 0.0, 0.0)) if abs(y_axis.z) > 0.9 else Vector((0.0, 0.0, 1.0))
        z_proj = fallback - y_axis * fallback.dot(y_axis)
    z_axis = z_proj.normalized()
    x_axis = y_axis.cross(z_axis).normalized()
    z_axis = x_axis.cross(y_axis).normalized()
    rot = Matrix((x_axis, y_axis, z_axis)).transposed().to_4x4()
    rot.translation = head
    return rot


def pose_limb_ik(
    arm_obj: bpy.types.Object,
    upper_name: str,
    fore_name: str,
    hand_name: str,
    shoulder_pos: Vector,
    wrist_target: Vector,
    pole_hint: Vector,
    hand_y_dir: Vector,
    hand_z_dir: Vector,
) -> None:
    upper_b = arm_obj.data.bones[upper_name]
    fore_b = arm_obj.data.bones[fore_name]
    len_u = (upper_b.tail_local - upper_b.head_local).length
    len_f = (fore_b.tail_local - fore_b.head_local).length

    elbow, wrist = solve_two_bone_ik(shoulder_pos, wrist_target, len_u, len_f, pole_hint)

    pb_u = arm_obj.pose.bones[upper_name]
    pb_f = arm_obj.pose.bones[fore_name]
    pb_h = arm_obj.pose.bones[hand_name]

    # Align UpperArm from shoulder -> elbow
    arm_up_hint = (pole_hint - shoulder_pos).normalized()
    mat_u = aim_bone_matrix(shoulder_pos, elbow, arm_up_hint)
    set_pose_bone_world_matrix(arm_obj, pb_u, mat_u)

    # Align Forearm from elbow -> wrist
    mat_f = aim_bone_matrix(elbow, wrist, hand_z_dir)
    set_pose_bone_world_matrix(arm_obj, pb_f, mat_f)

    # Orient Hand at wrist along (hand_y_dir, hand_z_dir)
    mat_h = aim_bone_matrix(wrist, wrist + hand_y_dir.normalized() * 0.08, hand_z_dir)
    set_pose_bone_world_matrix(arm_obj, pb_h, mat_h)


def rotate_bone_local(arm_obj: bpy.types.Object, bone_name: str, euler_deg: tuple[float, float, float]) -> None:
    pb = arm_obj.pose.bones.get(bone_name)
    if pb is None:
        return
    pb.rotation_mode = "QUATERNION"
    q = Euler(tuple(math.radians(a) for a in euler_deg), "XYZ").to_quaternion()
    pb.rotation_quaternion = pb.rotation_quaternion @ q
    bpy.context.view_layer.update()


def aim_bone_world(arm_obj: bpy.types.Object, bone_name: str, target_world: Vector) -> None:
    """Swing a PoseBone along the shortest geodesic arc so its +Y axis points at target_world."""
    pb = arm_obj.pose.bones.get(bone_name)
    if pb is None:
        return
    bpy.context.view_layer.update()
    mw = arm_obj.matrix_world
    head_w = mw @ pb.head
    tail_w = mw @ pb.tail
    cur_dir = tail_w - head_w
    tgt_dir = target_world - head_w
    if cur_dir.length < 1e-6 or tgt_dir.length < 1e-6:
        return
    delta_q = cur_dir.normalized().rotation_difference(tgt_dir.normalized())
    rot_m = delta_q.to_matrix().to_4x4()
    cur_w = mw @ pb.matrix
    new_w = Matrix.Translation(head_w) @ rot_m @ Matrix.Translation(-head_w) @ cur_w
    pb.matrix = mw.inverted() @ new_w
    bpy.context.view_layer.update()


def aim_chain_world(
    arm_obj: bpy.types.Object,
    bone_names: tuple[str, ...],
    targets: tuple[tuple[float, float, float], ...],
) -> None:
    for bname, tgt in zip(bone_names, targets):
        aim_bone_world(arm_obj, bname, Vector(tgt))


def apply_pose_as_new_rest(arm_obj: bpy.types.Object, mesh_obj: bpy.types.Object) -> None:
    """Bake the current posed skeleton cleanly into the mesh and armature rest pose."""
    bpy.ops.object.mode_set(mode="OBJECT")
    bpy.ops.object.select_all(action="DESELECT")

    # Apply the Armature modifier onto the mesh so vertices freeze in the new stance
    bpy.context.view_layer.objects.active = mesh_obj
    mesh_obj.select_set(True)
    arm_mod = next((m for m in mesh_obj.modifiers if m.type == "ARMATURE"), None)
    if arm_mod is not None:
        bpy.ops.object.modifier_apply(modifier=arm_mod.name)

    # Apply the current pose as the new rest pose on the Armature
    bpy.ops.object.select_all(action="DESELECT")
    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)
    bpy.ops.object.mode_set(mode="POSE")
    bpy.ops.pose.armature_apply(selected=False)
    bpy.ops.object.mode_set(mode="OBJECT")

    # Re-bind mesh to the updated Armature rest pose
    new_mod = mesh_obj.modifiers.new(name="Armature", type="ARMATURE")
    new_mod.object = arm_obj

    # Keep WeaponAttach at exact origin (0, 0, 0) matching weapon asset root
    bpy.ops.object.mode_set(mode="EDIT")
    wa = arm_obj.data.edit_bones.get("WeaponAttach")
    if wa is not None:
        wa.head = Vector((0.0, 0.0, 0.0))
        wa.tail = Vector((0.0, 0.3703, 0.0))
        wa.roll = 0.0
    bpy.ops.object.mode_set(mode="OBJECT")


def author_idle_clip(
    arm_obj: bpy.types.Object,
    clip_name: str,
    breath_z: float = 0.0022,
    sway_x: float = 0.0014,
    pitch_deg: float = 0.45,
) -> None:
    """Author a clean 72-frame looping idle breathing animation pushed onto an NLA track."""
    # Clear imported rifle animations so only the target clip exists
    if arm_obj.animation_data:
        for track in list(arm_obj.animation_data.nla_tracks):
            arm_obj.animation_data.nla_tracks.remove(track)
        arm_obj.animation_data.action = None
    for act in list(bpy.data.actions):
        bpy.data.actions.remove(act)

    action = bpy.data.actions.new(name=clip_name)
    arm_obj.animation_data_create()
    arm_obj.animation_data.action = action

    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")
    root_pb = arm_obj.pose.bones["ArmsRoot"]
    root_pb.rotation_mode = "QUATERNION"

    # Keyframe smooth closed loop across frames 1..73 (72-frame cycle at 24fps = 3.0s)
    num_frames = 72
    key_frames = [1, 19, 37, 55, 73]
    for f in key_frames:
        t = ((f - 1) / num_frames) * math.tau
        dz = math.sin(t) * breath_z
        dx = math.sin(t * 0.5) * sway_x
        rx = math.radians(math.sin(t) * pitch_deg)
        rz = math.radians(math.cos(t) * pitch_deg * 0.45)

        # ArmsRoot in imported rig has local +Y forward, +Z up (via -90 X root quaternion)
        root_pb.location = Vector((dx, 0.0, dz))
        root_pb.rotation_quaternion = Euler((rx, 0.0, rz), "XYZ").to_quaternion()
        root_pb.keyframe_insert(data_path="location", frame=f)
        root_pb.keyframe_insert(data_path="rotation_quaternion", frame=f)

    for fc in action.fcurves:
        for kp in fc.keyframe_points:
            kp.interpolation = "BEZIER"
            kp.handle_left_type = "AUTO_CLAMPED"
            kp.handle_right_type = "AUTO_CLAMPED"

    # Push down to NLA track with exact Asset Contract clip name
    track = arm_obj.animation_data.nla_tracks.new()
    track.name = clip_name
    strip = track.strips.new(clip_name, 1, action)
    strip.action_frame_start = 1
    strip.action_frame_end = 73
    arm_obj.animation_data.action = None
    bpy.ops.object.mode_set(mode="OBJECT")


def ensure_clean_mesh_and_material(mesh_obj: bpy.types.Object) -> None:
    if not mesh_obj.data.uv_layers:
        uv_layer = mesh_obj.data.uv_layers.new(name="UVMap")
        for poly in mesh_obj.data.polygons:
            for li in poly.loop_indices:
                v = mesh_obj.data.vertices[mesh_obj.data.loops[li].vertex_index].co
                uv_layer.data[li].uv = (v.x * 2.0 + 0.5, v.y * 2.0 + 0.5)
    for slot in mesh_obj.material_slots:
        if slot.material:
            slot.material.use_backface_culling = True


def build_arms_variant(
    base_arms_glb: Path,
    variant: str,
    out_glb: Path,
    out_blend: Path | None,
) -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=str(base_arms_glb))

    arm_obj = next(o for o in bpy.data.objects if o.type == "ARMATURE")
    mesh_obj = next(o for o in bpy.data.objects if o.type == "MESH" and o.name == "FP_Arms_Mesh")
    # Remove any bone-shape helper meshes (e.g. Icosphere) created by io_scene_gltf2 import
    for obj in list(bpy.data.objects):
        if obj not in (arm_obj, mesh_obj):
            bpy.data.objects.remove(obj, do_unlink=True)

    # Organize into Asset Contract collections
    col_asset = bpy.data.collections.new("COL_Asset")
    bpy.context.scene.collection.children.link(col_asset)
    col_geo = bpy.data.collections.new("COL_Geo")
    col_rig = bpy.data.collections.new("COL_Rig")
    col_asset.children.link(col_geo)
    col_asset.children.link(col_rig)

    for obj, target_col in ((mesh_obj, col_geo), (arm_obj, col_rig)):
        for c in list(obj.users_collection):
            c.objects.unlink(obj)
        target_col.objects.link(obj)

    # Reset any imported animation pose to rest before posing
    if arm_obj.animation_data:
        arm_obj.animation_data.action = None
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")
    for pb in arm_obj.pose.bones:
        pb.location = Vector((0.0, 0.0, 0.0))
        pb.rotation_quaternion = Quaternion((1.0, 0.0, 0.0, 0.0))
        pb.scale = Vector((1.0, 1.0, 1.0))
    bpy.context.view_layer.update()

    if variant == "pistol":
        # High-tang two-handed thumbs-forward pistol grip around Pistol grip
        # (frame dust-cover X in [-0.0135, +0.0135], grip center (0.0, 0.0535, -0.0680))
        pose_limb_ik(
            arm_obj,
            "UpperArm_R",
            "Forearm_R",
            "Hand_R",
            shoulder_pos=Vector((0.148, -0.285, -0.074)),
            wrist_target=Vector((0.036, -0.014, -0.068)),
            pole_hint=Vector((0.242, -0.145, -0.265)),
            hand_y_dir=Vector((-0.06, 0.95, 0.30)),
            hand_z_dir=Vector((0.90, -0.08, 0.42)),
        )
        # Right trigger finger indexed cleanly along RIGHT exterior of polymer frame (X > +0.015)
        aim_chain_world(
            arm_obj,
            ("Index_01_R", "Index_02_R", "Index_03_R"),
            ((0.022, 0.088, -0.017), (0.021, 0.114, -0.018), (0.019, 0.135, -0.021)),
        )
        # Right middle/ring/pinky wrap snugly across the front-left of the grip
        aim_chain_world(
            arm_obj,
            ("Middle_01_R", "Middle_02_R", "Middle_03_R"),
            ((0.004, 0.086, -0.044), (-0.018, 0.079, -0.049), (-0.019, 0.058, -0.052)),
        )
        aim_chain_world(
            arm_obj,
            ("Ring_01_R", "Ring_02_R", "Ring_03_R"),
            ((0.004, 0.080, -0.064), (-0.017, 0.073, -0.069), (-0.018, 0.054, -0.072)),
        )
        aim_chain_world(
            arm_obj,
            ("Pinky_01_R", "Pinky_02_R", "Pinky_03_R"),
            ((0.004, 0.074, -0.083), (-0.016, 0.067, -0.087), (-0.017, 0.050, -0.090)),
        )
        # Right thumb tucked tightly against the rear-left grip tang (never floating in air)
        aim_chain_world(
            arm_obj,
            ("Thumb_01_R", "Thumb_02_R", "Thumb_03_R"),
            ((-0.016, 0.028, -0.030), (-0.020, 0.048, -0.024), (-0.021, 0.066, -0.021)),
        )

        # Support left hand wraps high around front/left of pistol grip with thumb pointing forward
        pose_limb_ik(
            arm_obj,
            "UpperArm_L",
            "Forearm_L",
            "Hand_L",
            shoulder_pos=Vector((-0.252, -0.245, -0.080)),
            wrist_target=Vector((-0.046, 0.010, -0.072)),
            pole_hint=Vector((-0.265, -0.085, -0.255)),
            hand_y_dir=Vector((0.32, 0.90, 0.27)),
            hand_z_dir=Vector((-0.90, 0.20, 0.39)),
        )
        # Left thumb rides forward along LEFT exterior of dust cover (X <= -0.016, zero frame clipping)
        aim_chain_world(
            arm_obj,
            ("Thumb_01_L", "Thumb_02_L", "Thumb_03_L"),
            ((-0.022, 0.054, -0.026), (-0.021, 0.084, -0.017), (-0.020, 0.112, -0.014)),
        )
        # Left fingers wrap snugly over the front of the right fingers & stop flush at right cheek (X <= +0.026)
        aim_chain_world(
            arm_obj,
            ("Index_01_L", "Index_02_L", "Index_03_L"),
            ((0.016, 0.092, -0.044), (0.025, 0.080, -0.047), (0.022, 0.060, -0.050)),
        )
        aim_chain_world(
            arm_obj,
            ("Middle_01_L", "Middle_02_L", "Middle_03_L"),
            ((0.016, 0.088, -0.063), (0.025, 0.075, -0.066), (0.022, 0.056, -0.069)),
        )
        aim_chain_world(
            arm_obj,
            ("Ring_01_L", "Ring_02_L", "Ring_03_L"),
            ((0.014, 0.082, -0.081), (0.023, 0.070, -0.084), (0.020, 0.052, -0.087)),
        )
        aim_chain_world(
            arm_obj,
            ("Pinky_01_L", "Pinky_02_L", "Pinky_03_L"),
            ((0.012, 0.076, -0.098), (0.021, 0.064, -0.100), (0.019, 0.048, -0.102)),
        )

        clip_name = "Idle_Pistol"
    elif variant == "knife":
        # Knife handle axis runs from pommel ~(0.015, 0.008, -0.105) through RightHandGrip
        # (+0.0443, +0.0448, -0.0562) up to crossguard ~(0.048, 0.072, -0.024).
        # Seat right wrist outside-right of the handle so the palm presses directly onto Knife_Handle.
        pose_limb_ik(
            arm_obj,
            "UpperArm_R",
            "Forearm_R",
            "Hand_R",
            shoulder_pos=Vector((0.195, -0.255, -0.092)),
            wrist_target=Vector((0.078, 0.002, -0.092)),
            pole_hint=Vector((0.295, -0.115, -0.285)),
            hand_y_dir=Vector((-0.26, 0.72, 0.64)),
            hand_z_dir=Vector((0.88, 0.14, 0.45)),
        )
        # Wrap all 4 right fingers tightly around Knife_Handle strictly below the crossguard
        aim_chain_world(
            arm_obj,
            ("Index_01_R", "Index_02_R", "Index_03_R"),
            ((0.044, 0.068, -0.044), (0.026, 0.062, -0.048), (0.029, 0.046, -0.052)),
        )
        aim_chain_world(
            arm_obj,
            ("Middle_01_R", "Middle_02_R", "Middle_03_R"),
            ((0.040, 0.062, -0.062), (0.022, 0.054, -0.066), (0.026, 0.038, -0.068)),
        )
        aim_chain_world(
            arm_obj,
            ("Ring_01_R", "Ring_02_R", "Ring_03_R"),
            ((0.036, 0.054, -0.080), (0.018, 0.046, -0.082), (0.022, 0.032, -0.084)),
        )
        aim_chain_world(
            arm_obj,
            ("Pinky_01_R", "Pinky_02_R", "Pinky_03_R"),
            ((0.030, 0.044, -0.096), (0.014, 0.038, -0.098), (0.018, 0.024, -0.098)),
        )
        # Right thumb presses firmly onto the left/spine cheek of Knife_Handle right under crossguard
        aim_chain_world(
            arm_obj,
            ("Thumb_01_R", "Thumb_02_R", "Thumb_03_R"),
            ((0.036, 0.028, -0.054), (0.024, 0.044, -0.038), (0.028, 0.058, -0.030)),
        )

        # Left hand positioned lower-left in an alert combat guard stance (clear of center HUD speedometer)
        pose_limb_ik(
            arm_obj,
            "UpperArm_L",
            "Forearm_L",
            "Hand_L",
            shoulder_pos=Vector((-0.365, -0.215, -0.118)),
            wrist_target=Vector((-0.255, 0.048, -0.098)),
            pole_hint=Vector((-0.380, -0.045, -0.275)),
            hand_y_dir=Vector((0.28, 0.86, 0.42)),
            hand_z_dir=Vector((-0.82, 0.16, 0.55)),
        )
        # Relax left hand into an alert open-palm combat guard posture
        for finger, relax in (("Index", 16.0), ("Middle", 18.0), ("Ring", 14.0), ("Pinky", 10.0)):
            rotate_bone_local(arm_obj, f"{finger}_01_L", (relax, 0.0, 0.0))
            rotate_bone_local(arm_obj, f"{finger}_02_L", (relax * 0.7, 0.0, 0.0))
        rotate_bone_local(arm_obj, "Thumb_01_L", (8.0, 10.0, 0.0))

        clip_name = "Idle_Knife"
    else:
        raise ValueError(f"Unsupported arms variant {variant!r}; expected 'pistol' or 'knife'")

    apply_pose_as_new_rest(arm_obj, mesh_obj)
    ensure_clean_mesh_and_material(mesh_obj)

    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from fp_clip_author import author_fp_clips

    clips = author_fp_clips(arm_obj, variant=variant)

    if out_blend is not None:
        out_blend.parent.mkdir(parents=True, exist_ok=True)
        bpy.context.preferences.filepaths.save_version = 0
        bpy.ops.wm.save_as_mainfile(filepath=str(out_blend))

    out_glb.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.export_scene.gltf(
        filepath=str(out_glb),
        export_format="GLB",
        export_yup=True,
        export_animations=True,
        export_animation_mode="NLA_TRACKS",
        export_nla_strips=True,
        export_skins=True,
        export_normals=True,
        export_texcoords=True,
        export_materials="EXPORT",
    )
    print(f"[build_fp_arms] Exported {variant} -> {out_glb} (clips={len(clips)}: {', '.join(clips)})")


def main() -> int:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-arms", type=Path, required=True)
    parser.add_argument("--variant", choices=("pistol", "knife"), required=True)
    parser.add_argument("--out-glb", type=Path, required=True)
    parser.add_argument("--out-blend", type=Path, default=None)
    args = parser.parse_args(argv)
    build_arms_variant(args.base_arms, args.variant, args.out_glb, args.out_blend)
    return 0


if __name__ == "__main__":
    sys.exit(main())
