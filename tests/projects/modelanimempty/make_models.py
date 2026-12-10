"""Writes synthetic ASCII FBX 7.4 models for empty AnimationCurveNode parity testing.

    python3 tests/projects/modelanimempty/make_models.py

Models written to Assets/Resources/Models:
- ChannelsGenericOff, ChannelsGenericReduced, ChannelsGenericOptimal, ChannelsGenericRemoveConstScale,
  ChannelsLegacyOff, ChannelsLegacyOptimal, ChannelsLegacyRemoveConstScale (copies of one FBX whose
  .meta files vary animationType, compression, and removeConstantScaleCurves):
    Driver          keyed moving Lcl Translation (0..1 s)
    EmptyMatch      empty AnimationCurveNodes (0 curves) on T/R/S, defaults matching rest pose
    EmptyDiffer     empty AnimationCurveNodes (0 curves) on T/R/S, defaults differing from rest pose
    ZeroKeyCurves   AnimationCurveNodes on T/R/S with connected 0-key AnimationCurves
    OutOfSpan       Lcl Translation curves whose keyframes lie strictly outside the take span (2..3 s)
    SingleAxisConst Lcl Translation curve node with only d|X keyed (constant) and d|Y default != rest
    SingleAxisVary  Lcl Rotation curve node with only d|Y keyed (0 -> 45 deg)
    SingleAxisScale Lcl Scaling curve node with only d|X keyed (constant 2.0 != rest 1.0)
    ConstMatch      2-key constant curves on T/R/S matching rest pose (control)
    ConstDiffer     1-key constant curves on T/R/S differing from rest pose (control)
    Unanimated      no AnimationCurveNodes at all (control)
- TargetRig:
    Same bone names as Channels* with shifted rest positions, rotations, and scales for runtime playback.
- MultiLayer:
    2-layer AnimStack testing empty/0-key/keyed combinations across BaseLayer and Layer2.
- Pivoted:
    Nodes with a non-zero RotationPivot and either empty AnimationCurveNodes, keyed rotation, or none.
- Extras:
    BlendShape channels (DeformPercent: empty curve node, 0-key curve, keyed curve) and user properties.
- HumanMaskNone, HumanMaskModel:
    Minimal humanoid rig with ExtraEmpty (empty curve nodes) and ExtraKeyed (keyed translation).
- AllEmptyTake:
    Single take where every AnimationCurveNode has 0 connected AnimationCurves.
"""
import os

PROBE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(PROBE, 'Assets', 'Resources', 'Models')
KTIME = 46186158000  # FBX time units per second (30 fps)


