using System;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class WebCamDefaultsRunner
{
    static readonly StringBuilder s_Out = new StringBuilder();
    static bool s_Ran;

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (s_Ran) return;
        string dir = Environment.GetEnvironmentVariable("WEBCAM_DEFAULTS_OUT");
        if (string.IsNullOrEmpty(dir) || IsExecuteMethod()) return;
        s_Ran = true;
        Record();
    }

    static bool IsExecuteMethod()
    {
        var args = Environment.GetCommandLineArgs();
        for (int i = 0; i < args.Length; i++)
            if (string.Equals(args[i], "-executeMethod", StringComparison.OrdinalIgnoreCase))
                return true;
        return false;
    }

    static string Esc(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 4);
        sb.Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else sb.Append(c);
        }
        sb.Append('"');
        return sb.ToString();
    }

    static void Emit(string key, string value)
    {
        s_Out.Append("{\"k\":").Append(Esc(key)).Append(",\"v\":").Append(Esc(value)).Append("}\n");
    }

    static string TryEval(Func<string> fn)
    {
        try { return "ok:" + fn(); }
        catch (System.Reflection.TargetInvocationException tie) when (tie.InnerException != null)
        { return "throw:" + tie.InnerException.GetType().FullName + ":" + tie.InnerException.Message; }
        catch (Exception e) { return "throw:" + e.GetType().FullName + ":" + e.Message; }
    }

    static string FmtColor(Color c) =>
        string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R},{2:R},{3:R})", c.r, c.g, c.b, c.a);

    static string FmtColor32(Color32 c) =>
        string.Format(CultureInfo.InvariantCulture, "({0},{1},{2},{3})", c.r, c.g, c.b, c.a);

    static string FmtVec2N(Vector2? v) =>
        v.HasValue ? string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R})", v.Value.x, v.Value.y) : "null";

    static string Describe(WebCamTexture w)
    {
        return string.Format(
            CultureInfo.InvariantCulture,
            "dev={0}|req={1}x{2}@{3:R}|sz={4}x{5}|gf={6}|read={7}|srgb={8}|dim={9}|mip={10}|aniso={11}|flt={12}|wrap={13}|play={14}|upd={15}|rot={16}|mir={17}|depth={18}|af={19}",
            w.deviceName ?? "<null>",
            w.requestedWidth, w.requestedHeight, w.requestedFPS,
            w.width, w.height,
            (int)w.graphicsFormat,
            w.isReadable,
            w.isDataSRGB,
            (int)w.dimension,
            w.mipmapCount,
            w.anisoLevel,
            (int)w.filterMode,
            (int)w.wrapMode,
            w.isPlaying,
            w.didUpdateThisFrame,
            w.videoRotationAngle,
            w.videoVerticallyMirrored,
            w.isDepth,
            FmtVec2N(w.autoFocusPoint));
    }

    public static void Record()
    {
        s_Out.Clear();
        string dir = Environment.GetEnvironmentVariable("WEBCAM_DEFAULTS_OUT");
        if (string.IsNullOrEmpty(dir))
            throw new InvalidOperationException("WEBCAM_DEFAULTS_OUT not set");
        Directory.CreateDirectory(dir);

        try
        {
            Emit("colorSpace", QualitySettings.activeColorSpace.ToString());
            Emit("devices.len", TryEval(() => WebCamTexture.devices.Length.ToString(CultureInfo.InvariantCulture)));

            var wDef = new WebCamTexture();
            Emit("ctor.default", TryEval(() => Describe(wDef)));

            var wEmpty = new WebCamTexture("");
            Emit("ctor.emptyName", TryEval(() => Describe(wEmpty)));

            var wNull = new WebCamTexture((string)null);
            Emit("ctor.nullName", TryEval(() => Describe(wNull)));

            var wNamed = new WebCamTexture("cam");
            Emit("ctor.named", TryEval(() => Describe(wNamed)));

            var wWh = new WebCamTexture(320, 240);
            Emit("ctor.wh", TryEval(() => Describe(wWh)));

            var wWhFps = new WebCamTexture(320, 240, 15);
            Emit("ctor.whFps", TryEval(() => Describe(wWhFps)));

            var wNamedWh = new WebCamTexture("cam", 320, 240);
            Emit("ctor.namedWh", TryEval(() => Describe(wNamedWh)));

            var wNamedWhFps = new WebCamTexture("cam", 320, 240, 15);
            Emit("ctor.namedWhFps", TryEval(() => Describe(wNamedWhFps)));

            var wNeg = new WebCamTexture("", -10, -20, -5);
            Emit("ctor.negative", TryEval(() => Describe(wNeg)));

            // deviceName setter transitions
            wDef.deviceName = "custom";
            Emit("set.device.custom", TryEval(() => wDef.deviceName ?? "<null>"));
            wDef.deviceName = "";
            Emit("set.device.empty", TryEval(() => wDef.deviceName ?? "<null>"));
            wDef.deviceName = null;
            Emit("set.device.null", TryEval(() => wDef.deviceName ?? "<null>"));
            wDef.deviceName = "again";
            Emit("set.device.again", TryEval(() => wDef.deviceName ?? "<null>"));

            // requested* setters
            wDef.requestedWidth = 640;
            wDef.requestedHeight = 480;
            wDef.requestedFPS = 29.5f;
            Emit("set.requested", TryEval(() => string.Format(CultureInfo.InvariantCulture, "{0}x{1}@{2:R}", wDef.requestedWidth, wDef.requestedHeight, wDef.requestedFPS)));

            // autoFocusPoint setter transitions + internalAutoFocusPoint reflection check
            var iafProp = typeof(WebCamTexture).GetProperty("internalAutoFocusPoint", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);
            Emit("af.internal.initial", TryEval(() => { var v = (Vector2)iafProp.GetValue(wDef); return string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R})", v.x, v.y); }));
            wDef.autoFocusPoint = new Vector2(0.5f, 0.25f);
            Emit("set.af.valid", TryEval(() => FmtVec2N(wDef.autoFocusPoint)));
            Emit("af.internal.afterSet", TryEval(() => { var v = (Vector2)iafProp.GetValue(wDef); return string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R})", v.x, v.y); }));
            wDef.autoFocusPoint = null;
            Emit("set.af.null", TryEval(() => FmtVec2N(wDef.autoFocusPoint)));
            wDef.autoFocusPoint = new Vector2(-1f, -1f);
            Emit("set.af.neg", TryEval(() => FmtVec2N(wDef.autoFocusPoint)));
            wDef.autoFocusPoint = new Vector2(2f, 3f);
            Emit("set.af.gt1", TryEval(() => FmtVec2N(wDef.autoFocusPoint)));

            // Play/Pause/Stop lifecycle on no-camera machine
            var wLife = new WebCamTexture();
            wLife.Play();
            Emit("life.afterPlay", TryEval(() => Describe(wLife)));
            wLife.Pause();
            Emit("life.afterPause", TryEval(() => Describe(wLife)));
            wLife.Stop();
            Emit("life.afterStop", TryEval(() => Describe(wLife)));

            // Pixel readbacks before Play and after Play
            var wPix = new WebCamTexture();
            Emit("pix.getPixel.0_0", TryEval(() => FmtColor(wPix.GetPixel(0, 0))));
            Emit("pix.getPixel.neg", TryEval(() => FmtColor(wPix.GetPixel(-1, -1))));
            Emit("pix.getPixel.oob", TryEval(() => FmtColor(wPix.GetPixel(100, 100))));
            Emit("pix.getPixels.all", TryEval(() =>
            {
                var arr = wPix.GetPixels();
                return arr.Length.ToString(CultureInfo.InvariantCulture) + ":" + (arr.Length > 0 ? FmtColor(arr[0]) + ":" + FmtColor(arr[arr.Length - 1]) : "");
            }));
            Emit("pix.getPixels.rect", TryEval(() =>
            {
                var arr = wPix.GetPixels(0, 0, 2, 2);
                return arr.Length.ToString(CultureInfo.InvariantCulture) + ":" + (arr.Length > 0 ? FmtColor(arr[0]) : "");
            }));
            Emit("pix.getPixels.rectOob", TryEval(() =>
            {
                var arr = wPix.GetPixels(0, 0, 32, 32);
                return arr.Length.ToString(CultureInfo.InvariantCulture);
            }));
            Emit("pix.getPixels.rectZero", TryEval(() =>
            {
                var arr = wPix.GetPixels(0, 0, 0, 0);
                return arr.Length.ToString(CultureInfo.InvariantCulture);
            }));
            Emit("pix.getPixels.rectNeg", TryEval(() =>
            {
                var arr = wPix.GetPixels(0, 0, -1, -1);
                return arr.Length.ToString(CultureInfo.InvariantCulture);
            }));
            Emit("pix.getPixels32.all", TryEval(() =>
            {
                var arr = wPix.GetPixels32();
                return arr.Length.ToString(CultureInfo.InvariantCulture) + ":" + (arr.Length > 0 ? FmtColor32(arr[0]) : "");
            }));
            Emit("pix.getPixels32.bufSame", TryEval(() =>
            {
                var buf = new Color32[256];
                var ret = wPix.GetPixels32(buf);
                return (ReferenceEquals(buf, ret) ? "same:" : "new:") + ret.Length.ToString(CultureInfo.InvariantCulture) + ":" + (ret.Length > 0 ? FmtColor32(ret[0]) : "");
            }));
            Emit("pix.getPixels32.bufSmall", TryEval(() =>
            {
                var buf = new Color32[4];
                var ret = wPix.GetPixels32(buf);
                return (ReferenceEquals(buf, ret) ? "same:" : "new:") + ret.Length.ToString(CultureInfo.InvariantCulture) + ":" + (ret.Length > 0 ? FmtColor32(ret[0]) : "");
            }));
            Emit("pix.getPixels32.bufNull", TryEval(() =>
            {
                var ret = wPix.GetPixels32(null);
                return (ret == null ? "null" : ret.Length.ToString(CultureInfo.InvariantCulture) + ":" + (ret.Length > 0 ? FmtColor32(ret[0]) : ""));
            }));

            // Named texture interpolation in exception messages
            wPix.name = "MyCam";
            Emit("pix.named.getPixels", TryEval(() => wPix.GetPixels().Length.ToString(CultureInfo.InvariantCulture)));
            Emit("pix.named.getPixels32Small", TryEval(() => wPix.GetPixels32(new Color32[4]).Length.ToString(CultureInfo.InvariantCulture)));
            Emit("pix.named.getPixels32All", TryEval(() => wPix.GetPixels32().Length.ToString(CultureInfo.InvariantCulture)));

            // Destroyed WebCamTexture checks
            var wDead = new WebCamTexture("deadCam");
            UnityEngine.Object.DestroyImmediate(wDead);
            Emit("dead.deviceName", TryEval(() => wDead.deviceName));
            Emit("dead.deviceName.set", TryEval(() => { wDead.deviceName = "x"; return "set"; }));
            Emit("dead.graphicsFormat", TryEval(() => ((int)wDead.graphicsFormat).ToString(CultureInfo.InvariantCulture)));
            Emit("dead.isReadable", TryEval(() => wDead.isReadable.ToString()));
            Emit("dead.isDataSRGB", TryEval(() => wDead.isDataSRGB.ToString()));
            Emit("dead.play", TryEval(() => { wDead.Play(); return "ok"; }));
            Emit("dead.pause", TryEval(() => { wDead.Pause(); return "ok"; }));
            Emit("dead.stop", TryEval(() => { wDead.Stop(); return "ok"; }));
            Emit("dead.isPlaying", TryEval(() => wDead.isPlaying.ToString()));
            Emit("dead.requestedFPS.get", TryEval(() => wDead.requestedFPS.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.requestedFPS.set", TryEval(() => { wDead.requestedFPS = 30f; return "set"; }));
            Emit("dead.requestedWidth.get", TryEval(() => wDead.requestedWidth.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.requestedWidth.set", TryEval(() => { wDead.requestedWidth = 640; return "set"; }));
            Emit("dead.requestedHeight.get", TryEval(() => wDead.requestedHeight.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.requestedHeight.set", TryEval(() => { wDead.requestedHeight = 480; return "set"; }));
            Emit("dead.videoRotationAngle", TryEval(() => wDead.videoRotationAngle.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.videoVerticallyMirrored", TryEval(() => wDead.videoVerticallyMirrored.ToString()));
            Emit("dead.didUpdateThisFrame", TryEval(() => wDead.didUpdateThisFrame.ToString()));
            Emit("dead.autoFocusPoint.get", TryEval(() => FmtVec2N(wDead.autoFocusPoint)));
            Emit("dead.autoFocusPoint.set", TryEval(() => { wDead.autoFocusPoint = new Vector2(0.5f, 0.5f); return "set"; }));
            Emit("dead.internalAutoFocusPoint.get", TryEval(() => { var v = (Vector2)iafProp.GetValue(wDead); return string.Format(CultureInfo.InvariantCulture, "({0:R},{1:R})", v.x, v.y); }));
            Emit("dead.internalAutoFocusPoint.set", TryEval(() => { iafProp.SetValue(wDead, Vector2.zero); return "set"; }));
            Emit("dead.isDepth", TryEval(() => wDead.isDepth.ToString()));
            Emit("dead.getPixel", TryEval(() => FmtColor(wDead.GetPixel(0, 0))));
            Emit("dead.getPixels", TryEval(() => wDead.GetPixels().Length.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.getPixels32", TryEval(() => wDead.GetPixels32().Length.ToString(CultureInfo.InvariantCulture)));
            Emit("dead.getPixels32Small", TryEval(() => wDead.GetPixels32(new Color32[4]).Length.ToString(CultureInfo.InvariantCulture)));

            // DestroyImmediate cleanup
            UnityEngine.Object.DestroyImmediate(wDef);
            UnityEngine.Object.DestroyImmediate(wEmpty);
            UnityEngine.Object.DestroyImmediate(wNull);
            UnityEngine.Object.DestroyImmediate(wNamed);
            UnityEngine.Object.DestroyImmediate(wWh);
            UnityEngine.Object.DestroyImmediate(wWhFps);
            UnityEngine.Object.DestroyImmediate(wNamedWh);
            UnityEngine.Object.DestroyImmediate(wNamedWhFps);
            UnityEngine.Object.DestroyImmediate(wNeg);
            UnityEngine.Object.DestroyImmediate(wLife);
            UnityEngine.Object.DestroyImmediate(wPix);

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
}
