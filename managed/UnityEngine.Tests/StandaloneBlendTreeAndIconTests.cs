using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("EngineState")]
    public class StandaloneBlendTreeAndIconTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Warnings = new List<string>();
            internal CapturingLogHandler(ILogHandler inner) => m_Inner = inner;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning)
                    Warnings.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
                m_Inner?.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) =>
                m_Inner?.LogException(exception, context);
        }

        static YNode Ref(long fileId, string guid = null, int type = 0)
        {
            if (string.IsNullOrEmpty(guid))
                return YNode.MakeMap(("fileID", YNode.MakeScalar(fileId.ToString())));
            return YNode.MakeMap(
                ("fileID", YNode.MakeScalar(fileId.ToString())),
                ("guid", YNode.MakeScalar(guid)),
                ("type", YNode.MakeScalar(type.ToString())));
        }

        static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };

        static List<YDocument> BuildMultiClipModelDocs(
            string guid,
            long rootGoId,
            params (long FileId, string Name)[] clips)
        {
            var docs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 1,
                    FileId = rootGoId,
                    TypeName = "GameObject",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("AnimRig")),
                        ("m_IsActive", YNode.MakeScalar("1")),
                        ("m_Layer", YNode.MakeScalar("0")),
                        ("m_TagString", YNode.MakeScalar("Untagged")),
                        ("m_Component", Seq(YNode.MakeMap(("component", Ref(400000))))))
                },
                new YDocument
                {
                    ClassId = 4,
                    FileId = 400000,
                    TypeName = "Transform",
                    Body = YNode.MakeMap(
                        ("m_GameObject", Ref(rootGoId)),
                        ("m_Father", Ref(0)),
                        ("m_Children", Seq()))
                },
            };
            for (int i = 0; i < clips.Length; i++)
            {
                docs.Add(new YDocument
                {
                    ClassId = 74,
                    FileId = clips[i].FileId,
                    TypeName = "AnimationClip",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar(clips[i].Name)),
                        ("m_SampleRate", YNode.MakeScalar("30")),
                        ("m_UnboundModel", YNode.MakeScalar(guid)),
                        ("m_UnboundClip", YNode.MakeScalar(i.ToString())))
                });
            }
            return docs;
        }

        [Fact]
        public void NestedBlendTreeAndOverrideControllerResolveMultiSubAssetModelClipsInStandalone()
        {
            const string modelAGuid = "1111111111111111111111111111111a";
            const string modelBGuid = "2222222222222222222222222222222b";
            const string controllerGuid = "3333333333333333333333333333333c";
            const string overrideGuid = "4444444444444444444444444444444d";
            const long idleClipId = 7400000;
            const long walkClipId = 7400002;
            const long hashedRunClipId = -5515984316546590077;
            const long overrideWalkClipId = 7400004;

            var modelADocs = BuildMultiClipModelDocs(
                modelAGuid,
                919132149155446097,
                (idleClipId, "Idle"),
                (walkClipId, "Walk"),
                (hashedRunClipId, "RunHashed"));
            var modelBDocs = BuildMultiClipModelDocs(
                modelBGuid,
                919132149155446098,
                (overrideWalkClipId, "WalkFast"));

            var controllerDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 91,
                    FileId = 9100000,
                    TypeName = "AnimatorController",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("Locomotion")),
                        ("m_AnimatorParameters", Seq(
                            YNode.MakeMap(("m_Name", YNode.MakeScalar("Speed")), ("m_Type", YNode.MakeScalar("1"))),
                            YNode.MakeMap(("m_Name", YNode.MakeScalar("Lean")), ("m_Type", YNode.MakeScalar("1"))))),
                        ("m_AnimatorLayers", Seq(
                            YNode.MakeMap(
                                ("m_Name", YNode.MakeScalar("Base Layer")),
                                ("m_StateMachine", Ref(100)),
                                ("m_DefaultWeight", YNode.MakeScalar("1"))))))
                },
                new YDocument
                {
                    ClassId = 1107,
                    FileId = 100,
                    TypeName = "AnimatorStateMachine",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("Base Layer")),
                        ("m_DefaultState", Ref(101)),
                        ("m_ChildStates", Seq(YNode.MakeMap(("m_State", Ref(101))))))
                },
                new YDocument
                {
                    ClassId = 1102,
                    FileId = 101,
                    TypeName = "AnimatorState",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("Move")),
                        ("m_Motion", Ref(200)))
                },
                new YDocument
                {
                    ClassId = 206,
                    FileId = 200,
                    TypeName = "BlendTree",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("OuterLocomotion")),
                        ("m_BlendParameter", YNode.MakeScalar("Speed")),
                        ("m_Childs", Seq(
                            YNode.MakeMap(("m_Motion", Ref(idleClipId, modelAGuid, 3)), ("m_Threshold", YNode.MakeScalar("0"))),
                            YNode.MakeMap(("m_Motion", Ref(201)), ("m_Threshold", YNode.MakeScalar("1"))))))
                },
                new YDocument
                {
                    ClassId = 206,
                    FileId = 201,
                    TypeName = "BlendTree",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("InnerMove")),
                        ("m_BlendParameter", YNode.MakeScalar("Lean")),
                        ("m_Childs", Seq(
                            YNode.MakeMap(("m_Motion", Ref(walkClipId, modelAGuid, 3)), ("m_Threshold", YNode.MakeScalar("0"))),
                            YNode.MakeMap(("m_Motion", Ref(hashedRunClipId, modelAGuid, 3)), ("m_Threshold", YNode.MakeScalar("1"))))))
                },
            };

            var overrideDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 221,
                    FileId = 22100000,
                    TypeName = "AnimatorOverrideController",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("FastLocomotion")),
                        ("m_Controller", Ref(9100000, controllerGuid, 2)),
                        ("m_Clips", Seq(
                            YNode.MakeMap(
                                ("m_OriginalClip", Ref(walkClipId, modelAGuid, 3)),
                                ("m_OverrideClip", Ref(overrideWalkClipId, modelBGuid, 3))))))
                }
            };

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            var prevDocOverride = Native.DocumentLoaderOverride;
            var prevCallOverride = Native.CallOverride;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var logCapture = new CapturingLogHandler(prevLogHandler);
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                AssetDatabaseRuntime.Clear();
                MissingMotion.ResetReported();
                Debug.unityLogger.logHandler = logCapture;

                AssetDatabaseRuntime.InfoOverride = g => g switch
                {
                    modelAGuid => new AssetDatabaseRuntime.AssetInfo { Guid = modelAGuid, Path = "Assets/Models/HeroA.fbx", Kind = "model", MainFileId = 919132149155446097 },
                    modelBGuid => new AssetDatabaseRuntime.AssetInfo { Guid = modelBGuid, Path = "Assets/Models/HeroB.fbx", Kind = "model", MainFileId = 919132149155446098 },
                    controllerGuid => new AssetDatabaseRuntime.AssetInfo { Guid = controllerGuid, Path = "Assets/Anim/Locomotion.controller", Kind = "yaml", MainFileId = 9100000 },
                    overrideGuid => new AssetDatabaseRuntime.AssetInfo { Guid = overrideGuid, Path = "Assets/Anim/FastLocomotion.overrideController", Kind = "yaml", MainFileId = 22100000 },
                    _ => null,
                };
                Native.CallOverride = (method, _) => method == "model-messages" ? "{\"errors\":[],\"warnings\":[]}" : "{}";
                Native.DocumentLoaderOverride = key =>
                {
                    if (key.StartsWith("subdoc:", StringComparison.Ordinal))
                    {
                        var rest = key.Substring("subdoc:".Length);
                        int colon = rest.IndexOf(':');
                        long fid = long.Parse(rest.Substring(0, colon));
                        string g = rest.Substring(colon + 1);
                        var src = g == modelAGuid ? modelADocs : g == modelBGuid ? modelBDocs : null;
                        var match = src?.FirstOrDefault(d => d.FileId == fid && d.ClassId == 74);
                        return match != null ? new List<YDocument> { match } : new List<YDocument>();
                    }
                    return key switch
                    {
                        modelAGuid => modelADocs,
                        modelBGuid => modelBDocs,
                        controllerGuid => controllerDocs,
                        overrideGuid => overrideDocs,
                        _ => null,
                    };
                };

                var aoc = AssetDatabaseRuntime.Load(overrideGuid, 22100000, typeof(AnimatorOverrideController)) as AnimatorOverrideController;
                Assert.NotNull(aoc);
                var ctrl = aoc.runtimeAnimatorController;
                Assert.NotNull(ctrl);
                Assert.NotNull(ctrl.Graph);
                Assert.Single(ctrl.m_Layers);

                var state = ctrl.m_Layers[0].StateMachine.DefaultState;
                Assert.NotNull(state);
                var outerBt = AnimatorModelAdapters.ExtractBlendTree(state.Motion);
                Assert.NotNull(outerBt);
                Assert.Equal(2, outerBt.Children.Count);
                var idleClip = Assert.IsType<AnimationClip>(outerBt.Children[0].motion);
                Assert.Equal("Idle", idleClip.name);

                var innerBt = AnimatorModelAdapters.ExtractBlendTree(outerBt.Children[1].motion);
                Assert.NotNull(innerBt);
                Assert.Equal(2, innerBt.Children.Count);
                var walkClip = Assert.IsType<AnimationClip>(innerBt.Children[0].motion);
                var runClip = Assert.IsType<AnimationClip>(innerBt.Children[1].motion);
                Assert.Equal("Walk", walkClip.name);
                Assert.Equal("RunHashed", runClip.name);

                // Override maps Walk -> WalkFast while keeping Idle and RunHashed intact.
                var overriddenWalk = aoc[walkClip];
                Assert.NotNull(overriddenWalk);
                Assert.Equal("WalkFast", overriddenWalk.name);
                Assert.Empty(logCapture.Warnings);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                Native.DocumentLoaderOverride = prevDocOverride;
                Native.CallOverride = prevCallOverride;
                AssetDatabaseRuntime.Clear();
            }
        }

        [Fact]
        public void AndroidMissingSubAssetFallbackDoesNotSubstituteMainObjectMotion()
        {
            const string animOnlyGuid = "5555555555555555555555555555555e";
            const string modelGuid = "5555555555555555555555555555555d";
            const string textGuid = "6666666666666666666666666666666f";
            var animDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 74,
                    FileId = 7400000,
                    TypeName = "AnimationClip",
                    Body = YNode.MakeMap(("m_Name", YNode.MakeScalar("OnlyClip")), ("m_SampleRate", YNode.MakeScalar("30")))
                }
            };
            var modelDocs = BuildMultiClipModelDocs(modelGuid, 919132149155446099, (7400000, "RigIdle"));
            var textDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 49,
                    FileId = 4900000,
                    TypeName = "TextAsset",
                    Body = YNode.MakeMap(("m_Name", YNode.MakeScalar("Cert")), ("m_Script", YNode.MakeScalar("hello")))
                }
            };

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            var prevDocOverride = Native.DocumentLoaderOverride;
            var prevCallOverride = Native.CallOverride;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                AssetDatabaseRuntime.Clear();
                AssetDatabaseRuntime.InfoOverride = g => g switch
                {
                    animOnlyGuid => new AssetDatabaseRuntime.AssetInfo { Guid = animOnlyGuid, Path = "Assets/Anim/OnlyClip.anim", Kind = "yaml", MainFileId = 7400000 },
                    modelGuid => new AssetDatabaseRuntime.AssetInfo { Guid = modelGuid, Path = "Assets/Models/Rig.fbx", Kind = "model", MainFileId = 919132149155446099 },
                    textGuid => new AssetDatabaseRuntime.AssetInfo { Guid = textGuid, Path = "Assets/Data/cert.pem", Kind = "yaml", MainFileId = 4900000 },
                    _ => null,
                };
                Native.CallOverride = (method, _) => method == "model-messages" ? "{\"errors\":[],\"warnings\":[]}" : "{}";
                Native.DocumentLoaderOverride = key => key switch
                {
                    animOnlyGuid => animDocs,
                    modelGuid => modelDocs,
                    textGuid => textDocs,
                    _ => null,
                };

                var validClip = AssetDatabaseRuntime.Load(animOnlyGuid, 7400000, typeof(Motion)) as AnimationClip;
                Assert.NotNull(validClip);
                Assert.Equal("OnlyClip", validClip.name);

                var missingClip = AssetDatabaseRuntime.Load(animOnlyGuid, 7400002, typeof(Motion));
                Assert.Null(missingClip);

                // Missing sub-asset on a model (GameObject MainObject) with untyped expected must also return null.
                Assert.Null(AssetDatabaseRuntime.Load(modelGuid, 7499999, typeof(Object)));
                Assert.Null(AssetDatabaseRuntime.Load(modelGuid, 7499999, null));

                // Control: ScriptedImporter TextAsset with non-matching fileID still resolves MainObject on Android.
                var fallbackText = AssetDatabaseRuntime.Load(textGuid, -123456789L, typeof(TextAsset)) as TextAsset;
                Assert.NotNull(fallbackText);
                Assert.Equal("Cert", fallbackText.name);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                Native.DocumentLoaderOverride = prevDocOverride;
                Native.CallOverride = prevCallOverride;
                AssetDatabaseRuntime.Clear();
            }
        }

        [Fact]
        public void StandaloneObjectGraphPrunesOrphanedControllerBlendTreesAndSkipsGameObjectIcon()
        {
            const string validClipGuid = "77777777777777777777777777777771";
            const string orphanAssetGuid = "88888888888888888888888888888882";
            const string iconTexGuid = "99999999999999999999999999999993";

            var validClipDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 74,
                    FileId = 7400000,
                    TypeName = "AnimationClip",
                    Body = YNode.MakeMap(("m_Name", YNode.MakeScalar("LiveIdle")), ("m_SampleRate", YNode.MakeScalar("30")))
                }
            };
            var iconTexDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 28,
                    FileId = 2800000,
                    TypeName = "Texture2D",
                    Body = YNode.MakeMap(("m_Name", YNode.MakeScalar("GizmoIcon")))
                }
            };
            var controllerDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 91,
                    FileId = 9100000,
                    TypeName = "AnimatorController",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("Hero")),
                        ("m_AnimatorLayers", Seq(
                            YNode.MakeMap(("m_Name", YNode.MakeScalar("Base Layer")), ("m_StateMachine", Ref(100))))))
                },
                new YDocument
                {
                    ClassId = 1107,
                    FileId = 100,
                    TypeName = "AnimatorStateMachine",
                    Body = YNode.MakeMap(
                        ("m_DefaultState", Ref(101)),
                        ("m_ChildStates", Seq(YNode.MakeMap(("m_State", Ref(101))))))
                },
                new YDocument
                {
                    ClassId = 1102,
                    FileId = 101,
                    TypeName = "AnimatorState",
                    Body = YNode.MakeMap(("m_Name", YNode.MakeScalar("Idle")), ("m_Motion", Ref(200)))
                },
                new YDocument
                {
                    ClassId = 206,
                    FileId = 200,
                    TypeName = "BlendTree",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("LiveBT")),
                        ("m_Childs", Seq(YNode.MakeMap(("m_Motion", Ref(7400000, validClipGuid, 2))))))
                },
                new YDocument
                {
                    ClassId = 206,
                    FileId = 999,
                    TypeName = "BlendTree",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("OrphanBT")),
                        ("m_Childs", Seq(YNode.MakeMap(("m_Motion", Ref(7499999, orphanAssetGuid, 3))))))
                },
            };
            var prefabDocs = new List<YDocument>
            {
                new YDocument
                {
                    ClassId = 1,
                    FileId = 1000,
                    TypeName = "GameObject",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("Marker")),
                        ("m_IsActive", YNode.MakeScalar("1")),
                        ("m_Icon", Ref(2800000, iconTexGuid, 3)),
                        ("m_Component", Seq(YNode.MakeMap(("component", Ref(1001))))))
                },
                new YDocument
                {
                    ClassId = 4,
                    FileId = 1001,
                    TypeName = "Transform",
                    Body = YNode.MakeMap(
                        ("m_GameObject", Ref(1000)),
                        ("m_Father", Ref(0)),
                        ("m_Children", Seq()))
                },
                new YDocument
                {
                    ClassId = 1,
                    FileId = 1002,
                    TypeName = "GameObject",
                    Body = YNode.MakeMap(
                        ("m_Name", YNode.MakeScalar("EditorDotMarker")),
                        ("m_IsActive", YNode.MakeScalar("1")),
                        ("m_Icon", Ref(4422084297763085999L, "0000000000000000d000000000000000", 0)),
                        ("m_Component", Seq(YNode.MakeMap(("component", Ref(1003))))))
                },
                new YDocument
                {
                    ClassId = 4,
                    FileId = 1003,
                    TypeName = "Transform",
                    Body = YNode.MakeMap(
                        ("m_GameObject", Ref(1002)),
                        ("m_Father", Ref(0)),
                        ("m_Children", Seq()))
                },
            };

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            var prevDocOverride = Native.DocumentLoaderOverride;
            var prevCallOverride = Native.CallOverride;
            int orphanLookups = 0;
            int editorResourceCalls = 0;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var logCapture = new CapturingLogHandler(prevLogHandler);
            try
            {
                AssetDatabaseRuntime.InfoOverride = g =>
                {
                    if (g == orphanAssetGuid) orphanLookups++;
                    return g switch
                    {
                        validClipGuid => new AssetDatabaseRuntime.AssetInfo { Guid = validClipGuid, Path = "Assets/Anim/LiveIdle.anim", Kind = "yaml", MainFileId = 7400000 },
                        orphanAssetGuid => new AssetDatabaseRuntime.AssetInfo { Guid = orphanAssetGuid, Path = "Assets/Models/Orphan.fbx", Kind = "model", MainFileId = 1 },
                        iconTexGuid => new AssetDatabaseRuntime.AssetInfo { Guid = iconTexGuid, Path = "Assets/Icons/Gizmo.png", Kind = "yaml", MainFileId = 2800000 },
                        _ => null,
                    };
                };
                Native.CallOverride = (method, _) =>
                {
                    if (method == "editor-resource") editorResourceCalls++;
                    return "{}";
                };
                Native.DocumentLoaderOverride = key => key switch
                {
                    validClipGuid => validClipDocs,
                    iconTexGuid => iconTexDocs,
                    _ => null,
                };
                Debug.unityLogger.logHandler = logCapture;

                // Standalone mode: orphaned BlendTree is pruned and GameObject.m_Icon is not resolved.
                ProjectInfo.IsAndroidPlayer = true;
                AssetDatabaseRuntime.Clear();
                MissingMotion.ResetReported();

                var standaloneCtrl = ObjectGraphBuilder.Build(
                    controllerDocs, "Assets/Anim/Hero.controller", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    ObjectGraphBuilder.Kind.Asset, null);
                Assert.True(standaloneCtrl.Objects.ContainsKey(200));
                Assert.False(standaloneCtrl.Objects.ContainsKey(999));
                Assert.Equal(0, orphanLookups);
                Assert.Empty(logCapture.Warnings);

                var standalonePrefab = ObjectGraphBuilder.Build(
                    prefabDocs, "Assets/Prefabs/Marker.prefab", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    ObjectGraphBuilder.Kind.PrefabAsset, null);
                var standaloneGo = Assert.IsType<GameObject>(standalonePrefab.Objects[1000]);
                Assert.Null(standaloneGo.m_Icon);
                Assert.Equal(0, editorResourceCalls);

                // Control (Editor mode): orphaned sub-asset remains loadable and GameObject.m_Icon resolves.
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                AssetDatabaseRuntime.Clear();
                MissingMotion.ResetReported();

                var editorCtrl = ObjectGraphBuilder.Build(
                    controllerDocs, "Assets/Anim/Hero.controller", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    ObjectGraphBuilder.Kind.Asset, null);
                Assert.True(editorCtrl.Objects.ContainsKey(999));

                var editorPrefab = ObjectGraphBuilder.Build(
                    prefabDocs, "Assets/Prefabs/Marker.prefab", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    ObjectGraphBuilder.Kind.PrefabAsset, null);
                var editorGo = Assert.IsType<GameObject>(editorPrefab.Objects[1000]);
                Assert.NotNull(editorGo.m_Icon);
                Assert.True(editorResourceCalls > 0, "control: Editor mode must attempt to resolve unity editor resources GameObject.m_Icon");
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                Native.DocumentLoaderOverride = prevDocOverride;
                Native.CallOverride = prevCallOverride;
                AssetDatabaseRuntime.Clear();
            }
        }

        [Fact]
        public void MissingMotionReportSilentForMissingGuidAndWarnsOnceForExistingAssetMissingClip()
        {
            const string missingGuid = "deadbeefdeadbeefdeadbeefdeadbeef";
            const string existingGuid = "cafebabecafebabecafebabecafebabe";
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var logCapture = new CapturingLogHandler(prevLogHandler);
            try
            {
                MissingMotion.ResetReported();
                AssetDatabaseRuntime.InfoOverride = g => g == existingGuid
                    ? new AssetDatabaseRuntime.AssetInfo { Guid = existingGuid, Path = "Assets/Models/Hero.fbx", Kind = "model", MainFileId = 1 }
                    : null;
                Debug.unityLogger.logHandler = logCapture;

                // Deleted/non-existent external GUID and dangling local ref resolve silently to null.
                MissingMotion.Report(new ObjectRef(7400000, missingGuid, 3), "blend tree 'Idle'");
                MissingMotion.Report(new ObjectRef(12345, "", 0), "blend tree 'Idle'");
                Assert.Empty(logCapture.Warnings);

                // Existing asset missing the requested clip fileID warns once.
                MissingMotion.Report(new ObjectRef(7499999, existingGuid, 3), "blend tree 'Idle'");
                MissingMotion.Report(new ObjectRef(7499999, existingGuid, 3), "blend tree 'Idle'");
                var warning = Assert.Single(logCapture.Warnings);
                Assert.Contains("Assets/Models/Hero.fbx has no such clip", warning);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                MissingMotion.ResetReported();
            }
        }
    }
}