class FbxBuilder:
    def __init__(self, take_name='Take 001', start=0, stop=KTIME):
        self.ids = iter(range(1000, 100000))
        self.objects = []
        self.conns = []
        self.counts = {}
        self.take_name = take_name
        self.start = start
        self.stop = stop

    def count(self, kind):
        self.counts[kind] = self.counts.get(kind, 0) + 1

    def add_node(self, name, parent, translation=(0, 0, 0), rotation=(0, 0, 0), scale=(1, 1, 1),
                 attr='Skeleton', pivot=None, user_props=()):
        mid = next(self.ids)
        kind = 'LimbNode' if attr == 'Skeleton' else ('Mesh' if attr == 'Mesh' else 'Null')
        extra = ''
        if attr == 'Skeleton':
            extra += '\n\t\t\tP: "DefaultAttributeIndex", "int", "Integer", "",0'
        if pivot is not None:
            extra += f'\n\t\t\tP: "RotationPivot", "Vector3D", "Vector", "",{pivot[0]},{pivot[1]},{pivot[2]}'
        for pname, pval in user_props:
            extra += f'\n\t\t\tP: "{pname}", "Number", "", "A+U",{pval}'
        self.objects.append(f'''\tModel: {mid}, "Model::{name}", "{kind}" {{
\t\tVersion: 232
\t\tProperties70:  {{
\t\t\tP: "Lcl Translation", "Lcl Translation", "", "A",{translation[0]},{translation[1]},{translation[2]}
\t\t\tP: "Lcl Rotation", "Lcl Rotation", "", "A",{rotation[0]},{rotation[1]},{rotation[2]}
\t\t\tP: "Lcl Scaling", "Lcl Scaling", "", "A",{scale[0]},{scale[1]},{scale[2]}{extra}
\t\t}}
\t\tShading: Y
\t\tCulling: "CullingOff"
\t}}''')
        self.count('Model')
        self.conns.append(f'\tC: "OO",{mid},{parent}')
        if attr in ('Skeleton', 'Null'):
            aid = next(self.ids)
            self.objects.append(f'''\tNodeAttribute: {aid}, "NodeAttribute::", "{kind}" {{
\t\tTypeFlags: "{attr}"
\t}}''')
            self.count('NodeAttribute')
            self.conns.append(f'\tC: "OO",{aid},{mid}')
        return mid

    def add_anim_stack_and_layers(self, layer_names=('BaseLayer',)):
        stack = next(self.ids)
        self.objects.append(f'''\tAnimationStack: {stack}, "AnimStack::{self.take_name}", "" {{
\t\tProperties70:  {{
\t\t\tP: "LocalStart", "KTime", "Time", "",{self.start}
\t\t\tP: "LocalStop", "KTime", "Time", "",{self.stop}
\t\t\tP: "ReferenceStart", "KTime", "Time", "",{self.start}
\t\t\tP: "ReferenceStop", "KTime", "Time", "",{self.stop}
\t\t}}
\t}}''')
        self.count('AnimationStack')
        layers = []
        for lname in layer_names:
            lid = next(self.ids)
            self.objects.append(f'\tAnimationLayer: {lid}, "AnimLayer::{lname}", "" {{\n\t}}')
            self.count('AnimationLayer')
            self.conns.append(f'\tC: "OO",{lid},{stack}')
            layers.append(lid)
        return stack, layers

    def add_curve(self, times, values, default=0.0):
        cid = next(self.ids)
        n = len(times)
        if n == 0:
            self.objects.append(f'''\tAnimationCurve: {cid}, "AnimCurve::", "" {{
\t\tDefault: {default}
\t\tKeyVer: 4009
\t\tKeyTime: *0 {{
\t\t\ta: 
\t\t}}
\t\tKeyValueFloat: *0 {{
\t\t\ta: 
\t\t}}
\t\tKeyAttrFlags: *0 {{
\t\t\ta: 
\t\t}}
\t\tKeyAttrDataFloat: *0 {{
\t\t\ta: 
\t\t}}
\t\tKeyAttrRefCount: *0 {{
\t\t\ta: 
\t\t}}
\t}}''')
        else:
            t_str = ','.join(str(t) for t in times)
            v_str = ','.join(str(v) for v in values)
            self.objects.append(f'''\tAnimationCurve: {cid}, "AnimCurve::", "" {{
\t\tDefault: {default}
\t\tKeyVer: 4009
\t\tKeyTime: *{n} {{
\t\t\ta: {t_str}
\t\t}}
\t\tKeyValueFloat: *{n} {{
\t\t\ta: {v_str}
\t\t}}
\t\tKeyAttrFlags: *1 {{
\t\t\ta: 8456
\t\t}}
\t\tKeyAttrDataFloat: *4 {{
\t\t\ta: 0,0,218434821,0
\t\t}}
\t\tKeyAttrRefCount: *1 {{
\t\t\ta: {n}
\t\t}}
\t}}''')
        self.count('AnimationCurve')
        return cid

    def add_curve_node(self, layer, target_id, prop, channels, defaults, curves_by_channel=None):
        """Creates an AnimationCurveNode connected to `target_id`.`prop` on `layer`.

        `curves_by_channel`: optional dict mapping channel name -> (times, values).
        Pass None or {} for an empty AnimationCurveNode (0 connected AnimationCurves).
        """
        cn = next(self.ids)
        props = '\n'.join(f'\t\t\tP: "d|{c}", "Number", "", "A",{v}' for c, v in zip(channels, defaults))
        self.objects.append(f'''\tAnimationCurveNode: {cn}, "AnimCurveNode::{prop}", "" {{
\t\tProperties70:  {{
{props}
\t\t}}
\t}}''')
        self.count('AnimationCurveNode')
        self.conns.append(f'\tC: "OO",{cn},{layer}')
        self.conns.append(f'\tC: "OP",{cn},{target_id}, "{prop}"')
        if curves_by_channel:
            channel_defaults = dict(zip(channels, defaults))
            for c, (times, values) in curves_by_channel.items():
                default = values[0] if values else channel_defaults.get(c, 0.0)
                cid = self.add_curve(times, values, default=default)
                self.conns.append(f'\tC: "OP",{cid},{cn}, "d|{c}"')
        return cn

    def build(self):
        definitions = '\n'.join(
            f'\tObjectType: "{k}" {{\n\t\tCount: {v}\n\t}}' for k, v in self.counts.items()
        )
        return f'''; FBX 7.4.0 project file
FBXHeaderExtension:  {{
\tFBXHeaderVersion: 1003
\tFBXVersion: 7400
\tCreator: "Unbound modelanimempty probe"
}}
GlobalSettings:  {{
\tVersion: 1000
\tProperties70:  {{
\t\tP: "UpAxis", "int", "Integer", "",1
\t\tP: "UpAxisSign", "int", "Integer", "",1
\t\tP: "FrontAxis", "int", "Integer", "",2
\t\tP: "FrontAxisSign", "int", "Integer", "",1
\t\tP: "CoordAxis", "int", "Integer", "",0
\t\tP: "CoordAxisSign", "int", "Integer", "",1
\t\tP: "OriginalUpAxis", "int", "Integer", "",1
\t\tP: "OriginalUpAxisSign", "int", "Integer", "",1
\t\tP: "UnitScaleFactor", "double", "Number", "",1
\t\tP: "OriginalUnitScaleFactor", "double", "Number", "",1
\t\tP: "TimeMode", "enum", "", "",6
\t\tP: "TimeSpanStart", "KTime", "Time", "",{self.start}
\t\tP: "TimeSpanStop", "KTime", "Time", "",{self.stop}
\t\tP: "CustomFrameRate", "double", "Number", "",-1
\t}}
}}
Definitions:  {{
\tVersion: 100
\tCount: {sum(self.counts.values())}
{definitions}
}}
Objects:  {{
{chr(10).join(self.objects)}
}}
Connections:  {{
{chr(10).join(self.conns)}
}}
Takes:  {{
\tCurrent: "{self.take_name}"
\tTake: "{self.take_name}" {{
\t\tFileName: "Take_001.tak"
\t\tLocalTime: {self.start},{self.stop}
\t\tReferenceTime: {self.start},{self.stop}
\t}}
}}
'''


