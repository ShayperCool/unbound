"""Generates AutoMapPrefixed.fbx with Blender's FBX exporter.

    blender -b --factory-startup --python tests/projects/humanmotionavatar/make_models.py

A skinned humanoid rig in an A-pose using colon-prefixed bone names (rig:Hips, rig:Spine,
rig:Spine1, rig:Spine2, rig:LeftUpLeg, rig:LeftLeg, rig:LeftFoot, rig:LeftToeBase,
rig:LeftArm, rig:LeftForeArm, rig:LeftHand, fingers) plus non-skinned leaf end bones
(rig:HeadTop_End, rig:LeftToe_End, rig:RightToe_End).
"""
import math
import os
import shutil

import bpy
from mathutils import Vector

PROBE = os.path.dirname(os.path.abspath(__file__))
STAGE = '/tmp/unbound-humanmotionavatar-models'


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 30
    scene.frame_start = 0


def side(bones):
    out = []
    for bone, parent, head, tail, roll in bones:
        out.append((bone, parent, head, tail, roll))
        out.append((
            bone.replace('Left', 'Right'),
            parent.replace('Left', 'Right') if parent else parent,
            (-head[0], head[1], head[2]),
            (-tail[0], tail[1], tail[2]),
            -roll,
        ))
    return out


def prefixed_bones():
    body = [
        ('rig:Hips', None, (0, 0, 0.96), (0, 0, 1.08), 0),
        ('rig:Spine', 'rig:Hips', (0, 0, 1.08), (0, 0, 1.20), 0),
        ('rig:Spine1', 'rig:Spine', (0, 0, 1.20), (0, 0, 1.32), 0),
        ('rig:Spine2', 'rig:Spine1', (0, 0, 1.32), (0, 0, 1.44), 0),
        ('rig:Neck', 'rig:Spine2', (0, 0, 1.47), (0, 0, 1.56), 0),
        ('rig:Head', 'rig:Neck', (0, 0, 1.56), (0, 0, 1.74), 0),
        ('rig:HeadTop_End', 'rig:Head', (0, 0, 1.74), (0, 0, 1.79), 0),
    ]
    limbs = side([
        ('rig:LeftShoulder', 'rig:Spine2', (0.04, 0, 1.42), (0.16, 0, 1.42), 0),
        ('rig:LeftArm', 'rig:LeftShoulder', (0.17, 0, 1.41), (0.38, 0, 1.24), 0),
        ('rig:LeftForeArm', 'rig:LeftArm', (0.38, 0, 1.24), (0.56, 0, 1.08), 0),
        ('rig:LeftHand', 'rig:LeftForeArm', (0.56, 0, 1.08), (0.63, 0, 1.02), 0),
        ('rig:LeftHandThumb1', 'rig:LeftHand', (0.57, -0.04, 1.06), (0.59, -0.07, 1.04), 0),
        ('rig:LeftHandThumb2', 'rig:LeftHandThumb1', (0.59, -0.07, 1.04), (0.61, -0.09, 1.02), 0),
        ('rig:LeftHandThumb3', 'rig:LeftHandThumb2', (0.61, -0.09, 1.02), (0.625, -0.105, 1.005), 0),
        ('rig:LeftHandIndex1', 'rig:LeftHand', (0.62, -0.03, 1.02), (0.65, -0.03, 0.99), 0),
        ('rig:LeftHandIndex2', 'rig:LeftHandIndex1', (0.65, -0.03, 0.99), (0.67, -0.03, 0.97), 0),
        ('rig:LeftHandIndex3', 'rig:LeftHandIndex2', (0.67, -0.03, 0.97), (0.685, -0.03, 0.955), 0),
        ('rig:LeftHandMiddle1', 'rig:LeftHand', (0.625, 0.0, 1.02), (0.655, 0.0, 0.99), 0),
        ('rig:LeftHandMiddle2', 'rig:LeftHandMiddle1', (0.655, 0.0, 0.99), (0.675, 0.0, 0.97), 0),
        ('rig:LeftHandMiddle3', 'rig:LeftHandMiddle2', (0.675, 0.0, 0.97), (0.69, 0.0, 0.955), 0),
        ('rig:LeftUpLeg', 'rig:Hips', (0.10, 0, 0.94), (0.10, 0, 0.52), 0),
        ('rig:LeftLeg', 'rig:LeftUpLeg', (0.10, 0, 0.52), (0.10, 0.02, 0.10), 0),
        ('rig:LeftFoot', 'rig:LeftLeg', (0.10, 0.02, 0.10), (0.10, -0.10, 0.03), 0),
        ('rig:LeftToeBase', 'rig:LeftFoot', (0.10, -0.10, 0.03), (0.10, -0.16, 0.03), 0),
        ('rig:LeftToe_End', 'rig:LeftToeBase', (0.10, -0.16, 0.03), (0.10, -0.19, 0.03), 0),
    ])
    return body + limbs


def make_prefixed():
    bones = prefixed_bones()
    arm_data = bpy.data.armatures.new('Armature')
    arm_obj = bpy.data.objects.new('Armature', arm_data)
    bpy.context.scene.collection.objects.link(arm_obj)
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode='EDIT')
    for name, parent, head, tail, roll in bones:
        eb = arm_data.edit_bones.new(name)
        eb.head = Vector(head)
        eb.tail = Vector(tail)
        eb.roll = math.radians(roll)
        if parent:
            eb.parent = arm_data.edit_bones[parent]
            eb.use_connect = False
    bpy.ops.object.mode_set(mode='OBJECT')

    # Attach a simple skinned mesh whose vertices weight every non-_End bone so
    # skinned-bone discovery (GetModelBones) and bind-pose sampling are exercised.
    mesh_data = bpy.data.meshes.new('BodyMesh')
    verts = []
    faces = []
    skinned_bones = [b for b in bones if not b[0].endswith('_End')]
    for idx, (name, _parent, head, _tail, _roll) in enumerate(skinned_bones):
        hx, hy, hz = head
        base = len(verts)
        verts.extend([
            (hx - 0.015, hy, hz),
            (hx + 0.015, hy, hz),
            (hx, hy - 0.015, hz + 0.02),
        ])
        faces.append((base, base + 1, base + 2))
    mesh_data.from_pydata(verts, [], faces)
    mesh_data.update()
    mesh_obj = bpy.data.objects.new('Body', mesh_data)
    bpy.context.scene.collection.objects.link(mesh_obj)
    mesh_obj.parent = arm_obj
    mod = mesh_obj.modifiers.new('Armature', 'ARMATURE')
    mod.object = arm_obj
    for idx, (name, *_rest) in enumerate(skinned_bones):
        vg = mesh_obj.vertex_groups.new(name=name)
        vg.add([idx * 3, idx * 3 + 1, idx * 3 + 2], 1.0, 'REPLACE')

    os.makedirs(STAGE, exist_ok=True)
    path = os.path.join(STAGE, 'AutoMapPrefixed.fbx')
    bpy.ops.object.select_all(action='DESELECT')
    arm_obj.select_set(True)
    mesh_obj.select_set(True)
    bpy.ops.export_scene.fbx(
        filepath=path,
        use_selection=True,
        add_leaf_bones=False,
        bake_anim=False,
    )
    dest = os.path.join(PROBE, 'Assets', 'Resources')
    os.makedirs(dest, exist_ok=True)
    shutil.copyfile(path, os.path.join(dest, 'AutoMapPrefixed.fbx'))


reset()
make_prefixed()
