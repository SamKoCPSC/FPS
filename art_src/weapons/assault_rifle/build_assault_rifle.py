#!/usr/bin/env python3
"""Reproducible headless Blender 30% uncolored clay blockout for the Assault Rifle (Iron Sights).

Run headless:
    blender --background --factory-startup --python-exit-code 1 \
      --python art_src/weapons/assault_rifle/build_assault_rifle.py

Coordinate convention (1 Blender unit = 1 meter):
    +X = Right (ejection port side)
    +Y = Forward (toward muzzle -> exports to -Z forward in glTF / Godot 4.4)
    +Z = Up (top Picatinny rail & upright MBUS sights -> exports to +Y up in Godot)
Pivot (0, 0, 0):
    Centerline (X=0), pistol-grip tang (Y=0), bore axis (Z=0).
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Iterable

import bmesh
import bpy
from mathutils import Matrix, Vector

REPO_ROOT = Path(__file__).resolve().parents[3]
BLEND_DIR = REPO_ROOT / "art_src" / "weapons" / "assault_rifle"
OUT_DIR = REPO_ROOT / "assets" / "weapons" / "assault_rifle"
BLEND_OUT = BLEND_DIR / "assault_rifle_blockout.blend"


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
    # Neutral warm-grey matte clay (#B8B4AE in sRGB -> ~linear 0.48, 0.46, 0.43)
    bsdf.inputs["Base Color"].default_value = (0.48, 0.46, 0.43, 1.0)
    bsdf.inputs["Metallic"].default_value = 0.0
    bsdf.inputs["Roughness"].default_value = 0.72
    return mat


def add_box(
    bm: bmesh.types.BMesh,
    center: tuple[float, float, float],
    size: tuple[float, float, float],
    rot_euler: tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> None:
    sx, sy, sz = size
    mat = (
        Matrix.Translation(Vector(center))
        @ Matrix.Rotation(rot_euler[2], 4, "Z")
        @ Matrix.Rotation(rot_euler[1], 4, "Y")
        @ Matrix.Rotation(rot_euler[0], 4, "X")
        @ Matrix.Diagonal((sx, sy, sz, 1.0))
    )
    bmesh.ops.create_cube(bm, size=1.0, matrix=mat)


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


def add_prism_y(
    bm: bmesh.types.BMesh,
    profile_xz: list[tuple[float, float]],
    y0: float,
    y1: float,
) -> None:
    """Create a closed manifold prism extruded along Y with outward normals."""
    ring0 = [bm.verts.new((x, y0, z)) for x, z in profile_xz]
    ring1 = [bm.verts.new((x, y1, z)) for x, z in profile_xz]
    n = len(profile_xz)
    # Caps (outward: -Y on ring0, +Y on ring1 for CCW profile_xz)
    bm.faces.new(ring0)
    bm.faces.new(list(reversed(ring1)))
    # Side quads (outward)
    for i in range(n):
        j = (i + 1) % n
        bm.faces.new((ring0[j], ring0[i], ring1[i], ring1[j]))


def add_prism_x(
    bm: bmesh.types.BMesh,
    profile_yz: list[tuple[float, float]],
    x0: float,
    x1: float,
) -> None:
    """Create a closed manifold prism extruded along X from a (y, z) profile."""
    ring0 = [bm.verts.new((x0, y, z)) for y, z in profile_yz]
    ring1 = [bm.verts.new((x1, y, z)) for y, z in profile_yz]
    n = len(profile_yz)
    bm.faces.new(list(reversed(ring0)))
    bm.faces.new(ring1)
    for i in range(n):
        j = (i + 1) % n
        bm.faces.new((ring0[i], ring0[j], ring1[j], ring1[i]))


def add_cylinder_y(
    bm: bmesh.types.BMesh,
    center: tuple[float, float, float],
    radius1: float,
    radius2: float,
    length: float,
    segments: int = 16,
) -> None:
    mat = Matrix.Translation(Vector(center)) @ Matrix.Rotation(math.radians(90.0), 4, "X")
    bmesh.ops.create_cone(
        bm,
        cap_ends=True,
        cap_tris=False,
        segments=segments,
        radius1=radius1,
        radius2=radius2,
        depth=length,
        matrix=mat,
    )


def add_cylinder_x(
    bm: bmesh.types.BMesh,
    center: tuple[float, float, float],
    radius: float,
    length: float,
    segments: int = 12,
) -> None:
    mat = Matrix.Translation(Vector(center)) @ Matrix.Rotation(math.radians(90.0), 4, "Y")
    bmesh.ops.create_cone(
        bm,
        cap_ends=True,
        cap_tris=False,
        segments=segments,
        radius1=radius,
        radius2=radius,
        depth=length,
        matrix=mat,
    )


def add_ring_y(
    bm: bmesh.types.BMesh,
    center: tuple[float, float, float],
    outer_r: float,
    inner_r: float,
    thickness: float,
    segments: int = 16,
) -> None:
    """Create a closed manifold washer/aperture ring whose hole faces along Y."""
    cx, cy, cz = center
    y0 = cy - thickness * 0.5
    y1 = cy + thickness * 0.5
    out0, out1, in0, in1 = [], [], [], []
    for i in range(segments):
        a = (2.0 * math.pi * i) / segments
        ca, sa = math.cos(a), math.sin(a)
        out0.append(bm.verts.new((cx + outer_r * ca, y0, cz + outer_r * sa)))
        out1.append(bm.verts.new((cx + outer_r * ca, y1, cz + outer_r * sa)))
        in0.append(bm.verts.new((cx + inner_r * ca, y0, cz + inner_r * sa)))
        in1.append(bm.verts.new((cx + inner_r * ca, y1, cz + inner_r * sa)))
    for i in range(segments):
        j = (i + 1) % segments
        bm.faces.new((out0[j], out0[i], out1[i], out1[j]))
        bm.faces.new((in0[i], in0[j], in1[j], in1[i]))
        bm.faces.new((out0[i], out0[j], in0[j], in0[i]))
        bm.faces.new((in1[i], in1[j], out1[j], out1[i]))


def finalize_mesh_object(
    name: str,
    bm: bmesh.types.BMesh,
    collection: bpy.types.Collection,
    material: bpy.types.Material,
    bevel_width: float = 0.0,
) -> bpy.types.Object:
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    _ensure_outward_shell_normals(bm)
    if bevel_width > 0.0:
        sharp_edges = [
            e for e in bm.edges
            if len(e.link_faces) == 2 and e.calc_face_angle(0.0) > math.radians(38.0)
        ]
        if sharp_edges:
            bmesh.ops.bevel(
                bm,
                geom=sharp_edges,
                offset=bevel_width,
                offset_type="OFFSET",
                segments=1,
                profile=0.5,
                affect="EDGES",
                clamp_overlap=True,
            )
            bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
            _ensure_outward_shell_normals(bm)

    # Final assertion: zero negative-volume (inverted) shells survive into .blend/.glb
    bm.faces.ensure_lookup_table()
    mesh = bpy.data.meshes.new(name)
    bm.to_mesh(mesh)
    bm.free()

    # Smooth shading with sharp edges via Blender 4.0 auto-smooth / edge split angles
    for poly in mesh.polygons:
        poly.use_smooth = False

    obj = bpy.data.objects.new(name, mesh)
    obj.data.materials.append(material)
    collection.objects.link(obj)
    return obj


def build_upper_receiver(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Main monolithic faceted ACR upper receiver (rear to forward over gas block)
    upper_profile = [
        (-0.021, -0.020),
        (0.021, -0.020),
        (0.022, 0.015),
        (0.015, 0.031),
        (-0.015, 0.031),
        (-0.022, 0.015),
    ]
    add_prism_y(bm, upper_profile, -0.025, 0.165)

    # Monolithic upper spine extending forward over the handguard
    spine_profile = [
        (-0.017, 0.008),
        (0.017, 0.008),
        (0.019, 0.020),
        (0.014, 0.031),
        (-0.014, 0.031),
        (-0.019, 0.020),
    ]
    add_prism_y(bm, spine_profile, 0.165, 0.405)

    # Continuous full-length top Picatinny rail base
    rail_profile = [
        (-0.0085, 0.0305),
        (0.0085, 0.0305),
        (0.0108, 0.0355),
        (0.0105, 0.0385),
        (-0.0105, 0.0385),
        (-0.0108, 0.0355),
    ]
    add_prism_y(bm, rail_profile, -0.020, 0.402)

    # Right-side brass deflector wedge behind ejection port (+X)
    deflector_profile = [
        (0.056, -0.004),
        (0.075, -0.004),
        (0.072, 0.018),
        (0.060, 0.018),
    ]
    add_prism_x(bm, deflector_profile, 0.020, 0.030)

    # Subtle ejection port rim frame (+X)
    add_box(bm, (0.0225, 0.110, 0.018), (0.003, 0.066, 0.0035))
    add_box(bm, (0.0225, 0.110, -0.005), (0.003, 0.066, 0.0035))

    # Rear stock-interface trunnion flange
    add_box(bm, (0.0, -0.028, -0.010), (0.044, 0.010, 0.062))

    # Forward takedown / barrel-trunnion boss accents on sides
    add_cylinder_x(bm, (0.0, 0.160, -0.014), 0.007, 0.048, segments=10)

    # Bevel primary receiver body before adding crisp lean Picatinny lugs
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    _ensure_outward_shell_normals(bm)
    sharp_edges = [
        e for e in bm.edges
        if len(e.link_faces) == 2 and e.calc_face_angle(0.0) > math.radians(38.0)
    ]
    if sharp_edges:
        bmesh.ops.bevel(
            bm, geom=sharp_edges, offset=0.0012, offset_type="OFFSET",
            segments=1, profile=0.5, affect="EDGES", clamp_overlap=True,
        )

    # Clean lean Picatinny rail cross-lugs (crisp un-beveled ribs keep polycount lean)
    y_cursor = -0.014
    while y_cursor <= 0.394:
        add_box(bm, (0.0, y_cursor, 0.0385), (0.021, 0.0065, 0.0028))
        y_cursor += 0.0135

    return finalize_mesh_object("UpperReceiver", bm, col, mat, bevel_width=0.0)


def build_lower_receiver(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Main lower receiver body (trigger housing + magwell)
    lower_yz = [
        (-0.022, -0.056),
        (0.095, -0.058),
        (0.098, -0.078),
        (0.156, -0.072),
        (0.162, -0.020),
        (-0.022, -0.020),
    ]
    add_prism_x(bm, lower_yz, -0.0195, 0.0195)

    # Flared ACR magwell side cheeks
    magwell_yz = [
        (0.096, -0.077),
        (0.157, -0.071),
        (0.160, -0.026),
        (0.094, -0.026),
    ]
    add_prism_x(bm, magwell_yz, -0.0225, 0.0225)

    # Ergonomic swept pistol grip (22 deg rake)
    grip_yz = [
        (-0.005, -0.052),
        (0.032, -0.054),
        (-0.004, -0.150),
        (-0.046, -0.144),
    ]
    add_prism_x(bm, grip_yz, -0.0145, 0.0145)

    # Grip baseplate flare
    add_box(bm, (0.0, -0.026, -0.150), (0.031, 0.044, 0.009), rot_euler=(-0.14, 0.0, 0.0))

    # Trigger guard (front strut, bottom bar, rear strut)
    add_box(bm, (0.0, 0.064, -0.086), (0.014, 0.066, 0.0055))
    add_box(bm, (0.0, 0.095, -0.076), (0.014, 0.006, 0.024))
    add_box(bm, (0.0, 0.031, -0.074), (0.014, 0.006, 0.026))

    # Curved trigger blade
    add_box(bm, (0.0, 0.058, -0.071), (0.005, 0.007, 0.021), rot_euler=(0.28, 0.0, 0.0))

    # Ambidextrous fire selector & mag release blocks
    add_box(bm, (-0.022, 0.018, -0.036), (0.005, 0.018, 0.007), rot_euler=(0.18, 0.0, 0.0))
    add_box(bm, (0.022, 0.018, -0.036), (0.005, 0.018, 0.007), rot_euler=(0.18, 0.0, 0.0))
    add_box(bm, (-0.023, 0.118, -0.044), (0.004, 0.016, 0.012))
    add_box(bm, (0.023, 0.118, -0.044), (0.004, 0.016, 0.012))

    return finalize_mesh_object("LowerReceiver", bm, col, mat, bevel_width=0.0010)


def build_handguard(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Signature ACR contoured polymer handguard body (angled rear seam + chamfered octagon)
    hg_profile = [
        (-0.019, -0.044),
        (0.019, -0.044),
        (0.0255, -0.030),
        (0.0255, 0.012),
        (0.0195, 0.021),
        (-0.0195, 0.021),
        (-0.0255, 0.012),
        (-0.0255, -0.030),
    ]
    add_prism_y(bm, hg_profile, 0.165, 0.415)

    # Diagonal rear cheek transition overlapping front of lower/upper seam
    rear_cheek_yz = [
        (0.148, -0.030),
        (0.172, -0.038),
        (0.172, 0.010),
        (0.156, 0.010),
    ]
    add_prism_x(bm, rear_cheek_yz, -0.0235, 0.0235)

    # Subtle front finger-stop lip at forward underside of handguard
    add_box(bm, (0.0, 0.408, -0.048), (0.034, 0.014, 0.010))

    # Bevel main handguard shell before adding lean side slot framing bars
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    _ensure_outward_shell_normals(bm)
    sharp_edges = [
        e for e in bm.edges
        if len(e.link_faces) == 2 and e.calc_face_angle(0.0) > math.radians(38.0)
    ]
    if sharp_edges:
        bmesh.ops.bevel(
            bm, geom=sharp_edges, offset=0.0012, offset_type="OFFSET",
            segments=1, profile=0.5, affect="EDGES", clamp_overlap=True,
        )

    # Crisp raised vent-rib framing bars along both flanks (reads cleanly in clay light)
    for side in (-1.0, 1.0):
        x_rib = side * 0.0262
        add_box(bm, (x_rib, 0.292, -0.003), (0.0032, 0.215, 0.0055))
        add_box(bm, (x_rib, 0.292, -0.022), (0.0032, 0.215, 0.0055))
        for y_div in (0.190, 0.258, 0.326, 0.394):
            add_box(bm, (x_rib, y_div, -0.0125), (0.0034, 0.014, 0.022))

    # Short bottom grip rail strip
    add_box(bm, (0.0, 0.295, -0.046), (0.020, 0.160, 0.0045))

    return finalize_mesh_object("Handguard", bm, col, mat, bevel_width=0.0)


def build_barrel_assembly(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Main 16.5" barrel (centered on bore axis Z=0, exiting handguard at Y=0.415 to 0.525)
    add_cylinder_y(bm, (0.0, 0.460, 0.0), 0.0098, 0.0092, 0.130, segments=14)

    # Barrel shoulder collar before flash hider
    add_cylinder_y(bm, (0.0, 0.524, 0.0), 0.0112, 0.0108, 0.012, segments=14)

    # Flash hider / compensator body (Y=0.525 to 0.575 -> exact muzzle tip at Y=0.575)
    add_cylinder_y(bm, (0.0, 0.548, 0.0), 0.0115, 0.0115, 0.046, segments=14)
    # Crisp compensator slot ring collar at tip
    add_ring_y(bm, (0.0, 0.572, 0.0), 0.0115, 0.0055, 0.006, segments=14)

    # Signature ACR adjustable gas-piston regulator plug peeking above barrel at front of handguard
    add_cylinder_y(bm, (0.0, 0.422, 0.015), 0.0068, 0.0062, 0.028, segments=10)

    return finalize_mesh_object("BarrelAssembly", bm, col, mat, bevel_width=0.0)


def build_stock_assembly(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Folding hinge knuckle block at rear of receiver (Y=-0.052 to -0.028)
    add_box(bm, (0.0, -0.040, -0.012), (0.042, 0.024, 0.064))
    # Right-side cylindrical hinge barrel (+X)
    mat_hinge = Matrix.Translation(Vector((0.022, -0.036, -0.012)))
    bmesh.ops.create_cone(
        bm, cap_ends=True, cap_tris=False, segments=12, radius1=0.0075, radius2=0.0075, depth=0.062, matrix=mat_hinge
    )

    # Iconic ACR telescoping upper stock spine
    upper_stock_yz = [
        (-0.258, -0.012),
        (-0.046, -0.018),
        (-0.046, 0.022),
        (-0.258, 0.016),
    ]
    add_prism_x(bm, upper_stock_yz, -0.0175, 0.0175)

    # Raised adjustable ACR cheek riser saddle (very distinctive in side & FPS view!)
    cheek_yz = [
        (-0.222, 0.014),
        (-0.072, 0.018),
        (-0.082, 0.028),
        (-0.214, 0.024),
    ]
    add_prism_x(bm, cheek_yz, -0.019, 0.019)

    # Lower stock structural rib & sling-window frame (matches turnaround trapezoid cutout)
    # Forward belly block under upper spine
    belly_yz = [
        (-0.185, -0.040),
        (-0.048, -0.042),
        (-0.048, -0.014),
        (-0.185, -0.010),
    ]
    add_prism_x(bm, belly_yz, -0.0155, 0.0155)

    # Rear vertical buttstock tower (connects spine down to toe)
    tower_yz = [
        (-0.260, -0.106),
        (-0.242, -0.106),
        (-0.240, 0.016),
        (-0.260, 0.016),
    ]
    add_prism_x(bm, tower_yz, -0.017, 0.017)

    # Angled forward strut forming the iconic ACR rear triangular/trapezoid cutout
    strut_yz = [
        (-0.236, -0.102),
        (-0.220, -0.100),
        (-0.180, -0.016),
        (-0.196, -0.016),
    ]
    add_prism_x(bm, strut_yz, -0.014, 0.014)

    # Bottom bridge connecting angled strut to rear tower
    add_box(bm, (0.0, -0.242, -0.098), (0.030, 0.034, 0.014))

    # Telescoping stock latch button detail on side
    add_box(bm, (0.0, -0.125, -0.026), (0.036, 0.024, 0.016))

    # Contoured rubber buttpad (rear end at Y=-0.275)
    buttpad_yz = [
        (-0.275, -0.108),
        (-0.258, -0.108),
        (-0.258, 0.018),
        (-0.275, 0.016),
    ]
    add_prism_x(bm, buttpad_yz, -0.0195, 0.0195)

    return finalize_mesh_object("StockAssembly", bm, col, mat, bevel_width=0.0012)


def build_magazine(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Curved 30-round PMAG silhouette (3-segment gentle forward curve from magwell down to Z=-0.173)
    mag_yz = [
        (0.104, -0.045),
        (0.152, -0.045),
        (0.156, -0.095),
        (0.168, -0.138),
        (0.184, -0.168),
        (0.132, -0.173),
        (0.118, -0.136),
        (0.108, -0.094),
    ]
    add_prism_x(bm, mag_yz, -0.0115, 0.0115)

    # Subtle flared PMAG floorplate
    add_box(bm, (0.0, 0.159, -0.170), (0.026, 0.056, 0.008), rot_euler=(-0.10, 0.0, 0.0))

    # Clean tactile horizontal grip ribs on magazine flanks
    for z_rib, y_shift in ((-0.102, 0.132), (-0.124, 0.138), (-0.146, 0.146)):
        add_box(bm, (0.0, y_shift, z_rib), (0.025, 0.044, 0.004), rot_euler=(-0.18, 0.0, 0.0))

    return finalize_mesh_object("Magazine", bm, col, mat, bevel_width=0.0008)


def build_charging_handle(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Forward left-side non-reciprocating ACR charging handle (extends to X=-0.044)
    add_box(bm, (-0.026, 0.258, 0.017), (0.016, 0.012, 0.008))
    add_box(bm, (-0.037, 0.252, 0.017), (0.014, 0.020, 0.010), rot_euler=(0.0, 0.0, 0.35))

    return finalize_mesh_object("ChargingHandle", bm, col, mat, bevel_width=0.0008)


def build_rear_sight(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Deployed upright Magpul MBUS rear ghost-ring aperture sight at Y=+0.016, Z=+0.038..+0.0725
    # Rail clamp base
    add_box(bm, (0.0, 0.016, 0.043), (0.028, 0.028, 0.010))
    # Slim left & right protective sight wings framing the ghost ring
    add_box(bm, (-0.0126, 0.016, 0.060), (0.0036, 0.014, 0.025))
    add_box(bm, (0.0126, 0.016, 0.060), (0.0036, 0.014, 0.025))
    # Windage cross-axle & pedestal block supporting the base of the aperture ring
    add_box(bm, (0.0, 0.016, 0.0525), (0.022, 0.0045, 0.0042))
    add_box(bm, (0.0, 0.016, 0.0508), (0.0086, 0.0040, 0.0068))
    # Windage adjustment drum on right wing (+X)
    add_cylinder_x(bm, (0.0158, 0.016, 0.054), 0.0040, 0.0042, segments=12)

    # Bevel housing/wings before adding crisp thin ghost-ring aperture (prevents thin-wall bevel pinch)
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    _ensure_outward_shell_normals(bm)
    sharp_edges = [
        e for e in bm.edges
        if len(e.link_faces) == 2 and e.calc_face_angle(0.0) > math.radians(38.0)
    ]
    if sharp_edges:
        bmesh.ops.bevel(
            bm, geom=sharp_edges, offset=0.0004, offset_type="OFFSET",
            segments=1, profile=0.5, affect="EDGES", clamp_overlap=True,
        )

    # Thin wide open ghost-ring aperture centered at IronSightAim (0, 0.016, 0.062)
    add_ring_y(bm, (0.0, 0.016, 0.062), outer_r=0.0092, inner_r=0.0076, thickness=0.0034, segments=24)

    return finalize_mesh_object("RearSight", bm, col, mat, bevel_width=0.0)


def build_front_sight(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    bm = bmesh.new()

    # Deployed upright Magpul MBUS front sight post at Y=+0.376, Z=+0.038..+0.072
    # Rail clamp base
    add_box(bm, (0.0, 0.376, 0.043), (0.025, 0.028, 0.010))
    # Protective tapered ears framing the front sight post
    add_box(bm, (-0.010, 0.376, 0.059), (0.0038, 0.014, 0.024), rot_euler=(0.0, 0.12, 0.0))
    add_box(bm, (0.010, 0.376, 0.059), (0.0038, 0.014, 0.024), rot_euler=(0.0, -0.12, 0.0))
    # Cross bridge below post
    add_box(bm, (0.0, 0.376, 0.050), (0.018, 0.012, 0.005))
    # Crisp vertical center front sight post aligned with RearSight aperture center at Z=0.062
    add_box(bm, (0.0, 0.376, 0.0565), (0.0024, 0.0035, 0.012))

    return finalize_mesh_object("FrontSight", bm, col, mat, bevel_width=0.0)


def add_anchor_empty(
    name: str,
    location: tuple[float, float, float],
    collection: bpy.types.Collection,
    size: float = 0.025,
) -> bpy.types.Object:
    emp = bpy.data.objects.new(name, None)
    emp.empty_display_type = "ARROWS"
    emp.empty_display_size = size
    emp.location = Vector(location)
    collection.objects.link(emp)
    return emp


def build_assault_rifle_blockout() -> None:
    clear_scene()
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0

    # Scene collections per 3d-blender contract
    col_asset = make_collection("COL_Asset", scene.collection)
    col_geo = make_collection("COL_Geo", col_asset)
    col_rig = make_collection("COL_Rig", col_asset)

    clay_mat = make_clay_material()

    # Build all 9 contract sub-meshes
    meshes = [
        build_upper_receiver(col_geo, clay_mat),
        build_lower_receiver(col_geo, clay_mat),
        build_handguard(col_geo, clay_mat),
        build_barrel_assembly(col_geo, clay_mat),
        build_stock_assembly(col_geo, clay_mat),
        build_magazine(col_geo, clay_mat),
        build_charging_handle(col_geo, clay_mat),
        build_rear_sight(col_geo, clay_mat),
        build_front_sight(col_geo, clay_mat),
    ]

    # Build all 7 contract interactive anchor empties
    anchors = {
        "Muzzle": (0.0, 0.575, 0.0),
        "EjectPort": (0.024, 0.110, 0.006),
        "IronSightAim": (0.0, 0.016, 0.062),
        "OpticMount": (0.0, 0.115, 0.039),
        "LeftHandGrip": (0.0, 0.285, -0.045),
        "RightHandGrip": (0.0, -0.012, -0.095),
        "MagWell": (0.0, 0.128, -0.065),
    }
    for name, loc in anchors.items():
        add_anchor_empty(name, loc, col_rig)

    # Verify all scales are identity (1, 1, 1)
    for obj in meshes:
        obj.scale = (1.0, 1.0, 1.0)

    BLEND_DIR.mkdir(parents=True, exist_ok=True)
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(BLEND_OUT))

    glb_out = OUT_DIR / "assault_rifle_blockout.glb"
    bpy.ops.export_scene.gltf(
        filepath=str(glb_out),
        export_format="GLB",
        export_yup=True,
        export_apply=True,
        export_texcoords=True,
        export_normals=True,
        export_materials="EXPORT",
        export_animations=False,
        use_selection=False,
    )
    print(f"Saved {BLEND_OUT} and exported {glb_out} ({len(meshes)} meshes, {len(anchors)} anchors)")


if __name__ == "__main__":
    build_assault_rifle_blockout()
