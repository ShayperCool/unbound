using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Tests;
using UnityEditor;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Material Variant serialization, override bitmasks, reparenting, flattening, reverts,
    /// lock-copy semantics and Undo snapshots (measured on Unity 6000.0.71f1 in
    /// tests/projects/scenesave material-variants and tests/projects/shaderkeywords).
    /// </summary>
    [Collection("Serial")]
    public sealed class MaterialVariantSerializationTests : IDisposable
    {
        readonly IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);
        readonly List<Object> m_Made = new List<Object>();

        public void Dispose()
        {
            Undo.ClearAll();
            foreach (var o in m_Made) if (o) Object.DestroyImmediate(o);
            m_Release.Dispose();
        }

        T Made<T>(T o) where T : Object { m_Made.Add(o); return o; }

        Shader MakeShader(string suffix)
        {
            var shader = Made(Shader.Create("Tests/MaterialVariant/" + suffix, 2000));
            shader.m_Properties.Clear();
            shader.m_Properties.Add(new ShaderPropertyInfo { Name = "_Color", Type = ShaderPropertyType.Color, DefaultValue = Vector4.one });
            shader.m_Properties.Add(new ShaderPropertyInfo { Name = "_Metallic", Type = ShaderPropertyType.Float, DefaultValue = Vector4.zero });
            shader.m_Properties.Add(new ShaderPropertyInfo { Name = "_Glossiness", Type = ShaderPropertyType.Float, DefaultValue = new Vector4(0.5f, 0, 0, 0) });
            shader.m_Properties.Add(new ShaderPropertyInfo { Name = "_BumpScale", Type = ShaderPropertyType.Float, DefaultValue = Vector4.one });
            shader.m_Properties.Add(new ShaderPropertyInfo { Name = "_MainTex", Type = ShaderPropertyType.Texture });
            shader.PropertiesChanged();
            return shader;
        }

        static string NewYaml(Material m) => UnityYamlText.Write(new List<YTextDocument>
        {
            new YTextDocument
            {
                Header = "",
                ClassName = "Material",
                Body = MaterialTypeTree.NewFileBody(m, o => YText.Scalar(o == null ? "none" : "'" + o.name + "'")),
            },
        });

        static string SavedYaml(Material m, bool includeVariantFields = true) => UnityYamlText.Write(new List<YTextDocument>
        {
            new YTextDocument
            {
                Header = "",
                ClassName = "Material",
                Body = MaterialTypeTree.FileBody(m, o => YText.Scalar(o == null ? "none" : "'" + o.name + "'"), includeVariantFields),
            },
        });

        [Fact]
        public void NewFileBodyWritesParentAndIndividualModifiedSerializedPropertyBitmasks()
        {
            var shader = MakeShader("Bitmasks");
            var parent = Made(new Material(shader) { name = "ParentA" });
            parent.renderQueue = 2200;

            var bitGI = Made(new Material(parent) { name = "BitGI", parent = parent });
            bitGI.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;
            Assert.Contains("m_Parent: 'ParentA'", NewYaml(bitGI));
            Assert.Contains("m_ModifiedSerializedProperties: 2", NewYaml(bitGI));

            var bitInst = Made(new Material(parent) { name = "BitInst", parent = parent });
            bitInst.enableInstancing = true;
            Assert.Contains("m_ModifiedSerializedProperties: 4", NewYaml(bitInst));

            var bitDouble = Made(new Material(parent) { name = "BitDouble", parent = parent });
            bitDouble.doubleSidedGI = true;
            Assert.Contains("m_ModifiedSerializedProperties: 8", NewYaml(bitDouble));

            var bitQueue = Made(new Material(parent) { name = "BitQueue", parent = parent });
            bitQueue.renderQueue = 2300;
            Assert.Contains("m_ModifiedSerializedProperties: 16", NewYaml(bitQueue));
            Assert.Contains("m_CustomRenderQueue: 2300", NewYaml(bitQueue));

            // Keywords, override tags and disabled passes do not set m_ModifiedSerializedProperties.
            var bitOther = Made(new Material(parent) { name = "BitOther", parent = parent });
            bitOther.EnableKeyword("CUSTOM_KW");
            bitOther.SetOverrideTag("RenderType", "Transparent");
            bitOther.SetShaderPassEnabled("ShadowCaster", false);
            var otherYaml = NewYaml(bitOther);
            Assert.Contains("m_ModifiedSerializedProperties: 0", otherYaml);
            Assert.Contains("m_CustomRenderQueue: -1", otherYaml);
            Assert.Contains("CUSTOM_KW", otherYaml);
            Assert.Contains("RenderType: Transparent", otherYaml);
            Assert.Contains("SHADOWCASTER", otherYaml);
        }

        [Fact]
        public void CopyConstructorDoesNotCopyLocksWhileInstantiateDoes()
        {
            var shader = MakeShader("Locks");
            var parent = Made(new Material(shader) { name = "Parent" });
            parent.SetPropertyLock("_Metallic", true);

            var copy = Made(new Material(parent));
            Assert.False(copy.IsPropertyLocked("_Metallic"));
            copy.parent = parent;
            Assert.False(copy.IsPropertyLocked("_Metallic"));
            Assert.True(copy.IsPropertyLockedByAncestor("_Metallic"));

            var clone = Made(Object.Instantiate(parent));
            Assert.True(clone.IsPropertyLocked("_Metallic"));
        }

        [Fact]
        public void RevertAllUpdatesEffectiveValuesWhilePreservingSerializedBackupFieldsAndKeywords()
        {
            var shader = MakeShader("RevertAll");
            var parent = Made(new Material(shader) { name = "ParentA" });
            parent.SetFloat("_Glossiness", 0.5f);
            parent.renderQueue = 2200;

            var variant = Made(new Material(parent) { name = "RichVar", parent = parent });
            variant.SetFloat("_Glossiness", 0.9f);
            variant.renderQueue = 2350;
            variant.enableInstancing = true;
            variant.doubleSidedGI = true;
            variant.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;
            variant.EnableKeyword("CUSTOM_KW");
            variant.SetPropertyLock("_Glossiness", true);

            Assert.Equal((MaterialSerializedProperty)30, variant.ModifiedSerializedProperties);
            variant.RevertAllPropertyOverrides();

            // Effective runtime values now come from parentA.
            Assert.Equal(2200, variant.renderQueue);
            Assert.Equal(2200, variant.rawRenderQueue);
            Assert.False(variant.enableInstancing);
            Assert.False(variant.doubleSidedGI);
            Assert.Equal(MaterialGlobalIlluminationFlags.EmissiveIsBlack, variant.globalIlluminationFlags);
            Assert.Equal(0.5f, variant.GetFloat("_Glossiness"));

            // Serialized YAML keeps m_ModifiedSerializedProperties: 0 and the stored backup fields/keywords/locks.
            var yaml = SavedYaml(variant);
            Assert.Contains("m_ModifiedSerializedProperties: 0", yaml);
            Assert.Contains("m_CustomRenderQueue: 2350", yaml);
            Assert.Contains("m_EnableInstancingVariants: 1", yaml);
            Assert.Contains("m_DoubleSidedGI: 1", yaml);
            Assert.Contains("m_LightmapFlags: 1", yaml);
            Assert.Contains("CUSTOM_KW", yaml);
            Assert.Contains("m_LockedProperties: _Glossiness", yaml);
            Assert.Contains("m_Floats: []", yaml);
        }

        [Fact]
        public void ReparentKeepsOverridesRemovesStaleInheritedValuesAndFlattenWritesNonVariant()
        {
            var shader = MakeShader("Reparent");
            var texA = Made(new Texture2D(1, 1) { name = "TexA" });
            var parentA = Made(new Material(shader) { name = "ParentA" });
            parentA.SetFloat("_Metallic", 0.25f);
            parentA.SetFloat("_Glossiness", 0.5f);
            parentA.SetTexture("_MainTex", texA);

            var parentB = Made(new Material(shader) { name = "ParentB" });
            // ParentB leaves _Metallic and _MainTex at shader defaults (not present in its dictionaries).
            parentB.SetFloat("_Glossiness", 0.75f);

            var variant = Made(new Material(parentA) { name = "ChainVar", parent = parentA });
            variant.SetFloat("_BumpScale", 0.6f);
            variant.SetPropertyLock("_BumpScale", true);
            Assert.Equal(0.25f, variant.GetFloat("_Metallic"));
            Assert.Same(texA, variant.GetTexture("_MainTex"));

            // Reparent to parentB: keeps _BumpScale override and lock, drops stale _Metallic/_MainTex from parentA.
            variant.parent = parentB;
            Assert.Same(parentB, variant.parent);
            Assert.True(variant.IsPropertyOverriden("_BumpScale"));
            Assert.True(variant.IsPropertyLocked("_BumpScale"));
            Assert.Equal(0.6f, variant.GetFloat("_BumpScale"));
            Assert.Equal(0f, variant.GetFloat("_Metallic"));
            Assert.Equal(0.75f, variant.GetFloat("_Glossiness"));
            Assert.Null(variant.GetTexture("_MainTex"));
            var reparentYaml = SavedYaml(variant);
            Assert.Contains("m_Parent: 'ParentB'", reparentYaml);
            Assert.Contains("_BumpScale: 0.6", reparentYaml);
            Assert.DoesNotContain("_Metallic:", reparentYaml);

            // Flatten to non-variant: keeps current effective values and clears m_Parent / m_ModifiedSerializedProperties.
            variant.parent = null;
            Assert.False(variant.isVariant);
            Assert.Equal(0f, variant.GetFloat("_Metallic"));
            Assert.Equal(0.75f, variant.GetFloat("_Glossiness"));
            Assert.Equal(0.6f, variant.GetFloat("_BumpScale"));
            var flatYaml = SavedYaml(variant);
            Assert.Contains("m_Parent: none", flatYaml);
            Assert.Contains("m_ModifiedSerializedProperties: 0", flatYaml);
            Assert.Contains("_Metallic: 0", flatYaml);
            Assert.Contains("_Glossiness: 0.75", flatYaml);
            Assert.Contains("_BumpScale: 0.6", flatYaml);

            // Legacy files without m_Parent omit variant fields when includeVariantFields is false.
            var legacyYaml = SavedYaml(variant, includeVariantFields: false);
            Assert.DoesNotContain("m_Parent:", legacyYaml);
            Assert.DoesNotContain("m_ModifiedSerializedProperties:", legacyYaml);
        }

        [Fact]
        public void ReadSerializedWithLockedPropertiesDoesNotMarkDirtyAndUndoSnapshotRoundTripsSerializedFields()
        {
            var shader = MakeShader("LoadAndUndo");
            var loaded = Made(new Material(shader) { name = "Loaded" });
            EditorUtility.ClearDirty(loaded);
            var doc = UnityYaml.Parse(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n"
                + "  m_Name: Loaded\n  m_Shader: {fileID: 0}\n  m_LockedProperties: _Metallic _Glossiness\n"
                + "  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n    m_Floats: []\n    m_Colors: []\n")[0].Body;
            loaded.ReadSerialized(doc, new NullResolver());
            Assert.True(loaded.IsPropertyLocked("_Metallic"));
            Assert.False(EditorUtility.IsDirty(loaded));

            // UndoSnapshot captures and restores Serialized* backup fields after RevertAllPropertyOverrides.
            var parent = Made(new Material(shader) { name = "P" });
            var v = Made(new Material(parent) { name = "V", parent = parent });
            var before = v.CaptureUndoSnapshot();
            v.renderQueue = 2350;
            v.enableInstancing = true;
            v.doubleSidedGI = true;
            v.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;
            v.RevertAllPropertyOverrides();
            var afterRevert = v.CaptureUndoSnapshot();
            Assert.False(before.ValueEquals(afterRevert));
            Assert.Equal(2350, v.SerializedRenderQueue);
            Assert.True(v.SerializedEnableInstancing);
            Assert.True(v.SerializedDoubleSidedGI);
            Assert.Equal(MaterialGlobalIlluminationFlags.RealtimeEmissive, v.SerializedLightmapFlags);

            v.RestoreUndoSnapshot(before);
            Assert.Equal(-1, v.SerializedRenderQueue);
            Assert.False(v.SerializedEnableInstancing);
            Assert.False(v.SerializedDoubleSidedGI);
            Assert.Equal(MaterialGlobalIlluminationFlags.EmissiveIsBlack, v.SerializedLightmapFlags);

            // Undo.RevertAllDownToGroup via SerializedObject does not re-dirty a clean material.
            int group = Undo.GetCurrentGroup();
            var so = new SerializedObject(v);
            so.FindProperty("m_AllowLocking").boolValue = false;
            Assert.True(so.ApplyModifiedProperties());
            Assert.True(EditorUtility.IsDirty(v));
            EditorUtility.ClearDirty(v);
            Undo.RevertAllDownToGroup(group);
            Assert.False(EditorUtility.IsDirty(v));
        }

        sealed class NullResolver : IReferenceResolver
        {
            public Object Resolve(ObjectRef reference, Type expected) => null;
        }
    }
}
