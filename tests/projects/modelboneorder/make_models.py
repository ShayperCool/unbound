#!/usr/bin/env python3
"""Authors ASCII FBX 7.4 models, explicit Unity .meta files, and an unpacked multi-mesh prefab
for the modelboneorder probe.

    python3 tests/projects/modelboneorder/make_models.py

Controls exercise ModelImporter `meshes.optimizeBones` (0, 1, omitted), rig types (Legacy,
Generic, Humanoid), `sortHierarchyByName` (0 vs 1), `optimizeGameObjects` (1), non-skeleton
cluster links, zero-skeleton FBX fallback to MeshRenderer, unweighted skinned vertices,
`SkinnedMeshRenderer.rootBone` selection (largest subtree, tie-breaking, self-node), and an
unpacked prefab referencing multi-mesh FBX submeshes with full-skeleton `m_Bones`.
"""
import hashlib
import math
from pathlib import Path

PROBE = Path(__file__).resolve().parent
MODELS = PROBE / "Assets/Resources/Models"
PREFAB = PROBE / "Assets/Resources/UnpackedMultiMesh.prefab"

MESH_A_FILE_ID = 4300000
MESH_B_FILE_ID = 4300002


def guid_for(seed: str) -> str:
    return hashlib.md5(f"unbound-modelboneorder:{seed}".encode("utf-8")).hexdigest()


def mat4_translate(t):
    return [
        [1.0, 0.0, 0.0, float(t[0])],
        [0.0, 1.0, 0.0, float(t[1])],
        [0.0, 0.0, 1.0, float(t[2])],
        [0.0, 0.0, 0.0, 1.0],
    ]


def mat4_mul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def mat4_inv_translate(m):
    return [
        [1.0, 0.0, 0.0, -m[0][3]],
        [0.0, 1.0, 0.0, -m[1][3]],
        [0.0, 0.0, 1.0, -m[2][3]],
        [0.0, 0.0, 0.0, 1.0],
    ]


def fbx_mat(m):
    return ",".join(f"{m[r][c]:.6g}" for c in range(4) for r in range(4))


def box_geometry(cx, cy, cz, hx, hy, hz):
    """8 vertices and 12 triangles (6 quads as 12 tris, outward winding) for a small solid box."""
    verts = [
        (cx - hx, cy - hy, cz - hz),
        (cx + hx, cy - hy, cz - hz),
        (cx + hx, cy + hy, cz - hz),
        (cx - hx, cy + hy, cz - hz),
        (cx - hx, cy - hy, cz + hz),
        (cx + hx, cy - hy, cz + hz),
        (cx + hx, cy + hy, cz + hz),
        (cx - hx, cy + hy, cz + hz),
    ]
    # 6 faces as triangle index list (FBX negative-last-index polygon encoding)
    tris = [
        (0, 2, 1), (0, 3, 2),  # -Z
        (4, 5, 6), (4, 6, 7),  # +Z
        (0, 1, 5), (0, 5, 4),  # -Y
        (3, 7, 6), (3, 6, 2),  # +Y
        (0, 4, 7), (0, 7, 3),  # -X
        (1, 2, 6), (1, 6, 5),  # +X
    ]
    return verts, tris


