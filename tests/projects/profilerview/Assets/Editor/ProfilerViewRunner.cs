using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Profiling;
using Unity.Profiling.Editor;
using Unity.Profiling.Memory;
using UnityEditor;
using UnityEditor.Profiling;
using UnityEngine;
using UnityEngine.UIElements;

public static class ProfilerViewRunner
{
    const string OutVar = "PROFILER_VIEW_OUT";
    const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const BindingFlags AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try
        {
            var r = f();
            return r == null ? "null" : r.ToString();
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return "ERR:" + e.GetType().Name;
        }
        catch (Exception e)
        {
            return "ERR:" + e.GetType().Name;
        }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordProfilerModuleAndValidator();
            RecordProfilerModuleViewController();
            RecordProfilerEditorUtility();
            RecordMemoryProfilerHelpers();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    [ProfilerModuleMetadata("Probe Valid Module", IconPath = "Icons/Probe.png")]
    sealed class ValidProbeModule : ProfilerModule
    {
        static readonly ProfilerCounterDescriptor[] k_Counters =
        {
            new ProfilerCounterDescriptor("CounterA", ProfilerCategory.Scripts),
            new ProfilerCounterDescriptor("CounterB", "CustomCat"),
        };

        public ValidProbeModule()
            : base(k_Counters, ProfilerModuleChartType.StackedArea, new[] { "Scripts", "CustomCat" })
        {
        }

        public ValidProbeModule(ProfilerCounterDescriptor[] counters, ProfilerModuleChartType chartType, string[] autoCats)
            : base(counters, chartType, autoCats)
        {
        }

        public ProfilerWindow ExposedWindow => ProfilerWindow;
    }

    sealed class NoAttrModule : ProfilerModule
    {
        public NoAttrModule() : base(null) { }
    }

    [ProfilerModuleMetadata("   ")]
    sealed class BlankNameModule : ProfilerModule
    {
        public BlankNameModule() : base(null) { }
    }

    [ProfilerModuleMetadata("Abstract Module")]
    abstract class AbstractProbeModule : ProfilerModule
    {
        protected AbstractProbeModule() : base(null) { }
    }

    [ProfilerModuleMetadata("Generic Module")]
    sealed class GenericProbeModule<T> : ProfilerModule
    {
        public GenericProbeModule() : base(null) { }
    }

    [ProfilerModuleMetadata("No Default Ctor")]
    sealed class NoDefaultCtorModule : ProfilerModule
    {
        public NoDefaultCtorModule(int x) : base(null) { }
    }

    [ProfilerModuleMetadata("Private Ctor Module")]
    sealed class PrivateCtorModule : ProfilerModule
    {
        PrivateCtorModule() : base(new[] { new ProfilerCounterDescriptor("P", "Scripts") }) { }
    }

    [ProfilerModuleMetadata("Not A Module")]
    sealed class AttributedNonModule
    {
    }

    [ProfilerModuleMetadata("Custom Lifecycle Module", IconPath = "Icons/Custom.png")]
    sealed class LifecycleProbeModule : ProfilerModule
    {
        public readonly List<string> Events = new List<string>();
        public bool ReturnNullController;
        public TestViewController LastController;

        public LifecycleProbeModule()
            : base(new[] { new ProfilerCounterDescriptor("A", ProfilerCategory.Scripts) })
        {
        }

        public override ProfilerModuleViewController CreateDetailsViewController()
        {
            Events.Add("CreateController");
            if (ReturnNullController)
                return null;
            LastController = new TestViewController(ProfilerWindow, Events);
            return LastController;
        }
    }

    sealed class TestViewController : ProfilerModuleViewController
    {
        public int CreateViewCalls;
        public int DisposeCalls;
        public bool LastDisposing;
        public VisualElement CreatedElement;
        readonly List<string> m_Log;

        public TestViewController(ProfilerWindow window, List<string> log = null) : base(window)
        {
            m_Log = log;
        }

        public ProfilerWindow ExposedWindow => ProfilerWindow;

        public void CallBaseDispose(bool disposing) => base.Dispose(disposing);

        protected override VisualElement CreateView()
        {
            CreateViewCalls++;
            m_Log?.Add("CreateView");
            CreatedElement = new Label("ProbeView");
            return CreatedElement;
        }

