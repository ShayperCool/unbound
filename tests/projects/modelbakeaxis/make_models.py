#!/usr/bin/env python3
"""Authors ASCII FBX 7.4 models and explicit Unity .meta files for the modelbakeaxis probe.

    python3 tests/projects/modelbakeaxis/make_models.py

Controls exercise FBX Bake Axis Conversion (`meshes.bakeAxisConversion`) on rigged skinned meshes,
blend shapes, pivots/pre-rotations/non-XYZ rotation orders, geometric transforms, root motion,
and Legacy/Generic animation curves across right-handed Z-up, right-handed Y-up, left-handed Z-up,
and left-handed Y-up coordinate systems.
"""
import hashlib
import math
from pathlib import Path

PROBE = Path(__file__).resolve().parent
MODELS = PROBE / "Assets/Resources/Models"

KTIME = 46186158000  # FBX ticks per second
ORDERS = ["xyz", "xzy", "yzx", "yxz", "zxy", "zyx"]


def mul3(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def euler(r, order="xyz"):
    def rx(a):
        c, s = math.cos(a), math.sin(a)
        return [[1, 0, 0], [0, c, -s], [0, s, c]]

    def ry(a):
        c, s = math.cos(a), math.sin(a)
        return [[c, 0, s], [0, 1, 0], [-s, 0, c]]

    def rz(a):
        c, s = math.cos(a), math.sin(a)
        return [[c, -s, 0], [s, c, 0], [0, 0, 1]]

    axes = {"x": rx, "y": ry, "z": rz}
    m = [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
    for a in order:
        m = mul3(axes[a](math.radians(r["xyz".index(a)])), m)
    return m


def trs(t, r, s):
    m = euler(r)
    return [[m[i][0] * s[0], m[i][1] * s[1], m[i][2] * s[2], t[i]] for i in range(3)] + [
        [0, 0, 0, 1]
    ]


def mul4(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def translate(t, sign=1):
    return [
        [1, 0, 0, sign * t[0]],
        [0, 1, 0, sign * t[1]],
        [0, 0, 1, sign * t[2]],
        [0, 0, 0, 1],
    ]


def rotate(r, order="xyz", inverse=False):
    m = euler(r, order)
    if inverse:
        m = [list(row) for row in zip(*m)]
    return [m[0] + [0], m[1] + [0], m[2] + [0], [0, 0, 0, 1]]


def node_matrix(p):
    zero = (0.0, 0.0, 0.0)
    active = p.get("RotationActive", 0)
    order = ORDERS[p.get("RotationOrder", 0)] if active else "xyz"
    chain = [
        translate(p.get("Lcl Translation", zero)),
        translate(p.get("RotationOffset", zero)),
        translate(p.get("RotationPivot", zero)),
        rotate(p.get("PreRotation", zero) if active else zero),
        rotate(p.get("Lcl Rotation", zero), order),
        rotate(p.get("PostRotation", zero) if active else zero, inverse=True),
        translate(p.get("RotationPivot", zero), -1),
        translate(p.get("ScalingOffset", zero)),
        translate(p.get("ScalingPivot", zero)),
        trs(zero, zero, p.get("Lcl Scaling", (1.0, 1.0, 1.0))),
        translate(p.get("ScalingPivot", zero), -1),
    ]
    m = chain[0]
    for step in chain[1:]:
        m = mul4(m, step)
    return m


def inverse4(m):
    a = [row[:3] + [1.0 if i == j else 0.0 for j in range(3)] for i, row in enumerate(m[:3])]
    for c in range(3):
        pivot = max(range(c, 3), key=lambda r: abs(a[r][c]))
        a[c], a[pivot] = a[pivot], a[c]
        div = a[c][c]
        a[c] = [x / div for x in a[c]]
        for r in range(3):
            if r != c:
                fac = a[r][c]
                a[r] = [x - fac * y for x, y in zip(a[r], a[c])]
    linear = [row[3:] for row in a]
    t = [-sum(linear[i][k] * m[k][3] for k in range(3)) for i in range(3)]
    return [linear[i] + [t[i]] for i in range(3)] + [[0.0, 0.0, 0.0, 1.0]]


def fbx_matrix(m):
    return [round(float(m[r][c]), 9) for c in range(4) for r in range(4)]


def arr(name, values, indent=" "):
    return f"{indent}{name}: *{len(values)} {{\n{indent} a: {','.join(map(str, values))}\n{indent}}}\n"


def normalize(v):
    l = math.sqrt(sum(c * c for c in v))
    return tuple(c / l for c in v) if l > 1e-12 else (0.0, 1.0, 0.0)


def cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def asymmetric_column():
    """Asymmetric 3-ring column (12 vertices, 10 quads -> 20 triangles) with distinct extents on
    all 3 axes, UVs, imported normals, tangents, binormals, and 3-bone skin weights."""
    # Distinct radii & skew on X/Y/Z so any axis swap or reflection is immediately visible.
    rings = [
        [(0.7, 0.0, 0.5), (0.6, 0.1, -0.4), (-0.5, 0.0, -0.6), (-0.6, -0.1, 0.5)],
        [(0.55, 2.0, 0.45), (0.5, 2.1, -0.35), (-0.4, 2.0, -0.5), (-0.45, 1.9, 0.4)],
        [(0.35, 4.2, 0.3), (0.3, 4.3, -0.25), (-0.25, 4.1, -0.35), (-0.3, 4.0, 0.35)],
    ]
    pts = [p for ring in rings for p in ring]
    faces = []
    for ring in range(2):
        for side in range(4):
            a = ring * 4 + side
            b = ring * 4 + (side + 1) % 4
            faces.append((a, b, b + 4, a + 4))
    faces.append((0, 3, 2, 1))
    faces.append((8, 9, 10, 11))

    corners = []
    uvs = []
    normals = []
    tangents = []
    binormals = []
    face_uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
    for fi, face in enumerate(faces):
        a, b, c, d = (pts[i] for i in face)
        e1 = sub(b, a)
        e2 = sub(d, a)
        n = normalize(cross(e1, e2))
        t = normalize(e1)
        # Alternate binormal sign on odd faces to test tangent handedness w (+1 and -1).
        bn = normalize(cross(n, t))
        if fi % 2 == 1:
            bn = (-bn[0], -bn[1], -bn[2])
        corners += [face[0], face[1], face[2], -face[3] - 1]
        for uv in face_uvs:
            uvs += [uv[0], uv[1]]
            normals += [round(x, 7) for x in n]
            tangents += [round(x, 7) for x in t]
            binormals += [round(x, 7) for x in bn]

    weights = {
        "Hips": {0: 1.0, 1: 1.0, 2: 1.0, 3: 1.0, 4: 0.6, 5: 0.5, 6: 0.4, 7: 0.5},
        "Spine": {4: 0.4, 5: 0.5, 6: 0.6, 7: 0.5, 8: 0.35, 9: 0.3, 10: 0.25, 11: 0.3},
        "Tip": {8: 0.65, 9: 0.7, 10: 0.75, 11: 0.7},
    }
    return pts, corners, uvs, normals, tangents, binormals, weights


def mesh_geometry(gid, name, pts, corners, uvs, normals, tangents, binormals, include_tangents=True):
    verts = [float(c) for p in pts for c in p]
    text = (
        f'Geometry: {gid}, "Geometry::{name}", "Mesh" {{\n'
        + arr("Vertices", verts)
        + arr("PolygonVertexIndex", corners)
        + " GeometryVersion: 124\n"
    )
    layer_refs = []
    if normals is not None:
        text += (
            ' LayerElementNormal: 0 {\n  Version: 102\n  Name: ""\n'
            '  MappingInformationType: "ByPolygonVertex"\n'
            '  ReferenceInformationType: "Direct"\n'
            + arr("Normals", normals, "  ")
            + " }\n"
        )
        layer_refs.append("LayerElementNormal")
    if include_tangents and tangents is not None and binormals is not None:
        text += (
            ' LayerElementTangent: 0 {\n  Version: 101\n  Name: ""\n'
            '  MappingInformationType: "ByPolygonVertex"\n'
            '  ReferenceInformationType: "Direct"\n'
            + arr("Tangents", tangents, "  ")
            + " }\n"
            ' LayerElementBinormal: 0 {\n  Version: 101\n  Name: ""\n'
            '  MappingInformationType: "ByPolygonVertex"\n'
            '  ReferenceInformationType: "Direct"\n'
            + arr("Binormals", binormals, "  ")
            + " }\n"
        )
        layer_refs += ["LayerElementTangent", "LayerElementBinormal"]
    if uvs is not None:
        text += (
            ' LayerElementUV: 0 {\n  Version: 101\n  Name: "map1"\n'
            '  MappingInformationType: "ByPolygonVertex"\n'
            '  ReferenceInformationType: "Direct"\n'
            + arr("UV", uvs, "  ")
            + " }\n"
        )
        layer_refs.append("LayerElementUV")
    if layer_refs:
        text += " Layer: 0 {\n  Version: 100\n"
        for ref in layer_refs:
            text += f'  LayerElement: {{\n   Type: "{ref}"\n   TypedIndex: 0\n  }}\n'
        text += " }\n"
    return text + "}\n"


PROPERTY_TYPES = {
    "Lcl Translation": ("Lcl Translation", "", "A"),
    "Lcl Rotation": ("Lcl Rotation", "", "A"),
    "Lcl Scaling": ("Lcl Scaling", "", "A"),
    "RotationActive": ("bool", "", ""),
    "InheritType": ("enum", "", ""),
    "RotationOrder": ("enum", "", ""),
    "DefaultAttributeIndex": ("int", "Integer", ""),
}


def fbx_model(mid, name, kind, props):
    if kind != "Null":
        props = dict(props, DefaultAttributeIndex=0)
    text = f'Model: {mid}, "Model::{name}", "{kind}" {{\n Version: 232\n Properties70: {{\n'
    for prop, value in props.items():
        kind_name, label, flags = PROPERTY_TYPES.get(prop, ("Vector3D", "Vector", ""))
        if isinstance(value, tuple):
            vals = ",".join(repr(float(x)) for x in value)
            text += f'  P: "{prop}", "{kind_name}", "{label}", "{flags}",{vals}\n'
        else:
            text += f'  P: "{prop}", "{kind_name}", "{label}", "{flags}",{value}\n'
    return text + ' }\n Shading: T\n Culling: "CullingOff"\n}\n'


def fbx_document(objects, connections, *, up, front, front_sign, coord=0, coord_sign=1, unit=1.0, animated=True):
    axes = {
        "UpAxis": up,
        "UpAxisSign": 1,
        "FrontAxis": front,
        "FrontAxisSign": front_sign,
        "CoordAxis": coord,
        "CoordAxisSign": coord_sign,
    }
    header = (
        "; FBX 7.4.0 project file\n"
        "FBXHeaderExtension: {\n FBXHeaderVersion: 1003\n FBXVersion: 7400\n}\n"
        "GlobalSettings: {\n Version: 1000\n Properties70: {\n"
    )
    header += "".join(f'  P: "{k}", "int", "Integer", "",{v}\n' for k, v in axes.items())
    header += f'  P: "UnitScaleFactor", "double", "Number", "",{unit}\n'
    if animated:
        header += '  P: "TimeMode", "enum", "", "",6\n'  # 30 fps
    header += " }\n}\n"
    links = "".join(
        f' C: "OO",{c[0]},{c[1]}\n' if len(c) == 2 else f' C: "OP",{c[0]},{c[1]}, "{c[2]}"\n'
        for c in connections
    )
    counts = {}
    for text in objects:
        kind = text.split(":", 1)[0]
        counts[kind] = counts.get(kind, 0) + 1
    definitions = (
        f"Definitions: {{\n Version: 100\n Count: {sum(counts.values())}\n"
        + "".join(f' ObjectType: "{k}" {{\n  Count: {n}\n }}\n' for k, n in counts.items())
        + "}\n"
    )
    return header + definitions + "Objects: {\n" + "".join(objects) + "}\nConnections: {\n" + links + "}\n"


def anim_curve(cid, times, values):
    return (
        f'AnimationCurve: {cid}, "AnimCurve::", "" {{\n Default: {float(values[0])}\n'
        " KeyVer: 4009\n"
        + arr("KeyTime", times)
        + arr("KeyValueFloat", [float(v) for v in values])
        + arr("KeyAttrFlags", [4])
        + arr("KeyAttrDataFloat", [0, 0, 0, 0])
        + arr("KeyAttrRefCount", [len(values)])
        + "}\n"
    )


def build_rigged_fbx(
    *,
    up,
    front,
    front_sign,
    unit=1.0,
    include_tangents=True,
    include_blend_shapes=True,
    mesh_geo=False,
    zero_tip_bone=False,
    spine_pivots=True,
    tip_anim_rot=False,
    tip_scaling_pivot=False,
):
    pts, corners, uvs, normals, tangents, binormals, weights = asymmetric_column()
    objects = [mesh_geometry(100, "Body", pts, corners, uvs, normals, tangents, binormals, include_tangents)]

    mesh_props = {
        "Lcl Translation": (0.4, -0.3, 0.7),
        "Lcl Rotation": (12.0, -18.0, 25.0),
        "Lcl Scaling": (1.0, 1.0, 1.0),
    }
    if mesh_geo:
        mesh_props["GeometricTranslation"] = (0.2, -0.35, 0.15)
        mesh_props["GeometricRotation"] = (15.0, -25.0, 35.0)
    objects.append(fbx_model(300, "Body", "Mesh", mesh_props))
    objects.append(fbx_model(301, "Rig", "Null", {"Lcl Translation": (0.5, 0.25, -0.75), "Lcl Rotation": (5.0, 10.0, -15.0), "Lcl Scaling": (1.0, 1.0, 1.0)}))
    links = [(301, 0), (300, 0), (100, 300), (400, 100)]

    # Skin deformer + 3 bones with pre-rotation, non-XYZ rotation order, pivot, leaf non-uniform scale
    objects.append('Deformer: 400, "Deformer::Skin", "Skin" {\n Version: 101\n Link_DeformAcuracy: 50\n}\n')
    rig_world = node_matrix({"Lcl Translation": (0.5, 0.25, -0.75), "Lcl Rotation": (5.0, 10.0, -15.0), "Lcl Scaling": (1.0, 1.0, 1.0)})
    mesh_world = node_matrix(mesh_props)

    spine_props = {
        "Lcl Translation": (0.1, 1.8, 0.25),
        "Lcl Rotation": (-12.0, 22.0, -8.0),
        "Lcl Scaling": (1.0, 1.0, 1.0),
    }
    if spine_pivots:
        spine_props.update(
            {
                "RotationActive": 1,
                "RotationOrder": 4,  # ZXY
                "PreRotation": (20.0, -10.0, 30.0),
                "RotationPivot": (0.15, 0.25, -0.1),
                "ScalingPivot": (0.15, 0.25, -0.1),
            }
        )
    tip_props = {
        "Lcl Translation": (-0.15, 1.9, 0.2),
        "Lcl Rotation": (0.0, 0.0, 0.0) if (zero_tip_bone and not tip_anim_rot) else (15.0, 5.0, -25.0),
        "Lcl Scaling": (0.0, 0.0, 0.0) if zero_tip_bone else (0.95, 1.05, 1.1),
    }
    if tip_scaling_pivot:
        tip_props["ScalingPivot"] = (0.2, -0.1, 0.3)

    bone_specs = [
        (
            "Hips",
            None,
            {
                "Lcl Translation": (0.2, 0.8, -0.3),
                "Lcl Rotation": (10.0, -15.0, 20.0),
                "Lcl Scaling": (1.0, 1.0, 1.0),
            },
            (25.0, -35.0, 15.0),  # posed rotation differs from bind
        ),
        (
            "Spine",
            "Hips",
            spine_props,
            (-20.0, 35.0, 18.0),
        ),
        (
            "Tip",
            "Spine",
            tip_props,
            (0.0, 0.0, 0.0) if (zero_tip_bone and not tip_anim_rot) else (30.0, -20.0, 40.0),
        ),
    ]

    worlds = {}
    bone_ids = {}
    pose = []
    for i, (name, parent, bind_props, posed_rot) in enumerate(bone_specs):
        # Compute valid non-singular bind world (even if rest pose Tip has zero scale)
        calc_props = dict(bind_props)
        if zero_tip_bone and name == "Tip":
            calc_props["Lcl Scaling"] = (1.0, 1.0, 1.0)
        bind_local = node_matrix(calc_props)
        parent_world = worlds[parent] if parent else rig_world
        worlds[name] = mul4(parent_world, bind_local)

        node_props = dict(bind_props)
        node_props["Lcl Rotation"] = posed_rot
        mid = 310 + i
        aid = 320 + i
        cid = 410 + i
        bone_ids[name] = mid
        objects.append(fbx_model(mid, name, "LimbNode", node_props))
        objects.append(f'NodeAttribute: {aid}, "NodeAttribute::{name}", "LimbNode" {{\n TypeFlags: "Skeleton"\n}}\n')
        links += [(aid, mid), (mid, bone_ids[parent] if parent else 301)]

        idxs = sorted(weights[name])
        objects.append(
            f'Deformer: {cid}, "SubDeformer::{name}", "Cluster" {{\n Version: 100\n'
            + arr("Indexes", idxs)
            + arr("Weights", [float(weights[name][k]) for k in idxs])
            + arr("Transform", fbx_matrix(mul4(inverse4(worlds[name]), mesh_world)))
            + arr("TransformLink", fbx_matrix(worlds[name]))
            + "}\n"
        )
        links += [(cid, 400), (mid, cid)]
        pose.append((mid, worlds[name]))

    pose.append((300, mesh_world))
    objects.append(
        'Pose: 500, "Pose::BindPose", "BindPose" {\n Type: "BindPose"\n Version: 100\n'
        f" NbPoseNodes: {len(pose)}\n"
        + "".join(
            f" PoseNode: {{\n  Node: {n}\n" + arr("Matrix", fbx_matrix(m), "  ") + " }\n"
            for n, m in pose
        )
        + "}\n"
    )

    # BlendShape deformer with 2 frames (weight 50 and 100) + initial DeformPercent = 25
    if include_blend_shapes:
        objects.append('Deformer: 450, "Deformer::BlendShape", "BlendShape" {\n Version: 100\n}\n')
        objects.append(
            'Deformer: 451, "SubDeformer::Grow", "BlendShapeChannel" {\n Version: 100\n'
            ' Properties70: {\n  P: "DeformPercent", "Number", "", "A",25\n }\n'
            " DeformPercent: 25\n"
            + arr("FullWeights", [50.0, 100.0])
            + "}\n"
        )
        # Sparse indices for shape frames with distinct deltas on X, Y, Z and normal deltas
        shape_idx = [4, 5, 8, 9, 10, 11]
        half_v = [0.25, 0.1, -0.15, -0.2, 0.15, 0.25, 0.3, 0.4, -0.2, -0.25, 0.35, 0.3, 0.15, -0.2, 0.4, -0.3, 0.25, -0.15]
        full_v = [0.6, 0.25, -0.35, -0.45, 0.3, 0.55, 0.7, 0.9, -0.5, -0.6, 0.8, 0.65, 0.35, -0.45, 0.85, -0.7, 0.55, -0.35]
        half_n = [0.1, -0.05, 0.08, -0.06, 0.09, -0.04, 0.07, 0.05, -0.09, -0.08, 0.06, 0.04, 0.05, -0.07, 0.06, -0.04, 0.08, -0.05]
        full_n = [0.2, -0.12, 0.16, -0.14, 0.18, -0.08, 0.15, 0.11, -0.18, -0.16, 0.12, 0.09, 0.11, -0.15, 0.13, -0.09, 0.17, -0.11]
        objects.append(
            'Geometry: 452, "Geometry::GrowHalf", "Shape" {\n Version: 100\n'
            + arr("Indexes", shape_idx)
            + arr("Vertices", half_v)
            + arr("Normals", half_n)
            + "}\n"
        )
        objects.append(
            'Geometry: 453, "Geometry::GrowFull", "Shape" {\n Version: 100\n'
            + arr("Indexes", shape_idx)
            + arr("Vertices", full_v)
            + arr("Normals", full_n)
            + "}\n"
        )
        links += [(450, 100), (451, 450), (452, 451), (453, 451)]

    # Animation take "Move" (1.0 s at 30 fps)
    stop = KTIME
    t3 = [0, stop // 2, stop]
    t4 = [0, stop // 3, (2 * stop) // 3, stop]
    objects += [
        'AnimationStack: 600, "AnimStack::Move", "" {\n Properties70: {\n'
        '  P: "LocalStart", "KTime", "Time", "",0\n'
        f'  P: "LocalStop", "KTime", "Time", "",{stop}\n'
        '  P: "ReferenceStart", "KTime", "Time", "",0\n'
        f'  P: "ReferenceStop", "KTime", "Time", "",{stop}\n }}\n}}\n',
        'AnimationLayer: 601, "AnimLayer::BaseLayer", "" {\n}\n',
    ]
    links.append((601, 600))

    # 1) Hips: Lcl Translation (3 keys), Lcl Rotation (>180 deg turn on Y, 4 keys), Lcl Scaling (non-uniform)
    # 2) Spine: Lcl Rotation (non-XYZ order + PreRotation when spine_pivots, 3 keys), Lcl Translation (3 keys)
    # 3) Tip: Lcl Rotation (3 keys), constant Lcl Scaling equal to rest (tests removeConstantScaleCurves)
    # 4) BlendShapeChannel Grow: DeformPercent (25 -> 100 -> 10)
    vec_tracks = [
        (610, 310, "Lcl Translation", (0.2, 0.8, -0.3), [(0, t3, [0.2, 1.4, -0.6]), (1, t3, [0.8, 1.5, 0.4]), (2, t3, [-0.3, 0.9, 1.2])]),
        (620, 310, "Lcl Rotation", (25.0, -35.0, 15.0), [(0, t4, [25.0, 55.0, 10.0, -20.0]), (1, t4, [-35.0, 80.0, 195.0, 235.0]), (2, t4, [15.0, -25.0, 45.0, -10.0])]),
        (630, 310, "Lcl Scaling", (1.0, 1.0, 1.0), [(0, t3, [1.0, 1.4, 0.8]), (1, t3, [1.0, 1.2, 0.9]), (2, t3, [1.0, 0.7, 1.3])]),
        (640, 311, "Lcl Rotation", (-20.0, 35.0, 18.0), [(0, t3, [-20.0, 45.0, -30.0]), (1, t3, [35.0, -50.0, 20.0]), (2, t3, [18.0, 70.0, -15.0])]),
        # Full 3-axis translation on Spine (non-XYZ order + PreRotation + RotationPivot/ScalingPivot)
        (650, 311, "Lcl Translation", (0.1, 1.8, 0.25), [(0, t3, [0.1, 0.6, -0.2]), (1, t3, [1.8, 2.0, 1.6]), (2, t3, [0.25, 0.5, -0.1])]),
        (
            660,
            312,
            "Lcl Rotation",
            (0.0, 0.0, 0.0) if (zero_tip_bone and not tip_anim_rot) else (30.0, -20.0, 40.0),
            []
            if (zero_tip_bone and not tip_anim_rot)
            else [(0, t3, [30.0, -40.0, 60.0]), (1, t3, [-20.0, 50.0, -10.0]), (2, t3, [40.0, -30.0, 25.0])],
        ),
        (
            670,
            312,
            "Lcl Scaling",
            (0.0, 0.0, 0.0) if zero_tip_bone else (0.95, 1.05, 1.1),
            []
            if zero_tip_bone
            else [
                (0, t3, [0.95, 0.95, 0.95]),
                (1, t3, [1.05, 1.05, 1.05]),
                (2, t3, [1.1, 1.1, 1.1]),
            ],
        ),
    ]
    for cn_id, target_id, prop_name, defaults, axis_curves in vec_tracks:
        if not axis_curves:
            continue
        d_lines = "".join(
            f'  P: "d|{ax}", "Number", "", "A",{float(val)}\n'
            for ax, val in zip("XYZ", defaults)
        )
        objects.append(
            f'AnimationCurveNode: {cn_id}, "AnimCurveNode::{prop_name[4]}", "" {{\n'
            f" Properties70: {{\n{d_lines} }}\n}}\n"
        )
        links += [(cn_id, 601), (cn_id, target_id, prop_name)]
        for ax_idx, times, vals in axis_curves:
            cid = cn_id + 1 + ax_idx
            objects.append(anim_curve(cid, times, vals))
            links.append((cid, cn_id, f"d|{'XYZ'[ax_idx]}"))

    if include_blend_shapes:
        # BlendShapeChannel DeformPercent curve
        objects.append(
            'AnimationCurveNode: 680, "AnimCurveNode::DeformPercent", "" {\n Properties70: {\n'
            '  P: "d|DeformPercent", "Number", "", "A",25\n }\n}\n'
        )
        objects.append(anim_curve(681, t3, [25.0, 100.0, 10.0]))
        links += [(680, 601), (680, 451, "DeformPercent"), (681, 680, "d|DeformPercent")]

    return fbx_document(objects, links, up=up, front=front, front_sign=front_sign, unit=unit, animated=True)


def build_single_root_anim_fbx(*, up=2, front=1, front_sign=-1, unit=1.0):
    """Single top-level animated mesh node to test preserveHierarchy=0 vs 1 with bakeAxisConversion."""
    pts, corners, uvs, normals, tangents, binormals, _ = asymmetric_column()
    objects = [mesh_geometry(100, "Solo", pts, corners, uvs, normals, tangents, binormals, True)]
    solo_props = {
        "Lcl Translation": (1.2, -0.5, 2.0),
        "Lcl Rotation": (20.0, -30.0, 45.0),
        "Lcl Scaling": (1.2, 0.8, 1.5),
    }
    objects.append(fbx_model(300, "Solo", "Mesh", solo_props))
    links = [(300, 0), (100, 300)]

    stop = KTIME
    t3 = [0, stop // 2, stop]
    objects += [
        'AnimationStack: 600, "AnimStack::Spin", "" {\n Properties70: {\n'
        '  P: "LocalStart", "KTime", "Time", "",0\n'
        f'  P: "LocalStop", "KTime", "Time", "",{stop}\n'
        '  P: "ReferenceStart", "KTime", "Time", "",0\n'
        f'  P: "ReferenceStop", "KTime", "Time", "",{stop}\n }}\n}}\n',
        'AnimationLayer: 601, "AnimLayer::BaseLayer", "" {\n}\n',
    ]
    links.append((601, 600))
    tracks = [
        (610, "Lcl Translation", (1.2, -0.5, 2.0), [[1.2, 2.5, 0.4], [-0.5, 0.7, -1.2], [2.0, 0.5, 3.1]]),
        (620, "Lcl Rotation", (20.0, -30.0, 45.0), [[20.0, 60.0, -10.0], [-30.0, 40.0, 120.0], [45.0, -15.0, 80.0]]),
        (630, "Lcl Scaling", (1.2, 0.8, 1.5), [[1.2, 1.5, 0.9], [0.8, 1.1, 0.7], [1.5, 1.0, 1.8]]),
    ]
    for cn_id, prop_name, defaults, curves in tracks:
        d_lines = "".join(
            f'  P: "d|{ax}", "Number", "", "A",{float(val)}\n'
            for ax, val in zip("XYZ", defaults)
        )
        objects.append(
            f'AnimationCurveNode: {cn_id}, "AnimCurveNode::{prop_name[4]}", "" {{\n'
            f" Properties70: {{\n{d_lines} }}\n}}\n"
        )
        links += [(cn_id, 601), (cn_id, 300, prop_name)]
        for ax_idx, vals in enumerate(curves):
            cid = cn_id + 1 + ax_idx
            objects.append(anim_curve(cid, t3, vals))
            links.append((cid, cn_id, f"d|{'XYZ'[ax_idx]}"))

    return fbx_document(objects, links, up=up, front=front, front_sign=front_sign, unit=unit, animated=True)


def make_guid(name: str) -> str:
    return hashlib.md5(f"modelbakeaxis:{name}".encode("utf-8")).hexdigest()


def make_meta(
    name: str,
    *,
    bake: int,
    global_scale: float = 1.5,
    use_file_scale: int = 1,
    preserve_hierarchy: int = 0,
    animation_type: int = 2,
    avatar_setup: int = 1,
    motion_node: str = "Rig/Hips",
    animation_compression: int = 0,
    animation_position_error: float = 0.5,
    remove_constant_scale: int = 1,
    normal_import_mode: int = 0,
    tangent_import_mode: int = 3,
    blend_shape_normal_mode: int = 2,
) -> str:
    return f"""fileFormatVersion: 2
guid: {make_guid(name)}
ModelImporter:
  serializedVersion: 22200
  internalIDToNameTable: []
  externalObjects: {{}}
  materials:
    materialImportMode: 0
    materialName: 0
    materialSearch: 1
    materialLocation: 1
  animations:
    legacyGenerateAnimations: 4
    bakeSimulation: 0
    resampleCurves: 1
    optimizeGameObjects: 0
    removeConstantScaleCurves: {remove_constant_scale}
    motionNodeName: {motion_node}
    animationImportErrors: 
    animationImportWarnings: 
    animationRetargetingWarnings: 
    animationDoRetargetingWarnings: 0
    importAnimatedCustomProperties: 0
    importConstraints: 0
    animationCompression: {animation_compression}
    animationRotationError: 0.5
    animationPositionError: {animation_position_error}
    animationScaleError: 0.5
    animationWrapMode: 0
    extraExposedTransformPaths: []
    extraUserProperties: []
    clipAnimations: []
    isReadable: 1
  meshes:
    lODScreenPercentages: []
    globalScale: {global_scale}
    meshCompression: 0
    addColliders: 0
    useSRGBMaterialColor: 1
    sortHierarchyByName: 1
    importPhysicalCameras: 1
    importVisibility: 1
    importBlendShapes: 1
    importCameras: 1
    importLights: 1
    nodeNameCollisionStrategy: 1
    fileIdsGeneration: 2
    swapUVChannels: 0
    generateSecondaryUV: 0
    useFileUnits: 1
    keepQuads: 0
    weldVertices: 1
    bakeAxisConversion: {bake}
    preserveHierarchy: {preserve_hierarchy}
    skinWeightsMode: 0
    maxBonesPerVertex: 4
    minBoneWeight: 0.001
    optimizeBones: 0
    meshOptimizationFlags: 0
    indexFormat: 0
    secondaryUVAngleDistortion: 8
    secondaryUVAreaDistortion: 15.000001
    secondaryUVHardAngle: 88
    secondaryUVMarginMethod: 1
    secondaryUVMinLightmapResolution: 40
    secondaryUVMinObjectScale: 1
    secondaryUVPackMargin: 4
    useFileScale: {use_file_scale}
    strictVertexDataChecks: 0
  tangentSpace:
    normalSmoothAngle: 60
    normalImportMode: {normal_import_mode}
    tangentImportMode: {tangent_import_mode}
    normalCalculationMode: 4
    legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes: 0
    blendShapeNormalImportMode: {blend_shape_normal_mode}
    normalSmoothingSource: 0
  referencedClips: []
  importAnimation: 1
  humanDescription:
    serializedVersion: 3
    human: []
    skeleton: []
    armTwist: 0.5
    foreArmTwist: 0.5
    upperLegTwist: 0.5
    legTwist: 0.5
    armStretch: 0.05
    legStretch: 0.05
    feetSpacing: 0
    globalScale: {global_scale}
    rootMotionBoneName: 
    hasTranslationDoF: 0
    hasExtraRoot: 0
    skeletonHasParents: 1
  lastHumanDescriptionAvatarSource: {{instanceID: 0}}
  autoGenerateAvatarMappingIfUnspecified: 1
  animationType: {animation_type}
  humanoidOversampling: 1
  avatarSetup: {avatar_setup}
  addHumanoidExtraRootOnlyWhenUsingAvatar: 1
  importBlendShapeDeformPercent: 1
  remapMaterialsIfMaterialImportModeIsNone: 0
  additionalBone: 0
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""


def main():
    MODELS.mkdir(parents=True, exist_ok=True)
    for old in MODELS.glob("*.fbx*"):
        old.unlink()

    cases = [
        # Right-handed Z-up (Blender/3dsMax): unbaked vs baked control (skinned + blendshape + anim + root motion)
        ("ZupRh_Unbaked", build_rigged_fbx(up=2, front=1, front_sign=-1), dict(bake=0)),
        ("ZupRh_Baked", build_rigged_fbx(up=2, front=1, front_sign=-1), dict(bake=1)),
        # Right-handed Y-up (Maya): unbaked vs baked control
        ("YupRh_Unbaked", build_rigged_fbx(up=1, front=2, front_sign=1), dict(bake=0)),
        ("YupRh_Baked", build_rigged_fbx(up=1, front=2, front_sign=1), dict(bake=1)),
        # Left-handed Z-up (handedness-preserving baked, reverse_winding=true)
        ("ZupLh_Baked", build_rigged_fbx(up=2, front=1, front_sign=1), dict(bake=1)),
        # Left-handed Y-up (Unity native axes, src == target, reverse_winding=true)
        ("YupLh_Baked", build_rigged_fbx(up=1, front=2, front_sign=-1), dict(bake=1)),
        # Skinned mesh with geometric transform (translation + rotation) and imported tangents
        (
            "ZupRh_MeshGeo_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_blend_shapes=False, mesh_geo=True),
            dict(bake=0, tangent_import_mode=3),
        ),
        (
            "ZupRh_MeshGeo_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_blend_shapes=False, mesh_geo=True),
            dict(bake=1, tangent_import_mode=3),
        ),
        # Imported tangents & binormals (handedness w = +/-1) without geometric offset
        (
            "ZupRh_ImpTan_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_blend_shapes=False),
            dict(bake=0, tangent_import_mode=0),
        ),
        (
            "ZupRh_ImpTan_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_blend_shapes=False),
            dict(bake=1, tangent_import_mode=0),
        ),
        (
            "ZupLh_ImpTan_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=1, include_blend_shapes=False),
            dict(bake=1, tangent_import_mode=0),
        ),
        # Legacy rig + Keyframe Reduction + animated localBounds (unbaked vs baked)
        (
            "ZupRh_Legacy_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1),
            dict(bake=0, animation_type=1, avatar_setup=0, motion_node="", animation_compression=1, animation_position_error=0.1),
        ),
        (
            "ZupRh_Legacy_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1),
            dict(bake=1, animation_type=1, avatar_setup=0, motion_node="", animation_compression=1, animation_position_error=0.1),
        ),
        # Calculated normals, MikkTSpace tangents, blend shapes without normals (blendShapeNormalImportMode=None)
        (
            "ZupRh_CalcNorm_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=0, normal_import_mode=1, tangent_import_mode=3, blend_shape_normal_mode=2),
        ),
        (
            "ZupRh_CalcNorm_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=1, normal_import_mode=1, tangent_import_mode=3, blend_shape_normal_mode=2),
        ),
        (
            "ZupLh_CalcNorm_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=1, include_tangents=False),
            dict(bake=1, normal_import_mode=1, tangent_import_mode=3, blend_shape_normal_mode=2),
        ),
        # Calculated blend shape normals & tangents on a smooth mesh (normalImportMode=Calculate,
        # blendShapeNormalImportMode=Calculate) matching the blendshapes probe workflow.
        (
            "ZupRh_ShapeNorm_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=0, normal_import_mode=1, tangent_import_mode=3, blend_shape_normal_mode=1),
        ),
        (
            "ZupRh_ShapeNorm_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=1, normal_import_mode=1, tangent_import_mode=3, blend_shape_normal_mode=1),
        ),
        # Imported blend shape normals (blendShapeNormalImportMode=Import) + MikkTSpace tangents
        (
            "ZupRh_ShapeImport_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=0, normal_import_mode=0, tangent_import_mode=3, blend_shape_normal_mode=0),
        ),
        (
            "ZupRh_ShapeImport_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, include_tangents=False),
            dict(bake=1, normal_import_mode=0, tangent_import_mode=3, blend_shape_normal_mode=0),
        ),
        # Single-root animated mesh: preserveHierarchy 0 vs 1
        (
            "ZupRh_SingleRoot_Baked",
            build_single_root_anim_fbx(up=2, front=1, front_sign=-1),
            dict(bake=1, preserve_hierarchy=0, avatar_setup=0, motion_node="", tangent_import_mode=0),
        ),
        (
            "ZupRh_Preserve_Baked",
            build_single_root_anim_fbx(up=2, front=1, front_sign=-1),
            dict(bake=1, preserve_hierarchy=1, avatar_setup=0, motion_node="", tangent_import_mode=0),
        ),
        # Singular zero-scale rest bone: pivoted parent unbaked vs baked, unpivoted parent unbaked vs baked,
        # and animated rotation + ScalingPivot + root motion on the zero-scale bone
        (
            "ZupRh_ZeroBone_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, zero_tip_bone=True),
            dict(bake=0),
        ),
        (
            "ZupRh_ZeroBone_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, zero_tip_bone=True),
            dict(bake=1),
        ),
        (
            "ZupRh_ZeroBoneNoPivot_Unbaked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, zero_tip_bone=True, spine_pivots=False),
            dict(bake=0),
        ),
        (
            "ZupRh_ZeroBoneNoPivot_Baked",
            build_rigged_fbx(up=2, front=1, front_sign=-1, zero_tip_bone=True, spine_pivots=False),
            dict(bake=1),
        ),
        (
            "ZupRh_ZeroBoneAnim_Unbaked",
            build_rigged_fbx(
                up=2,
                front=1,
                front_sign=-1,
                zero_tip_bone=True,
                tip_anim_rot=True,
                tip_scaling_pivot=True,
            ),
            dict(bake=0, motion_node="Rig/Hips/Spine/Tip"),
        ),
        (
            "ZupRh_ZeroBoneAnim_Baked",
            build_rigged_fbx(
                up=2,
                front=1,
                front_sign=-1,
                zero_tip_bone=True,
                tip_anim_rot=True,
                tip_scaling_pivot=True,
            ),
            dict(bake=1, motion_node="Rig/Hips/Spine/Tip"),
        ),
    ]

    for name, fbx_text, meta_opts in cases:
        (MODELS / f"{name}.fbx").write_text(fbx_text)
        (MODELS / f"{name}.fbx.meta").write_text(make_meta(name, **meta_opts))
    print(f"Wrote {len(cases)} FBX models to {MODELS}")


if __name__ == "__main__":
    main()
