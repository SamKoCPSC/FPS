#!/usr/bin/env python3
"""Reproducible headless Blender 30% uncolored clay blockout for generic Option C mannequin FPS arms.

Run headless:
    blender --background --factory-startup --python-exit-code 1 \
      --python art_src/characters/fp_arms/build_fp_arms.py

Coordinate convention (1 Blender unit = 1 meter, aligned to WeaponPivot):
    +X = Right
    +Y = Forward (toward muzzle -> exports to -Z forward in glTF / Godot 4.4)
    +Z = Up (-> exports to +Y up in Godot 4.4)
Origin (0, 0, 0):
    Matches WeaponPivot (Assault Rifle pistol-grip tang Y=0, centerline X=0, bore axis Z=0).
"""

from __future__ import annotations

import math
from pathlib import Path

import bmesh
import bpy
from mathutils import Euler, Matrix, Quaternion, Vector

REPO_ROOT = Path(__file__).resolve().parents[3]
BLEND_DIR = REPO_ROOT / "art_src" / "characters" / "fp_arms"
OUT_DIR = REPO_ROOT / "assets" / "characters" / "fp_arms"
BLEND_OUT = BLEND_DIR / "fp_arms_rifle.blend"
GLB_OUT = OUT_DIR / "fp_arms_rifle.glb"

# Exact anatomical limb lengths (identical on L and R for forkable animation reuse)
UPPER_ARM_LEN = 0.275
FOREARM_LEN = 0.262
PALM_LEN = 0.082


def clear_scene() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)


def make_collection(name: str, parent: bpy.types.Collection) -> bpy.types.Collection:
    col = bpy.data.collections.new(name)
    parent.children.link(col)
    return col


def make_clay_material() -> bpy.types.Material:
    mat = bpy.data.materials.new(name="Mat_Clay_Blockout")
    mat.use_nodes = True
    mat.use_backface_culling = True
    bsdf = next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    # Neutral warm-grey matte clay matching Assault Rifle blockout
    bsdf.inputs["Base Color"].default_value = (0.48, 0.46, 0.43, 1.0)
    bsdf.inputs["Metallic"].default_value = 0.0
    bsdf.inputs["Roughness"].default_value = 0.72
    return mat


def solve_two_bone_ik(
    root: Vector,
    target: Vector,
    pole_hint: Vector,
    len1: float,
    len2: float,
) -> tuple[Vector, Vector]:
    """Return exact (elbow, clamped_target) satisfying dist(root, elbow)=len1 and dist(elbow, target)=len2."""
    diff = target - root
    d = diff.length
    min_d = abs(len1 - len2) + 0.015
    max_d = (len1 + len2) - 0.008
    d_clamped = max(min_d, min(max_d, d))
    axis = diff.normalized() if d > 1e-6 else Vector((0.0, 1.0, 0.0))
    end = root + axis * d_clamped

    # Project pole vector perpendicular to root->end axis
    pole_vec = pole_hint - root
    pole_perp = pole_vec - axis * pole_vec.dot(axis)
    if pole_perp.length < 1e-5:
        pole_perp = Vector((0.0, 0.0, -1.0))
    pole_dir = pole_perp.normalized()

    # Law of cosines for triangle (root, elbow, end)
    x = (len1 * len1 + d_clamped * d_clamped - len2 * len2) / (2.0 * d_clamped)
    h_sq = max(0.0, len1 * len1 - x * x)
    h = math.sqrt(h_sq)
    elbow = root + axis * x + pole_dir * h
    return elbow, end


def frame_from_y_and_up(y_dir: Vector, up_hint: Vector) -> Matrix:
    """Build an orthonormal 3x3 rotation matrix whose +Y aligns with y_dir and +Z approximates up_hint."""
    y = y_dir.normalized()
    z_proj = up_hint - y * up_hint.dot(y)
    if z_proj.length < 1e-5:
        z_proj = Vector((0.0, 0.0, 1.0)) - y * y.z
        if z_proj.length < 1e-5:
            z_proj = Vector((1.0, 0.0, 0.0))
    z = z_proj.normalized()
    x = y.cross(z).normalized()
    z = x.cross(y).normalized()
    m = Matrix((
        (x.x, y.x, z.x, 0.0),
        (x.y, y.y, z.y, 0.0),
        (x.z, y.z, z.z, 0.0),
        (0.0, 0.0, 0.0, 1.0),
    ))
    return m