def write_fbx(path: Path, nodes, skeleton_attr_order, meshes, mesh_parents):
    """Writes a minimal ASCII FBX 7.4 file with explicit NodeAttribute declaration order."""
    node_ids = {n["name"]: 1000 + i for i, n in enumerate(nodes)}
    world_mats = {}
    for n in nodes:
        local = mat4_translate(n["pos"])
        parent = n["parent"]
        world_mats[n["name"]] = (
            mat4_mul(world_mats[parent], local) if parent else local
        )

    lines = [
        "; FBX 7.4.0 project file",
        "FBXHeaderExtension:  {",
        "\tFBXHeaderVersion: 1003",
        "\tFBXVersion: 7400",
        "}",
        "GlobalSettings:  {",
        "\tVersion: 1000",
        "\tProperties70:  {",
        '\t\tP: "UpAxis", "int", "Integer", "",1',
        '\t\tP: "UpAxisSign", "int", "Integer", "",1',
        '\t\tP: "FrontAxis", "int", "Integer", "",2',
        '\t\tP: "FrontAxisSign", "int", "Integer", "",1',
        '\t\tP: "CoordAxis", "int", "Integer", "",0',
        '\t\tP: "CoordAxisSign", "int", "Integer", "",1',
        '\t\tP: "UnitScaleFactor", "double", "Number", "",100',
        "\t}",
        "}",
    ]

    model_count = len(nodes)
    geom_count = len(meshes)
    attr_count = len(skeleton_attr_order)
    deformer_count = sum(1 + len(m["clusters"]) for m in meshes)
    lines += [
        "Definitions:  {",
        "\tVersion: 100",
        f"\tCount: {model_count + geom_count + attr_count + deformer_count}",
        '\tObjectType: "Model" {',
        f"\t\tCount: {model_count}",
        "\t}",
        '\tObjectType: "Geometry" {',
        f"\t\tCount: {geom_count}",
        "\t}",
    ]
    if attr_count:
        lines += [
            '\tObjectType: "NodeAttribute" {',
            f"\t\tCount: {attr_count}",
            "\t}",
        ]
    if deformer_count:
        lines += [
            '\tObjectType: "Deformer" {',
            f"\t\tCount: {deformer_count}",
            "\t}",
        ]
    lines += ["}", "Objects:  {"]

    conns = []
    attr_ids = {}
    next_id = 5000
    for bname in skeleton_attr_order:
        aid = next_id
        next_id += 1
        attr_ids[bname] = aid
        lines += [
            f'\tNodeAttribute: {aid}, "NodeAttribute::{bname}", "LimbNode" {{',
            '\t\tTypeFlags: "Skeleton"',
            "\t}",
        ]

    for n in nodes:
        nid = node_ids[n["name"]]
        kind = n["kind"]
        px, py, pz = n["pos"]
        lines += [
            f'\tModel: {nid}, "Model::{n["name"]}", "{kind}" {{',
            "\t\tVersion: 232",
            "\t\tProperties70:  {",
            f'\t\t\tP: "Lcl Translation", "Lcl Translation", "", "A",{px:.6g},{py:.6g},{pz:.6g}',
            "\t\t}",
            "\t\tShading: T",
            '\t\tCulling: "CullingOff"',
            "\t}",
        ]
        parent_id = node_ids[n["parent"]] if n["parent"] else 0
        conns.append(f'\tC: "OO",{nid},{parent_id}')
        if n["name"] in attr_ids:
            conns.append(f'\tC: "OO",{attr_ids[n["name"]]},{nid}')

    for m in meshes:
        gid = next_id
        next_id += 1
        verts_flat = []
        for vx, vy, vz in m["verts"]:
            verts_flat.extend([f"{vx:.6g}", f"{vy:.6g}", f"{vz:.6g}"])
        idx_flat = []
        for a, b, c in m["tris"]:
            idx_flat.extend([str(a), str(b), str(-(c + 1))])
        lines += [
            f'\tGeometry: {gid}, "Geometry::{m["name"]}", "Mesh" {{',
            f"\t\tVertices: *{len(verts_flat)} {{",
            "\t\t\ta: " + ",".join(verts_flat),
            "\t\t}",
            f"\t\tPolygonVertexIndex: *{len(idx_flat)} {{",
            "\t\t\ta: " + ",".join(idx_flat),
            "\t\t}",
            "\t\tGeometryVersion: 124",
            "\t}",
        ]
        mesh_node = mesh_parents[m["name"]]
        conns.append(f'\tC: "OO",{gid},{node_ids[mesh_node]}')
        mesh_world = world_mats[mesh_node]

        if m["clusters"]:
            sid = next_id
            next_id += 1
            lines += [
                f'\tDeformer: {sid}, "Deformer::{m["name"]}_Skin", "Skin" {{',
                "\t\tVersion: 101",
                "\t\tLink_DeformAcuracy: 50",
                "\t}",
            ]
            conns.append(f'\tC: "OO",{sid},{gid}')
            for cname, indices, weights in m["clusters"]:
                cid = next_id
                next_id += 1
                bone_world = world_mats[cname]
                geom_to_bone = mat4_mul(mat4_inv_translate(bone_world), mesh_world)
                lines += [
                    f'\tDeformer: {cid}, "SubDeformer::{m["name"]}_{cname}", "Cluster" {{',
                    "\t\tVersion: 100",
                    f"\t\tIndexes: *{len(indices)} {{",
                    "\t\t\ta: " + ",".join(map(str, indices)),
                    "\t\t}",
                    f"\t\tWeights: *{len(weights)} {{",
                    "\t\t\ta: " + ",".join(f"{w:.6g}" for w in weights),
                    "\t\t}",
                    "\t\tTransform: *16 {",
                    "\t\t\ta: " + fbx_mat(geom_to_bone),
                    "\t\t}",
                    "\t\tTransformLink: *16 {",
                    "\t\t\ta: " + fbx_mat(bone_world),
                    "\t\t}",
                    "\t}",
                ]
                conns.append(f'\tC: "OO",{cid},{sid}')
                conns.append(f'\tC: "OO",{node_ids[cname]},{cid}')

    lines += ["}", "Connections:  {"] + conns + ["}", ""]
    path.write_text("\n".join(lines), encoding="utf-8")


