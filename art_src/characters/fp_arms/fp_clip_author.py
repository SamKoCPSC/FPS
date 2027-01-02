#!/usr/bin/env python3
"""Shared keyframed skeletal clip authoring for Trigger's FP viewmodel arms rigs.

Exports a uniform 9-clip Asset Contract onto NLA tracks for all weapon arm rigs
(`fp_arms_rifle.glb`, `fp_arms_pistol.glb`, `fp_arms_knife.glb`):
    Idle, Fire, Reload_Tac, Reload_Empty, Draw, Holster, Sprint, WeaponBash, Dash

Coordinate convention for authored deltas (Armature space):
    +X = Right
    +Y = Forward (toward muzzle -> -Z in Godot)
    +Z = Up (-> +Y in Godot)
All deltas are automatically transformed into each PoseBone's exact rest-pose local
frame so freshly built rigs (`build_fp_arms.py`) and re-imported GLB variants
(`build_fp_arms_variants.py`) animate identically with zero axis drift.
"""

from __future__ import annotations

import math
from typing import Iterable

import bpy
from mathutils import Euler, Quaternion, Vector


def _armature_delta_to_pose(
    arm_obj: bpy.types.Object,
    bone_name: str,
    loc_arm: tuple[float, float, float] = (0.0, 0.0, 0.0),
    euler_deg_arm: tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> tuple[Vector, Quaternion]:
    """Convert an armature-space translation and XYZ Euler rotation delta into PoseBone local space."""
    bone = arm_obj.data.bones[bone_name]
    rest_rot = bone.matrix_local.to_3x3()
    rest_inv = rest_rot.inverted()

    loc_local = rest_inv @ Vector(loc_arm)

    rx, ry, rz = (math.radians(a) for a in euler_deg_arm)
    rot_arm_mat = Euler((rx, ry, rz), "XYZ").to_matrix()
    rot_local_mat = rest_inv @ rot_arm_mat @ rest_rot
    rot_local_quat = rot_local_mat.to_quaternion()
    return loc_local, rot_local_quat


def _clear_existing_animations(arm_obj: bpy.types.Object) -> None:
    if arm_obj.animation_data:
        for track in list(arm_obj.animation_data.nla_tracks):
            arm_obj.animation_data.nla_tracks.remove(track)
        arm_obj.animation_data.action = None
    for act in list(bpy.data.actions):
        bpy.data.actions.remove(act)


def _reset_pose(arm_obj: bpy.types.Object) -> None:
    for pb in arm_obj.pose.bones:
        pb.rotation_mode = "QUATERNION"
        pb.location = Vector((0.0, 0.0, 0.0))
        pb.rotation_quaternion = Quaternion((1.0, 0.0, 0.0, 0.0))
        pb.scale = Vector((1.0, 1.0, 1.0))


def _push_clip(
    arm_obj: bpy.types.Object,
    clip_name: str,
    frame_end: int,
    keyframes: Iterable[tuple[int, dict[str, tuple[tuple[float, float, float], tuple[float, float, float]]]]],
) -> None:
    """Create an Action from armature-space bone deltas, smooth curves, and push to an NLA track."""
    action = bpy.data.actions.new(name=clip_name)
    arm_obj.animation_data.action = action
    _reset_pose(arm_obj)

    for frame, bone_map in keyframes:
        for bname, (loc_arm, rot_deg_arm) in bone_map.items():
            pb = arm_obj.pose.bones.get(bname)
            if pb is None:
                continue
            pb.rotation_mode = "QUATERNION"
            loc_local, rot_local = _armature_delta_to_pose(arm_obj, bname, loc_arm, rot_deg_arm)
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
    _reset_pose(arm_obj)


def author_fp_clips(arm_obj: bpy.types.Object, variant: str = "rifle") -> list[str]:
    """Author all 9 Phase 10 contract clips for an FP arms armature (`rifle`, `pistol`, or `knife`)."""
    scene = bpy.context.scene
    scene.render.fps = 30
    scene.frame_start = 1

    _clear_existing_animations(arm_obj)
    arm_obj.animation_data_create()

    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")

    z0 = (0.0, 0.0, 0.0)
    authored: list[str] = []

    # 1. Idle (72f = 2.4s smooth closed breathing loop)
    breath = 0.0022 if variant != "rifle" else 0.0018
    sway = 0.0012 if variant != "rifle" else 0.0009
    idle_keys = []
    for f in (1, 19, 37, 55, 73):
        t = ((f - 1) / 72.0) * math.tau
        dz = math.sin(t) * breath
        dx = math.sin(t * 0.5) * sway
        pitch = math.sin(t) * 0.42
        roll = math.cos(t) * 0.25
        idle_keys.append(
            (
                f,
                {
                    "ArmsRoot": ((dx, 0.0, dz), (pitch, roll, 0.0)),
                    "Forearm_L": (z0, (math.sin(t) * 0.4, 0.0, 0.0)),
                    "Forearm_R": (z0, (math.sin(t) * 0.3, 0.0, 0.0)),
                },
            )
        )
    _push_clip(arm_obj, "Idle", 73, idle_keys)
    authored.append("Idle")

    # 2. Fire (10f = 0.33s for firearms, 14f = 0.47s diagonal slash for knife)
    if variant == "knife":
        fire_keys = [
            (1, {"ArmsRoot": (z0, z0), "UpperArm_R": (z0, z0), "Forearm_R": (z0, z0), "Hand_R": (z0, z0)}),
            (
                4,
                {
                    "ArmsRoot": ((0.055, -0.025, 0.035), (14.0, -18.0, -22.0)),
                    "UpperArm_R": (z0, (12.0, 0.0, -14.0)),
                    "Forearm_R": (z0, (18.0, -10.0, 0.0)),
                    "Hand_R": (z0, (12.0, -14.0, -8.0)),
                },
            ),
            (
                8,
                {
                    "ArmsRoot": ((-0.125, 0.135, -0.045), (-18.0, 32.0, 42.0)),
                    "UpperArm_R": (z0, (-14.0, 10.0, 24.0)),
                    "Forearm_R": (z0, (-16.0, 22.0, 14.0)),
                    "Hand_R": (z0, (-22.0, 28.0, 18.0)),
                },
            ),
            (14, {"ArmsRoot": (z0, z0), "UpperArm_R": (z0, z0), "Forearm_R": (z0, z0), "Hand_R": (z0, z0)}),
        ]
        _push_clip(arm_obj, "Fire", 14, fire_keys)
    else:
        kick_y = -0.020 if variant == "rifle" else -0.016
        kick_pitch = 3.2 if variant == "rifle" else 4.6
        fire_keys = [
            (1, {"ArmsRoot": (z0, z0), "Hand_R": (z0, z0)}),
            (
                3,
                {
                    "ArmsRoot": ((0.0, kick_y, 0.004), (kick_pitch, 0.8, 0.0)),
                    "Hand_R": (z0, (kick_pitch * 0.45, 0.0, 0.0)),
                },
            ),
            (
                6,
                {
                    "ArmsRoot": ((0.0, kick_y * 0.35, 0.001), (kick_pitch * 0.25, -0.3, 0.0)),
                    "Hand_R": (z0, (kick_pitch * 0.12, 0.0, 0.0)),
                },
            ),
            (10, {"ArmsRoot": (z0, z0), "Hand_R": (z0, z0)}),
        ]
        _push_clip(arm_obj, "Fire", 10, fire_keys)
    authored.append("Fire")

    # 3. Reload_Tac (54f = 1.80s) — weapon cant + left arm mag drop & seat
    reload_tac_keys = [
        (1, {"ArmsRoot": (z0, z0), "UpperArm_L": (z0, z0), "Forearm_L": (z0, z0), "Hand_L": (z0, z0)}),
        (
            10,
            {
                "ArmsRoot": ((-0.015, 0.010, -0.022), (9.0, -22.0, 8.0)),
                "UpperArm_L": (z0, (-12.0, 0.0, 8.0)),
                "Forearm_L": (z0, (-18.0, 8.0, 12.0)),
                "Hand_L": (z0, (-10.0, 0.0, 0.0)),
            },
        ),
        (
            24,
            {
                "ArmsRoot": ((-0.018, 0.012, -0.026), (11.0, -26.0, 10.0)),
                "UpperArm_L": (z0, (-34.0, 6.0, 16.0)),
                "Forearm_L": (z0, (-42.0, 12.0, 14.0)),
                "Hand_L": (z0, (-18.0, 12.0, 0.0)),
            },
        ),
        (
            38,
            {
                "ArmsRoot": ((-0.014, 0.008, -0.014), (13.0, -20.0, 7.0)),
                "UpperArm_L": (z0, (-6.0, 0.0, 4.0)),
                "Forearm_L": (z0, (-8.0, 4.0, 6.0)),
                "Hand_L": (z0, (4.0, 0.0, 0.0)),
            },
        ),
        (
            44,
            {
                "ArmsRoot": ((-0.010, 0.004, -0.006), (6.0, -10.0, 4.0)),
                "UpperArm_L": (z0, (-2.0, 0.0, 2.0)),
                "Forearm_L": (z0, (-2.0, 0.0, 2.0)),
                "Hand_L": (z0, z0),
            },
        ),
        (54, {"ArmsRoot": (z0, z0), "UpperArm_L": (z0, z0), "Forearm_L": (z0, z0), "Hand_L": (z0, z0)}),
    ]
    _push_clip(arm_obj, "Reload_Tac", 54, reload_tac_keys)
    authored.append("Reload_Tac")

    # 4. Reload_Empty (66f = 2.20s) — mag swap + distinct bolt / slide rack pull
    reload_empty_keys = [
        (1, {"ArmsRoot": (z0, z0), "UpperArm_L": (z0, z0), "Forearm_L": (z0, z0), "Hand_L": (z0, z0)}),
        (
            12,
            {
                "ArmsRoot": ((-0.016, 0.010, -0.024), (10.0, -25.0, 9.0)),
                "UpperArm_L": (z0, (-16.0, 0.0, 10.0)),
                "Forearm_L": (z0, (-24.0, 8.0, 12.0)),
                "Hand_L": (z0, (-12.0, 0.0, 0.0)),
            },
        ),
        (
            26,
            {
                "ArmsRoot": ((-0.020, 0.012, -0.028), (12.0, -28.0, 11.0)),
                "UpperArm_L": (z0, (-38.0, 8.0, 18.0)),
                "Forearm_L": (z0, (-46.0, 14.0, 16.0)),
                "Hand_L": (z0, (-20.0, 14.0, 0.0)),
            },
        ),
        (
            40,
            {
                "ArmsRoot": ((-0.015, 0.008, -0.015), (14.0, -22.0, 8.0)),
                "UpperArm_L": (z0, (-8.0, 0.0, 5.0)),
                "Forearm_L": (z0, (-10.0, 4.0, 6.0)),
                "Hand_L": (z0, (6.0, 0.0, 0.0)),
            },
        ),
        # Charging handle / slide rack pull back
        (
            50,
            {
                "ArmsRoot": ((-0.006, -0.018, -0.008), (5.0, -14.0, 5.0)),
                "UpperArm_L": (z0, (6.0, -6.0, -10.0)),
                "Forearm_L": (z0, (14.0, -10.0, -12.0)),
                "Hand_L": (z0, (8.0, -8.0, 0.0)),
            },
        ),
        # Bolt snap release
        (
            56,
            {
                "ArmsRoot": ((0.0, 0.006, -0.002), (-2.0, -4.0, 1.0)),
                "UpperArm_L": (z0, (2.0, 0.0, -2.0)),
                "Forearm_L": (z0, (3.0, 0.0, -2.0)),
                "Hand_L": (z0, z0),
            },
        ),
        (66, {"ArmsRoot": (z0, z0), "UpperArm_L": (z0, z0), "Forearm_L": (z0, z0), "Hand_L": (z0, z0)}),
    ]
    _push_clip(arm_obj, "Reload_Empty", 66, reload_empty_keys)
    authored.append("Reload_Empty")

    # 5. Draw (16f = 0.53s)
    draw_keys = [
        (1, {"ArmsRoot": ((0.035, -0.040, -0.140), (-26.0, 14.0, -12.0))}),
        (9, {"ArmsRoot": ((0.004, 0.006, 0.008), (2.4, -1.5, 1.0))}),
        (16, {"ArmsRoot": (z0, z0)}),
    ]
    _push_clip(arm_obj, "Draw", 16, draw_keys)
    authored.append("Draw")

    # 6. Holster (12f = 0.40s)
    holster_keys = [
        (1, {"ArmsRoot": (z0, z0)}),
        (5, {"ArmsRoot": ((0.015, -0.012, -0.045), (-10.0, 6.0, -4.0))}),
        (12, {"ArmsRoot": ((0.040, -0.045, -0.155), (-28.0, 16.0, -14.0))}),
    ]
    _push_clip(arm_obj, "Holster", 12, holster_keys)
    authored.append("Holster")

    # 7. Sprint (24f = 0.80s rhythmic low-ready stride loop)
    sprint_keys = []
    for f in (1, 7, 13, 19, 25):
        t = ((f - 1) / 24.0) * math.tau
        sx = -0.016 + math.sin(t) * 0.012
        sz = -0.036 + abs(math.cos(t)) * 0.010
        pitch = -10.5 + math.cos(t * 2.0) * 1.8
        yaw = 18.0 + math.sin(t) * 3.5
        roll = 12.0 + math.sin(t) * 2.8
        sprint_keys.append((f, {"ArmsRoot": ((sx, -0.010, sz), (pitch, roll, yaw))}))
    _push_clip(arm_obj, "Sprint", 25, sprint_keys)
    authored.append("Sprint")

    # 8. WeaponBash (16f = 0.53s punchy cross-body rifle-butt / pistol-whip strike)
    bash_keys = [
        (1, {"ArmsRoot": (z0, z0), "UpperArm_R": (z0, z0), "Forearm_R": (z0, z0)}),
        (
            4,
            {
                "ArmsRoot": ((0.042, -0.048, -0.012), (-6.0, -12.0, -18.0)),
                "UpperArm_R": (z0, (8.0, 0.0, -10.0)),
                "Forearm_R": (z0, (6.0, 0.0, -6.0)),
            },
        ),
        (
            8,
            {
                "ArmsRoot": ((-0.095, 0.165, 0.016), (8.0, 28.0, 36.0)),
                "UpperArm_R": (z0, (-10.0, 12.0, 18.0)),
                "Forearm_R": (z0, (-8.0, 14.0, 14.0)),
            },
        ),
        (
            11,
            {
                "ArmsRoot": ((-0.045, 0.075, 0.004), (3.0, 12.0, 16.0)),
                "UpperArm_R": (z0, (-4.0, 4.0, 6.0)),
                "Forearm_R": (z0, (-3.0, 4.0, 4.0)),
            },
        ),
        (16, {"ArmsRoot": (z0, z0), "UpperArm_R": (z0, z0), "Forearm_R": (z0, z0)}),
    ]
    _push_clip(arm_obj, "WeaponBash", 16, bash_keys)
    authored.append("WeaponBash")

    # 9. Dash (12f = 0.40s aerodynamic tuck)
    dash_keys = [
        (1, {"ArmsRoot": (z0, z0)}),
        (4, {"ArmsRoot": ((0.014, -0.055, -0.026), (-8.5, 11.0, 8.0))}),
        (8, {"ArmsRoot": ((0.008, -0.032, -0.014), (-4.5, 6.0, 4.0))}),
        (12, {"ArmsRoot": (z0, z0)}),
    ]
    _push_clip(arm_obj, "Dash", 12, dash_keys)
    authored.append("Dash")

    bpy.ops.object.mode_set(mode="OBJECT")
    return authored
