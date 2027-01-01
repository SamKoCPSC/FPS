#!/usr/bin/env python3
"""Reproducible headless Blender 4.x builder for Trigger's `Knife` tactical melee viewmodel.

Modeled after the approved tactical fixed-blade combat knife concept:
  - Faceted drop-point / tanto hybrid blade with sharp primary bevel & central fuller ridge
  - Notched spine thumb-ramp jimping near the bolster
  - Double protective crossguard with angled quillions
  - Ergonomic finger-grooved handle with subtle palm swell
  - Angular tactical pommel with beveled lanyard cutout

Coordinate contract (Blender Z-up -> glTF/Godot Y-up via export_yup=True):
  +X = Right, +Y = Forward (Godot -Z), +Z = Up (Godot +Y), 1 unit = 1 meter.
  Oriented directly at the natural first-person combat-ready diagonal grip angle.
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


def make_clay_material(name: str, rgba: tuple[float, float, float, float], roughness: float = 0.45) -> bpy.types.Material:
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    mat.use_backface_culling = True
    bsdf = next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf.inputs["Base Color"].default_value = rgba
    bsdf.inputs["Metallic"].default_value = 0.25
    bsdf.inputs["Roughness"].default_value = roughness
    return mat


def copy_bmesh_transformed(dst: bmesh.types.BMesh, src: bmesh.types.BMesh, mat: Matrix) -> None:
    bmesh.ops.transform(src, matrix=mat, verts=src.verts)
    vmap = {v: dst.verts.new(v.co) for v in src.verts}
    for f in src.faces:
        try:
            dst.faces.new([vmap[v] for v in f.verts])
        except ValueError:
            pass
    src.free()


def add_box(
    bm: bmesh.types.BMesh,
    size: tuple[float, float, float],
    center: tuple[float, float, float],
    rot_euler: tuple[float, float, float] = (0.0, 0.0, 0.0),
    bevel: float = 0.0,
    bevel_segments: int = 1,
    world_xf: Matrix = Matrix.Identity(4),
) -> None:
    sub = bmesh.new()
    bmesh.ops.create_cube(sub, size=1.0)
    bmesh.ops.transform(sub, matrix=Matrix.Diagonal((size[0], size[1], size[2], 1.0)), verts=sub.verts)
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
    local_m = Matrix.Translation(Vector(center)) @ Euler(rot_euler, "XYZ").to_matrix().to_4x4()
    copy_bmesh_transformed(bm, sub, world_xf @ local_m)


def add_faceted_blade(bm: bmesh.types.BMesh, world_xf: Matrix) -> None:
    """Build a watertight, manifold faceted tanto/drop-point blade along +Y in knife-local space."""
    # Cross-section stations along local Y (from bolster y=0.008 to tip y=0.172)
    # Each station is a 6-vertex closed profile in XZ:
    # (spine_top_R, spine_top_L, bevel_shoulder_L, edge_bottom, bevel_shoulder_R) -> wait:
    # Let's use a symmetric 6-vert diamond-hex profile so normals & bevels read super sharp!
    # Order CCW when viewed from +Y:
    # 0: (+spine_w, +spine_z)
    # 1: (-spine_w, +spine_z)
    # 2: (-mid_w, mid_z)
    # 3: (-edge_w, edge_z)
    # 4: (+edge_w, edge_z)
    # 5: (+mid_w, mid_z)
    stations = [
        # (y,     spine_w, spine_z,  mid_w,   mid_z,   edge_w,  edge_z)
        (0.006, 0.0028, 0.0155, 0.0032, 0.0040, 0.0005, -0.0135),  # bolster base
        (0.024, 0.0028, 0.0160, 0.0032, 0.0045, 0.0004, -0.0145),  # choil transition
        (0.036, 0.0028, 0.0165, 0.0032, 0.0048, 0.0003, -0.0168),  # full blade belly
        (0.118, 0.0026, 0.0162, 0.0030, 0.0045, 0.0003, -0.0158),  # tanto angle start
        (0.146, 0.0018, 0.0118, 0.0022, 0.0040, 0.0003, -0.0082),  # drop-point taper
        (0.168, 0.0006, 0.0052, 0.0008, 0.0032, 0.0002,  0.0012),  # near tip
    ]

    sub = bmesh.new()
    rings = []
    for y, sw, sz, mw, mz, ew, ez in stations:
        pts = [
            Vector((sw, y, sz)),
            Vector((-sw, y, sz)),
            Vector((-mw, y, mz)),
            Vector((-ew, y, ez)),
            Vector((ew, y, ez)),
            Vector((mw, y, mz)),
        ]
        rings.append([sub.verts.new(p) for p in pts])

    # Cap base at bolster
    sub.faces.new(list(reversed(rings[0])))

    # Loft quad rings
    for r0, r1 in zip(rings, rings[1:]):
        n = len(r0)
        for i in range(n):
            j = (i + 1) % n
            sub.faces.new([r0[i], r0[j], r1[j], r1[i]])

    # Close sharp blade tip at a single point
    tip_v = sub.verts.new(Vector((0.0, 0.176, 0.0036)))
    last_ring = rings[-1]
    for i in range(len(last_ring)):
        j = (i + 1) % len(last_ring)
        sub.faces.new([last_ring[i], last_ring[j], tip_v])

    bmesh.ops.recalc_face_normals(sub, faces=sub.faces)
    copy_bmesh_transformed(bm, sub, world_xf)

    # Tactile fuller accent rails along both blade flanks (clean recessed groove silhouette)
    for side in (-1.0, 1.0):
        add_box(bm, (0.0011, 0.072, 0.0022), (side * 0.0033, 0.078, 0.0112), bevel=0.0003, world_xf=world_xf)
        add_box(bm, (0.0011, 0.072, 0.0022), (side * 0.0033, 0.078, 0.0056), bevel=0.0003, world_xf=world_xf)

    # Spine jimping notches near thumb ramp
    for i in range(4):
        add_box(
            bm,
            (0.0052, 0.0028, 0.0022),
            (0.0, 0.016 + i * 0.0052, 0.0172),
            bevel=0.0003,
            world_xf=world_xf,
        )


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


def add_anchor(name: str, loc: tuple[float, float, float], col: bpy.types.Collection) -> None:
    empty = bpy.data.objects.new(name, None)
    empty.empty_display_type = "PLAIN_AXES"
    empty.empty_display_size = 0.015
    empty.location = Vector(loc)
    col.objects.link(empty)


def build_knife(out_glb: Path, out_blend: Path | None) -> None:
    clear_scene()
    root_col = make_collection("COL_Asset")
    geo_col = make_collection("COL_Geo", root_col)
    rig_col = make_collection("COL_Rig", root_col)

    blade_mat = make_clay_material("Mat_Knife_Blade", (0.64, 0.67, 0.72, 1.0), roughness=0.32)
    grip_mat = make_clay_material("Mat_Knife_Grip", (0.32, 0.34, 0.37, 1.0), roughness=0.68)

    # Pose the knife in its natural first-person combat-ready diagonal stance (held in right hand,
    # blade angled forward, upward, and slightly inward toward screen center just like concept).
    knife_origin = Vector((0.020, 0.072, -0.022))
    knife_rot = Euler((math.radians(46.0), math.radians(-18.0), math.radians(24.0)), "XYZ")
    world_xf = Matrix.Translation(knife_origin) @ knife_rot.to_matrix().to_4x4()

    # 1. Blade & bolster mesh
    bm_blade = bmesh.new()
    add_faceted_blade(bm_blade, world_xf)
    finalize_mesh("Knife_Blade", bm_blade, blade_mat, geo_col)

    # 2. Crossguard, contoured polymer grip, and angular pommel
    bm_grip = bmesh.new()
    # Double crossguard with angled lower finger guard
    add_box(bm_grip, (0.0185, 0.0115, 0.0490), (0.0, 0.002, -0.0025), bevel=0.0018, bevel_segments=2, world_xf=world_xf)
    add_box(bm_grip, (0.0155, 0.0140, 0.0120), (0.0, 0.006, -0.0235), rot_euler=(math.radians(-18.0), 0.0, 0.0), bevel=0.0014, world_xf=world_xf)

    # Ergonomic handle core (y=-0.005 down to y=-0.105)
    add_box(bm_grip, (0.0210, 0.0980, 0.0285), (0.0, -0.052, 0.0010), bevel=0.0042, bevel_segments=2, world_xf=world_xf)

    # Sculpted finger-groove palm bolsters along handle underside & spine swells
    for idx, y_off in enumerate((-0.026, -0.054, -0.082)):
        add_box(
            bm_grip,
            (0.0228, 0.0180, 0.0140),
            (0.0, y_off, -0.0115 + idx * 0.0008),
            bevel=0.0028,
            world_xf=world_xf,
        )

    # Angular tactical pommel butt-cap
    add_box(
        bm_grip,
        (0.0195, 0.0220, 0.0320),
        (0.0, -0.106, -0.0030),
        rot_euler=(math.radians(14.0), 0.0, 0.0),
        bevel=0.0025,
        world_xf=world_xf,
    )
    finalize_mesh("Knife_Handle", bm_grip, grip_mat, geo_col)

    def xform(pt: tuple[float, float, float]) -> tuple[float, float, float]:
        v = world_xf @ Vector(pt)
        return (round(v.x, 5), round(v.y, 5), round(v.z, 5))

    # All 7 Trigger Weapon Asset Contract anchors (parity with firearms)
    anchors = {
        "Muzzle": xform((0.0, 0.176, 0.0036)),
        "EjectPort": xform((0.006, 0.050, 0.008)),
        "IronSightAim": (0.0, 0.040, 0.030),
        "OpticMount": xform((0.0, 0.018, 0.018)),
        "LeftHandGrip": (-0.155, 0.095, -0.065),
        "RightHandGrip": xform((0.0, -0.050, 0.0)),
        "MagWell": xform((0.0, -0.110, -0.003)),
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
    print(f"[build_knife] Exported {out_glb}")


def main() -> int:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-glb", type=Path, required=True)
    parser.add_argument("--out-blend", type=Path, default=None)
    args = parser.parse_args(argv)
    build_knife(args.out_glb, args.out_blend)
    return 0


if __name__ == "__main__":
    sys.exit(main())