def _ensure_outward_shell_normals(bm: bmesh.types.BMesh) -> None:
    """Guarantee every closed connected shell in `bm` has strictly outward face normals (positive signed volume)."""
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
            vol6 = -vol6
        if vol6 <= 0.0:
            raise ValueError(f"Degenerate or non-positive volume shell detected (vol6={vol6})")


def add_lofted_shell(
    bm: bmesh.types.BMesh,
    xform: Matrix,
    rings_spec: list[tuple[float, float, float, float, float]],
    segments: int = 12,
    tag_layer: bmesh.types.BMLayerItem | None = None,
    group_id: int = 0,
) -> None:
    """Create a closed manifold sculpted mannequin shell along local +Y.

    rings_spec: list of (y_pos, rx, rz, offset_x, offset_z) sorted by ascending y_pos.
    """
    rings: list[list[bmesh.types.BMVert]] = []
    for y_pos, rx, rz, ox, oz in rings_spec:
        ring: list[bmesh.types.BMVert] = []
        for i in range(segments):
            a = (2.0 * math.pi * i) / segments
            # Subtle superellipse flattening for sleek mannequin armor-plate contour
            ca, sa = math.cos(a), math.sin(a)
            lx = ox + rx * math.copysign(abs(ca) ** 0.88, ca)
            lz = oz + rz * math.copysign(abs(sa) ** 0.88, sa)
            world_p = xform @ Vector((lx, y_pos, lz))
            v = bm.verts.new(world_p)
            if tag_layer is not None:
                v[tag_layer] = group_id
            ring.append(v)
        rings.append(ring)

    # Bottom cap (-Y) and top cap (+Y)
    bm.faces.new(rings[0])
    bm.faces.new(list(reversed(rings[-1])))

    # Side quads
    for r in range(len(rings) - 1):
        r0 = rings[r]
        r1 = rings[r + 1]
        for i in range(segments):
            j = (i + 1) % segments
            bm.faces.new((r0[j], r0[i], r1[i], r1[j]))


def add_joint_sphere(
    bm: bmesh.types.BMesh,
    center: Vector,
    radius_xyz: tuple[float, float, float],
    rot_mat: Matrix,
    segments: int = 10,
    rings: int = 6,
    tag_layer: bmesh.types.BMLayerItem | None = None,
    group_id: int = 0,
) -> None:
    """Create a sleek mannequin ball joint centered at `center`."""
    mat = (
        Matrix.Translation(center)
        @ rot_mat
        @ Matrix.Diagonal((radius_xyz[0], radius_xyz[1], radius_xyz[2], 1.0))
    )
    res = bmesh.ops.create_uvsphere(
        bm,
        u_segments=segments,
        v_segments=rings,
        radius=1.0,
        matrix=mat,
    )
    if tag_layer is not None:
        for v in res["verts"]:
            v[tag_layer] = group_id


def add_beveled_palm(
    bm: bmesh.types.BMesh,
    xform: Matrix,
    length: float,
    width_wrist: float,
    width_knuckle: float,
    thick_wrist: float,
    thick_knuckle: float,
    side_sign: float,
    tag_layer: bmesh.types.BMLayerItem,
    group_id: int,
) -> None:
    """Sculpted mannequin palm shell along local +Y (palm inner face on -Z, dorsal back on +Z).

    side_sign: +1.0 for Right hand (thumb toward -X), -1.0 for Left hand (thumb toward +X).
    """
    # 5 cross-section stations from wrist cuff to MCP knuckle bridge
    stations = [
        (0.004, width_wrist * 0.44, thick_wrist * 0.44, 0.0, 0.0),
        (0.014, width_wrist * 0.50, thick_wrist * 0.52, -side_sign * 0.003, 0.001),
        (length * 0.48, (width_wrist + width_knuckle) * 0.265, (thick_wrist + thick_knuckle) * 0.265, -side_sign * 0.002, 0.0015),
        (length * 0.88, width_knuckle * 0.50, thick_knuckle * 0.50, 0.0, 0.001),
        (length, width_knuckle * 0.44, thick_knuckle * 0.40, 0.0, 0.0),
    ]
    add_lofted_shell(bm, xform, stations, segments=12, tag_layer=tag_layer, group_id=group_id)

    # Subtle dorsal knuckle guard ridge across MCP line (Option C mannequin detail)
    bar_mat = (
        xform
        @ Matrix.Translation(Vector((0.0, length * 0.84, thick_knuckle * 0.42)))
        @ Matrix.Diagonal((width_knuckle * 0.78, 0.012, 0.004, 1.0))
    )
    res = bmesh.ops.create_cube(bm, size=1.0, matrix=bar_mat)
    for v in res["verts"]:
        v[tag_layer] = group_id