        protected override void Dispose(bool disposing)
        {
            DisposeCalls++;
            LastDisposing = disposing;
            m_Log?.Add($"Dispose({disposing})");
            base.Dispose(disposing);
        }
    }

    sealed class MockSelectionController : IProfilerFrameTimeViewSampleSelectionController
    {
        public ProfilerTimeSampleSelection LastSelection;
        public int SetCalls;
        public bool ReturnValue = true;

        public ProfilerTimeSampleSelection selection => LastSelection;
        public string sampleNameSearchFilter { get; set; }
        public int focusedThreadIndex { get; set; }
        public event Action<IProfilerFrameTimeViewSampleSelectionController, ProfilerTimeSampleSelection> selectionChanged;

        public bool SetSelection(ProfilerTimeSampleSelection selection)
        {
            SetCalls++;
            LastSelection = selection;
            selectionChanged?.Invoke(this, selection);
            return ReturnValue;
        }

        public void ClearSelection()
        {
            LastSelection = null;
        }
    }

    static void RecordProfilerModuleAndValidator()
    {
        var modType = typeof(ProfilerModule);
        var mIsValidName = modType.GetMethod("IsValidDisplayName", AnyStatic);
        Emit("mod.validDisplayName",
            $"{mIsValidName.Invoke(null, new object[] { null })}|" +
            $"{mIsValidName.Invoke(null, new object[] { "" })}|" +
            $"{mIsValidName.Invoke(null, new object[] { "   " })}|" +
            $"{mIsValidName.Invoke(null, new object[] { "Valid" })}");

        var mod = new ValidProbeModule();
        var pId = modType.GetProperty("Identifier", AnyInstance);
        var pCounters = modType.GetProperty("ChartCounters", AnyInstance);
        var pArea = modType.GetProperty("area", AnyInstance);
        var pActive = modType.GetProperty("active", AnyInstance);
        var pOrder = modType.GetProperty("orderIndex", AnyInstance);
        var pWarn = modType.GetProperty("WarningMsg", AnyInstance);
        var pAutoCats = modType.GetProperty("GetAutoEnabledCategoryNames", AnyInstance);
        var pIcon = modType.GetProperty("IconPath", AnyInstance);
        var pDefOrder = modType.GetProperty("defaultOrderIndex", AnyInstance);
        var mMinH = modType.GetMethod("GetMinimumChartHeight", AnyInstance);

        var counters = (ProfilerCounterDescriptor[])pCounters.GetValue(mod);
        var autoCats = (string[])pAutoCats.GetValue(mod);
        Emit("mod.initial",
            $"display={mod.DisplayName ?? "null"}|id={pId.GetValue(mod) ?? "null"}|icon={pIcon.GetValue(mod) ?? "null"}|" +
            $"winNull={mod.ExposedWindow == null}|area={pArea.GetValue(mod)}|active={pActive.GetValue(mod)}|" +
            $"order={pOrder.GetValue(mod)}|defOrder={pDefOrder.GetValue(mod)}|warn={pWarn.GetValue(mod) ?? "null"}|" +
            $"counters={counters?.Length ?? -1}|autoCats={autoCats?.Length ?? -1}|minH={TryEval(() => mMinH.Invoke(mod, null))}");

        // Null counters ctor & derived autoEnabledCategoryNames from chartCounters (Finding 1)
        var modNull = new ValidProbeModule(null, ProfilerModuleChartType.Line, null);
        var nullCounters = (ProfilerCounterDescriptor[])pCounters.GetValue(modNull);
        var nullAuto = (string[])pAutoCats.GetValue(modNull);
        Emit("mod.nullArgs", $"counters={(nullCounters == null ? "null" : nullCounters.Length.ToString())}|auto={(nullAuto == null ? "null" : nullAuto.Length.ToString())}");

        var dupCounters = new[]
        {
            new ProfilerCounterDescriptor("A", ProfilerCategory.Scripts),
            new ProfilerCounterDescriptor("B", "CustomCat"),
            new ProfilerCounterDescriptor("C", ProfilerCategory.Scripts),
        };
        var modDerivedNull = new ValidProbeModule(dupCounters, ProfilerModuleChartType.Line, null);
        var modDerivedEmpty = new ValidProbeModule(dupCounters, ProfilerModuleChartType.Line, Array.Empty<string>());
        Emit("mod.derivedAutoCats",
            $"null={string.Join(",", (string[])pAutoCats.GetValue(modDerivedNull))}|" +
            $"empty={string.Join(",", (string[])pAutoCats.GetValue(modDerivedEmpty))}");

        // Setting active=true with null ProfilerWindow throws NullReferenceException (Finding 3)
        Emit("mod.activeNullWin", TryEval(() => { pActive.SetValue(mod, true); return "ok"; }));

        // AssertIsValid before vs after Initialize
        var mAssertValid = modType.GetMethod("AssertIsValid", AnyInstance);
        Emit("mod.assertBeforeInit", TryEval(() => { mAssertValid.Invoke(mod, null); return "ok"; }));

        // Initialize(InitializationArgs)
        var initArgsType = modType.GetNestedType("InitializationArgs", AnyInstance | BindingFlags.Public | BindingFlags.NonPublic);
        var initArgs = Activator.CreateInstance(initArgsType, new object[] { "probe.id", "Probe Display", "Icons/Init.png", null });
        Emit("mod.initArgs",
            $"id={initArgsType.GetProperty("Identifier").GetValue(initArgs)}|" +
            $"name={initArgsType.GetProperty("DisplayName").GetValue(initArgs)}|" +
            $"icon={initArgsType.GetProperty("IconPath").GetValue(initArgs)}|" +
            $"winNull={initArgsType.GetProperty("ProfilerWindow").GetValue(initArgs) == null}");

        var mInit = modType.GetMethod("Initialize", AnyInstance);
        Emit("mod.initialize", TryEval(() => { mInit.Invoke(mod, new object[] { initArgs }); return "ok"; }));
        Emit("mod.afterInit",
            $"display={mod.DisplayName ?? "null"}|id={pId.GetValue(mod) ?? "null"}|icon={pIcon.GetValue(mod) ?? "null"}");
        Emit("mod.assertAfterInit", TryEval(() => { mAssertValid.Invoke(mod, null); return "ok"; }));

        // Preference keys & SetName
        var pActiveKey = modType.GetProperty("activeStatePreferenceKey", AnyInstance);
        var pOrderKey = modType.GetProperty("orderIndexPreferenceKey", AnyInstance);
        var pLegacyKey = modType.GetProperty("legacyPreferenceKey", AnyInstance);
        Emit("mod.prefKeys",
            $"active={TryEval(() => pActiveKey.GetValue(mod))}|order={TryEval(() => pOrderKey.GetValue(mod))}|legacy={TryEval(() => pLegacyKey.GetValue(mod))}");

        var mSetName = modType.GetMethod("SetName", AnyInstance);
        Emit("mod.setName", TryEval(() => { mSetName.Invoke(mod, new object[] { "Renamed Module" }); return "ok"; }));
        Emit("mod.afterSetName", $"display={mod.DisplayName ?? "null"}|id={pId.GetValue(mod) ?? "null"}");

        // InternalSetChartCounters / InternalSetAutoEnabledCategoryNames (including null)
        var mSetCounters = modType.GetMethod("InternalSetChartCounters", AnyInstance);
        var mSetAuto = modType.GetMethod("InternalSetAutoEnabledCategoryNames", AnyInstance);
        Emit("mod.mutators", TryEval(() =>
        {
            mSetCounters.Invoke(mod, new object[] { new[] { new ProfilerCounterDescriptor("One", "Render") } });
            mSetAuto.Invoke(mod, new object[] { new[] { "Render" } });
            string first = $"counters={((ProfilerCounterDescriptor[])pCounters.GetValue(mod)).Length}|auto={string.Join(",", (string[])pAutoCats.GetValue(mod))}";
            mSetAuto.Invoke(mod, new object[] { null });
            var afterNull = (string[])pAutoCats.GetValue(mod);
            return $"{first}|afterNull={(afterNull == null ? "null" : afterNull.Length.ToString())}";
        }));

        // LocalizationResource
        var locResType = modType.GetNestedType("LocalizationResource", AnyInstance | BindingFlags.Public | BindingFlags.NonPublic);
        var locRes = Activator.CreateInstance(locResType);
        var iResType = typeof(ProfilerModuleMetadataAttribute).GetNestedType("IResource", AnyInstance | BindingFlags.Public | BindingFlags.NonPublic);
        var mLoc = iResType.GetMethod("GetLocalizedString");
        Emit("mod.locResource", TryEval(() => mLoc.Invoke(locRes, new object[] { "Audio" })));

        // Default CreateDetailsViewController (with null ProfilerWindow) & StandardDetailsViewController controls (Finding 8)
        var pVcView = typeof(ProfilerModuleViewController).GetProperty("View", AnyInstance);
        var mVcDisposeBool = typeof(ProfilerModuleViewController).GetMethod("Dispose", AnyInstance, null, new[] { typeof(bool) }, null);
        Emit("mod.createDetailsNullWin", TryEval(() =>
        {
            var vc = mod.CreateDetailsViewController();
            string typeName = vc == null ? "null" : vc.GetType().FullName;
            string nullWinView = TryEval(() => pVcView.GetValue(vc));
            mVcDisposeBool.Invoke(vc, new object[] { false });
            bool disposedAfterFalse = vc.Disposed;
            string disposeNullWin = TryEval(() => { vc.Dispose(); return "ok"; });
            return $"{typeName}|nullWinView={nullWinView}|dFalse={disposedAfterFalse}|dNullWin={disposeNullWin}|dAfter={vc.Disposed}";
        }));

        // ProfilerModuleTypeValidator (Finding 7: DynamicProfilerModule + AttributedNonModule)
        var valType = modType.Assembly.GetType("Unity.Profiling.Editor.ProfilerModuleTypeValidator");
        var dynModType = modType.Assembly.GetType("UnityEditor.Profiling.DynamicProfilerModule");
        var mVal = valType.GetMethod("IsValidModuleTypeDefinition", AnyStatic);
        string EvalVal(Type t)
        {
            return TryEval(() =>
            {
                object[] args = { t, null, null };
                bool ok = (bool)mVal.Invoke(null, args);
                var attr = args[1] as ProfilerModuleMetadataAttribute;
                var err = args[2] as string;
                return $"{ok}|attr={(attr != null ? attr.DisplayName : "null")}|hasErr={!string.IsNullOrEmpty(err)}";
            });
        }

        Emit("validator.valid", EvalVal(typeof(ValidProbeModule)));
        Emit("validator.noAttr", EvalVal(typeof(NoAttrModule)));
        Emit("validator.blankName", EvalVal(typeof(BlankNameModule)));
        Emit("validator.abstract", EvalVal(typeof(AbstractProbeModule)));
        Emit("validator.genericOpen", EvalVal(typeof(GenericProbeModule<>)));
        Emit("validator.genericClosed", EvalVal(typeof(GenericProbeModule<int>)));
        Emit("validator.noDefaultCtor", EvalVal(typeof(NoDefaultCtorModule)));
        Emit("validator.notModule", EvalVal(typeof(object)));
        Emit("validator.attrNonModule", EvalVal(typeof(AttributedNonModule)));
        Emit("validator.dynamicModule", EvalVal(dynModType));
        Emit("validator.null", EvalVal(null));
    }

