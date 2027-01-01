#!/usr/bin/env python3
"""Reproducible headless Blender 4.x builder for Trigger's `Pistol` viewmodel blockout.

Inspired by an angular boxy polymer-frame service pistol (flat beveled slide, rear vertical
serrations, rear-left fire-selector switch, squared trigger guard, underbarrel rail, open
U-notch rear sight + front blade post, 17-degree ergonomic grip with extended magazine).
Zero brand logos or trademark markings.

Coordinate contract (Blender Z-up -> glTF/Godot Y-up via export_yup=True):
  +X = Right, +Y = Forward (Godot -Z), +Z = Up (Godot +Y), 1 unit = 1 meter.
"""

from __future__ import annotations

import argparse
import math
import sys
from pathlib import Path

import bmesh
import bpy
from mathutils import Euler, Matrix, Vector


def clear_scene() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)


def make_collection(name: str, parent: bpy.types.Collection | None = None) -> bpy.types.Collection:
    col = bpy.data.collections.new(name)
    if parent is None:
        bpy.context.scene.collection.children.link(col)
    else:
        parent.children.link(col)
    return col


def make_clay_material(name: str, rgba: tuple[float, float, float, float], roughness: float = 0.52) -> bpy.types.Material:
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    mat.use_backface_culling = True
    bsdf = next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf.inputs["Base Color"].default_value = rgba
    bsdf.inputs["Metallic"].default_value = 0.08
    bsdf.inputs["Roughness"].default_value = roughness
    return mat


def add_box(
    bm: bmesh.types.BMesh,
    size: tuple[float, float, float],
    center: tuple[float, float, float],
    rot_euler: tuple[float, float, float] = (0.0, 0.0, 0.0),
    bevel: float = 0.0,
    bevel_segments: int = 1,
) -> None:
    sub = bmesh.new()
    bmesh.ops.create_cube(sub, size=1.0)
    scale_m = Matrix.Diagonal((size[0], size[1], size[2], 1.0))
    bmesh.ops.transform(sub, matrix=scale_m, verts=sub.verts)
    if bevel > 0.0:
        bmesh.ops.bevel(
            sub,
            geom=list(sub.edges),
            offset=bevel,
            offset_type="OFFSET",
            segments=bevel_segments,
            profile=0.5,
            affect="EDGES",
            clamp_overlap=True,
        )
    rot_m = Euler(rot_euler, "XYZ").to_matrix().to_4x4()
    trans_m = Matrix.Translation(Vector(center))
    bmesh.ops.transform(sub, matrix=trans_m @ rot_m, verts=sub.verts)

    # Copy into target bmesh cleanly
    vert_map = {}
    for v in sub.verts:
        vert_map[v] = bm.verts.new(v.co)
    for f in sub.faces:
        try:
            bm.faces.new([vert_map[v] for v in f.verts])
        except ValueError:
            pass
    sub.free()


def add_cylinder(
    bm: bmesh.types.BMesh,
    radius: float,
    depth: float,
    center: tuple[float, float, float],
    rot_euler: tuple[float, float, float] = (0.0, 0.0, 0.0),
    segments: int = 16,
    radius2: float | None = None,
) -> None:
    sub = bmesh.new()
    r2 = radius if radius2 is None else radius2
    bmesh.ops.create_cone(
        sub,
        cap_ends=True,
        cap_tris=False,
        segments=segments,
        radius1=radius,
        radius2=r2,
        depth=depth,
    )
    rot_m = Euler(rot_euler, "XYZ").to_matrix().to_4x4()
    trans_m = Matrix.Translation(Vector(center))
    bmesh.ops.transform(sub, matrix=trans_m @ rot_m, verts=sub.verts)

    vert_map = {v: bm.verts.new(v.co) for v in sub.verts}
    for f in sub.faces:
        try:
            bm.faces.new([vert_map[v] for v in f.verts])
        except ValueError:
            pass
    sub.free()


def finalize_mesh(
    name: str,
    bm: bmesh.types.BMesh,
    mat: bpy.types.Material,
    col: bpy.types.Collection,
) -> bpy.types.Object:
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=0.0001)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bmesh.ops.triangulate(bm, faces=[f for f in bm.faces if len(f.verts) > 4])

    mesh = bpy.data.meshes.new(name)
    bm.to_mesh(mesh)
    bm.free()

    # Clean box-projected UVs so every polygon has valid non-zero UV coordinates
    uv_layer = mesh.uv_layers.new(name="UVMap")
    for poly in mesh.polygons:
        n = poly.normal
        ax = (abs(n.x), abs(n.y), abs(n.z))
        for loop_idx in poly.loop_indices:
            v = mesh.vertices[mesh.loops[loop_idx].vertex_index].co
            if ax[0] >= ax[1] and ax[0] >= ax[2]:
                u, w = v.y * 4.0, v.z * 4.0
            elif ax[1] >= ax[0] and ax[1] >= ax[2]:
                u, w = v.x * 4.0, v.z * 4.0
            else:
                u, w = v.x * 4.0, v.y * 4.0
            uv_layer.data[loop_idx].uv = (u + 0.5, w + 0.5)

    mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    col.objects.link(obj)
    obj.scale = (1.0, 1.0, 1.0)
    return obj