def build_channels():
    fbx = FbxBuilder()
    _, [layer] = fbx.add_anim_stack_and_layers()

    rig = fbx.add_node('Rig', 0, attr='Null')
    driver = fbx.add_node('Driver', rig, (0, 0, 0), (0, 0, 0), (1, 1, 1))
    fbx.add_curve_node(layer, driver, 'Lcl Translation', 'XYZ', (0, 0, 0), {
        'X': ([0, KTIME], [0, 100]),
        'Y': ([0, KTIME], [0, 0]),
        'Z': ([0, KTIME], [0, 0]),
    })

    # Case A1: empty AnimationCurveNodes (0 curves) matching rest pose.
    empty_match = fbx.add_node('EmptyMatch', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, empty_match, 'Lcl Translation', 'XYZ', (10, 20, 30))
    fbx.add_curve_node(layer, empty_match, 'Lcl Rotation', 'XYZ', (0, 15, 0))
    fbx.add_curve_node(layer, empty_match, 'Lcl Scaling', 'XYZ', (1, 1, 1))

    # Case A2: empty AnimationCurveNodes (0 curves) differing from rest pose.
    empty_differ = fbx.add_node('EmptyDiffer', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, empty_differ, 'Lcl Translation', 'XYZ', (500, 600, 700))
    fbx.add_curve_node(layer, empty_differ, 'Lcl Rotation', 'XYZ', (45, 90, 0))
    fbx.add_curve_node(layer, empty_differ, 'Lcl Scaling', 'XYZ', (2, 3, 4))

    # Case B1: connected AnimationCurves with 0 keyframes.
    zero_key = fbx.add_node('ZeroKeyCurves', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, zero_key, 'Lcl Translation', 'XYZ', (10, 20, 30),
                       {'X': ([], []), 'Y': ([], []), 'Z': ([], [])})
    fbx.add_curve_node(layer, zero_key, 'Lcl Rotation', 'XYZ', (0, 15, 0),
                       {'X': ([], []), 'Y': ([], []), 'Z': ([], [])})
    fbx.add_curve_node(layer, zero_key, 'Lcl Scaling', 'XYZ', (1, 1, 1),
                       {'X': ([], []), 'Y': ([], []), 'Z': ([], [])})

    # Case B2: keyed curves strictly outside the take span (2..3 s vs 0..1 s).
    out_of_span = fbx.add_node('OutOfSpan', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, out_of_span, 'Lcl Translation', 'XYZ', (10, 20, 30), {
        'X': ([2 * KTIME, 3 * KTIME], [50, 80]),
        'Y': ([2 * KTIME, 3 * KTIME], [20, 20]),
        'Z': ([2 * KTIME, 3 * KTIME], [30, 30]),
    })

    # Case C1: only d|X has a constant 2-key curve; d|Y default differs from rest Y=20.
    single_const = fbx.add_node('SingleAxisConst', rig, (10, 20, 30), (0, 0, 0), (1, 1, 1))
    fbx.add_curve_node(layer, single_const, 'Lcl Translation', 'XYZ', (10, 999, 30), {
        'X': ([0, KTIME], [10, 10]),
    })

    # Case C2: only d|Y has a varying 2-key rotation curve; d|X default differs from rest X=10.
    single_vary = fbx.add_node('SingleAxisVary', rig, (0, 0, 0), (10, 0, 0), (1, 1, 1))
    fbx.add_curve_node(layer, single_vary, 'Lcl Rotation', 'XYZ', (85, 0, 0), {
        'Y': ([0, KTIME], [0, 45]),
    })

    # Case C3: only d|X has a 1-key constant scale curve differing from rest 1.0.
    single_scale = fbx.add_node('SingleAxisScale', rig, (0, 0, 0), (0, 0, 0), (1, 1, 1))
    fbx.add_curve_node(layer, single_scale, 'Lcl Scaling', 'XYZ', (2, 1, 1), {
        'X': ([0], [2]),
    })

    # Case D1: 2-key constant curves matching rest pose (control).
    const_match = fbx.add_node('ConstMatch', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, const_match, 'Lcl Translation', 'XYZ', (10, 20, 30), {
        'X': ([0, KTIME], [10, 10]), 'Y': ([0, KTIME], [20, 20]), 'Z': ([0, KTIME], [30, 30]),
    })
    fbx.add_curve_node(layer, const_match, 'Lcl Rotation', 'XYZ', (0, 15, 0), {
        'X': ([0, KTIME], [0, 0]), 'Y': ([0, KTIME], [15, 15]), 'Z': ([0, KTIME], [0, 0]),
    })
    fbx.add_curve_node(layer, const_match, 'Lcl Scaling', 'XYZ', (1, 1, 1), {
        'X': ([0, KTIME], [1, 1]), 'Y': ([0, KTIME], [1, 1]), 'Z': ([0, KTIME], [1, 1]),
    })

    # Case D2: 1-key constant curves differing from rest pose (control).
    const_differ = fbx.add_node('ConstDiffer', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))
    fbx.add_curve_node(layer, const_differ, 'Lcl Translation', 'XYZ', (40, 50, 60), {
        'X': ([0], [40]), 'Y': ([0], [50]), 'Z': ([0], [60]),
    })
    fbx.add_curve_node(layer, const_differ, 'Lcl Rotation', 'XYZ', (0, 30, 0), {
        'X': ([0], [0]), 'Y': ([0], [30]), 'Z': ([0], [0]),
    })
    fbx.add_curve_node(layer, const_differ, 'Lcl Scaling', 'XYZ', (2, 2, 2), {
        'X': ([0], [2]), 'Y': ([0], [2]), 'Z': ([0], [2]),
    })

    # Case D3: completely unanimated control.
    fbx.add_node('Unanimated', rig, (10, 20, 30), (0, 15, 0), (1, 1, 1))

    return fbx.build()