    static void RecordProfilerModuleViewController()
    {
        Emit("vc.nullWindowCtor", TryEval(() => new TestViewController(null)));

        // Create a real ProfilerWindow (hidden/unshown via CreateInstance) so ctor succeeds
        var win = ScriptableObject.CreateInstance<ProfilerWindow>();
        try
        {
            var vc = new TestViewController(win);
            var pView = typeof(ProfilerModuleViewController).GetProperty("View", AnyInstance);
            Emit("vc.initial", $"disposed={vc.Disposed}|winSame={ReferenceEquals(vc.ExposedWindow, win)}|createCalls={vc.CreateViewCalls}");
            var v1 = pView.GetValue(vc) as VisualElement;
            var v2 = pView.GetValue(vc) as VisualElement;
            Emit("vc.viewLazy", $"v1NotNull={v1 != null}|same={ReferenceEquals(v1, v2)}|createCalls={vc.CreateViewCalls}");

            // Finding 4: Dispose(true) detaches view from parent hierarchy
            var hostParent = new VisualElement();
            hostParent.Add(v1);
            int beforeDetach = hostParent.childCount;
            vc.Dispose();
            Emit("vc.afterDispose", $"disposed={vc.Disposed}|disposeCalls={vc.DisposeCalls}|lastDisposing={vc.LastDisposing}|viewAfter={TryEval(() => pView.GetValue(vc) != null)}|beforeDetach={beforeDetach}|afterDetach={hostParent.childCount}|parentNull={v1.parent == null}");
            vc.Dispose();
            Emit("vc.afterSecondDispose", $"disposed={vc.Disposed}|disposeCalls={vc.DisposeCalls}");

            // Finding 4: Dispose(false) marks Disposed=true without detaching; subsequent Dispose(true) short-circuits
            var vcFalse = new TestViewController(win);
            var vf = pView.GetValue(vcFalse) as VisualElement;
            var hostFalse = new VisualElement();
            hostFalse.Add(vf);
            vcFalse.CallBaseDispose(false);
            int afterFalse = hostFalse.childCount;
            vcFalse.Dispose();
            Emit("vc.disposeFalse", $"disposed={vcFalse.Disposed}|afterFalse={afterFalse}|afterTrue={hostFalse.childCount}");

            // StandardDetailsViewController via ProfilerModule.CreateDetailsViewController with real ProfilerWindow
            var mod = new ValidProbeModule();
            var initArgsType = typeof(ProfilerModule).GetNestedType("InitializationArgs", AnyInstance | BindingFlags.Public | BindingFlags.NonPublic);
            var initArgs = Activator.CreateInstance(initArgsType, new object[] { "probe.realwin", "Probe RealWin", "Icons/Init.png", win });
            var mInit = typeof(ProfilerModule).GetMethod("Initialize", AnyInstance);
            var mAssertValid = typeof(ProfilerModule).GetMethod("AssertIsValid", AnyInstance);
            Emit("mod.initRealWin", TryEval(() => { mInit.Invoke(mod, new object[] { initArgs }); return "ok"; }));
            Emit("mod.assertRealWin", TryEval(() => { mAssertValid.Invoke(mod, null); return "ok"; }));

            // Finding 2: AssertIsValid rejects blank id, blank name, blank icon, null counters, empty counters, >10 counters
            var modBadId = new ValidProbeModule();
            var badIdArgs = Activator.CreateInstance(initArgsType, new object[] { "", "Good Name", "Icons/Init.png", win });
            Emit("mod.initBlankId", TryEval(() => { mInit.Invoke(modBadId, new object[] { badIdArgs }); return "ok"; }));
            var modBadName = new ValidProbeModule();
            var badNameArgs = Activator.CreateInstance(initArgsType, new object[] { "good.id", "   ", "Icons/Init.png", win });
            Emit("mod.initBlankName", TryEval(() => { mInit.Invoke(modBadName, new object[] { badNameArgs }); return "ok"; }));
            var modBadIcon = new ValidProbeModule();
            var badIconArgs = Activator.CreateInstance(initArgsType, new object[] { "good.id", "Good Name", "", win });
            Emit("mod.initBlankIcon", TryEval(() => { mInit.Invoke(modBadIcon, new object[] { badIconArgs }); return "ok"; }));
            var modNoCounters = new ValidProbeModule(null, ProfilerModuleChartType.Line, null);
            var noCountersArgs = Activator.CreateInstance(initArgsType, new object[] { "good.id", "Good Name", "Icons/Init.png", win });
            Emit("mod.initNullCounters", TryEval(() => { mInit.Invoke(modNoCounters, new object[] { noCountersArgs }); return "ok"; }));
            var modEmptyCounters = new ValidProbeModule(Array.Empty<ProfilerCounterDescriptor>(), ProfilerModuleChartType.Line, null);
            Emit("mod.initEmptyCounters", TryEval(() => { mInit.Invoke(modEmptyCounters, new object[] { noCountersArgs }); return "ok"; }));
            var elevenCounters = new ProfilerCounterDescriptor[11];
            for (int i = 0; i < elevenCounters.Length; i++)
                elevenCounters[i] = new ProfilerCounterDescriptor("C" + i, "Scripts");
            var modTooMany = new ValidProbeModule(elevenCounters, ProfilerModuleChartType.Line, null);
            Emit("mod.initTooManyCounters", TryEval(() => { mInit.Invoke(modTooMany, new object[] { noCountersArgs }); return "ok"; }));

            // Finding 3: active / orderIndex EditorPrefs persistence, ToggleActive, DeleteAllPreferences
            var pActive = typeof(ProfilerModule).GetProperty("active", AnyInstance);
            var pOrder = typeof(ProfilerModule).GetProperty("orderIndex", AnyInstance);
            var mToggle = typeof(ProfilerModule).GetMethod("ToggleActive", AnyInstance);
            var mResetPrefs = typeof(ProfilerModule).GetMethod("ResetToDefaultPreferences", AnyInstance);
            var mDelPrefs = typeof(ProfilerModule).GetMethod("DeleteAllPreferences", AnyInstance);
            var mReadActive = typeof(ProfilerModule).GetMethod("ReadActiveState", AnyInstance);
            EditorPrefs.DeleteKey("ProfilerModule.probe.realwin.Active");
            EditorPrefs.DeleteKey("ProfilerModule.probe.realwin.OrderIndex");
            bool readDef = (bool)mReadActive.Invoke(mod, null);
            string setA = TryEval(() => { pActive.SetValue(mod, true); return pActive.GetValue(mod); });
            bool prefA1 = EditorPrefs.GetBool("ProfilerModule.probe.realwin.Active", false);
            bool readAfterTrue = (bool)mReadActive.Invoke(mod, null);
            string setO = TryEval(() => { pOrder.SetValue(mod, 7); return pOrder.GetValue(mod); });
            int prefO1 = EditorPrefs.GetInt("ProfilerModule.probe.realwin.OrderIndex", -1);
            string tog = TryEval(() => { mToggle.Invoke(mod, null); return pActive.GetValue(mod); });
            bool prefA2 = EditorPrefs.GetBool("ProfilerModule.probe.realwin.Active", true);
            string del1 = TryEval(() => { mDelPrefs.Invoke(mod, null); return "ok"; });
            bool hasA = EditorPrefs.HasKey("ProfilerModule.probe.realwin.Active");
            bool hasO = EditorPrefs.HasKey("ProfilerModule.probe.realwin.OrderIndex");
            string rst = TryEval(() => { mResetPrefs.Invoke(mod, null); return $"{pActive.GetValue(mod)},{pOrder.GetValue(mod)}"; });
            Emit("mod.stateOps", $"readDef={readDef}|setA={setA}|prefA1={prefA1}|readT={readAfterTrue}|setO={setO}|prefO1={prefO1}|tog={tog}|prefA2={prefA2}|del={del1}|hasA={hasA}|hasO={hasO}|rst={rst}");

            // Finding 2 (R2): active=true after InternalSetAutoEnabledCategoryNames(null) throws NRE even with real window and does not persist EditorPrefs
            var modNullCats = new ValidProbeModule();
            var nullCatsArgs = Activator.CreateInstance(initArgsType, new object[] { "probe.nullcats", "Probe NullCats", "Icons/Init.png", win });
            mInit.Invoke(modNullCats, new object[] { nullCatsArgs });
            EditorPrefs.DeleteKey("ProfilerModule.probe.nullcats.Active");
            var mSetAuto2 = typeof(ProfilerModule).GetMethod("InternalSetAutoEnabledCategoryNames", AnyInstance);
            mSetAuto2.Invoke(modNullCats, new object[] { null });
            string activeNullCats = TryEval(() => { pActive.SetValue(modNullCats, true); return "ok"; });
            bool prefNullCats = EditorPrefs.HasKey("ProfilerModule.probe.nullcats.Active");
            Emit("mod.activeNullCats", $"res={activeNullCats}|hasPref={prefNullCats}");

            var stdVc = mod.CreateDetailsViewController();
            var mStdDisposeBool = typeof(ProfilerModuleViewController).GetMethod("Dispose", AnyInstance, null, new[] { typeof(bool) }, null);
            mStdDisposeBool.Invoke(stdVc, new object[] { false });
            bool stdAfterFalse = stdVc.Disposed;
            stdVc.Dispose();
            Emit("mod.stdDetailsVc", $"type={(stdVc != null ? stdVc.GetType().FullName : "null")}|dFalse={stdAfterFalse}|dTrue={stdVc.Disposed}");

            // Finding 2: LegacyModuleInitialize, CreateDetailsView / CloseDetailsView lifecycle, double-open, null controller, OnSelected/OnDeselected
            var lcMod = new LifecycleProbeModule();
            var lcArgs = Activator.CreateInstance(initArgsType, new object[] { "probe.lifecycle", "Probe Lifecycle", "Icons/Custom.png", win });
            mInit.Invoke(lcMod, new object[] { lcArgs });
            var mCreateDetails = typeof(ProfilerModule).GetMethod("CreateDetailsView", AnyInstance);
            var mCloseDetails = typeof(ProfilerModule).GetMethod("CloseDetailsView", AnyInstance);
            var lcVe = mCreateDetails.Invoke(lcMod, null) as VisualElement;
            string secondOpen = TryEval(() => mCreateDetails.Invoke(lcMod, null));
            mCloseDetails.Invoke(lcMod, null);
            mCloseDetails.Invoke(lcMod, null); // idempotent second close
            lcMod.ReturnNullController = true;
            string nullCtrlOpen = TryEval(() => mCreateDetails.Invoke(lcMod, null));
            Emit("mod.createDetailsView", $"veNotNull={lcVe != null}|secondOpen={secondOpen}|nullCtrl={nullCtrlOpen}|events={string.Join(",", lcMod.Events)}");

            // Finding 5: ProfilerWindow range validation and GetProfilerModuleByType exceptions
            var utilType = typeof(ProfilerEditorUtility);
            var mGetFrame = utilType.GetMethod("GetActiveVisibleFrameIndex", AnyStatic);
            var mSetFrame = utilType.GetMethod("SetActiveVisibleFrameIndex", AnyStatic);
            var mGetMod = utilType.GetMethod("GetProfilerModuleByType", AnyStatic).MakeGenericMethod(typeof(ValidProbeModule));
            var mWinSetActive = typeof(ProfilerWindow).GetMethod("SetActiveVisibleFrameIndex", AnyInstance);
            var mWinGetMod = typeof(ProfilerWindow).GetMethod("GetProfilerModuleByType", AnyInstance);
            Emit("util.winHelpers.null",
                $"get={TryEval(() => mGetFrame.Invoke(null, new object[] { null }))}|" +
                $"set={TryEval(() => { mSetFrame.Invoke(null, new object[] { null, 5 }); return "ok"; })}|" +
                $"mod={TryEval(() => mGetMod.Invoke(null, new object[] { null }))}");
            Emit("util.winHelpers.real",
                $"get={TryEval(() => mGetFrame.Invoke(null, new object[] { win }))}|" +
                $"mod={TryEval(() => mGetMod.Invoke(null, new object[] { win }))}|" +
                $"setSelNeg1={TryEval(() => { win.selectedFrameIndex = -1; return "ok"; })}|" +
                $"setSel0={TryEval(() => { win.selectedFrameIndex = 0; return "ok"; })}|" +
                $"setSel15={TryEval(() => { win.selectedFrameIndex = 15; return "ok"; })}|" +
                $"setActNeg1={TryEval(() => { mWinSetActive.Invoke(win, new object[] { -1 }); return "ok"; })}|" +
                $"setActNeg2={TryEval(() => { mWinSetActive.Invoke(win, new object[] { -2 }); return "ok"; })}|" +
                $"setAct0={TryEval(() => { mWinSetActive.Invoke(win, new object[] { 0 }); return "ok"; })}|" +
                $"setAct15={TryEval(() => { mWinSetActive.Invoke(win, new object[] { 15 }); return "ok"; })}|" +
                $"modNull={TryEval(() => mWinGetMod.Invoke(win, new object[] { null }))}|" +
                $"modAbs={TryEval(() => mWinGetMod.Invoke(win, new object[] { typeof(ProfilerModule) }))}|" +
                $"modObj={TryEval(() => mWinGetMod.Invoke(win, new object[] { typeof(object) }))}|" +
                $"modPriv={TryEval(() => mWinGetMod.Invoke(win, new object[] { typeof(PrivateCtorModule) }))}");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(win);
        }
    }

