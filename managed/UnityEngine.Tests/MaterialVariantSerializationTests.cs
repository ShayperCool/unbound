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
            Assert.False(before.SameAs(afterRevert));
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

        [Fact]
        public void ReloadedRevertedVariantStillInheritsParentQueueWhileKeepingBackupSerializedQueue()
        {
            var shader = MakeShader("ReloadReverted");
            var parent = Made(new Material(shader) { name = "ParentA" });
            parent.renderQueue = 2200;

            var variant = Made(new Material(parent) { name = "RichVar", parent = parent });
            variant.renderQueue = 2350;
            variant.enableInstancing = true;
            variant.RevertAllPropertyOverrides();
            Assert.Equal(2200, variant.renderQueue);
            Assert.Equal(2200, variant.rawRenderQueue);

            var savedText = UnityYamlText.Write(new List<YTextDocument>
            {
                new YTextDocument
                {
                    Header = "--- !u!21 &2100000",
                    ClassName = "Material",
                    Body = MaterialTypeTree.NewFileBody(variant, o => YText.Scalar(
                        o == parent ? "{fileID: 2100000, guid: 11111111111111111111111111111111, type: 2}"
                        : o == shader ? "{fileID: 4800000, guid: 22222222222222222222222222222222, type: 3}"
                        : "{fileID: 0}")),
                },
            });
            Assert.Contains("m_ModifiedSerializedProperties: 0", savedText);
            Assert.Contains("m_CustomRenderQueue: 2350", savedText);

            var reloaded = Made(new Material(shader) { name = "RichVarReloaded" });
            reloaded.ReadSerialized(UnityYaml.Parse(savedText)[0].Body, new MapResolver(shader, parent));
            Assert.Same(parent, reloaded.parent);
            Assert.Equal(2200, reloaded.renderQueue);
            Assert.Equal(2200, reloaded.rawRenderQueue);
            Assert.Equal(2350, reloaded.SerializedRenderQueue);
            Assert.False(reloaded.enableInstancing);
            Assert.True(reloaded.SerializedEnableInstancing);
        }

        [Fact]
        public void NonOverridingScriptVariantInheritsQueueAndFlagsAcrossSerializedApplyAndReparent()
        {
            var shader = MakeShader("ScriptInherit");
            var parentA = Made(new Material(shader) { name = "ParentA" });
            parentA.renderQueue = 2200;
            parentA.enableInstancing = true;
            parentA.doubleSidedGI = true;
            parentA.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;

            var parentB = Made(new Material(shader) { name = "ParentB" });
            // parentB leaves renderQueue=-1, enableInstancing=false, doubleSidedGI=false, EmissiveIsBlack.

            var plainVar = Made(new Material(parentA) { name = "PlainVar", parent = parentA });
            Assert.Equal(MaterialSerializedProperty.None, plainVar.ModifiedSerializedProperties);
            Assert.Equal(2200, plainVar.renderQueue);
            Assert.Equal(2200, plainVar.rawRenderQueue);
            Assert.True(plainVar.enableInstancing);

            // SerializedObject edit of m_AllowLocking keeps inheriting parentA's queue and flags.
            var so = new SerializedObject(plainVar);
            so.FindProperty("m_AllowLocking").boolValue = false;
            Assert.True(so.ApplyModifiedProperties());
            Assert.Equal(2200, plainVar.renderQueue);
            Assert.Equal(2200, plainVar.rawRenderQueue);
            Assert.True(plainVar.enableInstancing);
            Assert.True(plainVar.doubleSidedGI);
            Assert.Equal(MaterialGlobalIlluminationFlags.RealtimeEmissive, plainVar.globalIlluminationFlags);

            // Reparent to parentB and flatten: takes parentB's -1/false/EmissiveIsBlack instead of stale parentA values.
            plainVar.parent = parentB;
            Assert.Equal(-1, plainVar.rawRenderQueue);
            Assert.Equal(2000, plainVar.renderQueue);
            Assert.False(plainVar.enableInstancing);
            Assert.False(plainVar.doubleSidedGI);
            Assert.Equal(MaterialGlobalIlluminationFlags.EmissiveIsBlack, plainVar.globalIlluminationFlags);

            plainVar.parent = null;
            var flatYaml = SavedYaml(plainVar);
            Assert.Contains("m_CustomRenderQueue: -1", flatYaml);
            Assert.Contains("m_EnableInstancingVariants: 0", flatYaml);
            Assert.Contains("m_DoubleSidedGI: 0", flatYaml);
            Assert.Contains("m_LightmapFlags: 4", flatYaml);
        }

        [Fact]
        public void NativeDocumentsWriteUpdatesExistingOnDiskVariantsAndLegacyFiles()
        {
            var shader = MakeShader("NativeWrite");
            var parentA = Made(new Material(shader) { name = "ParentA" });
            var parentB = Made(new Material(shader) { name = "ParentB" });

            // Existing on-disk Material Variant document: edit override, reparent, then flatten.
            var existingText = UnityYamlText.Preamble
                + "--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_ObjectHideFlags: 0\n"
                + "  m_Name: OnDiskVar\n  m_Shader: {fileID: 4800000, guid: 22222222222222222222222222222222, type: 3}\n"
                + "  m_Parent: {fileID: 2100000, guid: 11111111111111111111111111111111, type: 2}\n"
                + "  m_ModifiedSerializedProperties: 0\n  m_ValidKeywords: []\n  m_InvalidKeywords: []\n"
                + "  m_LightmapFlags: 4\n  m_EnableInstancingVariants: 0\n  m_DoubleSidedGI: 0\n  m_CustomRenderQueue: -1\n"
                + "  stringTagMap: {}\n  disabledShaderPasses: []\n  m_LockedProperties: \n"
                + "  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n    m_Floats:\n    - _Glossiness: 0.9\n    m_Colors: []\n"
                + "  m_BuildTextureStacks: []\n  m_AllowLocking: 1\n";
            var variant = Made(new Material(shader) { name = "OnDiskVar" });
            variant.ReadSerialized(UnityYaml.Parse(existingText)[0].Body, new MapResolver(shader, parentA));
            variant.renderQueue = 2300;
            variant.parent = parentB;

            var doc = UnityYamlText.Parse(existingText)[0];
            var ids = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [variant] = 2100000, [parentB] = 2100001 };
            int unlocated = 0;
            Assert.True(NativeDocuments.Write(doc, variant, ids, new AssetDatabaseRuntime.Locations(), ref unlocated));
            var written = UnityYamlText.Write(new List<YTextDocument> { doc });
            Assert.Contains("  m_Parent: {fileID: 2100001}\n  m_ModifiedSerializedProperties: 16\n", written);
            Assert.Contains("  m_CustomRenderQueue: 2300\n", written);
            Assert.Contains("    - _Glossiness: 0.9\n", written);

            // Flattening clears m_Parent and m_ModifiedSerializedProperties in-place.
            variant.parent = null;
            Assert.True(NativeDocuments.Write(doc, variant, ids, new AssetDatabaseRuntime.Locations(), ref unlocated));
            var flattened = UnityYamlText.Write(new List<YTextDocument> { doc });
            Assert.Contains("  m_Parent: {fileID: 0}\n  m_ModifiedSerializedProperties: 0\n", flattened);

            // Legacy .mat lacking m_Parent omits variant fields when plain, and inserts them after m_Shader when made a variant.
            var legacyText = UnityYamlText.Preamble
                + "--- !u!21 &2100000\nMaterial:\n  serializedVersion: 6\n  m_ObjectHideFlags: 0\n"
                + "  m_Name: Legacy\n  m_Shader: {fileID: 0}\n  m_ValidKeywords: []\n  m_InvalidKeywords: []\n"
                + "  m_LightmapFlags: 4\n  m_EnableInstancingVariants: 0\n  m_DoubleSidedGI: 0\n  m_CustomRenderQueue: -1\n"
                + "  stringTagMap: {}\n  disabledShaderPasses: []\n  m_LockedProperties: \n"
                + "  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n    m_Floats: []\n    m_Colors: []\n"
                + "  m_AllowLocking: 1\n";
            var legacyMat = Made(new Material(shader) { name = "Legacy" });
            var legacyDoc = UnityYamlText.Parse(legacyText)[0];
            Assert.True(NativeDocuments.Write(legacyDoc, legacyMat, ids, new AssetDatabaseRuntime.Locations(), ref unlocated));
            Assert.DoesNotContain("m_Parent:", UnityYamlText.Write(new List<YTextDocument> { legacyDoc }));

            legacyMat.parent = parentB;
            Assert.True(NativeDocuments.Write(legacyDoc, legacyMat, ids, new AssetDatabaseRuntime.Locations(), ref unlocated));
            var upgraded = UnityYamlText.Write(new List<YTextDocument> { legacyDoc });
            Assert.Contains("  m_Shader: {fileID: 0}\n  m_Parent: {fileID: 2100001}\n  m_ModifiedSerializedProperties: 0\n", upgraded);
        }

        [Fact]
        public void SnapshotTracksParentAndModifiedSerializedPropertiesChanges()
        {
            var shader = MakeShader("Snapshot");
            var parentA = Made(new Material(shader) { name = "ParentA" });
            parentA.renderQueue = 2200;
            var parentB = Made(new Material(shader) { name = "ParentB" });
            parentB.renderQueue = 2200;

            var variant = Made(new Material(parentA) { name = "V", parent = parentA });
            var before = MaterialTypeTree.Snapshot(variant);
            // Setting renderQueue to -1 keeps SerializedRenderQueue == -1 while flipping m_ModifiedSerializedProperties 0 -> 16.
            variant.renderQueue = -1;
            var afterFlag = MaterialTypeTree.Snapshot(variant);
            Assert.NotEqual(before, afterFlag);

            variant.parent = parentB;
            var afterReparent = MaterialTypeTree.Snapshot(variant);
            Assert.NotEqual(afterFlag, afterReparent);
        }

        [Fact]
        public void NonShaderSavedSheetFollowsVariantReparentRevertAndFlattenWithoutPhantomEntries()
        {
            var shader = MakeShader("OldPropSheet");
            var parentAYaml = UnityYamlText.Preamble
                + "--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_Name: ParentA\n"
                + "  m_Shader: {fileID: 4800000, guid: 22222222222222222222222222222222, type: 3}\n"
                + "  m_Parent: {fileID: 0}\n  m_ModifiedSerializedProperties: 0\n"
                + "  m_ValidKeywords: []\n  m_InvalidKeywords: []\n"
                + "  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n"
                + "    m_Floats:\n    - _OldProp: 1.5\n    m_Colors: []\n";
            var parentA = Made(new Material(shader) { name = "ParentA" });
            parentA.ReadSerialized(UnityYaml.Parse(parentAYaml)[0].Body, new MapResolver(shader, null));
            var parentB = Made(new Material(shader) { name = "ParentB" });

            // Case A: copy from parentA -> variant of A -> reparent B -> flatten drops stale _OldProp.
            var fromA = Made(new Material(parentA) { name = "FromA", parent = parentA });
            fromA.parent = parentB;
            fromA.parent = null;
            Assert.DoesNotContain("_OldProp", SavedYaml(fromA));

            // Case D: plain variant of parentA flattened directly inherits parentA's _OldProp: 1.5.
            var flatFromA = Made(new Material(parentA) { name = "FlatFromA", parent = parentA });
            flatFromA.parent = null;
            Assert.Contains("_OldProp: 1.5", SavedYaml(flatFromA));
            Assert.Contains("_Glossiness: 0.5", SavedYaml(flatFromA));

            string VariantYaml(string name) => UnityYamlText.Preamble
                + $"--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_Name: {name}\n"
                + "  m_Shader: {fileID: 4800000, guid: 22222222222222222222222222222222, type: 3}\n"
                + "  m_Parent: {fileID: 2100000, guid: 11111111111111111111111111111111, type: 2}\n"
                + "  m_ModifiedSerializedProperties: 0\n  m_ValidKeywords: []\n  m_InvalidKeywords: []\n"
                + "  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n"
                + "    m_Floats:\n    - _OldProp: 2.5\n    m_Colors: []\n";

            // Case B: loaded variant with non-shader override keeps _OldProp: 2.5 across reparent and flatten.
            var loadedOv = Made(new Material(shader) { name = "LoadedOv" });
            loadedOv.ReadSerialized(UnityYaml.Parse(VariantYaml("LoadedOv"))[0].Body, new MapResolver(shader, parentA));
            loadedOv.parent = parentB;
            Assert.Contains("_OldProp: 2.5", SavedYaml(loadedOv));
            loadedOv.parent = null;
            Assert.Contains("_OldProp: 2.5", SavedYaml(loadedOv));
            Assert.Contains("_Glossiness: 0.5", SavedYaml(loadedOv));

            // Case C: loaded variant of parentA reverted then flattened inherits parentA's _OldProp: 1.5.
            var revertFromA = Made(new Material(shader) { name = "RevertFromA" });
            revertFromA.ReadSerialized(UnityYaml.Parse(VariantYaml("RevertFromA"))[0].Body, new MapResolver(shader, parentA));
            revertFromA.RevertAllPropertyOverrides();
            Assert.DoesNotContain("_OldProp", SavedYaml(revertFromA));
            revertFromA.parent = null;
            Assert.Contains("_OldProp: 1.5", SavedYaml(revertFromA));

            // Case E: loaded variant of parentB (no _OldProp) reverted then flattened emits no phantom _OldProp.
            var revertFromB = Made(new Material(shader) { name = "RevertFromB" });
            revertFromB.ReadSerialized(UnityYaml.Parse(VariantYaml("RevertFromB"))[0].Body, new MapResolver(shader, parentB));
            revertFromB.RevertAllPropertyOverrides();
            Assert.DoesNotContain("_OldProp", SavedYaml(revertFromB));
            revertFromB.parent = null;
            Assert.DoesNotContain("_OldProp", SavedYaml(revertFromB));

            // Single-property revert also prunes m_Sheet so flattening emits no phantom _OldProp: 0.
            var revertOne = Made(new Material(shader) { name = "RevertOne" });
            revertOne.ReadSerialized(UnityYaml.Parse(VariantYaml("RevertOne"))[0].Body, new MapResolver(shader, parentB));
            revertOne.RevertPropertyOverride("_OldProp");
            revertOne.parent = null;
            Assert.DoesNotContain("_OldProp", SavedYaml(revertOne));
        }

        [Fact]
        public void ScriptVariantWithPreParentRenderQueueOverrideResetsQueueOnShaderChangeWithoutWarning()
        {
            var geom = Made(ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/MatVar/GeomQueue\" { Properties { _Glossiness (\"G\", Range(0,1)) = 0.5 } SubShader { Tags { \"Queue\"=\"Geometry\" } Pass { } } }"));
            var transp = Made(ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/MatVar/TranspQueue\" { Properties { _Glossiness (\"G\", Range(0,1)) = 0.5 } SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } } }"));

            var parent = Made(new Material(geom) { name = "Parent" });
            var variant = Made(new Material(geom) { name = "QueueOverrideVar", renderQueue = 2100 });
            variant.parent = parent;
            Assert.Equal(2100, variant.rawRenderQueue);

            const string key = "Material.shader of a variant that takes its parent's render queue";
            Stubs.Forget(key);
            var prev = Debug.unityLogger.logHandler;
            var warnings = new List<string>();
            var capture = new WarningLogHandler(warnings);
            try
            {
                Debug.unityLogger.logHandler = capture;
                variant.shader = transp;
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                Stubs.Forget(key);
            }
            Assert.DoesNotContain(warnings, w => w.Contains(key));
            Assert.Equal(-1, variant.rawRenderQueue);
            Assert.Equal(3000, variant.renderQueue);
        }

        sealed class WarningLogHandler : ILogHandler
        {
            readonly List<string> m_Warnings;
            internal WarningLogHandler(List<string> warnings) => m_Warnings = warnings;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning) m_Warnings.Add(string.Format(format, args));
            }
            public void LogException(Exception exception, Object context) { }
        }

        sealed class NullResolver : IReferenceResolver
        {
            public Object Resolve(ObjectRef reference, Type expected) => null;
        }

        sealed class MapResolver : IReferenceResolver
        {
            readonly Shader m_Shader;
            readonly Material m_Parent;
            internal MapResolver(Shader shader, Material parent) { m_Shader = shader; m_Parent = parent; }
            public Object Resolve(ObjectRef reference, Type expected) =>
                expected == typeof(Shader) ? m_Shader : expected == typeof(Material) ? m_Parent : null;
        }
    }
}
