using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.Analytics;
using UnityEditor.Connect;
using UnityEngine;
using UnityEngine.Networking;
using UnityEngine.XR;

public static class XrServicesRunner
{
    static readonly List<string> s_Lines = new List<string>();

    static string Esc(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default: sb.Append(c); break;
            }
        }
        sb.Append('"');
        return sb.ToString();
    }

    static void Emit(string key, object value)
    {
        string v = value == null ? "null" : value.ToString();
        s_Lines.Add($"{{\"k\":{Esc(key)},\"v\":{Esc(v)}}}");
    }

    static string TryEval(Func<object> fn)
    {
        try
        {
            var r = fn();
            return r == null ? "null" : r.ToString();
        }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "ERR:" + tie.InnerException.GetType().Name;
        }
        catch (Exception ex)
        {
            return "ERR:" + ex.GetType().Name;
        }
    }

    public static void Record()
    {
        s_Lines.Clear();
        try
        {
            RecordXR();
            RecordUnityConnect();
            RecordConnectDrawers();
            RecordAnalyticsSettings();
            RecordWebRequestSuppressErrors();
            s_Lines.Add("{\"k\":\"complete\",\"v\":true}");

            string outDir = Environment.GetEnvironmentVariable("XR_SERVICES_OUT") ?? ".";
            Directory.CreateDirectory(outDir);
            File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), s_Lines, new UTF8Encoding(false));
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            EditorApplication.Exit(1);
            return;
        }
        EditorApplication.Exit(0);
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
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("XR_SERVICES_OUT")))
            return;
        if (IsExecuteMethod())
            return;
        Record();
    }

    static void RecordXR()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (msg, stack, type) => logs.Add(type + ":" + msg);
        Application.logMessageReceived += onLog;
        try
        {
#pragma warning disable 0618
            Emit("xr.inputTracking.recenter", TryEval(() => { InputTracking.Recenter(); return "ok"; }));
#pragma warning restore 0618
            Emit("xr.inputTracking.recenter.logs", logs.Count);
            logs.Clear();

            var sub = new XRInputSubsystem();
            Emit("xr.sub.running", sub.running);
            Emit("xr.sub.originMode", TryEval(() => sub.GetTrackingOriginMode()));
            Emit("xr.sub.supportedModes", TryEval(() => sub.GetSupportedTrackingOriginModes()));
            Emit("xr.sub.trySetDevice", TryEval(() => sub.TrySetTrackingOriginMode(TrackingOriginModeFlags.Device)));
            Emit("xr.sub.trySetFloor", TryEval(() => sub.TrySetTrackingOriginMode(TrackingOriginModeFlags.Floor)));
            Emit("xr.sub.trySetUnknown", TryEval(() => sub.TrySetTrackingOriginMode(TrackingOriginModeFlags.Unknown)));
            Emit("xr.sub.tryRecenter", TryEval(() => sub.TryRecenter()));

            Emit("xr.sub.getDevices.null", TryEval(() => sub.TryGetInputDevices(null)));
            var devices = new List<InputDevice> { default };
            Emit("xr.sub.getDevices.list", TryEval(() =>
            {
                bool ok = sub.TryGetInputDevices(devices);
                return $"{ok}|{devices.Count}";
            }));

            Emit("xr.sub.getBoundary.null", TryEval(() => sub.TryGetBoundaryPoints(null)));
            var pts = new List<Vector3> { Vector3.one };
            Emit("xr.sub.getBoundary.list", TryEval(() =>
            {
                bool ok = sub.TryGetBoundaryPoints(pts);
                return $"{ok}|{pts.Count}";
            }));

            var subType = typeof(XRInputSubsystem);
            var getIndex = subType.GetMethod("GetIndex", BindingFlags.Instance | BindingFlags.NonPublic);
            var getIds = subType.GetMethod("TryGetDeviceIds_AsList", BindingFlags.Instance | BindingFlags.NonPublic);
            Emit("xr.sub.getIndex", TryEval(() => getIndex?.Invoke(sub, null)));
            var idList = new List<ulong> { 42UL };
            Emit("xr.sub.getDeviceIds", TryEval(() =>
            {
                getIds?.Invoke(sub, new object[] { idList });
                return idList.Count;
            }));

            int originFired = 0, boundaryFired = 0;
            Action<XRInputSubsystem> onOrigin = _ => originFired++;
            Action<XRInputSubsystem> onBoundary = _ => boundaryFired++;
            sub.trackingOriginUpdated += onOrigin;
            sub.boundaryChanged += onBoundary;
            sub.trackingOriginUpdated -= onOrigin;
            sub.boundaryChanged -= onBoundary;
            Emit("xr.sub.events", $"{originFired}|{boundaryFired}");
            Emit("xr.sub.logs", logs.Count);
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    static void RecordUnityConnect()
    {
        var ucType = typeof(EditorApplication).Assembly.GetType("UnityEditor.Connect.UnityConnect");
        Emit("uc.typeFound", ucType != null);
        if (ucType == null) return;

        var instProp = ucType.GetProperty("instance", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        var inst = instProp?.GetValue(null);
        Emit("uc.instanceNotNull", inst != null);
        if (inst == null) return;

        object Prop(string name) => ucType.GetProperty(name, BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)?.GetValue(inst);
        object Call(string name) => ucType.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic, null, Type.EmptyTypes, null)?.Invoke(inst, null);

        Emit("uc.flags", $"loggedIn={TryEval(() => Prop("loggedIn"))}|projectValid={TryEval(() => Prop("projectValid"))}|workingOffline={TryEval(() => Prop("workingOffline"))}|canBuildWithUPID={TryEval(() => Prop("canBuildWithUPID"))}|isUserInfoReady={TryEval(() => Prop("isUserInfoReady"))}");
        Emit("uc.staticFlags", $"prefs={TryEval(() => Prop("preferencesEnabled"))}|skipUPID={TryEval(() => Prop("skipMissingUPID"))}|disableWin={TryEval(() => Prop("isDisableServicesWindow"))}|disableLogin={TryEval(() => Prop("isDisableUserLogin"))}");
        Emit("uc.meta", $"env={TryEval(() => Call("GetEnvironment"))}|apiVer={TryEval(() => Call("GetAPIVersion"))}|config={TryEval(() => Prop("configuration"))}|errCode={TryEval(() => Prop("lastErrorCode"))}|errMsg={TryEval(() => Prop("lastErrorMessage"))}");
        string uid = Call("GetUserId") as string;
        string uname = Call("GetUserName") as string;
        string udisp = Call("GetUserDisplayName") as string;
        Emit("uc.emptyIds", $"tokenEmpty={string.IsNullOrEmpty(Call("GetAccessToken") as string)}|uid={(uid == "anonymous" ? "anonymous" : (string.IsNullOrEmpty(uid) ? "empty" : "other"))}|uname={(uname == "anonymous" ? "anonymous" : (string.IsNullOrEmpty(uname) ? "empty" : "other"))}|udisp={(udisp == "anonymous" ? "anonymous" : (string.IsNullOrEmpty(udisp) ? "empty" : "other"))}|projGuidEmpty={string.IsNullOrEmpty(Call("GetProjectGUID") as string)}|orgIdEmpty={string.IsNullOrEmpty(Call("GetOrganizationId") as string)}|orgFkEmpty={string.IsNullOrEmpty(Call("GetOrganizationForeignKey") as string)}");
        Emit("uc.projName", TryEval(() => Call("GetProjectName")));
        Emit("uc.orgName", TryEval(() => Call("GetOrganizationName")));

        var pInfo = Call("GetProjectInfo");
        if (pInfo != null)
        {
            var pt = pInfo.GetType();
            Emit("uc.projectInfo", $"valid={pt.GetProperty("valid")?.GetValue(pInfo)}|bound={pt.GetProperty("projectBound")?.GetValue(pInfo)}|buildAllowed={pt.GetProperty("buildAllowed")?.GetValue(pInfo)}|coppa={pt.GetProperty("COPPA")?.GetValue(pInfo)}|coppaLock={pt.GetProperty("coppaLock")?.GetValue(pInfo)}|moveLock={pt.GetProperty("moveLock")?.GetValue(pInfo)}");
            Emit("uc.projectInfoStrs", $"pid={pt.GetProperty("projectId")?.GetValue(pInfo) ?? "<null>"}|guid={pt.GetProperty("projectGUID")?.GetValue(pInfo) ?? "<null>"}|pname={pt.GetProperty("projectName")?.GetValue(pInfo) ?? "<null>"}|oid={pt.GetProperty("organizationId")?.GetValue(pInfo) ?? "<null>"}|oname={pt.GetProperty("organizationName")?.GetValue(pInfo) ?? "<null>"}|ofk={pt.GetProperty("organizationForeignKey")?.GetValue(pInfo) ?? "<null>"}");
            var defP = Activator.CreateInstance(pt);
            Emit("uc.projectInfoDef", $"pidNull={pt.GetProperty("projectId")?.GetValue(defP) == null}");
        }
        var uInfo = Call("GetUserInfo");
        if (uInfo != null)
        {
            var ut = uInfo.GetType();
            var orgNames = ut.GetProperty("organizationNames")?.GetValue(uInfo) as string[];
            Emit("uc.userInfo", $"valid={ut.GetProperty("valid")?.GetValue(uInfo)}|whitelisted={ut.GetProperty("whitelisted")?.GetValue(uInfo)}|primaryOrgEmpty={string.IsNullOrEmpty(ut.GetProperty("primaryOrg")?.GetValue(uInfo) as string)}");
            Emit("uc.userInfoExtra", $"uid={ut.GetProperty("userId")?.GetValue(uInfo) ?? "<null>"}|uname={ut.GetProperty("userName")?.GetValue(uInfo) ?? "<null>"}|disp={ut.GetProperty("displayName")?.GetValue(uInfo) ?? "<null>"}|ofk={ut.GetProperty("organizationForeignKeys")?.GetValue(uInfo) ?? "<null>"}|tok={ut.GetProperty("accessToken")?.GetValue(uInfo) ?? "<null>"}|orgNames={(orgNames == null ? "<null>" : orgNames.Length.ToString(CultureInfo.InvariantCulture))}");
            var defU = Activator.CreateInstance(ut);
            Emit("uc.userInfoDef", $"whitelisted={ut.GetProperty("whitelisted")?.GetValue(defU)}|uidNull={ut.GetProperty("userId")?.GetValue(defU) == null}|orgNamesNull={ut.GetProperty("organizationNames")?.GetValue(defU) == null}");
        }
        var cInfo = Call("GetConnectInfo");
        if (cInfo != null)
        {
            var ct = cInfo.GetType();
            Emit("uc.connectInfo", $"init={ct.GetProperty("initialized")?.GetValue(cInfo)}|ready={ct.GetProperty("ready")?.GetValue(cInfo)}|loggedIn={ct.GetProperty("loggedIn")?.GetValue(cInfo)}|error={ct.GetProperty("error")?.GetValue(cInfo)}|maint={ct.GetProperty("maintenance")?.GetValue(cInfo)}");
            Emit("uc.connectInfoExtra", $"workOffline={ct.GetProperty("workOffline")?.GetValue(cInfo)}|showLogin={ct.GetProperty("showLoginWindow")?.GetValue(cInfo)}|errMsg={ct.GetProperty("lastErrorMsg")?.GetValue(cInfo) ?? "<null>"}");
            var defC = Activator.CreateInstance(ct);
            Emit("uc.connectInfoDef", $"errMsgNull={ct.GetProperty("lastErrorMsg")?.GetValue(defC) == null}");
        }

        // Subscribe/unsubscribe all 4 UnityConnect events cleanly
        int evHits = 0;
        foreach (var evName in new[] { "StateChanged", "ProjectRefreshed", "ProjectStateChanged", "UserStateChanged" })
        {
            var ev = ucType.GetEvent(evName, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            if (ev == null) continue;
            var pType = ev.EventHandlerType.GetMethod("Invoke").GetParameters()[0].ParameterType;
            var stub = typeof(XrServicesRunner).GetMethod(nameof(NoOpConnectCallback), BindingFlags.Static | BindingFlags.NonPublic).MakeGenericMethod(pType);
            var del = Delegate.CreateDelegate(ev.EventHandlerType, stub);
            ev.AddEventHandler(inst, del);
            ev.RemoveEventHandler(inst, del);
            evHits++;
        }
        Emit("uc.events.subUnsub", evHits);
    }

    static void NoOpConnectCallback<T>(T _) { }

    static void RecordConnectDrawers()
    {
        Emit("drawer.coppa", TryEval(() =>
        {
            var d = new CoppaDrawer();
            Action onState = () => { };
            Action<CoppaCompliance, Exception> onEx = (_, _) => { };
            d.stateChangeButtonFired += onState;
            d.exceptionCallback += onEx;
            var ve = d.GetVisualElement();
            var c0 = ve != null && ve.childCount > 0 ? ve[0] : null;
            string res = $"veNotNull={ve != null}|veType={ve?.GetType().Name}|children={(ve != null ? ve.childCount : -1)}|c0Type={c0?.GetType().Name}|c0Name={c0?.name}";
            d.stateChangeButtonFired -= onState;
            d.exceptionCallback -= onEx;
            d.Dispose();
            bool nullAfterDispose = d.GetVisualElement() == null;
            d.Dispose();
            return res + $"|nullAfterDispose={nullAfterDispose}";
        }));

        Emit("drawer.bind", TryEval(() =>
        {
            var d = new ProjectBindDrawer();
            Action onState = () => { };
            Action<Exception> onEx = _ => { };
            d.stateChangeButtonFired += onState;
            d.exceptionCallback += onEx;
            var ve = d.GetVisualElement();
            var c0 = ve != null && ve.childCount > 0 ? ve[0] : null;
            string res = $"veNotNull={ve != null}|veType={ve?.GetType().Name}|children={(ve != null ? ve.childCount : -1)}|c0Type={c0?.GetType().Name}|c0Name={c0?.name}";
            d.stateChangeButtonFired -= onState;
            d.exceptionCallback -= onEx;
            d.Dispose();
            bool nullAfterDispose = d.GetVisualElement() == null;
            d.Dispose();
            return res + $"|nullAfterDispose={nullAfterDispose}";
        }));
    }

    static void RecordAnalyticsSettings()
    {
        string Snapshot()
        {
            var objs = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/UnityConnectSettings.asset");
            string soVal = "none";
            if (objs != null && objs.Length > 0 && objs[0] != null)
            {
                var so = new SerializedObject(objs[0]);
                var prop = so.FindProperty("UnityAnalyticsSettings.m_Enabled");
                soVal = prop != null ? prop.boolValue.ToString() : "missing";
            }
            var hasCoreProp = typeof(AnalyticsSettings).GetProperty("hasCoreStatsInBuild", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            var enabledPlatProp = typeof(AnalyticsSettings).GetProperty("enabledForPlatform", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            return $"en={AnalyticsSettings.enabled}|plat={enabledPlatProp?.GetValue(null)}|core={hasCoreProp?.GetValue(null)}|dev={AnalyticsSettings.deviceStatsEnabledInBuild}|rt={UnityEngine.Analytics.Analytics.enabled}|so={soVal}";
        }
        bool orig = AnalyticsSettings.enabled;
        var ucPath = Path.Combine(Path.GetDirectoryName(Application.dataPath), "ProjectSettings", "UnityConnectSettings.asset");
        string origDisk = File.Exists(ucPath) ? File.ReadAllText(ucPath) : "";
        try
        {
            Emit("analytics.orig", orig);
            Emit("analytics.snap.orig", Snapshot());

            // No-op write when already false: check dirty flag and whether SaveAssets alters disk bytes.
            var ucObjs = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/UnityConnectSettings.asset");
            var ucObj = ucObjs != null && ucObjs.Length > 0 ? ucObjs[0] : null;
            AnalyticsSettings.enabled = false;
            bool dirtyNoop = ucObj != null && EditorUtility.IsDirty(ucObj);
            AssetDatabase.SaveAssets();
            string afterNoopDisk = File.Exists(ucPath) ? File.ReadAllText(ucPath) : "";
            Emit("analytics.disk.noop", $"dirty={dirtyNoop}|diskChanged={afterNoopDisk != origDisk}");
            Emit("analytics.afterFalse", AnalyticsSettings.enabled);
            Emit("analytics.snap.false", Snapshot());

            // Mutate via AnalyticsSettings.enabled = true: check dirty flag, before/after SaveAssets disk bytes.
            AnalyticsSettings.enabled = true;
            bool dirtyTrue = ucObj != null && EditorUtility.IsDirty(ucObj);
            string beforeSaveDisk = File.Exists(ucPath) ? File.ReadAllText(ucPath) : "";
            AssetDatabase.SaveAssets();
            string afterSaveDisk = File.Exists(ucPath) ? File.ReadAllText(ucPath) : "";
            Emit("analytics.disk.setTrue", $"dirty={dirtyTrue}|changedBeforeSave={beforeSaveDisk != origDisk}|changedAfterSave={afterSaveDisk != origDisk}|hasEnabled1={afterSaveDisk.Contains("m_Enabled: 1")}");
            Emit("analytics.afterTrue", AnalyticsSettings.enabled);
            Emit("analytics.snap.true", Snapshot());

            // Restore to false, then test SerializedObject write -> AnalyticsSettings/CoreStats/runtime sync.
            AnalyticsSettings.enabled = false;
            AssetDatabase.SaveAssets();
            string afterRestoreDisk = File.Exists(ucPath) ? File.ReadAllText(ucPath) : "";
            Emit("analytics.disk.restoreExact", afterRestoreDisk == origDisk);

            if (ucObj != null)
            {
                var so = new SerializedObject(ucObj);
                so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = true;
                bool appliedTrue = so.ApplyModifiedProperties();
                Emit("analytics.so.setTrue", $"applied={appliedTrue}|{Snapshot()}");
                so.Update();
                so.FindProperty("UnityAnalyticsSettings.m_Enabled").boolValue = false;
                bool appliedFalse = so.ApplyModifiedProperties();
                Emit("analytics.so.setFalse", $"applied={appliedFalse}|{Snapshot()}");
            }
        }
        finally
        {
            AnalyticsSettings.enabled = orig;
            AssetDatabase.SaveAssets();
        }
    }

    static void RecordWebRequestSuppressErrors()
    {
        var prop = typeof(UnityWebRequest).GetProperty("suppressErrorsToConsole", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("uwr.suppress.propFound", prop != null);
        if (prop == null) return;

        var req = new UnityWebRequest();
        Emit("uwr.suppress.def", TryEval(() => prop.GetValue(req)));
        Emit("uwr.suppress.setTrue", TryEval(() => { prop.SetValue(req, true); return prop.GetValue(req); }));
        Emit("uwr.suppress.setFalse", TryEval(() => { prop.SetValue(req, false); return prop.GetValue(req); }));
        req.Dispose();
        Emit("uwr.suppress.afterDisposeGet", TryEval(() => prop.GetValue(req)));
        Emit("uwr.suppress.afterDisposeSet", TryEval(() => { prop.SetValue(req, true); return prop.GetValue(req); }));
    }
}