    static void RecordProfilerEditorUtility()
    {
        var mock = new MockSelectionController();
        Emit("util.setSel.null1", TryEval(() => ProfilerEditorUtility.SetSelection(null, 0, "", "Main Thread", "Sample")));
        Emit("util.setSel.null2", TryEval(() => ProfilerEditorUtility.SetSelection(null, 0, "", "Main Thread", 1)));
        Emit("util.setSel.null3", TryEval(() => ProfilerEditorUtility.SetSelection(null, "Sample")));
        Emit("util.setSel.mock1", TryEval(() => ProfilerEditorUtility.SetSelection(mock, 0, "", "Main Thread", "Sample")));
        Emit("util.setSel.mock2", TryEval(() => ProfilerEditorUtility.SetSelection(mock, 0, "", "Main Thread", 1)));
        Emit("util.setSel.mock3", TryEval(() => ProfilerEditorUtility.SetSelection(mock, "Sample")));
        Emit("util.setSel.mockCalls", mock.SetCalls);
    }

    static void RecordMemoryProfilerHelpers()
    {
        var mpType = typeof(MemoryProfiler);
        var mWriteInt = mpType.GetMethod("WriteIntToByteArray", AnyStatic);
        var mWriteStr = mpType.GetMethod("WriteStringToByteArray", AnyStatic);

        var buf = new byte[32];
        int off1 = (int)mWriteInt.Invoke(null, new object[] { buf, 0, 305419896 });
        int off2 = (int)mWriteStr.Invoke(null, new object[] { buf, off1, "AB" });
        int off3 = (int)mWriteStr.Invoke(null, new object[] { buf, off2, "" });
        int off4 = (int)mWriteStr.Invoke(null, new object[] { buf, off3, "\u00e9" });
        Emit("mem.writeHelpers",
            $"off1={off1}|off2={off2}|off3={off3}|off4={off4}|bytes={BitConverter.ToString(buf, 0, off4)}");
        Emit("mem.writeNullStr", TryEval(() => mWriteStr.Invoke(null, new object[] { new byte[16], 0, null })));
        Emit("mem.writeIntNeg", TryEval(() =>
        {
            var b2 = new byte[4];
            int o = (int)mWriteInt.Invoke(null, new object[] { b2, 0, -1 });
            return $"{o}|{BitConverter.ToString(b2)}";
        }));
        Emit("mem.writeIntOob", TryEval(() => mWriteInt.Invoke(null, new object[] { new byte[2], 0, 1 })));

        var meta = new MemorySnapshotMetadata();
        var pData = typeof(MemorySnapshotMetadata).GetProperty("Data", AnyInstance);
        var initData = pData.GetValue(meta) as byte[];
        pData.SetValue(meta, new byte[] { 1, 2, 3 });
        var setData = pData.GetValue(meta) as byte[];
        Emit("mem.metadata", $"descNull={meta.Description == null}|initDataNull={initData == null}|setLen={setData?.Length ?? -1}");

        var logs = new List<string>();
        void OnLog(string condition, string stackTrace, LogType type) => logs.Add($"{type}:{condition}");
        Application.logMessageReceived += OnLog;
        try
        {
            string nullCb = "none";
            Emit("mem.takeSnapshotNullPath", TryEval(() =>
            {
                logs.Clear();
                MemoryProfiler.TakeSnapshot(null, (p, ok) => nullCb = $"{p ?? "null"}|{ok}");
                return $"ok|cb={nullCb}|log={string.Join(";", logs)}";
            }));
            string emptyCb = "none";
            Emit("mem.takeSnapshotEmptyPath", TryEval(() =>
            {
                logs.Clear();
                MemoryProfiler.TakeSnapshot("", (p, ok) => emptyCb = $"{(p == "" ? "empty" : p ?? "null")}|{ok}");
                return $"ok|cb={emptyCb}|log={string.Join(";", logs)}";
            }));
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
        }
    }
}