def write_model_meta(
    path: Path,
    *,
    guid: str,
    optimize_bones,  # None to omit, else 0 or 1
    animation_type: int = 2,
    sort_hierarchy_by_name: int = 1,
    optimize_game_objects: int = 0,
    avatar_setup: int = 0,
    internal_ids=None,
):
    if internal_ids:
        table_lines = ["  internalIDToNameTable:"]
        for class_id, file_id, name in internal_ids:
            table_lines += [
                "  - first:",
                f"      {class_id}: {file_id}",
                f"    second: {name}",
            ]
        table_yaml = "\n".join(table_lines)
    else:
        table_yaml = "  internalIDToNameTable: []"

    opt_bones_line = (
        f"    optimizeBones: {optimize_bones}\n" if optimize_bones is not None else ""
    )
    meta = f"""fileFormatVersion: 2
guid: {guid}
ModelImporter:
  serializedVersion: 22200
{table_yaml}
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
    optimizeGameObjects: {optimize_game_objects}
    removeConstantScaleCurves: 1
    motionNodeName: 
    animationImportErrors: 
    animationImportWarnings: 
    animationRetargetingWarnings: 
    animationDoRetargetingWarnings: 0
    importAnimatedCustomProperties: 0
    importConstraints: 0
    animationCompression: 0
    animationRotationError: 0.5
    animationPositionError: 0.5
    animationScaleError: 0.5
    animationWrapMode: 0
    extraExposedTransformPaths: []
    extraUserProperties: []
    clipAnimations: []
    isReadable: 1
  meshes:
    lODScreenPercentages: []
    globalScale: 1
    meshCompression: 0
    addColliders: 0
    useSRGBMaterialColor: 1
    sortHierarchyByName: {sort_hierarchy_by_name}
    meshOptimizationFlags: -1
    indexFormat: 0
    secondaryUVAngleDistortion: 8
    secondaryUVAreaDistortion: 15.000001
    secondaryUVHardAngle: 88
    secondaryUVMarginMethod: 1
    secondaryUVMinLightmapResolution: 40
    secondaryUVMinObjectScale: 1
    secondaryUVPackMargin: 4
    useFileScale: 1
    strictVertexDataChecks: 0
{opt_bones_line}  tangentSpace:
    normalSmoothAngle: 60
    normalImportMode: 2
    tangentImportMode: 2
    normalCalculationMode: 4
    legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes: 0
    blendShapeNormalImportMode: 0
    normalSmoothingSource: 0
  referencedClips: []
  importAnimation: 0
  humanDescription:
    serializedVersion: 3
    human: []
    skeleton: []
    armTwist: 0.5
    foreArmTwist: 0.5
    upperLegTwist: 0.5
    lowerLegTwist: 0.5
    armStretch: 0.05
    legStretch: 0.05
    feetSpacing: 0
    globalScale: 1
    rootMotionBoneName: 
    hasTranslationDoF: 0
    hasExtraRoot: 0
    skeletonHasParents: 1
  lastHumanDescriptionAvatarSource: {{instanceID: 0}}
  autoGenerateAvatarMappingIfMissing: 1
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
    path.with_suffix(".fbx.meta").write_text(meta, encoding="utf-8")


def build_multi_subset(path: Path):
    """4 skeleton bones + 1 Null node, 3 submeshes with distinct cluster subsets.

    Four distinct orderings:
      - Hierarchy DFS:     Hips, Spine, Head, LegL
      - Alphabetical:      Head, Hips, LegL, Spine
      - FBX NodeAttribute: LegL, Head, Hips, Spine   <-- Unity optimizeBones=0 order
      - MeshA clusters:    Spine, Hips
      - MeshB clusters:    Head, LegL  (vertex 7 unweighted -> (0, 1.0) fallback)
      - MeshC clusters:    HelperNull (Null), Spine
    """
    nodes = [
        {"name": "Hips", "kind": "LimbNode", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "Spine", "kind": "LimbNode", "parent": "Hips", "pos": (0.0, 1.0, 0.0)},
        {"name": "Head", "kind": "LimbNode", "parent": "Spine", "pos": (0.0, 1.0, 0.0)},
        {"name": "LegL", "kind": "LimbNode", "parent": "Hips", "pos": (-0.6, -0.8, 0.0)},
        {"name": "HelperNull", "kind": "Null", "parent": "Hips", "pos": (0.7, 0.2, 0.0)},
        {"name": "MeshA", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "MeshB", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "MeshC", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
    ]
    skeleton_attr_order = ["LegL", "Head", "Hips", "Spine"]

    va, ta = box_geometry(0.55, 0.55, 0.0, 0.35, 0.45, 0.15)
    vb, tb = box_geometry(-0.55, 1.45, 0.0, 0.35, 0.40, 0.15)
    vc, tc = box_geometry(0.0, -0.4, 0.0, 0.25, 0.25, 0.15)

    meshes = [
        {
            "name": "MeshA",
            "verts": va,
            "tris": ta,
            "clusters": [
                ("Spine", [0, 1, 2, 3, 4, 5, 6, 7], [0.7, 0.7, 0.9, 0.9, 0.7, 0.7, 0.9, 0.9]),
                ("Hips", [0, 1, 2, 3, 4, 5, 6, 7], [0.3, 0.3, 0.1, 0.1, 0.3, 0.3, 0.1, 0.1]),
            ],
        },
        {
            "name": "MeshB",
            "verts": vb,
            "tris": tb,
            "clusters": [
                # Vertex 7 intentionally omitted from all clusters to test (boneIndex0=0, weight0=1.0)
                ("Head", [0, 1, 2, 3, 4, 5, 6], [0.8, 0.8, 1.0, 1.0, 0.8, 0.8, 1.0]),
                ("LegL", [0, 1, 4, 5], [0.2, 0.2, 0.2, 0.2]),
            ],
        },
        {
            "name": "MeshC",
            "verts": vc,
            "tris": tc,
            "clusters": [
                ("HelperNull", [0, 1, 2, 3, 4, 5, 6, 7], [0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6]),
                ("Spine", [0, 1, 2, 3, 4, 5, 6, 7], [0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4]),
            ],
        },
    ]
    write_fbx(
        path,
        nodes,
        skeleton_attr_order,
        meshes,
        {"MeshA": "MeshA", "MeshB": "MeshB", "MeshC": "MeshC"},
    )


def build_no_skeleton(path: Path):
    """Skinned mesh bound only to Null nodes (zero FbxSkeleton NodeAttributes)."""
    nodes = [
        {"name": "NullA", "kind": "Null", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "NullB", "kind": "Null", "parent": "NullA", "pos": (0.0, 1.0, 0.0)},
        {"name": "MeshNullOnly", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
    ]
    v, t = box_geometry(0.0, 0.5, 0.0, 0.25, 0.25, 0.25)
    meshes = [
        {
            "name": "MeshNullOnly",
            "verts": v,
            "tris": t,
            "clusters": [
                ("NullB", list(range(8)), [0.6] * 8),
                ("NullA", list(range(8)), [0.4] * 8),
            ],
        }
    ]
    write_fbx(path, nodes, [], meshes, {"MeshNullOnly": "MeshNullOnly"})


def build_root_bone_cases(path: Path):
    """Exercises SkinnedMeshRenderer.rootBone selection:
      - MeshDisconnected: SmallRoot (1 bone) vs BigRoot (3 bones) -> BigRoot
      - MeshTie:          TieRoot1 (2 bones) vs TieRoot2 (2 bones) -> TieRoot2 (tie picks last)
      - MeshSelf:         mesh node itself is the root bone -> rootBone is null
    """
    nodes = [
        {"name": "SmallRoot", "kind": "LimbNode", "parent": None, "pos": (-2.0, 0.0, 0.0)},
        {"name": "BigRoot", "kind": "LimbNode", "parent": None, "pos": (2.0, 0.0, 0.0)},
        {"name": "BigChildA", "kind": "LimbNode", "parent": "BigRoot", "pos": (0.0, 1.0, 0.0)},
        {"name": "BigChildB", "kind": "LimbNode", "parent": "BigChildA", "pos": (0.0, 1.0, 0.0)},
        {"name": "TieRoot1", "kind": "LimbNode", "parent": None, "pos": (-1.0, 2.0, 0.0)},
        {"name": "TieChild1", "kind": "LimbNode", "parent": "TieRoot1", "pos": (0.0, 1.0, 0.0)},
        {"name": "TieRoot2", "kind": "LimbNode", "parent": None, "pos": (1.0, 2.0, 0.0)},
        {"name": "TieChild2", "kind": "LimbNode", "parent": "TieRoot2", "pos": (0.0, 1.0, 0.0)},
        {"name": "MeshDisconnected", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "MeshTie", "kind": "Mesh", "parent": None, "pos": (0.0, 0.0, 0.0)},
        {"name": "MeshSelf", "kind": "Mesh", "parent": None, "pos": (0.0, -2.0, 0.0)},
        {"name": "SelfChild", "kind": "LimbNode", "parent": "MeshSelf", "pos": (0.0, 1.0, 0.0)},
    ]
    skel = [
        "SmallRoot", "BigRoot", "BigChildA", "BigChildB",
        "TieRoot1", "TieChild1", "TieRoot2", "TieChild2", "SelfChild",
    ]
    v, t = box_geometry(0.0, 0.5, 0.0, 0.25, 0.25, 0.25)
    meshes = [
        {
            "name": "MeshDisconnected",
            "verts": v,
            "tris": t,
            "clusters": [
                ("SmallRoot", [0, 1], [1.0, 1.0]),
                ("BigChildB", [2, 3], [1.0, 1.0]),
                ("BigRoot", [4, 5], [1.0, 1.0]),
                ("BigChildA", [6, 7], [1.0, 1.0]),
            ],
        },
        {
            "name": "MeshTie",
            "verts": v,
            "tris": t,
            "clusters": [
                ("TieRoot1", [0, 1], [1.0, 1.0]),
                ("TieChild1", [2, 3], [1.0, 1.0]),
                ("TieRoot2", [4, 5], [1.0, 1.0]),
                ("TieChild2", [6, 7], [1.0, 1.0]),
            ],
        },
        {
            "name": "MeshSelf",
            "verts": v,
            "tris": t,
            "clusters": [
                ("SelfChild", [0, 1, 2, 3], [1.0] * 4),
                ("MeshSelf", [4, 5, 6, 7], [1.0] * 4),
            ],
        },
    ]
    write_fbx(
        path,
        nodes,
        skel,
        meshes,
        {
            "MeshDisconnected": "MeshDisconnected",
            "MeshTie": "MeshTie",
            "MeshSelf": "MeshSelf",
        },
    )


def write_unpacked_prefab(fbx_guid: str):
    """Writes an unpacked Unity YAML prefab referencing MultiSubset_OptOff.fbx submeshes
    (MeshA and MeshB) with full 4-bone skeleton m_Bones = [LegL, Head, Hips, Spine].
    """
    # Transform fileIDs:
    #   Root:  4000001 (GO 1000001)
    #   Hips:  4000002 (GO 1000002) pos (0, 0, 0)
    #   Spine: 4000003 (GO 1000003) pos (0, 1, 0)
    #   Head:  4000004 (GO 1000004) pos (0, 1, 0)
    #   LegL:  4000005 (GO 1000005) pos (0.6, -0.8, 0)   [FBX -0.6 -> Unity +0.6 X]
    #   PartA: 4000006 (GO 1000006) SMR -> MeshA (fileID 4300000)
    #   PartB: 4000007 (GO 1000007) SMR -> MeshB (fileID 4300002)
    yaml = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &1000001
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000001}}
  m_Layer: 0
  m_Name: UnpackedMultiMesh
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000001
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000001}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children:
  - {{fileID: 4000002}}
  - {{fileID: 4000006}}
  - {{fileID: 4000007}}
  m_Father: {{fileID: 0}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!1 &1000002
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000002}}
  m_Layer: 0
  m_Name: Hips
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000002
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000002}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children:
  - {{fileID: 4000003}}
  - {{fileID: 4000005}}
  m_Father: {{fileID: 4000001}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!1 &1000003
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000003}}
  m_Layer: 0
  m_Name: Spine
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000003
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000003}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 1, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children:
  - {{fileID: 4000004}}
  m_Father: {{fileID: 4000002}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!1 &1000004
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000004}}
  m_Layer: 0
  m_Name: Head
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000004
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000004}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 1, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 4000003}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!1 &1000005
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000005}}
  m_Layer: 0
  m_Name: LegL
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000005
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000005}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0.6, y: -0.8, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 4000002}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!1 &1000006
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000006}}
  - component: {{fileID: 13700006}}
  m_Layer: 0
  m_Name: PartA
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000006
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000006}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 4000001}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!137 &13700006
SkinnedMeshRenderer:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000006}}
  m_Enabled: 1
  m_CastShadows: 0
  m_ReceiveShadows: 0
  m_DynamicOccludee: 1
  m_StaticShadowCaster: 0
  m_MotionVectors: 1
  m_LightProbeUsage: 0
  m_ReflectionProbeUsage: 0
  m_RayTracingMode: 0
  m_RayTraceProcedural: 0
  m_RenderingLayerMask: 1
  m_RendererPriority: 0
  m_Materials:
  - {{fileID: 10303, guid: 0000000000000000f000000000000000, type: 0}}
  m_StaticBatchInfo:
    firstSubMesh: 0
    subMeshCount: 0
  m_StaticBatchRoot: {{fileID: 0}}
  m_ProbeAnchor: {{fileID: 0}}
  m_LightProbeVolumeOverride: {{fileID: 0}}
  m_ScaleInLightmap: 1
  m_ReceiveGI: 1
  m_PreserveUVs: 0
  m_IgnoreNormalsForChartDetection: 0
  m_ImportantGI: 0
  m_StitchLightmapSeams: 1
  m_SelectedEditorRenderState: 3
  m_MinimumChartSize: 4
  m_AutoUVMaxDistance: 0.5
  m_AutoUVMaxAngle: 89
  m_LightmapParameters: {{fileID: 0}}
  m_SortingLayerID: 0
  m_SortingLayer: 0
  m_SortingOrder: 0
  serializedVersion: 2
  m_Quality: 0
  m_UpdateWhenOffscreen: 1
  m_SkinnedMotionVectors: 1
  m_Mesh: {{fileID: {MESH_A_FILE_ID}, guid: {fbx_guid}, type: 3}}
  m_Bones:
  - {{fileID: 4000005}}
  - {{fileID: 4000004}}
  - {{fileID: 4000002}}
  - {{fileID: 4000003}}
  m_BlendShapeWeights: []
  m_RootBone: {{fileID: 4000002}}
  m_AABB:
    m_Center: {{x: 0, y: 0.5, z: 0}}
    m_Extent: {{x: 1, y: 1, z: 1}}
  m_DirtyAABB: 0
--- !u!1 &1000007
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 4000007}}
  - component: {{fileID: 13700007}}
  m_Layer: 0
  m_Name: PartB
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &4000007
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000007}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 4000001}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!137 &13700007
SkinnedMeshRenderer:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 1000007}}
  m_Enabled: 1
  m_CastShadows: 0
  m_ReceiveShadows: 0
  m_DynamicOccludee: 1
  m_StaticShadowCaster: 0
  m_MotionVectors: 1
  m_LightProbeUsage: 0
  m_ReflectionProbeUsage: 0
  m_RayTracingMode: 0
  m_RayTraceProcedural: 0
  m_RenderingLayerMask: 1
  m_RendererPriority: 0
  m_Materials:
  - {{fileID: 10303, guid: 0000000000000000f000000000000000, type: 0}}
  m_StaticBatchInfo:
    firstSubMesh: 0
    subMeshCount: 0
  m_StaticBatchRoot: {{fileID: 0}}
  m_ProbeAnchor: {{fileID: 0}}
  m_LightProbeVolumeOverride: {{fileID: 0}}
  m_ScaleInLightmap: 1
  m_ReceiveGI: 1
  m_PreserveUVs: 0
  m_IgnoreNormalsForChartDetection: 0
  m_ImportantGI: 0
  m_StitchLightmapSeams: 1
  m_SelectedEditorRenderState: 3
  m_MinimumChartSize: 4
  m_AutoUVMaxDistance: 0.5
  m_AutoUVMaxAngle: 89
  m_LightmapParameters: {{fileID: 0}}
  m_SortingLayerID: 0
  m_SortingLayer: 0
  m_SortingOrder: 0
  serializedVersion: 2
  m_Quality: 0
  m_UpdateWhenOffscreen: 1
  m_SkinnedMotionVectors: 1
  m_Mesh: {{fileID: {MESH_B_FILE_ID}, guid: {fbx_guid}, type: 3}}
  m_Bones:
  - {{fileID: 4000005}}
  - {{fileID: 4000004}}
  - {{fileID: 4000002}}
  - {{fileID: 4000003}}
  m_BlendShapeWeights: []
  m_RootBone: {{fileID: 4000002}}
  m_AABB:
    m_Center: {{x: 0, y: 1.5, z: 0}}
    m_Extent: {{x: 1, y: 1, z: 1}}
  m_DirtyAABB: 0
"""
    PREFAB.write_text(yaml, encoding="utf-8")
    prefab_meta = f"""fileFormatVersion: 2
guid: {guid_for("UnpackedMultiMesh.prefab")}
PrefabImporter:
  externalObjects: {{}}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""
    PREFAB.with_suffix(".prefab.meta").write_text(prefab_meta, encoding="utf-8")


def main():
    MODELS.mkdir(parents=True, exist_ok=True)

    opt_off_guid = guid_for("MultiSubset_OptOff")
    variants = [
        ("MultiSubset_OptOff", build_multi_subset, dict(
            guid=opt_off_guid, optimize_bones=0, animation_type=2, sort_hierarchy_by_name=1,
            internal_ids=[(43, MESH_A_FILE_ID, "MeshA"), (43, MESH_B_FILE_ID, "MeshB")],
        )),
        ("MultiSubset_OptOn", build_multi_subset, dict(
            guid=guid_for("MultiSubset_OptOn"), optimize_bones=1, animation_type=2,
        )),
        ("MultiSubset_Omitted", build_multi_subset, dict(
            guid=guid_for("MultiSubset_Omitted"), optimize_bones=None, animation_type=2,
        )),
        ("MultiSubset_OptOff_Humanoid", build_multi_subset, dict(
            guid=guid_for("MultiSubset_OptOff_Humanoid"), optimize_bones=0, animation_type=3,
        )),
        ("MultiSubset_OptOff_Legacy", build_multi_subset, dict(
            guid=guid_for("MultiSubset_OptOff_Legacy"), optimize_bones=0, animation_type=1,
        )),
        ("MultiSubset_OptOff_NoSort", build_multi_subset, dict(
            guid=guid_for("MultiSubset_OptOff_NoSort"), optimize_bones=0, animation_type=2,
            sort_hierarchy_by_name=0,
        )),
        ("MultiSubset_OptOff_OptGO", build_multi_subset, dict(
            guid=guid_for("MultiSubset_OptOff_OptGO"), optimize_bones=0, animation_type=2,
            optimize_game_objects=1, avatar_setup=1,
        )),
        ("NoSkel_OptOff", build_no_skeleton, dict(
            guid=guid_for("NoSkel_OptOff"), optimize_bones=0, animation_type=2,
        )),
        ("NoSkel_OptOn", build_no_skeleton, dict(
            guid=guid_for("NoSkel_OptOn"), optimize_bones=1, animation_type=2,
        )),
        ("RootBone_OptOn", build_root_bone_cases, dict(
            guid=guid_for("RootBone_OptOn"), optimize_bones=1, animation_type=2,
        )),
    ]

    for name, builder, meta_kwargs in variants:
        fbx = MODELS / f"{name}.fbx"
        builder(fbx)
        write_model_meta(fbx, **meta_kwargs)

    write_unpacked_prefab(opt_off_guid)
    print(f"wrote {len(variants)} models and {PREFAB.name}")


if __name__ == "__main__":
    main()
