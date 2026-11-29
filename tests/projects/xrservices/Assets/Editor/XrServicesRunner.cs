using System;
using System.Collections.Generic;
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

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("XR_SERVICES_OUT")))
            return;
        if (Application.isBatchMode)
            return;
        EditorApplication.delayCall += Record;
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

        var pInfo = Call("GetProjectInfo");
        if (pInfo != null)
        {
            var pt = pInfo.GetType();
            Emit("uc.projectInfo", $"valid={pt.GetProperty("valid")?.GetValue(pInfo)}|bound={pt.GetProperty("projectBound")?.GetValue(pInfo)}|buildAllowed={pt.GetProperty("buildAllowed")?.GetValue(pInfo)}|coppa={pt.GetProperty("COPPA")?.GetValue(pInfo)}|coppaLock={pt.GetProperty("coppaLock")?.GetValue(pInfo)}|moveLock={pt.GetProperty("moveLock")?.GetValue(pInfo)}");
        }
        var uInfo = Call("GetUserInfo");
        if (uInfo != null)
        {
            var ut = uInfo.GetType();
            Emit("uc.userInfo", $"valid={ut.GetProperty("valid")?.GetValue(uInfo)}|whitelisted={ut.GetProperty("whitelisted")?.GetValue(uInfo)}|primaryOrgEmpty={string.IsNullOrEmpty(ut.GetProperty("primaryOrg")?.GetValue(uInfo) as string)}");
        }
        var cInfo = Call("GetConnectInfo");
        if (cInfo != null)
        {
            var ct = cInfo.GetType();
            Emit("uc.connectInfo", $"init={ct.GetProperty("initialized")?.GetValue(cInfo)}|ready={ct.GetProperty("ready")?.GetValue(cInfo)}|loggedIn={ct.GetProperty("loggedIn")?.GetValue(cInfo)}|error={ct.GetProperty("error")?.GetValue(cInfo)}|maint={ct.GetProperty("maintenance")?.GetValue(cInfo)}");
        }
    }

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
            d.Dispose();
            return res;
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
            d.Dispose();
            return res;
        }));
    }

    static void RecordAnalyticsSettings()
    {
        bool orig = AnalyticsSettings.enabled;
        try
        {
            Emit("analytics.orig", orig);
            AnalyticsSettings.enabled = false;
            Emit("analytics.afterFalse", AnalyticsSettings.enabled);
            AnalyticsSettings.enabled = true;
            Emit("analytics.afterTrue", AnalyticsSettings.enabled);
        }
        finally
        {
            AnalyticsSettings.enabled = orig;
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