def add_phalange_segment(
    bm: bmesh.types.BMesh,
    p0: Vector,
    p1: Vector,
    up_hint: Vector,
    r0: float,
    r1: float,
    tag_layer: bmesh.types.BMLayerItem,
    group_id: int,
    segments: int = 8,
    add_knuckle: bool = True,
) -> None:
    """Create a clean mannequin finger phalange from p0 to p1 with optional proximal knuckle joint."""
    vec = p1 - p0
    seg_len = vec.length
    if seg_len < 1e-5:
        return
    rot = frame_from_y_and_up(vec, up_hint)
    xform = Matrix.Translation(p0) @ rot
    inset = min(0.002, seg_len * 0.12)
    stations = [
        (inset, r0 * 0.88, r0 * 0.80, 0.0, 0.0),
        (seg_len * 0.25, r0 * 1.00, r0 * 0.90, 0.0, 0.0),
        (seg_len * 0.78, r1 * 0.98, r1 * 0.88, 0.0, 0.0),
        (seg_len - inset * 0.5, r1 * 0.78, r1 * 0.70, 0.0, 0.0),
    ]
    add_lofted_shell(bm, xform, stations, segments=segments, tag_layer=tag_layer, group_id=group_id)
    if add_knuckle:
        add_joint_sphere(
            bm,
            p0,
            (r0 * 0.90, r0 * 0.90, r0 * 0.84),
            rot,
            segments=6,
            rings=4,
            tag_layer=tag_layer,
            group_id=group_id,
        )


def build_finger_chain_points(
    base_pos: Vector,
    hand_rot: Matrix,
    base_dir_local: Vector,
    curl_axis_local: Vector,
    lengths: tuple[float, float, float],
    curls_deg: tuple[float, float, float],
) -> tuple[list[tuple[Vector, Vector]], Vector]:
    """Compute 3 connected phalange segments (head, tail) from local start direction and sequential curls."""
    d_local = base_dir_local.normalized()
    c_axis = curl_axis_local.normalized()
    pts: list[tuple[Vector, Vector]] = []
    cur = base_pos.copy()
    d_world = (hand_rot.to_3x3() @ d_local).normalized()
    c_world = (hand_rot.to_3x3() @ c_axis).normalized()
    for seg_len, ang_deg in zip(lengths, curls_deg):
        q = Quaternion(c_world, math.radians(ang_deg))
        d_world = (q @ d_world).normalized()
        nxt = cur + d_world * seg_len
        pts.append((cur, nxt))
        cur = nxt
    up_hint = d_world.cross(c_world).normalized()
    return pts, up_hint