def build_target_rig():
    """Second rig with the same bone names as Channels* but shifted rest transforms."""
    fbx = FbxBuilder()
    rig = fbx.add_node('Rig', 0, attr='Null')
    names = [
        'Driver', 'EmptyMatch', 'EmptyDiffer', 'ZeroKeyCurves', 'OutOfSpan',
        'SingleAxisConst', 'SingleAxisVary', 'SingleAxisScale',
        'ConstMatch', 'ConstDiffer', 'Unanimated',
    ]
    for i, name in enumerate(names):
        fbx.add_node(name, rig, (200 + i * 10, 300, 400), (0, 35, 0), (1.5, 1.5, 1.5))
    return fbx.build()


def build_multilayer():
    fbx = FbxBuilder()
    _, [layer0, layer1] = fbx.add_anim_stack_and_layers(('BaseLayer', 'Layer2'))
    rig = fbx.add_node('Rig', 0, attr='Null')

    driver = fbx.add_node('Driver', rig, (0, 0, 0))
    fbx.add_curve_node(layer0, driver, 'Lcl Translation', 'XYZ', (0, 0, 0), {
        'X': ([0, KTIME], [0, 100]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })

    # Layer 0 empty curve node, Layer 1 keyed.
    e_then_k = fbx.add_node('EmptyThenKeyed', rig, (10, 0, 0))
    fbx.add_curve_node(layer0, e_then_k, 'Lcl Translation', 'XYZ', (10, 0, 0))
    fbx.add_curve_node(layer1, e_then_k, 'Lcl Translation', 'XYZ', (10, 0, 0), {
        'X': ([0, KTIME], [10, 50]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })

    # Layer 0 keyed, Layer 1 empty curve node.
    k_then_e = fbx.add_node('KeyedThenEmpty', rig, (10, 0, 0))
    fbx.add_curve_node(layer0, k_then_e, 'Lcl Translation', 'XYZ', (10, 0, 0), {
        'X': ([0, KTIME], [10, 50]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })
    fbx.add_curve_node(layer1, k_then_e, 'Lcl Translation', 'XYZ', (10, 0, 0))

    # Both layers have empty curve nodes (0 curves).
    both_e = fbx.add_node('EmptyBothLayers', rig, (10, 20, 30))
    fbx.add_curve_node(layer0, both_e, 'Lcl Translation', 'XYZ', (10, 20, 30))
    fbx.add_curve_node(layer1, both_e, 'Lcl Translation', 'XYZ', (10, 20, 30))

    # Layer 0 0-key curve, Layer 1 keyed.
    z_then_k = fbx.add_node('ZeroKeyThenKeyed', rig, (10, 0, 0))
    fbx.add_curve_node(layer0, z_then_k, 'Lcl Translation', 'XYZ', (10, 0, 0),
                       {'X': ([], []), 'Y': ([], []), 'Z': ([], [])})
    fbx.add_curve_node(layer1, z_then_k, 'Lcl Translation', 'XYZ', (10, 0, 0), {
        'X': ([0, KTIME], [10, 60]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })

    # Multi-layer custom user property: Layer 0 0-key, Layer 1 keyed.
    user_ml = fbx.add_node('UserMultiLayer', rig, (0, 0, 0), user_props=[('CustomVal', 0)])
    fbx.add_curve_node(layer0, user_ml, 'CustomVal', ['CustomVal'], [0], {'CustomVal': ([], [])})
    fbx.add_curve_node(layer1, user_ml, 'CustomVal', ['CustomVal'], [0], {'CustomVal': ([0, KTIME], [2, 8])})

    return fbx.build()


def build_pivoted():
    fbx = FbxBuilder()
    _, [layer] = fbx.add_anim_stack_and_layers()
    rig = fbx.add_node('Rig', 0, attr='Null')

    driver = fbx.add_node('Driver', rig, (0, 0, 0))
    fbx.add_curve_node(layer, driver, 'Lcl Translation', 'XYZ', (0, 0, 0), {
        'X': ([0, KTIME], [0, 100]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })

    # Pivoted node with ONLY empty AnimationCurveNodes.
    p_empty = fbx.add_node('PivotEmpty', rig, (10, 20, 30), (0, 0, 0), (1, 1, 1), pivot=(50, 0, 0))
    fbx.add_curve_node(layer, p_empty, 'Lcl Translation', 'XYZ', (10, 20, 30))
    fbx.add_curve_node(layer, p_empty, 'Lcl Rotation', 'XYZ', (0, 0, 0))

    # Pivoted node with keyed rotation and no translation curve.
    p_rot = fbx.add_node('PivotKeyedRot', rig, (10, 20, 30), (0, 0, 0), (1, 1, 1), pivot=(50, 0, 0))
    fbx.add_curve_node(layer, p_rot, 'Lcl Rotation', 'XYZ', (0, 0, 0), {
        'Y': ([0, KTIME], [0, 90]),
    })

    # Pivoted node with no AnimationCurveNodes at all.
    fbx.add_node('PivotNone', rig, (10, 20, 30), (0, 0, 0), (1, 1, 1), pivot=(50, 0, 0))

    return fbx.build()


def build_extras():
    fbx = FbxBuilder()
    _, [layer] = fbx.add_anim_stack_and_layers()
    rig = fbx.add_node('Rig', 0, attr='Null')

    driver = fbx.add_node('Driver', rig, (0, 0, 0), user_props=[
        ('UserEmpty', 1), ('UserZeroKey', 2), ('UserKeyed', 3),
    ])
    fbx.add_curve_node(layer, driver, 'Lcl Translation', 'XYZ', (0, 0, 0), {
        'X': ([0, KTIME], [0, 100]), 'Y': ([0, KTIME], [0, 0]), 'Z': ([0, KTIME], [0, 0]),
    })
    fbx.add_curve_node(layer, driver, 'UserEmpty', ['UserEmpty'], [1])
    fbx.add_curve_node(layer, driver, 'UserZeroKey', ['UserZeroKey'], [2], {'UserZeroKey': ([], [])})
    fbx.add_curve_node(layer, driver, 'UserKeyed', ['UserKeyed'], [3], {'UserKeyed': ([0, KTIME], [3, 9])})

    # Mesh with three blendshape channels: empty curve node, 0-key curve, keyed curve.
    mesh_node = fbx.add_node('MorphMesh', rig, (0, 0, 0), attr='Mesh')
    geom_id = next(fbx.ids)
    fbx.objects.append(f'''\tGeometry: {geom_id}, "Geometry::MorphMesh", "Mesh" {{
\t\tVertices: *9 {{
\t\t\ta: 0,0,0,100,0,0,0,100,0
\t\t}}
\t\tPolygonVertexIndex: *3 {{
\t\t\ta: 0,1,-3
\t\t}}
\t\tGeometryVersion: 124
\t}}''')
    fbx.count('Geometry')
    fbx.conns.append(f'\tC: "OO",{geom_id},{mesh_node}')

    bs_id = next(fbx.ids)
    fbx.objects.append(f'''\tDeformer: {bs_id}, "Deformer::BlendShape", "BlendShape" {{
\t\tVersion: 100
\t}}''')
    fbx.count('Deformer')
    fbx.conns.append(f'\tC: "OO",{bs_id},{geom_id}')

    for sname, mode in (('ShapeEmpty', 'empty'), ('ShapeZeroKey', 'zerokey'), ('ShapeKeyed', 'keyed')):
        ch_id = next(fbx.ids)
        fbx.objects.append(f'''\tDeformer: {ch_id}, "SubDeformer::{sname}", "BlendShapeChannel" {{
\t\tVersion: 100
\t\tDeformPercent: 0
\t\tFullWeights: *1 {{
\t\t\ta: 100
\t\t}}
\t}}''')
        fbx.count('Deformer')
        fbx.conns.append(f'\tC: "OO",{ch_id},{bs_id}')

        sh_id = next(fbx.ids)
        fbx.objects.append(f'''\tGeometry: {sh_id}, "Geometry::{sname}", "Shape" {{
\t\tVersion: 100
\t\tIndexes: *1 {{
\t\t\ta: 0
\t\t}}
\t\tVertices: *3 {{
\t\t\ta: 0,10,0
\t\t}}
\t\tNormals: *3 {{
\t\t\ta: 0,0,0
\t\t}}
\t}}''')
        fbx.count('Geometry')
        fbx.conns.append(f'\tC: "OO",{sh_id},{ch_id}')

        if mode == 'empty':
            fbx.add_curve_node(layer, ch_id, 'DeformPercent', ['DeformPercent'], [0])
        elif mode == 'zerokey':
            fbx.add_curve_node(layer, ch_id, 'DeformPercent', ['DeformPercent'], [0],
                               {'DeformPercent': ([], [])})
        else:
            fbx.add_curve_node(layer, ch_id, 'DeformPercent', ['DeformPercent'], [0],
                               {'DeformPercent': ([0, KTIME], [0, 100])})

    return fbx.build()


def build_humanoid():
    fbx = FbxBuilder()
    _, [layer] = fbx.add_anim_stack_and_layers()
    rig = fbx.add_node('Rig', 0, attr='Null')

    hips = fbx.add_node('Hips', rig, (0, 100, 0))
    spine = fbx.add_node('Spine', hips, (0, 15, 0))
    chest = fbx.add_node('Chest', spine, (0, 15, 0))
    neck = fbx.add_node('Neck', chest, (0, 15, 0))
    head = fbx.add_node('Head', neck, (0, 15, 0))

    l_uleg = fbx.add_node('LeftUpperLeg', hips, (10, -5, 0))
    l_lleg = fbx.add_node('LeftLowerLeg', l_uleg, (0, -45, 0))
    fbx.add_node('LeftFoot', l_lleg, (0, -45, 0))

    r_uleg = fbx.add_node('RightUpperLeg', hips, (-10, -5, 0))
    r_lleg = fbx.add_node('RightLowerLeg', r_uleg, (0, -45, 0))
    fbx.add_node('RightFoot', r_lleg, (0, -45, 0))

    l_uarm = fbx.add_node('LeftUpperArm', chest, (20, 10, 0))
    l_larm = fbx.add_node('LeftLowerArm', l_uarm, (25, 0, 0))
    fbx.add_node('LeftHand', l_larm, (25, 0, 0))

    r_uarm = fbx.add_node('RightUpperArm', chest, (-20, 10, 0))
    r_larm = fbx.add_node('RightLowerArm', r_uarm, (-25, 0, 0))
    fbx.add_node('RightHand', r_larm, (-25, 0, 0))

    # Animate hips & head so the humanoid clip is non-empty.
    fbx.add_curve_node(layer, hips, 'Lcl Translation', 'XYZ', (0, 100, 0), {
        'X': ([0, KTIME], [0, 0]), 'Y': ([0, KTIME], [100, 110]), 'Z': ([0, KTIME], [0, 0]),
    })
    fbx.add_curve_node(layer, head, 'Lcl Rotation', 'XYZ', (0, 0, 0), {
        'X': ([0, KTIME], [0, 0]), 'Y': ([0, KTIME], [0, 30]), 'Z': ([0, KTIME], [0, 0]),
    })

    # Non-humanoid extra bones: one with empty curve nodes, one with keyed translation.
    extra_empty = fbx.add_node('ExtraEmpty', spine, (30, 0, 0))
    fbx.add_curve_node(layer, extra_empty, 'Lcl Translation', 'XYZ', (30, 0, 0))
    fbx.add_curve_node(layer, extra_empty, 'Lcl Rotation', 'XYZ', (0, 0, 0))
    fbx.add_curve_node(layer, extra_empty, 'Lcl Scaling', 'XYZ', (1, 1, 1))

    extra_keyed = fbx.add_node('ExtraKeyed', spine, (-30, 0, 0))
    fbx.add_curve_node(layer, extra_keyed, 'Lcl Translation', 'XYZ', (-30, 0, 0), {
        'X': ([0, KTIME], [-30, -30]), 'Y': ([0, KTIME], [0, 20]), 'Z': ([0, KTIME], [0, 0]),
    })

    return fbx.build()


def build_all_empty_take():
    fbx = FbxBuilder()
    _, [layer] = fbx.add_anim_stack_and_layers()
    rig = fbx.add_node('Rig', 0, attr='Null')
    bone = fbx.add_node('OnlyEmpty', rig, (10, 20, 30))
    fbx.add_curve_node(layer, bone, 'Lcl Translation', 'XYZ', (10, 20, 30))
    fbx.add_curve_node(layer, bone, 'Lcl Rotation', 'XYZ', (0, 0, 0))
    return fbx.build()


def main():
    os.makedirs(OUT, exist_ok=True)
    channels = build_channels()
    humanoid = build_humanoid()
    files = {
        'ChannelsGenericOff': channels,
        'ChannelsGenericReduced': channels,
        'ChannelsGenericOptimal': channels,
        'ChannelsGenericRemoveConstScale': channels,
        'ChannelsLegacyOff': channels,
        'ChannelsLegacyOptimal': channels,
        'ChannelsLegacyRemoveConstScale': channels,
        'TargetRig': build_target_rig(),
        'MultiLayer': build_multilayer(),
        'Pivoted': build_pivoted(),
        'Extras': build_extras(),
        'HumanMaskNone': humanoid,
        'HumanMaskModel': humanoid,
        'AllEmptyTake': build_all_empty_take(),
    }
    for name, text in files.items():
        with open(os.path.join(OUT, name + '.fbx'), 'w', newline='\n') as f:
            f.write(text)
    print('wrote', len(files), 'models to', OUT)


if __name__ == '__main__':
    main()
