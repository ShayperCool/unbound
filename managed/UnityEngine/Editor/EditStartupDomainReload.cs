using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Unbound.Runtime;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
using UnityEditor.Scripting.ScriptCompilation;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    /// <summary>
    /// Reloads Direct Play's collectible Edit-startup <see cref="GameDomain"/> into a fresh
    /// non-collectible Play domain after <c>OnPostprocessAllAssets</c> runs at project open
    /// (Unity 6000.0, <c>tests/projects/startupeditorupdates</c>): every Edit-domain static field
    /// and delegate is cleared while imported pure-engine assets (<see cref="Texture2D"/>,
    /// <see cref="Sprite"/>, etc.), <see cref="SessionState"/>, <see cref="PlayerPrefs"/> and
    /// <see cref="SettingsAssets"/> stay intact in memory, and unsaved dirty YAML/created assets
    /// that hold scripted types from the Edit domain are round-tripped in memory into the new
    /// domain with their dirty state preserved.
    /// </summary>
    internal static class EditStartupDomainReload
    {
        internal sealed class CapturedAsset
        {
            internal string Guid;
            internal string Path;
            internal string Yaml;
            internal long MainFileId;
            internal bool Created;
            internal bool Unsaved;
            internal bool MainRemoved;
            internal List<long> AddedFileIds;
            internal List<(long FileId, int Count)> Dirty = new List<(long, int)>();
        }

        /// <summary>Engine and Editor types whose static delegate/event fields game code can
        /// subscribe to during Edit-mode startup import. Explicit so sweeping never invokes static
        /// constructors on unrelated engine classes.</summary>
        static readonly Type[] s_DelegateOwners =
        {
            typeof(EditorApplication),
            typeof(AssemblyReloadEvents),
            typeof(Selection),
            typeof(Undo),
            typeof(Application),
            typeof(SceneManager),
            typeof(EditorSceneManager),
            typeof(CompilationPipeline),
            typeof(UnityEditor.Build.BuildDefines),
            typeof(RenderPipelineManager),
            typeof(GraphicsSettings),
            typeof(QualitySettings),
            typeof(PrefabUtility),
            typeof(PrefabStageUtility),
            typeof(PrefabStage),
            typeof(SceneHierarchyHooks),
            typeof(Lightmapping),
            typeof(SceneView),
            typeof(EditorWindow),
            typeof(PlayModeTintResolver),
            typeof(EditorBuildSettings),
            typeof(EditorUserBuildSettings),
            typeof(EditorUtility),
            typeof(EditorPrefs),
            typeof(ObjectFactory),
            typeof(ObjectChangeEvents),
            typeof(SettingsService),
            typeof(SceneVisibilityManager),
            typeof(AssetDatabase),
            typeof(Menu),
            typeof(Editor),
            typeof(Tools),
            typeof(EditorSnapSettings),
            typeof(GridSettings),
            typeof(GridSnapping),
            typeof(UnityEditor.EditorTools.ToolManager),
            typeof(UnityEditor.EditorTools.EditorTools),
            typeof(UnityEditor.EditorTools.EditorToolManager),
            typeof(ActiveEditorTracker),
            typeof(UnityEditor.Analytics.AnalyticsSettings),
            typeof(ClipboardUtility),
            typeof(SpriteUtilityWindow),
            typeof(UnityEditor.AI.NavMeshEditorHelpers),
            typeof(Unity.Profiling.Memory.MemoryProfiler),
            typeof(AnimationMode),
            typeof(AnimationUtility),
            typeof(Canvas),
            typeof(Font),
            typeof(UnityEngine.U2D.SpriteAtlasManager),
            typeof(UnityEngine.Tilemaps.Tilemap),
            typeof(RectTransform),
            typeof(UnityEngineInternal.Input.NativeInputSystem),
            typeof(SendMouseEvents),
            typeof(AudioSettings),
            typeof(SubsystemManager),
            typeof(UnityEngine.Analytics.AnalyticsSessionInfo),
            typeof(BuildPlayerWindow),
            typeof(UnityEditor.VFX.VisualEffectResource),
            typeof(TagManager),
            typeof(UnityEditor.PackageManager.Events),
            typeof(UnityEditor.ShortcutManagement.ShortcutManager),
            typeof(UnityEditor.MPE.ChannelService),
            typeof(UnityEngine.TextCore.Text.FontAsset),
            typeof(Camera),
            typeof(LightProbes),
            typeof(SortingLayer),
            typeof(EditorGUI),
            typeof(UnityEngine.UIElements.UIElementsRuntimeUtility),
            typeof(UnityEngine.UIElements.UIElementsUtility),
            typeof(CustomRenderTextureManager),
            typeof(UnityEngine.Video.VideoPlayer),
            typeof(Physics),
            typeof(UnityEngine.XR.XRDevice),
            typeof(CanvasRenderer),
            typeof(UnityEngine.TextCore.Text.TextGenerator),
            typeof(UnityEngine.TextCore.Text.TextGenerationSettings),
            typeof(UnityEditor.UIElements.Bindings.SerializedObjectBindingContext),
            typeof(UnityEditor.ShortcutManagement.ContextManager),
            typeof(AudioSettings.Mobile),
            typeof(RemoteSettings),
            typeof(EditorGUIUtility),
            typeof(UnityEditor.VersionControl.Provider),
            typeof(UnityEngine.Android.AndroidApplication),
            typeof(UnityEngine.UnityConsent.EndUserConsent),
            typeof(UnityEditor.Toolbars.PlayModeButtons),
            typeof(IMGUITextHandle),
        };

        /// <summary>Performs the Edit-startup-to-Play domain reload in process. Returns true when
        /// the old collectible load context was verified collected (or there was none to collect).</summary>
        internal static bool Reload()
        {
            if (!GameDomain.CanReloadCollectible) return true;
            var captured = CaptureAndEvict(out var weak);
            bool collected = WaitForUnload(weak);
            if (!collected)
                Debug.LogWarning("Unbound: the Edit-mode startup game domain stayed referenced after reload; Play mode continues with a fresh domain.");
            GameDomain.ReloadAfterUnload(collectible: false);
            RestoreCapturedAssets(captured);
            try { RenderPipelineManager.ActivateConfiguredPipelineTag(); }
            catch (Exception e) { Debug.LogException(e); }
            return collected;
        }

        /// <summary>Runs in a non-inlined frame so no local variable holding <c>oldContext</c> or
        /// old-domain objects survives on the caller's stack when <see cref="WaitForUnload"/> runs GC.</summary>
        [MethodImpl(MethodImplOptions.NoInlining)]
        static List<CapturedAsset> CaptureAndEvict(out WeakReference weak)
        {
            var oldContext = GameDomain.CurrentContext;
            Undo.FlushDirtiness();
            var captured = CaptureAndEvictDomainAssets(oldContext);
            StripAllDomainDelegates(oldContext);
            ClearDomainState(oldContext);
            NativeInput.ResetForDomainReload();
            weak = GameDomain.UnloadCurrent();
            return captured;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static bool WaitForUnload(WeakReference weak)
        {
            if (weak == null) return true;
            for (int i = 0; i < 10 && weak.IsAlive; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
            }
            return !weak.IsAlive;
        }

        static List<CapturedAsset> CaptureAndEvictDomainAssets(AssemblyLoadContext oldContext)
        {
            var captured = new List<CapturedAsset>();
            var domainGuids = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            foreach (var file in AssetDatabaseRuntime.LoadedFiles())
            {
                if (file == null || string.IsNullOrEmpty(file.Guid)) continue;
                if (ContainsDomainObjects(file, oldContext)) domainGuids.Add(file.Guid);
            }
            foreach (var guid in AssetDatabase.CreatedGuidsForDomain(oldContext))
                domainGuids.Add(guid);

            foreach (var guid in domainGuids)
            {
                var file = AssetDatabaseRuntime.LoadedOrNull(guid);
                if (AssetDatabase.IsCreated(guid))
                {
                    if (AssetDatabase.TryCaptureCreated(guid, out var path, out var yaml, out var mainFileId, out var unsaved,
                            out var mainRemoved, out var addedFileIds, out var dirty))
                    {
                        var entry = new CapturedAsset
                        {
                            Guid = guid,
                            Path = path,
                            Yaml = yaml,
                            MainFileId = mainFileId,
                            Created = true,
                            Unsaved = unsaved,
                            MainRemoved = mainRemoved,
                            AddedFileIds = addedFileIds,
                        };
                        entry.Dirty.AddRange(dirty);
                        captured.Add(entry);
                    }
                }
                else if (file != null)
                {
                    var info = Native.IsReady ? AssetDatabaseRuntime.Info(guid) : null;
                    if (info != null && !string.IsNullOrEmpty(info.File) && !AssetDatabase.IsImmutablePackagePath(info.Path))
                    {
                        var entry = CaptureExistingDirtyAsset(guid, file, info.Kind, info.File, info.Path, info.MainFileId);
                        if (entry != null) captured.Add(entry);
                    }
                }
                AssetDatabase.RemoveCreatedForDomainReload(guid);
                AssetDatabaseRuntime.EvictForDomainReload(guid);
            }

            return captured;
        }

        internal static CapturedAsset CaptureExistingDirtyAsset(string guid, LoadedFile file, string kind, string filePath, string assetPath, long mainFileId)
        {
            var dirtyObjects = new List<Object>();
            foreach (var obj in file.Objects.Values)
                if (obj != null && EditorUtility.IsDirty(obj) && AssetFiles.Saved(obj, out _))
                    dirtyObjects.Add(obj);
            if (dirtyObjects.Count == 0) return null;
            if (kind != "yaml")
            {
                Debug.LogWarning($"Unbound: dirty {kind} asset '{assetPath}' from the Edit-mode startup import is not preserved across the Play domain reload.");
                return null;
            }
            if (AssetFiles.SerializeYaml(filePath, assetPath, file, dirtyObjects, forDomainReload: true) is not { } yaml)
                return null;
            var entry = new CapturedAsset
            {
                Guid = guid,
                Path = assetPath,
                Yaml = yaml,
                MainFileId = mainFileId,
                Created = false,
            };
            foreach (var pair in file.Objects)
                if (pair.Value != null && EditorUtility.IsDirty(pair.Value))
                    entry.Dirty.Add((pair.Key, EditorUtility.GetDirtyCount(pair.Value)));
            return entry;
        }

        static bool ContainsDomainObjects(LoadedFile file, AssemblyLoadContext oldContext)
        {
            if (file.MainObject != null && HoldsDomainReference(file.MainObject, oldContext))
                return true;
            foreach (var obj in file.Objects.Values)
                if (obj != null && HoldsDomainReference(obj, oldContext)) return true;
            return false;
        }

        static bool HoldsDomainReference(Object obj, AssemblyLoadContext oldContext) =>
            GameDomain.BelongsTo(obj.GetType(), oldContext)
            || (obj is MonoScript ms && ms.HoldsDomainType(oldContext));

        internal static void ClearDomainState(AssemblyLoadContext oldContext)
        {
            AssetImporter.EvictDomainImporters(oldContext);
            RenderPipelineManager.ResetForDomainReload();
            GraphicsSettings.ResetForDomainReload(oldContext);
            QualitySettings.ClearPipelineCache();
            PlayerSettings.ClearPreloadedCache();
            EditorBuildSettings.EvictDomainConfigObjects(oldContext);
            Undo.ClearForDomainReload();
            Selection.EvictDomainObjects(oldContext);
            EditorWindow.ClearDomainState(oldContext);
            InspectorWindow.ClearDomainState();
            ActiveEditorTracker.ClearDomainState();
            SceneView.ClearDomainState();
            SceneViewGrid.ResetDomainState();
            UnityEditor.SceneManagement.StageNavigationManager.ClearDomainState(oldContext);
            UnityEditor.EditorTools.EditorToolManager.ClearDomainState(oldContext);
            UnityEditor.EditorTools.EditorToolUtility.ClearDomainCaches();
            #pragma warning disable 618
            UnityEditor.AI.NavMeshBuilder.Cancel();
            #pragma warning restore 618
            Tools.ClearDomainState();
            UnityEditorInternal.InternalEditorUtility.ClearDomainState();
            L10n.ClearDomainCaches();
            EditorGUIUtility.CleanupDomainReloadResources();
            GUIUtility.ResetEditorScreenPointOffset();
            ObjectRegistry.UnregisterDomainObjects(oldContext);
            FrameBuilder.ClearDomainState();

            AssetPostprocessing.ClearDomainCaches(oldContext);
            ModelMaterialImport.ClearDomainCache();
            ScriptedImports.ClearDomainCache();
            EditorInitialization.ClearDomainCaches();
            TypeCache.Clear();
            Menu.Clear();
            CustomEditorAttributes.ClearForDomainReload();
            ImportedPrefabDocuments.ClearCache();
            EditorUtility.ClearTypeCaches();
            PostprocessBuildPlayer.ClearForDomainReload();
            EditorSession.ClearDomainCaches();
            HierarchyPostprocessing.ClearDomainCaches();
            CompilationPipeline.ClearDomainCaches();
            AssetDatabaseRuntime.Reachability.ClearCaches();
            Unbound.MonoEnumNames.ClearCache();
            ClassCoverage.ClearCache();
            Unity.Properties.Internal.PropertyBagStore.ClearDomainCaches(oldContext);
            Unity.Properties.TypeUtility.ClearDomainCaches(oldContext);
            Unity.Collections.LowLevel.Unsafe.UnsafeUtility.ClearDomainCaches();
            UnityEngine.EnumDataUtility.ClearCache();
            MaterialValidation.ClearCache();
            ReaderFieldSchema.ClearCache();
            UnityEditor.Rendering.RenderPipelineEditorUtility.ClearCache();
            DrawerDispatch.ClearDomainCaches();
            ObjectNames.ClearCache();
            AssetPreview.ClearTypeThumbnailCache();
            ObjectChangeEvents.ClearPendingForDomainReload();
            Unbound.UIElements.UxmlTypeIndex.ClearDomainCaches();
            UnityEngine.UIElements.UxmlSerializedDataUtility.ClearDomainCaches(oldContext);
            Unbound.UIElements.UxmlBuilder.ClearDomainCaches();
            UnityEngine.UIElements.EventDispatcher.ClearEditorDispatcher();
            Unbound.NativeCallbackRoots.RemoveDomainDelegates(oldContext);
            Unbound.MonoMarshal.RemoveDomainDelegates(oldContext);
            PlayerLoopDriver.ResetForDomainReload(oldContext);
            UnityEngine.InputForUI.EventProvider.ClearDomainState(oldContext);
            UnityEditor.Rendering.Analytics.GraphicsToolLifetimeAnalytic.ClearDomainState(oldContext);
            UnityEngine.UIElements.UIElementsUtility.ClearContainerStack();
            UnityEditorInternal.SpriteMaskUtility.ClearDomainState();
            UnityEditor.TerrainTools.PaintDetailsToolUtility.ClearDomainState();
            UnityEngine.TerrainTools.PaintContext.ClearDomainState();
            UnityEngine.TerrainTools.TerrainPaintUtility.ClearDomainState();
            UnityEditor.TerrainTools.TerrainPaintUtilityEditor.ClearDomainState();
            UnityEditor.TerrainTools.PaintTreesDetailsContext.ClearDomainState();
        }

        internal static void StripAllDomainDelegates(AssemblyLoadContext oldContext)
        {
            if (oldContext == null) return;
            // Reset non-null-default delegate holders before generic static stripping so they
            // return to their built-in default delegates instead of null.
            if (GameDomain.BelongsTo(Lightmapping.GetAdditionalBakeDelegate(), oldContext))
                Lightmapping.ResetAdditionalBakeDelegate();
            if (GameDomain.BelongsTo(UnityEngine.Experimental.GlobalIllumination.Lightmapping.GetDelegate(), oldContext))
                UnityEngine.Experimental.GlobalIllumination.Lightmapping.ResetDelegate();
            foreach (var type in s_DelegateOwners)
                StripStaticDelegates(type, oldContext);
            EditorCompilationInterface.ClearDomainDelegates(oldContext);
            BeforeRenderHelper.RemoveDomainCallbacks(oldContext);
            UnityEditor.MPE.ChannelService.RemoveDomainHandlers(oldContext);
            EditorApplication.RemoveDomainDelayedCallbacks(oldContext);
            UnityEditor.Connect.UnityConnect.RemoveDomainDelegates(oldContext);
            Toolbar.RemoveDomainSubToolbars(oldContext);
            StageNavigationManager.RemoveDomainDelegates(oldContext);
            UnityEngine.TextCore.Text.TextEventManager.RemoveDomainDelegates(oldContext);
            UnityEngine.TerrainTools.PaintContext.RemoveDomainDelegates(oldContext);
            DragAndDrop.ClearDropHandlers();
        }

        static void StripStaticDelegates(Type owner, AssemblyLoadContext oldContext)
        {
            const BindingFlags flags = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            foreach (var field in owner.GetFields(flags))
            {
                if (field.IsInitOnly || !typeof(Delegate).IsAssignableFrom(field.FieldType)) continue;
                if (field.GetValue(null) is not Delegate current) continue;
                Delegate kept = null;
                bool changed = false;
                foreach (var item in current.GetInvocationList())
                {
                    if (GameDomain.BelongsTo(item, oldContext)) { changed = true; continue; }
                    kept = Delegate.Combine(kept, item);
                }
                if (changed) field.SetValue(null, kept);
            }
        }

        internal static void RestoreCapturedAssets(List<CapturedAsset> captured)
        {
            if (captured == null || captured.Count == 0) return;
            foreach (var entry in captured)
            {
                if (entry == null || string.IsNullOrEmpty(entry.Guid) || string.IsNullOrEmpty(entry.Yaml)) continue;
                var docs = ParseYamlDocuments(entry.Yaml);
                var file = AssetDatabaseRuntime.LoadYamlFromDocuments(entry.Guid, entry.Path, entry.MainFileId, docs);
                if (file == null) continue;
                if (entry.Created)
                    AssetDatabase.RestoreCreated(entry.Guid, entry.Path, file, entry.MainFileId, entry.Unsaved, entry.MainRemoved, entry.AddedFileIds);
                foreach (var (fileId, count) in entry.Dirty)
                    if (file.Objects.TryGetValue(fileId, out var obj) && obj != null)
                        EditorUtility.RestoreDirty(obj, count);
            }
        }

        internal static List<YDocument> ParseYamlDocuments(string yaml)
        {
            var result = new List<YDocument>();
            foreach (var d in UnityYamlText.Parse(yaml))
            {
                result.Add(new YDocument
                {
                    FileId = d.FileId,
                    ClassId = d.ClassId,
                    TypeName = d.ClassName,
                    Body = d.Body != null ? d.Body.ToNode() : YNode.Null,
                });
            }
            return result;
        }
    }
}