def build_fp_arms_rifle() -> None:
    clear_scene()
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0

    col_asset = make_collection("COL_Asset", scene.collection)
    col_geo = make_collection("COL_Geo", col_asset)
    col_rig = make_collection("COL_Rig", col_asset)

    clay_mat = make_clay_material()

    # =========================================================================
    # 1. Exact Anatomical Joint Coordinates (WeaponPivot / Assault Rifle Grip Space)
    # =========================================================================
    # Left Arm (Support hand cupping Assault Rifle handguard around LeftHandGrip=(0, 0.285, -0.045))
    shoulder_l = Vector((-0.305, -0.185, -0.135))
    wrist_l_target = Vector((-0.032, 0.236, -0.078))
    elbow_l_pole = Vector((-0.220, 0.045, -0.300))
    elbow_l, wrist_l = solve_two_bone_ik(
        shoulder_l, wrist_l_target, elbow_l_pole, UPPER_ARM_LEN, FOREARM_LEN
    )

    # Left Hand orientation: +Y forward-inward across bottom of handguard,
    # +Z (back of hand) pointing downward-left so palm (-Z) cups the handguard cleanly
    hand_l_dir = Vector((0.34, 0.88, 0.33)).normalized()
    hand_l_dorsal = Vector((-0.42, -0.15, -0.89)).normalized()
    hand_l_rot = frame_from_y_and_up(hand_l_dir, hand_l_dorsal)
    hand_l_tail = wrist_l + (hand_l_rot.to_3x3() @ Vector((0.0, PALM_LEN, 0.0)))

    # Right Arm (Trigger hand gripping Assault Rifle pistol grip around RightHandGrip=(0, -0.012, -0.095))
    shoulder_r = Vector((0.095, -0.350, -0.075))
    wrist_r_target = Vector((0.036, -0.056, -0.112))
    elbow_r_pole = Vector((0.250, -0.210, -0.380))
    elbow_r, wrist_r = solve_two_bone_ik(
        shoulder_r, wrist_r_target, elbow_r_pole, UPPER_ARM_LEN, FOREARM_LEN
    )

    # Right Hand orientation: +Y forward along pistol grip right cheek,
    # +Z (back of hand) facing right (+X) so palm (-Z) presses firmly on pistol grip right/back
    hand_r_dir = Vector((-0.12, 0.96, 0.24)).normalized()
    hand_r_dorsal = Vector((0.96, 0.10, 0.24)).normalized()
    hand_r_rot = frame_from_y_and_up(hand_r_dir, hand_r_dorsal)
    hand_r_tail = wrist_r + (hand_r_rot.to_3x3() @ Vector((0.0, PALM_LEN, 0.0)))

    # =========================================================================
    # 2. Define Bone Table (Name -> (head, tail, parent, roll_up_hint))
    # =========================================================================
    bones_spec: list[tuple[str, Vector, Vector, str | None, Vector]] = [
        ("ArmsRoot", Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.08, 0.0)), None, Vector((0.0, 0.0, 1.0))),
        ("WeaponAttach", Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.12, 0.0)), "ArmsRoot", Vector((0.0, 0.0, 1.0))),
        # Left arm chain
        ("UpperArm_L", shoulder_l, elbow_l, "ArmsRoot", Vector((0.0, 0.0, 1.0))),
        ("Forearm_L", elbow_l, wrist_l, "UpperArm_L", Vector((0.0, 0.0, 1.0))),
        ("Hand_L", wrist_l, hand_l_tail, "Forearm_L", hand_l_rot.to_3x3() @ Vector((0.0, 0.0, 1.0))),
        # Right arm chain
        ("UpperArm_R", shoulder_r, elbow_r, "ArmsRoot", Vector((0.0, 0.0, 1.0))),
        ("Forearm_R", elbow_r, wrist_r, "UpperArm_R", Vector((0.0, 0.0, 1.0))),
        ("Hand_R", wrist_r, hand_r_tail, "Forearm_R", hand_r_rot.to_3x3() @ Vector((0.0, 0.0, 1.0))),
    ]

    # Finger definitions: (finger_name, local_base_on_hand, base_dir_local, curl_axis_local, lengths, curls_deg, radii)
    # Right-hand rule in local hand frame (+Y fingertips, +Z dorsal, -Z palmar):
    # Rotating +Y by positive degrees around (-1, 0, 0) ALWAYS curls toward -Z (palmar inward)!

    left_fingers = [
        # Thumb rides flush forward along left flank of handguard (clear of charging handle at y=0.258!)
        (
            "Thumb",
            Vector((0.028, 0.026, -0.008)),
            Vector((0.26, 0.88, -0.40)),
            Vector((0.20, -0.15, 0.96)),
            (0.032, 0.026, 0.022),
            (10.0, 14.0, 12.0),
            (0.0115, 0.0095, 0.0080, 0.0068),
        ),
        # Index..Pinky curl PALMAR (-Z, around -X axis) UPWARD around the right flank (+X) of the handguard
        (
            "Index",
            Vector((0.026, PALM_LEN - 0.004, -0.004)),
            Vector((0.04, 0.90, -0.44)),
            Vector((-1.0, 0.0, 0.0)),
            (0.038, 0.024, 0.019),
            (24.0, 38.0, 26.0),
            (0.0088, 0.0076, 0.0066, 0.0056),
        ),
        (
            "Middle",
            Vector((0.008, PALM_LEN, -0.004)),
            Vector((0.00, 0.88, -0.48)),
            Vector((-1.0, 0.0, 0.0)),
            (0.041, 0.026, 0.020),
            (26.0, 40.0, 28.0),
            (0.0090, 0.0078, 0.0068, 0.0058),
        ),
        (
            "Ring",
            Vector((-0.011, PALM_LEN - 0.003, -0.004)),
            Vector((-0.03, 0.86, -0.50)),
            Vector((-1.0, 0.0, 0.0)),
            (0.038, 0.024, 0.019),
            (28.0, 42.0, 30.0),
            (0.0084, 0.0073, 0.0063, 0.0054),
        ),
        (
            "Pinky",
            Vector((-0.028, PALM_LEN - 0.009, -0.004)),
            Vector((-0.06, 0.84, -0.54)),
            Vector((-1.0, 0.0, 0.0)),
            (0.031, 0.020, 0.017),
            (32.0, 44.0, 32.0),
            (0.0074, 0.0065, 0.0056, 0.0048),
        ),
    ]

    right_fingers = [
        # Right thumb crosses behind pistol-grip tang (-Z) and curls FORWARD (+Y around +X) along left grip cheek
        (
            "Thumb",
            Vector((-0.024, 0.026, -0.010)),
            Vector((-0.34, 0.42, -0.84)),
            Vector((0.92, -0.10, 0.36)),
            (0.032, 0.026, 0.022),
            (22.0, 28.0, 18.0),
            (0.0115, 0.0095, 0.0080, 0.0068),
        ),
        # Right index finger runs straight outside the trigger guard (01) then curls onto the trigger blade (02/03)
        (
            "Index",
            Vector((-0.026, PALM_LEN - 0.004, 0.002)),
            Vector((-0.04, 0.99, 0.06)),
            Vector((-1.0, 0.0, 0.0)),
            (0.038, 0.024, 0.019),
            (0.0, 26.0, 38.0),
            (0.0088, 0.0076, 0.0066, 0.0056),
        ),
        # Middle, Ring, Pinky curl PALMAR (-X axis) snugly around the front strap of the pistol grip
        (
            "Middle",
            Vector((-0.008, PALM_LEN, -0.004)),
            Vector((0.02, 0.84, -0.54)),
            Vector((-1.0, 0.0, 0.0)),
            (0.041, 0.026, 0.020),
            (32.0, 50.0, 42.0),
            (0.0090, 0.0078, 0.0068, 0.0058),
        ),
        (
            "Ring",
            Vector((0.011, PALM_LEN - 0.003, -0.004)),
            Vector((0.05, 0.82, -0.57)),
            Vector((-1.0, 0.0, 0.0)),
            (0.038, 0.024, 0.019),
            (34.0, 52.0, 44.0),
            (0.0084, 0.0073, 0.0063, 0.0054),
        ),
        (
            "Pinky",
            Vector((0.028, PALM_LEN - 0.009, -0.004)),
            Vector((0.08, 0.78, -0.62)),
            Vector((-1.0, 0.0, 0.0)),
            (0.031, 0.020, 0.017),
            (36.0, 54.0, 46.0),
            (0.0074, 0.0065, 0.0056, 0.0048),
        ),
    ]

    finger_geo_specs: list[tuple[str, Vector, Vector, Vector, float, float]] = []

    for side_tag, wrist_pos, h_rot, f_list in (
        ("L", wrist_l, hand_l_rot, left_fingers),
        ("R", wrist_r, hand_r_rot, right_fingers),
    ):
        hand_name = f"Hand_{side_tag}"
        for fname, local_base, bdir, caxis, flens, fcurls, fradii in f_list:
            world_base = wrist_pos + (h_rot.to_3x3() @ local_base)
            segs, up_hint = build_finger_chain_points(
                world_base, h_rot, bdir, caxis, flens, fcurls
            )
            parent_name = hand_name
            for idx, (p0, p1) in enumerate(segs):
                bname = f"{fname}_0{idx + 1}_{side_tag}"
                bones_spec.append((bname, p0, p1, parent_name, up_hint))
                finger_geo_specs.append((bname, p0, p1, up_hint, fradii[idx], fradii[idx + 1]))
                parent_name = bname

    # Map bone name -> integer vertex-group ID
    bone_names = [b[0] for b in bones_spec]
    group_id_map = {name: i for i, name in enumerate(bone_names)}

    # =========================================================================
    # 3. Build Armature (`FP_Arms_Rig`)
    # =========================================================================
    arm_data = bpy.data.armatures.new("FP_Arms_Rig")
    arm_obj = bpy.data.objects.new("FP_Arms_Rig", arm_data)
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
    # 4. Build Consolidated Option C Mannequin Mesh (`FP_Arms_Mesh`)
    # =========================================================================
    bm = bmesh.new()
    grp_layer = bm.verts.layers.int.new("bone_group_id")

    # Build UpperArm, Elbow Joint, Forearm, Wrist Joint, and Sculpted Palm for both sides
    for side_tag, side_sign, sh_pos, el_pos, wr_pos, h_rot in (
        ("L", -1.0, shoulder_l, elbow_l, wrist_l, hand_l_rot),
        ("R", +1.0, shoulder_r, elbow_r, wrist_r, hand_r_rot),
    ):
        ua_name = f"UpperArm_{side_tag}"
        fa_name = f"Forearm_{side_tag}"
        ha_name = f"Hand_{side_tag}"

        ua_gid = group_id_map[ua_name]
        fa_gid = group_id_map[fa_name]
        ha_gid = group_id_map[ha_name]

        # Upper arm shell (sleek anatomical deltoid-to-elbow mannequin segment)
        ua_vec = el_pos - sh_pos
        ua_len = ua_vec.length
        ua_rot = frame_from_y_and_up(ua_vec, Vector((0.0, 0.0, 1.0)))
        ua_xform = Matrix.Translation(sh_pos) @ ua_rot
        ua_rings = [
            (0.012, 0.044, 0.048, 0.0, 0.0),
            (0.045, 0.052, 0.056, 0.0, 0.002),
            (ua_len * 0.45, 0.046, 0.050, 0.0, 0.002),
            (ua_len * 0.84, 0.039, 0.041, 0.0, 0.0),
            (ua_len - 0.022, 0.034, 0.035, 0.0, 0.0),
        ]
        add_lofted_shell(bm, ua_xform, ua_rings, segments=12, tag_layer=grp_layer, group_id=ua_gid)

        # Shoulder cap sphere
        add_joint_sphere(
            bm, sh_pos, (0.048, 0.048, 0.050), ua_rot, segments=10, rings=6, tag_layer=grp_layer, group_id=ua_gid
        )

        # Recessed Elbow mechanical ball joint (parented to Forearm for clean bend)
        fa_vec = wr_pos - el_pos
        fa_len = fa_vec.length
        fa_rot = frame_from_y_and_up(fa_vec, Vector((0.0, 0.0, 1.0)))
        add_joint_sphere(
            bm, el_pos, (0.034, 0.035, 0.034), fa_rot, segments=12, rings=6, tag_layer=grp_layer, group_id=fa_gid
        )

        # Forearm shell (Option C tapered mannequin plate with crisp proximal cuff & sleek wrist taper)
        fa_xform = Matrix.Translation(el_pos) @ fa_rot
        fa_rings = [
            (0.022, 0.035, 0.036, 0.0, 0.0),
            (0.052, 0.042, 0.043, 0.0, 0.002),
            (fa_len * 0.42, 0.039, 0.038, 0.0, 0.001),
            (fa_len * 0.78, 0.030, 0.027, 0.0, 0.0),
            (fa_len - 0.016, 0.026, 0.022, 0.0, 0.0),
        ]
        add_lofted_shell(bm, fa_xform, fa_rings, segments=12, tag_layer=grp_layer, group_id=fa_gid)

        # Wrist mechanical pivot sphere
        add_joint_sphere(
            bm, wr_pos, (0.024, 0.021, 0.020), h_rot, segments=10, rings=6, tag_layer=grp_layer, group_id=ha_gid
        )

        # Sculpted anatomical mannequin palm
        hand_xform = Matrix.Translation(wr_pos) @ h_rot
        add_beveled_palm(
            bm=bm,
            xform=hand_xform,
            length=PALM_LEN,
            width_wrist=0.056,
            width_knuckle=0.078,
            thick_wrist=0.026,
            thick_knuckle=0.024,
            side_sign=side_sign,
            tag_layer=grp_layer,
            group_id=ha_gid,
        )

    # Build all 30 articulated finger phalange segments (weighted 100% per phalange bone)
    for bname, p0, p1, up_hint, r0, r1 in finger_geo_specs:
        add_phalange_segment(
            bm=bm,
            p0=p0,
            p1=p1,
            up_hint=up_hint,
            r0=r0,
            r1=r1,
            tag_layer=grp_layer,
            group_id=group_id_map[bname],
            segments=8,
            add_knuckle=True,
        )

    # Guarantee every closed shell has positive signed volume & outward normals
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    _ensure_outward_shell_normals(bm)

    # Extract vertex-group assignments before freeing bmesh
    bm.verts.ensure_lookup_table()
    vert_groups_by_idx = [v[grp_layer] for v in bm.verts]

    mesh_data = bpy.data.meshes.new("FP_Arms_Mesh")
    bm.to_mesh(mesh_data)
    bm.free()

    # Smooth-shaded anatomical shells with clean bevel/creased joint silhouettes
    for poly in mesh_data.polygons:
        poly.use_smooth = True

    mesh_obj = bpy.data.objects.new("FP_Arms_Mesh", mesh_data)
    mesh_obj.data.materials.append(clay_mat)
    col_geo.objects.link(mesh_obj)

    # Create vertex groups matching exact bone names and assign 1.0 rigid mannequin weights
    vgroups = [mesh_obj.vertex_groups.new(name=bname) for bname in bone_names]
    for v_idx, gid in enumerate(vert_groups_by_idx):
        vgroups[gid].add([v_idx], 1.0, "REPLACE")

    # Parent mesh to armature with Armature modifier
    mesh_obj.parent = arm_obj
    arm_mod = mesh_obj.modifiers.new(name="Armature", type="ARMATURE")
    arm_mod.object = arm_obj

    # =========================================================================
    # 5. Author Subtle Looping `Idle_Rifle` Breathing Clip on NLA Track
    # =========================================================================
    scene.render.fps = 30
    scene.frame_start = 1
    scene.frame_end = 90  # 3.0s smooth breathing loop

    arm_obj.animation_data_create()
    action = bpy.data.actions.new(name="Idle_Rifle")
    arm_obj.animation_data.action = action

    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")

    pb_root = arm_obj.pose.bones["ArmsRoot"]
    pb_root.rotation_mode = "XYZ"

    # Subtle 3-second rifle breathing cycle (gentle 1.8 mm vertical rise + 0.35 deg pitch settle)
    keyframes = [
        (1, (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)),
        (45, (0.0, 0.0012, -0.0018), (math.radians(-0.35), 0.0, 0.0)),
        (90, (0.0, 0.0, 0.0), (0.0, 0.0, 0.0)),
    ]
    for frame, loc, rot_xyz in keyframes:
        scene.frame_set(frame)
        pb_root.location = Vector(loc)
        pb_root.rotation_euler = Euler(rot_xyz, "XYZ")
        pb_root.keyframe_insert(data_path="location", frame=frame)
        pb_root.keyframe_insert(data_path="rotation_euler", frame=frame)

    # Smooth bezier interpolation for organic loop
    for fc in action.fcurves:
        for kp in fc.keyframe_points:
            kp.interpolation = "BEZIER"
            kp.handle_left_type = "AUTO_CLAMPED"
            kp.handle_right_type = "AUTO_CLAMPED"

    # Reset to rest pose frame 1 and push action onto NLA track for glTF export
    scene.frame_set(1)
    pb_root.location = Vector((0.0, 0.0, 0.0))
    pb_root.rotation_euler = Euler((0.0, 0.0, 0.0), "XYZ")
    bpy.ops.object.mode_set(mode="OBJECT")

    nla_track = arm_obj.animation_data.nla_tracks.new()
    nla_track.name = "Idle_Rifle"
    nla_track.strips.new("Idle_Rifle", 1, action)
    arm_obj.animation_data.action = None

    # =========================================================================
    # 6. Save .blend and Export .glb (Y-up, Skinned, NLA Animations Included)
    # =========================================================================
    arm_obj.scale = (1.0, 1.0, 1.0)
    mesh_obj.scale = (1.0, 1.0, 1.0)

    BLEND_DIR.mkdir(parents=True, exist_ok=True)
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(BLEND_OUT))

    bpy.ops.export_scene.gltf(
        filepath=str(GLB_OUT),
        export_format="GLB",
        export_yup=True,
        export_apply=False,  # Keep Armature skinning modifier live!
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
        f"Saved {BLEND_OUT} and exported {GLB_OUT} "
        f"(bones={len(bone_names)}, verts={len(mesh_data.vertices)}, polys={len(mesh_data.polygons)})"
    )


if __name__ == "__main__":
    build_fp_arms_rifle()