def build_pistol_slide(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    """Upper boxy slide, chamfered top edges, rear serrations, selector switch, barrel, and iron sights."""
    bm = bmesh.new()

    # Main boxy slide body (rear y=0.014 .. front y=0.224 -> 0.210m long, 0.027m wide, 0.028m tall)
    add_box(bm, (0.0270, 0.210, 0.0275), (0.0, 0.119, 0.0125), bevel=0.0022, bevel_segments=2)

    # Subtle recessed chamber / ejection port block on top-right (gives silhouette & shadow read)
    add_box(bm, (0.0170, 0.044, 0.0040), (0.0025, 0.125, 0.0252), bevel=0.0006)

    # Rear vertical slide serrations (6 crisp tactile ribs per side near rear of slide)
    for idx in range(6):
        y_pos = 0.024 + idx * 0.0054
        for side in (-1.0, 1.0):
            add_box(
                bm,
                (0.0018, 0.0026, 0.0205),
                (side * 0.0138, y_pos, 0.0120),
                bevel=0.0003,
            )

    # Iconic rear-left fire-selector boss + angled tactical switch lever (signature silhouette detail)
    add_cylinder(
        bm,
        radius=0.0056,
        depth=0.0038,
        center=(-0.0146, 0.032, 0.0135),
        rot_euler=(0.0, math.pi * 0.5, 0.0),
        segments=14,
    )
    add_box(
        bm,
        (0.0044, 0.0115, 0.0036),
        (-0.0162, 0.0285, 0.0105),
        rot_euler=(math.radians(-30.0), 0.0, 0.0),
        bevel=0.0005,
    )

    # Rear slide backplate cap
    add_box(bm, (0.0220, 0.0040, 0.0220), (0.0, 0.0130, 0.0115), bevel=0.0008)

    # Barrel outer ring & recoil spring guide rod protruding subtly at muzzle face
    add_cylinder(
        bm,
        radius=0.0068,
        depth=0.014,
        center=(0.0, 0.223, 0.0130),
        rot_euler=(math.pi * 0.5, 0.0, 0.0),
        segments=18,
    )
    add_cylinder(
        bm,
        radius=0.0042,
        depth=0.010,
        center=(0.0, 0.222, 0.0005),
        rot_euler=(math.pi * 0.5, 0.0, 0.0),
        segments=12,
    )

    # Open U-notch rear iron sight (low base + left/right posts cleanly framing center notch)
    add_box(bm, (0.0190, 0.0110, 0.0028), (0.0, 0.024, 0.0270), bevel=0.0004)
    add_box(bm, (0.0056, 0.0105, 0.0068), (-0.0067, 0.024, 0.0308), bevel=0.0005)
    add_box(bm, (0.0056, 0.0105, 0.0068), (0.0067, 0.024, 0.0308), bevel=0.0005)

    # Front sight blade dead-center on X=0 (aligns cleanly inside rear U-notch at IronSightAim)
    add_box(bm, (0.0032, 0.0120, 0.0074), (0.0, 0.211, 0.0306), bevel=0.0004)

    return finalize_mesh("Pistol_Slide", bm, mat, col)


def build_pistol_frame(col: bpy.types.Collection, mat: bpy.types.Material) -> bpy.types.Object:
    """Polymer lower receiver, accessory rail, squared trigger guard, trigger, angled grip & extended mag."""
    bm = bmesh.new()

    # Main polymer dust-cover & upper frame rail
    add_box(bm, (0.0258, 0.194, 0.0190), (0.0, 0.123, -0.0080), bevel=0.0018, bevel_segments=2)

    # Underbarrel Picatinny rail blocks (2 transverse lugs for classic polymer tactical profile)
    add_box(bm, (0.0215, 0.056, 0.0058), (0.0, 0.191, -0.0185), bevel=0.0008)
    add_box(bm, (0.0225, 0.012, 0.0042), (0.0, 0.180, -0.0212), bevel=0.0005)
    add_box(bm, (0.0225, 0.012, 0.0042), (0.0, 0.202, -0.0212), bevel=0.0005)

    # Subtle beaver-tail tang above grip backstrap
    add_box(
        bm,
        (0.0230, 0.026, 0.0135),
        (0.0, 0.024, -0.0125),
        rot_euler=(math.radians(16.0), 0.0, 0.0),
        bevel=0.0016,
    )

    # Squared trigger guard (front vertical strut + bottom horizontal bar, offset slightly to avoid coplanar corner overlap)
    add_box(bm, (0.0128, 0.0066, 0.0330), (0.0, 0.1385, -0.0295), bevel=0.0009)
    add_box(bm, (0.0135, 0.0560, 0.0068), (0.0, 0.1140, -0.0470), bevel=0.0009)

    # Trigger shoe + center safety tab inside guard
    add_box(
        bm,
        (0.0052, 0.0060, 0.0215),
        (0.0, 0.113, -0.0275),
        rot_euler=(math.radians(-22.0), 0.0, 0.0),
        bevel=0.0006,
    )

    # Slide takedown tabs & magazine release button
    add_box(bm, (0.0286, 0.0095, 0.0055), (0.0, 0.149, -0.0065), bevel=0.0005)
    add_box(bm, (0.0038, 0.0090, 0.0095), (-0.0140, 0.083, -0.0340), bevel=0.0006)
    add_box(bm, (0.0032, 0.0190, 0.0050), (-0.0144, 0.080, -0.0015), bevel=0.0005)

    # 17-degree angled polymer grip (main body + subtle palm swell + 3 front finger swells)
    grip_tilt = math.radians(-17.0)
    add_box(
        bm,
        (0.0282, 0.0500, 0.1080),
        (0.0, 0.0535, -0.0680),
        rot_euler=(grip_tilt, 0.0, 0.0),
        bevel=0.0034,
        bevel_segments=2,
    )
    for idx in range(3):
        dz = -0.046 - idx * 0.021
        dy = 0.084 - idx * 0.0065
        add_box(
            bm,
            (0.0260, 0.0095, 0.0120),
            (0.0, dy, dz),
            rot_euler=(grip_tilt, 0.0, 0.0),
            bevel=0.0022,
        )

    # Extended tactical magazine sleeve + angled baseplate (classic high-cap look from concept)
    add_box(
        bm,
        (0.0235, 0.0410, 0.0320),
        (0.0, 0.0340, -0.1290),
        rot_euler=(grip_tilt, 0.0, 0.0),
        bevel=0.0018,
    )
    add_box(
        bm,
        (0.0295, 0.0495, 0.0155),
        (0.0, 0.0295, -0.1450),
        rot_euler=(grip_tilt, 0.0, 0.0),
        bevel=0.0022,
    )

    return finalize_mesh("Pistol_Frame", bm, mat, col)


def add_anchor(name: str, loc: tuple[float, float, float], col: bpy.types.Collection) -> None:
    empty = bpy.data.objects.new(name, None)
    empty.empty_display_type = "PLAIN_AXES"
    empty.empty_display_size = 0.015
    empty.location = Vector(loc)
    col.objects.link(empty)


def build_pistol(out_glb: Path, out_blend: Path | None) -> None:
    clear_scene()
    root_col = make_collection("COL_Asset")
    geo_col = make_collection("COL_Geo", root_col)
    rig_col = make_collection("COL_Rig", root_col)

    slide_mat = make_clay_material("Mat_Pistol_Slide", (0.48, 0.50, 0.54, 1.0), roughness=0.44)
    frame_mat = make_clay_material("Mat_Pistol_Frame", (0.34, 0.36, 0.39, 1.0), roughness=0.62)

    build_pistol_slide(geo_col, slide_mat)
    build_pistol_frame(geo_col, frame_mat)

    # All 7 Trigger Weapon Asset Contract anchors (Blender space: +Y forward, +Z up)
    anchors = {
        "Muzzle": (0.0, 0.232, 0.013),
        "EjectPort": (0.015, 0.125, 0.018),
        "IronSightAim": (0.0, 0.024, 0.0322),
        "OpticMount": (0.0, 0.060, 0.027),
        "LeftHandGrip": (-0.018, 0.064, -0.066),
        "RightHandGrip": (0.0, 0.052, -0.068),
        "MagWell": (0.0, 0.030, -0.145),
    }
    for name, loc in anchors.items():
        add_anchor(name, loc, rig_col)

    if out_blend is not None:
        out_blend.parent.mkdir(parents=True, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_blend))

    out_glb.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.export_scene.gltf(
        filepath=str(out_glb),
        export_format="GLB",
        export_yup=True,
        export_apply=True,
        export_normals=True,
        export_texcoords=True,
        export_materials="EXPORT",
        export_extras=False,
    )
    print(f"[build_pistol] Exported {out_glb}")


def main() -> int:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-glb", type=Path, required=True)
    parser.add_argument("--out-blend", type=Path, default=None)
    args = parser.parse_args(argv)
    build_pistol(args.out_glb, args.out_blend)
    return 0


if __name__ == "__main__":
    sys.exit(main())
