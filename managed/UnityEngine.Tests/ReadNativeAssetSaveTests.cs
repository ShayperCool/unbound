using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    /// <summary>Native assets read from their files and saved: a document written again unchanged
    /// is the file byte for byte (every Unity-written mesh, texture and physics material document
    /// of the probe projects and their references), and an edit writes only the keys it changes
    /// (tests/projects/scenesave native-saves, Unity 6000.0.71f1).</summary>
    public class ReadNativeAssetSaveTests
    {
        readonly ITestOutputHelper m_Output;

        public ReadNativeAssetSaveTests(ITestOutputHelper output) => m_Output = output;

        static string Repo([System.Runtime.CompilerServices.CallerFilePath] string source = "") =>
            Path.GetFullPath(Path.Combine(Path.GetDirectoryName(source), "..", ".."));

        /// <summary>The probe projects' files, without probe runs' copies and caches (Library,
        /// Temp: they can hold links back into the project).</summary>
        static IEnumerable<string> ProjectFiles(string directory)
        {
            foreach (var file in Directory.EnumerateFiles(directory)) yield return file;
            foreach (var sub in Directory.EnumerateDirectories(directory))
            {
                var name = Path.GetFileName(sub);
                if (name is "Library" or "Temp" or "Logs" or "obj" || new DirectoryInfo(sub).LinkTarget != null) continue;
                foreach (var file in ProjectFiles(sub)) yield return file;
            }
        }

        static Object Make(int classId) => classId switch
        {
            43 => new Mesh(),
            28 => new Texture2D(1, 1),
            74 => new AnimationClip(),
            134 => new PhysicsMaterial(),
            _ => null,
        };

        static void Read(Object o, string documentText)
        {
            var body = TestYaml.DocumentBody(documentText);
            // As a load reads every asset document: its name, then its type's fields.
            ObjectGraphBuilder.ReadName(o, body);
            switch (o)
            {
                case Mesh m: m.ReadSerialized(body, new NullResolver()); break;
                case Texture2D t: t.ReadSerialized(body, new NullResolver()); break;
                case AnimationClip c: c.ReadSerialized(body, new NullResolver()); break;
                case PhysicsMaterial p: p.ReadSerialized(body, new NullResolver()); break;
            }
        }

        /// <summary>The file written again from the objects read from it, the documents of the
        /// given classes overlaid; null when a document is kept as read.</summary>
        internal static string Rewrite(string text, Func<Object, Object> edit = null)
        {
            var docs = UnityYamlText.Parse(text);
            var objects = new List<Object>();
            try
            {
                foreach (var doc in docs)
                {
                    var o = Make(doc.ClassId);
                    if (o == null) continue;
                    objects.Add(o);
                    var single = UnityYamlText.Write(new List<YTextDocument> { doc });
                    Read(o, single);
                    edit?.Invoke(o);
                    // Saved as an edited asset is.
                    EditorUtility.SetDirty(o);
                    int unlocated = 0;
                    var ids = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [o] = doc.FileId };
                    if (!NativeDocuments.Write(doc, o, ids, new AssetDatabaseRuntime.Locations(), ref unlocated)) return null;
                }
                return UnityYamlText.Write(docs);
            }
            finally
            {
                foreach (var o in objects) Object.DestroyImmediate(o);
            }
        }

        /// <summary>The one residual: a mesh read from its file holds its vertices as floats, so an
        /// SNorm16 component stored as -32768 is written as -32767 (both are -1).</summary>
        const string SNormMinimumMesh = "vfx/Authored/unity-6000.0.71f1/default/Assets/Objects/MeshMixed.asset";
        const string SNormMinimum = "000080bf0000003f0000003f0000003f000080bf00806400c8000180";
        const string SNormMinimumWritten = "000080bf0000003f0000003f0000003f000080bf01806400c8000180";

        static string Reference(string path) => File.ReadAllText(Path.Combine(Repo(), "tests", "projects", "scenesave", path));

        /// <summary>A rename of a mesh, a texture and a physics material read from their files is
        /// written with them (a rename is an edit: tests/projects/tmpatlas op.Rename,
        /// op.RenamedMaterial).</summary>
        [Fact]
        public void ARenamedReadAssetIsWrittenWithItsNewName()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            foreach (var path in new[] { "Assets/Native/Tri.asset", "Assets/Native/Alpha.asset", "Assets/Native/Bouncy.physicMaterial", "Assets/Native/Move.anim" })
            {
                var written = Rewrite(Reference(path), o => { o.name = "Renamed"; return o; });
                Assert.NotNull(written);
                Assert.Contains("\n  m_Name: Renamed\n", written);
            }
        }

        /// <summary>The probe's edits of a mesh, a texture and a physics material read from their
        /// files give the files the Editor saved (tests/projects/scenesave native-saves).</summary>
        [Fact]
        public void EditsOfReadAssetsAreWrittenAsTheEditorWroteThem()
        {
            // Measured on 6000.0 (other families keep their earlier, unmeasured behaviour).
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string saved = "Reference/unity-6000.0.71f1/native-saves/snapshots/";
            Assert.Equal(Reference(saved + "mesh.file"), Rewrite(Reference("Assets/Native/Tri.asset"), o =>
            {
                var mesh = (Mesh)o;
                mesh.vertices = new[] { Vector3.zero, Vector3.right * 2f, Vector3.up * 2f };
                mesh.RecalculateBounds();
                return o;
            }));
            Assert.Equal(Reference(saved + "texture.file"), Rewrite(Reference("Assets/Native/Alpha.asset"), o =>
            {
                var texture = (Texture2D)o;
                texture.SetPixel(1, 1, new Color(0f, 0f, 0f, 0.5f));
                texture.Apply();
                return o;
            }));
            Assert.Equal(Reference(saved + "physic.file"), Rewrite(Reference("Assets/Native/Bouncy.physicMaterial"), o =>
            {
                ((PhysicsMaterial)o).bounciness = 0.9f;
                return o;
            }));
            Assert.Equal(Reference(saved + "clip.file"), Rewrite(Reference("Assets/Native/Move.anim"), o =>
            {
                ((AnimationClip)o).SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f));
                return o;
            }));
        }

        [Fact]
        public void ReadAnimationClipDirtyingAndUnwritableSafeguardsMatchMeasuredRules()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var moveText = Reference("Assets/Native/Move.anim");
            var clip = new AnimationClip();
            try
            {
                clip.ReadSerialized(TestYaml.DocumentBody(moveText), new NullResolver());
                clip.IsPersistentAsset = true;
                Assert.False(EditorUtility.IsDirty(clip));
                Assert.True(clip.hasGenericRootTransform);

                void ExpectDirty(Action edit, bool expected)
                {
                    EditorUtility.ClearDirty(clip);
                    edit();
                    Assert.Equal(expected, EditorUtility.IsDirty(clip));
                }

                // Dirtying APIs on 6000.0.71f1 (tests/projects/scenesave native-saves, tests/projects/animclipsaves):
                ExpectDirty(() => clip.frameRate = clip.frameRate, true);
                ExpectDirty(() => clip.frameRate = 30f, true);
                ExpectDirty(() => clip.wrapMode = clip.wrapMode, true);
                ExpectDirty(() => clip.wrapMode = WrapMode.Loop, true);
                ExpectDirty(() => clip.localBounds = clip.localBounds, true);
                ExpectDirty(() => clip.localBounds = new Bounds(Vector3.one, Vector3.one), true);
                ExpectDirty(() => clip.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 3f)), true);
                Assert.False(clip.hasGenericRootTransform);
                Assert.Equal(2f, clip.length);
                ExpectDirty(() => clip.EnsureQuaternionContinuity(), true);
                ExpectDirty(() => AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("", typeof(Light), "m_Range"), AnimationCurve.Linear(0f, 1f, 1f, 2f)), true);
                Assert.True(clip.hasGenericRootTransform);
                ExpectDirty(() => AnimationUtility.SetObjectReferenceCurve(clip, EditorCurveBinding.PPtrCurve("", typeof(MeshRenderer), "m_Materials.Array.data[0]"), new[] { new ObjectReferenceKeyframe { time = 0f, value = null } }), true);
                ExpectDirty(() => AnimationUtility.SetAnimationClipSettings(clip, AnimationUtility.GetAnimationClipSettings(clip)), true);
                ExpectDirty(() => AnimationUtility.SetAnimationEvents(clip, new[] { new AnimationEvent { time = 0.25f, functionName = "OnHit" } }), true);
                ExpectDirty(() => AnimationUtility.SetAdditiveReferencePose(clip, null, 0f), false);
                ExpectDirty(() => AnimationUtility.SetAdditiveReferencePose(clip, null, 0.5f), true);
                ExpectDirty(() => clip.ClearCurves(), true);

                // Non-dirtying APIs on 6000.0.71f1 (tests/projects/animclipsaves):
                ExpectDirty(() => clip.AddEvent(new AnimationEvent { time = 0.1f, functionName = "Tick" }), false);
                ExpectDirty(() => clip.events = Array.Empty<AnimationEvent>(), false);
                ExpectDirty(() => clip.legacy = true, false);

                // Unmeasured release family leaves read clips clean and keeps files as read.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    ExpectDirty(() => clip.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f)), false);
                    Assert.Null(Rewrite(moveText, o => { ((AnimationClip)o).SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f)); return o; }));
                }

                // Loaded clips with compressed curves, compressed rotation curves, Euler editor curves, or motion float curves are refused (kept as read).
                var compressedText = moveText.Replace("  m_Compressed: 0\n", "  m_Compressed: 1\n");
                var motionFloatText = moveText.Replace("  m_HasMotionFloatCurves: 0\n", "  m_HasMotionFloatCurves: 1\n");
                var compressedRotText = moveText.Replace("  m_CompressedRotationCurves: []\n", "  m_CompressedRotationCurves:\n  - m_Path: \n");
                var eulerEditorText = moveText.Replace("  m_EulerEditorCurves: []\n", "  m_EulerEditorCurves:\n  - serializedVersion: 2\n");
                Assert.Null(Rewrite(compressedText, o => o));
                Assert.Null(Rewrite(motionFloatText, o => o));
                Assert.Null(Rewrite(compressedRotText, o => o));
                Assert.Null(Rewrite(eulerEditorText, o => o));
                // ClearCurves clears curve-only loaded unwritable reasons (compressed rotation / Euler editor) and rewrites those sections to [], while keeping clip-level flags refused.
                var clearedCompressedRot = Rewrite(compressedRotText, o => { ((AnimationClip)o).ClearCurves(); return o; });
                Assert.NotNull(clearedCompressedRot);
                Assert.Contains("  m_CompressedRotationCurves: []\n", clearedCompressedRot);
                Assert.DoesNotContain("  - m_Path: \n", clearedCompressedRot);
                var clearedEulerEditor = Rewrite(eulerEditorText, o => { ((AnimationClip)o).ClearCurves(); return o; });
                Assert.NotNull(clearedEulerEditor);
                Assert.Contains("  m_EulerEditorCurves: []\n", clearedEulerEditor);
                Assert.DoesNotContain("  m_EulerEditorCurves:\n  - serializedVersion: 2\n", clearedEulerEditor);
                Assert.Null(Rewrite(compressedText, o => { ((AnimationClip)o).ClearCurves(); return o; }));
                Assert.Null(Rewrite(motionFloatText, o => { ((AnimationClip)o).ClearCurves(); return o; }));
                // Unmodeled m_UseHighQualityCurve: 0 is preserved on in-place save.
                var lowQuality = Rewrite(moveText.Replace("  m_UseHighQualityCurve: 1\n", "  m_UseHighQualityCurve: 0\n"), o =>
                {
                    ((AnimationClip)o).frameRate = 30f;
                    return o;
                });
                Assert.NotNull(lowQuality);
                Assert.Contains("  m_UseHighQualityCurve: 0\n", lowQuality);
                Assert.Contains("  m_SampleRate: 30\n", lowQuality);

                // A loaded clip with m_EditorCurves and m_ClipBindingConstant keeps both when frameRate changes,
                // drops both when SetCurve edits it (keeping m_HasGenericRootTransform: 1), and removes stale
                // synthesized sibling axes when SetEditorCurve edits a partial Transform vector axis.
                var editorAnim = Reference("Reference/unity-6000.0.71f1/clip-assets/files/Assets/Clips/Editor.anim");
                var editorRateSaved = Rewrite(editorAnim, o => { ((AnimationClip)o).frameRate = 30f; return o; });
                Assert.NotNull(editorRateSaved);
                Assert.Equal(editorAnim.Replace("  m_SampleRate: 60\n", "  m_SampleRate: 30\n"), editorRateSaved);

                var editorSetCurveSaved = Rewrite(editorAnim, o =>
                {
                    ((AnimationClip)o).SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 3f));
                    return o;
                });
                Assert.NotNull(editorSetCurveSaved);
                Assert.Contains("  m_EditorCurves: []\n", editorSetCurveSaved);
                Assert.Contains("    genericBindings: []\n", editorSetCurveSaved);
                Assert.Contains("    m_StopTime: 2\n", editorSetCurveSaved);
                Assert.Contains("  m_HasGenericRootTransform: 1\n", editorSetCurveSaved);

                var editorSetEditorCurveSaved = Rewrite(editorAnim, o =>
                {
                    AnimationUtility.SetEditorCurve((AnimationClip)o, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.z"), AnimationCurve.Linear(0f, 0f, 2f, 8f));
                    return o;
                });
                Assert.NotNull(editorSetEditorCurveSaved);
                int posStart = editorSetEditorCurveSaved.IndexOf("  m_PositionCurves:", StringComparison.Ordinal);
                int scaleStart = editorSetEditorCurveSaved.IndexOf("  m_ScaleCurves:", StringComparison.Ordinal);
                var posSection = editorSetEditorCurveSaved.Substring(posStart, scaleStart - posStart);
                Assert.Contains("time: 0\n", posSection);
                Assert.Contains("time: 2\n", posSection);
                Assert.DoesNotContain("time: 1\n", posSection);
                Assert.Contains("    m_StopTime: 2\n", editorSetEditorCurveSaved);

                // Multi-authored Transform m_EditorCurves (x: 0..1, z: 0..2 merged at {0,1,2}): shortening or deleting z
                // replaces stale Flags==0 merged x with its authored m_EditorCurves copy so no phantom t=2 key remains.
                var multiSource = new AnimationClip();
                try
                {
                    AnimationUtility.SetEditorCurve(multiSource, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.x"), AnimationCurve.Linear(0f, 0f, 1f, 2f));
                    AnimationUtility.SetEditorCurve(multiSource, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.z"), AnimationCurve.Linear(0f, 0f, 2f, 4f));
                    var multiYaml = UnityYamlWriter.Write(new Object[] { multiSource }, new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [multiSource] = 7400000 });
                    var shortened = Rewrite(multiYaml, o =>
                    {
                        AnimationUtility.SetEditorCurve((AnimationClip)o, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.z"), AnimationCurve.Linear(0f, 0f, 0.5f, 1f));
                        return o;
                    });
                    Assert.NotNull(shortened);
                    var shortPos = shortened.Substring(shortened.IndexOf("  m_PositionCurves:", StringComparison.Ordinal),
                        shortened.IndexOf("  m_ScaleCurves:", StringComparison.Ordinal) - shortened.IndexOf("  m_PositionCurves:", StringComparison.Ordinal));
                    Assert.Contains("time: 0\n", shortPos);
                    Assert.Contains("time: 0.5\n", shortPos);
                    Assert.Contains("time: 1\n", shortPos);
                    Assert.DoesNotContain("time: 2\n", shortPos);
                    Assert.Contains("    m_StopTime: 1\n", shortened);

                    var deletedZ = Rewrite(multiYaml, o =>
                    {
                        AnimationUtility.SetEditorCurve((AnimationClip)o, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.z"), null);
                        return o;
                    });
                    Assert.NotNull(deletedZ);
                    var delPos = deletedZ.Substring(deletedZ.IndexOf("  m_PositionCurves:", StringComparison.Ordinal),
                        deletedZ.IndexOf("  m_ScaleCurves:", StringComparison.Ordinal) - deletedZ.IndexOf("  m_PositionCurves:", StringComparison.Ordinal));
                    Assert.Contains("time: 0\n", delPos);
                    Assert.Contains("time: 1\n", delPos);
                    Assert.DoesNotContain("time: 2\n", delPos);
                    Assert.Contains("    m_StopTime: 1\n", deletedZ);
                }
                finally { Object.DestroyImmediate(multiSource); }

                // Loaded clip with m_EulerCurves (EulerStart on .x) followed by m_PositionCurves: editing .y clears EulerStart
                // so adjacent curves in m_Curves are never treated as Euler y/z channels.
                var eulerClip = new AnimationClip();
                try
                {
                    AnimationUtility.SetEditorCurve(eulerClip, EditorCurveBinding.FloatCurve("", typeof(Transform), "localEulerAnglesRaw.x"), AnimationCurve.Linear(0f, 0f, 1f, 45f));
                    AnimationUtility.SetEditorCurve(eulerClip, EditorCurveBinding.FloatCurve("Child", typeof(Transform), "m_LocalPosition.x"), AnimationCurve.Linear(0f, 0f, 1f, 3f));
                    var eulerYaml = UnityYamlWriter.Write(new Object[] { eulerClip }, new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [eulerClip] = 7400000 });
                    ClipReader.Read(clip, TestYaml.DocumentBody(eulerYaml), new NullResolver());
                    Assert.Contains(clip.m_Curves, c => c.EulerStart);
                    AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("", typeof(Transform), "localEulerAnglesRaw.y"), AnimationCurve.Linear(0f, 0f, 2f, 90f));
                    Assert.DoesNotContain(clip.m_Curves, c => c.EulerStart);
                }
                finally { Object.DestroyImmediate(eulerClip); }

                // Range updates on loaded clips with non-zero startTime / zero stopTime are gated on Compat.
                var addStartText = File.ReadAllText(Path.Combine(Repo(), "tests", "projects", "animatoradditive", "Assets", "Resources", "AddStart.anim"));
                var poseText = File.ReadAllText(Path.Combine(Repo(), "tests", "projects", "animatorapi", "Assets", "Clips", "Pose.anim"));
                ClipReader.Read(clip, TestYaml.DocumentBody(addStartText), new NullResolver());
                Assert.Equal(0.25f, AnimationUtility.GetAnimationClipSettings(clip).startTime);
                clip.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 2f));
                Assert.Equal(0f, AnimationUtility.GetAnimationClipSettings(clip).startTime);
                Assert.Equal(2f, AnimationUtility.GetAnimationClipSettings(clip).stopTime);
                ClipReader.Read(clip, TestYaml.DocumentBody(poseText), new NullResolver());
                Assert.Equal(0f, clip.length);
                clip.ClearCurves();
                Assert.Equal(1f, clip.length);
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    ClipReader.Read(clip, TestYaml.DocumentBody(addStartText), new NullResolver());
                    clip.SetCurve("", typeof(Transform), "localScale.y", AnimationCurve.Linear(0f, 1f, 2f, 2f));
                    Assert.Equal(0.25f, AnimationUtility.GetAnimationClipSettings(clip).startTime);
                    Assert.Equal(1f, AnimationUtility.GetAnimationClipSettings(clip).stopTime);
                }

                // Reloading an existing clip instance as legacy clears m_SerializedGenericRoot and hasGenericRootTransform.
                ClipReader.Read(clip, TestYaml.DocumentBody(moveText), new NullResolver());
                Assert.True(clip.hasGenericRootTransform);
                Assert.True(clip.m_SerializedGenericRoot);
                ClipReader.Read(clip, TestYaml.DocumentBody(moveText.Replace("  m_Legacy: 0\n", "  m_Legacy: 1\n")), new NullResolver());
                Assert.False(clip.hasGenericRootTransform);
                Assert.False(clip.m_SerializedGenericRoot);
            }
            finally { Object.DestroyImmediate(clip); }
        }

        /// <summary>A document in an older serialization (its keys unprefixed, another version) is
        /// kept as read when its object is edited: nothing is mixed into it.</summary>
        [Fact]
        public void AnOlderSerializationIsKeptAsRead()
        {
            const string older = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!134 &13400000\nPhysicMaterial:\n"
                + "  m_ObjectHideFlags: 0\n  m_Name: Slippy\n  dynamicFriction: 0.1\n  staticFriction: 0.1\n  bounciness: 0\n"
                + "  frictionCombine: 0\n  bounceCombine: 0\n";
            Assert.Null(Rewrite(older, o => { ((PhysicsMaterial)o).bounciness = 0.9f; return o; }));
            var mesh = Reference("Assets/Native/Tri.asset");
            Assert.Null(Rewrite(mesh.Replace("  serializedVersion: 11\n", "  serializedVersion: 10\n"), o => o));
            Assert.Null(Rewrite(mesh.Replace("    serializedVersion: 3\n    m_VertexCount", "    serializedVersion: 2\n    m_VertexCount"), o => o));
        }

        /// <summary>Legacy Texture2D documents (serializedVersion: 2, authored before 6000.0) are
        /// upgraded to serializedVersion: 3 when saved on 6000.0 (dropping m_ForcedFallbackFormat,
        /// m_DownscaleFallback and m_IgnoreMasterTextureLimit, inserting absent v3 fields in
        /// canonical order, and writing edited pixel data or keeping pixels intact when only
        /// another document in the file is dirty; tests/projects/tmpatlas LegacyPackages).
        /// Unreadable/compressed edited textures and unmeasured release families stay kept as read.</summary>
        [Fact]
        public void LegacyTexture2DVersion2UpgradesToVersion3OnMeasuredSave()
        {
            const string tex2022 =
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!28 &2800000\nTexture2D:\n"
                + "  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {fileID: 0}\n  m_PrefabInstance: {fileID: 0}\n  m_PrefabAsset: {fileID: 0}\n"
                + "  m_Name: LegacyAtlas\n  m_ImageContentsHash:\n    serializedVersion: 2\n    Hash: 00000000000000000000000000000000\n"
                + "  m_ForcedFallbackFormat: 4\n  m_DownscaleFallback: 0\n  m_IsAlphaChannelOptional: 0\n  serializedVersion: 2\n"
                + "  m_Width: 4\n  m_Height: 4\n  m_CompleteImageSize: 16\n  m_MipsStripped: 0\n  m_TextureFormat: 1\n  m_MipCount: 1\n"
                + "  m_IsReadable: 1\n  m_IsPreProcessed: 0\n  m_IgnoreMipmapLimit: 1\n  m_MipmapLimitGroupName: \n"
                + "  m_StreamingMipmaps: 0\n  m_StreamingMipmapsPriority: 0\n  m_VTOnly: 0\n  m_AlphaIsTransparency: 0\n"
                + "  m_ImageCount: 1\n  m_TextureDimension: 2\n  m_TextureSettings:\n    serializedVersion: 2\n"
                + "    m_FilterMode: 1\n    m_Aniso: 1\n    m_MipBias: 0\n    m_WrapU: 0\n    m_WrapV: 0\n    m_WrapW: 0\n"
                + "  m_LightmapFormat: 0\n  m_ColorSpace: 0\n  m_PlatformBlob: \n  image data: 16\n  _typelessdata: 000102030405060708090a0b0c0d0e0f\n"
                + "  m_StreamData:\n    serializedVersion: 2\n    offset: 0\n    size: 0\n    path: \n";

            const string tex2019 =
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!28 &2800000\nTexture2D:\n"
                + "  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {fileID: 0}\n  m_PrefabInstance: {fileID: 0}\n  m_PrefabAsset: {fileID: 0}\n"
                + "  m_Name: Legacy2019\n  m_ImageContentsHash:\n    serializedVersion: 2\n    Hash: 00000000000000000000000000000000\n"
                + "  m_ForcedFallbackFormat: 4\n  m_DownscaleFallback: 0\n  serializedVersion: 2\n"
                + "  m_Width: 2\n  m_Height: 2\n  m_CompleteImageSize: 4\n  m_TextureFormat: 1\n  m_MipCount: 1\n"
                + "  m_IsReadable: 1\n  m_IgnoreMasterTextureLimit: 1\n  m_StreamingMipmaps: 0\n  m_StreamingMipmapsPriority: 0\n"
                + "  m_AlphaIsTransparency: 1\n  m_ImageCount: 1\n  m_TextureDimension: 2\n  m_TextureSettings:\n    serializedVersion: 2\n"
                + "    m_FilterMode: 1\n    m_Aniso: 1\n    m_MipBias: 0\n    m_WrapU: 0\n    m_WrapV: 0\n    m_WrapW: 0\n"
                + "  m_LightmapFormat: 0\n  m_ColorSpace: 0\n  image data: 4\n  _typelessdata: 01020304\n"
                + "  m_StreamData:\n    serializedVersion: 2\n    offset: 0\n    size: 0\n    path: \n";

            using var release = TestRelease.Pin(TestRelease.Measured);

            // Reinitializing a Unity 2022 v2 texture shrinks its image data and upgrades to v3.
            var shrunk = Rewrite(tex2022, o => { ((Texture2D)o).Reinitialize(1, 1, TextureFormat.Alpha8, false); return o; });
            Assert.NotNull(shrunk);
            Assert.Contains("\n  serializedVersion: 3\n", shrunk);
            Assert.DoesNotContain("m_ForcedFallbackFormat", shrunk);
            Assert.DoesNotContain("m_DownscaleFallback", shrunk);
            Assert.Contains("\n  m_Width: 1\n  m_Height: 1\n  m_CompleteImageSize: 1\n", shrunk);
            Assert.Contains("\n  m_IgnoreMipmapLimit: 1\n", shrunk);
            Assert.Contains("\n  image data: 1\n  _typelessdata: cd\n", shrunk);

            // A Unity 2019/2021 v2 texture migrates m_IgnoreMasterTextureLimit, preserves m_AlphaIsTransparency,
            // and inserts absent v3 fields in Unity's canonical order.
            var upgraded2019 = Rewrite(tex2019, o => { ((Texture2D)o).Reinitialize(1, 1, TextureFormat.Alpha8, false); return o; });
            Assert.NotNull(upgraded2019);
            Assert.Contains("\n  m_IsAlphaChannelOptional: 0\n  serializedVersion: 3\n", upgraded2019);
            Assert.Contains("\n  m_IsReadable: 1\n  m_IsPreProcessed: 0\n  m_IgnoreMipmapLimit: 1\n  m_MipmapLimitGroupName: \n", upgraded2019);
            Assert.Contains("\n  m_StreamingMipmapsPriority: 0\n  m_VTOnly: 0\n  m_AlphaIsTransparency: 1\n", upgraded2019);
            Assert.Contains("\n  m_ColorSpace: 0\n  m_PlatformBlob: \n  image data: 1\n  _typelessdata: cd\n", upgraded2019);
            Assert.DoesNotContain("m_ForcedFallbackFormat", upgraded2019);
            Assert.DoesNotContain("m_DownscaleFallback", upgraded2019);
            Assert.DoesNotContain("m_IgnoreMasterTextureLimit", upgraded2019);

            // A zero-sized v2 texture (e.g. an already-cleared dynamic font atlas) upgrades cleanly without throwing.
            var zeroV2 = tex2019
                .Replace("  m_Width: 2\n  m_Height: 2\n  m_CompleteImageSize: 4\n", "  m_Width: 0\n  m_Height: 0\n  m_CompleteImageSize: 0\n")
                .Replace("  image data: 4\n  _typelessdata: 01020304\n", "  image data: 0\n  _typelessdata: \n");
            var upgradedZero = Rewrite(zeroV2);
            Assert.NotNull(upgradedZero);
            Assert.Contains("\n  serializedVersion: 3\n", upgradedZero);
            Assert.Contains("\n  m_Width: 0\n  m_Height: 0\n  m_CompleteImageSize: 0\n", upgradedZero);
            Assert.Contains("\n  image data: 0\n  _typelessdata: \n", upgradedZero);

            // A non-dirty v2 texture in a multi-document file being saved upgrades its schema while keeping pixels intact.
            var docs = UnityYamlText.Parse(tex2019);
            var cleanTex = new Texture2D(1, 1);
            try
            {
                Read(cleanTex, tex2019);
                EditorUtility.ClearDirty(cleanTex);
                int unlocated = 0;
                var ids = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [cleanTex] = docs[0].FileId };
                Assert.True(NativeDocuments.Write(docs[0], cleanTex, ids, new AssetDatabaseRuntime.Locations(), ref unlocated));
                var schemaOnly = UnityYamlText.Write(docs);
                Assert.Contains("\n  serializedVersion: 3\n", schemaOnly);
                Assert.DoesNotContain("m_ForcedFallbackFormat", schemaOnly);
                Assert.Contains("\n  m_IgnoreMipmapLimit: 1\n", schemaOnly);
                Assert.Contains("\n  image data: 4\n  _typelessdata: 01020304\n", schemaOnly);
            }
            finally { Object.DestroyImmediate(cleanTex); }

            // Dirty unreadable v2 texture is still kept as read (cannot write edited pixels).
            Assert.Null(Rewrite(tex2022.Replace("  m_IsReadable: 1\n", "  m_IsReadable: 0\n")));

            // Unmeasured release family keeps legacy v2 Texture2D as read.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Assert.Null(Rewrite(tex2022, o => { ((Texture2D)o).Reinitialize(1, 1, TextureFormat.Alpha8, false); return o; }));
            }
        }

        /// <summary>A mesh read from its file holds its file's layout; bone weights set later add the
        /// skin channels to it, so they are listed.</summary>
        [Fact]
        public void BoneWeightsSetOnAReadMeshAreInItsLayout()
        {
            var mesh = new Mesh();
            try
            {
                mesh.ReadSerialized(TestYaml.DocumentBody(Reference("Assets/Native/Tri.asset")), new NullResolver());
                Assert.False(mesh.HasVertexAttribute(UnityEngine.Rendering.VertexAttribute.BlendWeight));
                mesh.boneWeights = new[] { new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f } };
                Assert.True(mesh.HasVertexAttribute(UnityEngine.Rendering.VertexAttribute.BlendWeight));
                Assert.True(mesh.HasVertexAttribute(UnityEngine.Rendering.VertexAttribute.BlendIndices));
                Assert.Equal(3, mesh.boneWeights.Length);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        /// <summary>The engine's own applies (a font atlas, a terrain's alphamaps, an import)
        /// do not dirty an asset texture; a script's Apply does. Under a release family without the
        /// measurement, edits of an asset this session did not make dirty nothing and its document
        /// is kept as read.</summary>
        [Fact]
        public void EngineAppliesAndUnmeasuredFamiliesDirtyNothing()
        {
            // Measured on 6000.0 (other families keep their earlier, unmeasured behaviour).
            using var release = TestRelease.Pin(TestRelease.Measured);
            var texture = new Texture2D(2, 2);
            var physics = new PhysicsMaterial();
            try
            {
                texture.IsPersistentAsset = true;
                texture.ApplyQuietly();
                Assert.False(EditorUtility.IsDirty(texture));
                texture.Apply();
                Assert.True(EditorUtility.IsDirty(texture));
                EditorUtility.ClearDirty(texture);
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    texture.Apply();
                    Assert.False(EditorUtility.IsDirty(texture));
                    physics.IsPersistentAsset = true;
                    physics.bounciness = 0.9f;
                    Assert.False(EditorUtility.IsDirty(physics));
                    Assert.Null(Rewrite(Reference("Assets/Native/Bouncy.physicMaterial"), o => { ((PhysicsMaterial)o).bounciness = 0.9f; return o; }));
                }
            }
            finally
            {
                Object.DestroyImmediate(texture);
                Object.DestroyImmediate(physics);
            }
        }

        [Fact]
        public void EveryUnityWrittenNativeDocumentIsWrittenAgainUnchanged()
        {
            var root = Path.Combine(Repo(), "tests", "projects");
            var checkedFiles = 0;
            var failures = new List<string>();
            foreach (var file in ProjectFiles(root)
                         .Where(f => f.EndsWith(".asset", StringComparison.Ordinal) || f.EndsWith(".physicMaterial", StringComparison.Ordinal)
                             || f.EndsWith(".anim", StringComparison.Ordinal) || f.EndsWith(".file", StringComparison.Ordinal)))
            {
                var relative = Path.GetRelativePath(root, file).Replace('\\', '/');
                var text = File.ReadAllText(file);
                if (!text.StartsWith(UnityYamlText.Preamble, StringComparison.Ordinal)) continue;
                if (!text.Contains("--- !u!43 &") && !text.Contains("--- !u!28 &") && !text.Contains("--- !u!74 &") && !text.Contains("--- !u!134 &")) continue;
                string written;
                try { written = Rewrite(text); }
                catch (Exception e) { failures.Add(file + ": " + e.GetType().Name + " " + e.Message); continue; }
                checkedFiles++;
                if (written == null) { m_Output.WriteLine("kept as read: " + file); continue; }
                var normalized = text.Replace("\r\n", "\n");
                // Loading and re-saving an uncompiled non-legacy SetCurve-created clip with root
                // position/rotation/Euler curves updates m_HasGenericRootTransform from 0 to 1,
                // matching Unity 6000.0.71f1 (native-saves Move.anim).
                bool expectedClipRootUpgrade = false;
                if (text.Contains("--- !u!74 &") && !normalized.Contains("  m_Legacy: 1\n")
                    && normalized.Contains("  m_HasGenericRootTransform: 0\n")
                    && written == normalized.Replace("  m_HasGenericRootTransform: 0\n", "  m_HasGenericRootTransform: 1\n"))
                {
                    var probeClip = new AnimationClip();
                    try
                    {
                        Read(probeClip, normalized);
                        expectedClipRootUpgrade = probeClip.HasRootTransformCurves();
                    }
                    finally { Object.DestroyImmediate(probeClip); }
                }
                if (written != normalized && !expectedClipRootUpgrade && !(relative == SNormMinimumMesh && written == text.Replace(SNormMinimum, SNormMinimumWritten)))
                {
                    var a = text.Replace("\r\n", "\n").Split('\n');
                    var b = written.Split('\n');
                    int i = 0;
                    while (i < a.Length && i < b.Length && a[i] == b[i]) i++;
                    failures.Add(file + ": line " + (i + 1) + ": " + (i < a.Length ? a[i] : "<end>") + " => " + (i < b.Length ? b[i] : "<end>"));
                }
            }
            foreach (var f in failures) m_Output.WriteLine(f);
            m_Output.WriteLine("checked " + checkedFiles);
            Assert.True(checkedFiles > 0);
            Assert.Empty(failures);
        }
    }
}
