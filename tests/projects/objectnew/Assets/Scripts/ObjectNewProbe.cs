using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Threading;
using UnityEngine;
using Object = UnityEngine.Object;

public class UserDirectObject : Object { }
public class UserDerivedFromUserObject : UserDirectObject { }
public class UserComponent : Component { }
public class UserBehaviour : Behaviour { }
public class UserMonoBehaviour : MonoBehaviour { }

public class UserScriptableObject : ScriptableObject
{
    public int FieldInit = 42;
    public int CtorValue;
    public int SeenFieldInAwake;
    public int SeenCtorValueInAwake;
    public bool AwakeCalled;
    public bool OnEnableCalled;
    public UserScriptableObject() { CtorValue = 99; }
    void Awake() { AwakeCalled = true; SeenFieldInAwake = FieldInit; SeenCtorValueInAwake = CtorValue; }
    void OnEnable() => OnEnableCalled = true;
}

namespace ProbeNs
{
    public class UserNamespacedObject : Object { }

    public class UserNamespacedSO : ScriptableObject
    {
        public bool AwakeCalled;
        public bool OnEnableCalled;
        void Awake() => AwakeCalled = true;
        void OnEnable() => OnEnableCalled = true;
    }

    public class OuterHolder
    {
        public class NestedSO : ScriptableObject { }
        public class NestedObject : Object { }
    }
}

public static class ObjectNewProbe
{
    const string Variable = "OBJECT_NEW_OUT";
    static readonly List<string> s_Logs = new List<string>();
    static bool s_Capturing;

    static void OnLog(string condition, string stackTrace, LogType type)
    {
        if (!s_Capturing) return;
        s_Logs.Add(type + ":" + condition.Replace("\r", "").Replace("\n", "\\n"));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run()
    {
        string outDir = Environment.GetEnvironmentVariable(Variable);
        if (string.IsNullOrEmpty(outDir)) return;
        Directory.CreateDirectory(outDir);

        var rows = new StringBuilder();
        void Put(string k, string v) =>
            rows.Append("{\"k\":\"").Append(k).Append("\",\"v\":\"").Append((v ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");

        Application.logMessageReceived += OnLog;
        try
        {
            string TryStr(Func<string> f)
            {
                try { return "ok:" + f(); }
                catch (Exception ex) { return "ex:" + ex.GetType().FullName + ":" + ex.Message.Replace("\r", "").Replace("\n", "\\n"); }
            }

            string TryAct(Action a)
            {
                try { a(); return "ok"; }
                catch (Exception ex) { return "ex:" + ex.GetType().FullName + ":" + ex.Message.Replace("\r", "").Replace("\n", "\\n"); }
            }

            string CaptureLogs(Action a, out Exception caught)
            {
                s_Logs.Clear();
                s_Capturing = true;
                caught = null;
                try { a(); }
                catch (Exception ex) { caught = ex; }
                finally { s_Capturing = false; }
                return string.Join(" || ", s_Logs);
            }

            Object ProbeOne(string prefix, Func<Object> factory)
            {
                Object o = null;
                string logs = CaptureLogs(() => o = factory(), out var ctorEx);
                Put(prefix + ".ctorEx", ctorEx == null ? "none" : ctorEx.GetType().FullName + ":" + ctorEx.Message.Replace("\r", "").Replace("\n", "\\n"));
                Put(prefix + ".ctorLogs", logs);
                if (o == null && ReferenceEquals(o, null)) return null;

                Put(prefix + ".idZero", (o.GetInstanceID() == 0).ToString());
                Put(prefix + ".hashZero", (o.GetHashCode() == 0).ToString());
                Put(prefix + ".bool", ((bool)o).ToString());
                Put(prefix + ".eqNull", (o == null).ToString());
                Put(prefix + ".eqSelf", (o == o).ToString());
                Put(prefix + ".equalsNull", o.Equals(null).ToString());
                Put(prefix + ".equalsSelf", o.Equals(o).ToString());
                Put(prefix + ".nameGet", TryStr(() => o.name));
                Put(prefix + ".nameSet", TryAct(() => o.name = "ProbeName"));
                Put(prefix + ".nameAfterSet", TryStr(() => o.name));
                Put(prefix + ".hideFlagsGet", TryStr(() => o.hideFlags.ToString()));
                Put(prefix + ".hideFlagsSet", TryAct(() => o.hideFlags = HideFlags.DontSave));
                Put(prefix + ".toString", TryStr(() => o.ToString()));
                Put(prefix + ".instantiate", TryStr(() =>
                {
                    var c = Object.Instantiate(o);
                    bool alive = (bool)c;
                    if (alive) Object.DestroyImmediate(c);
                    return "alive=" + alive;
                }));
                string destroyLogs = CaptureLogs(() => Object.DestroyImmediate(o), out var destroyEx);
                Put(prefix + ".destroyEx", destroyEx == null ? "none" : destroyEx.GetType().FullName + ":" + destroyEx.Message.Replace("\r", "").Replace("\n", "\\n"));
                Put(prefix + ".destroyLogs", destroyLogs);
                return o;
            }

            var plain = ProbeOne("plainObject", () => new Object());
            var userDirect = ProbeOne("userDirectObject", () => new UserDirectObject());
            var userDerived = ProbeOne("userDerivedObject", () => new UserDerivedFromUserObject());
            var userNs = ProbeOne("userNamespacedObject", () => new ProbeNs.UserNamespacedObject());
            var userNested = ProbeOne("userNestedObject", () => new ProbeNs.OuterHolder.NestedObject());
            var userComp = ProbeOne("userComponent", () => new UserComponent());
            var userBeh = ProbeOne("userBehaviour", () => new UserBehaviour());
            var userMb = ProbeOne("userMonoBehaviour", () => new UserMonoBehaviour());

            // Equality across distinct uncreated instances.
            Put("uncreatedEq.plain_userDirect", (plain == userDirect).ToString());
            Put("uncreatedEq.userDirect_userDerived", (userDirect == userDerived).ToString());
            Put("uncreatedEq.userDirect_userComp", (userDirect == userComp).ToString());
            Put("uncreatedEq.plain_equals_userDirect", plain.Equals(userDirect).ToString());

            // ScriptableObject created with new vs CreateInstance.
            ProbeOne("plainSO", () => new ScriptableObject());
            ProbeOne("newGUISkin", () => new GUISkin());
            GUISkin ciSkin = null;
            ProbeOne("createInstanceGUISkin", () =>
            {
                ciSkin = ScriptableObject.CreateInstance<GUISkin>();
                return ciSkin;
            });
            // Control: setting customStyles = null on an existing GUISkin triggers "custom styles is null".
            {
                var skin = ScriptableObject.CreateInstance<GUISkin>();
                try
                {
                    string setNullLogs = CaptureLogs(() => skin.customStyles = null, out var setNullEx);
                    Put("guiSkinSetCustomStylesNull.ex", setNullEx == null ? "none" : setNullEx.GetType().FullName);
                    Put("guiSkinSetCustomStylesNull.logs", setNullLogs);
                }
                finally { Object.DestroyImmediate(skin); }
            }
            ProbeOne("newStyleSheet", () => new UnityEngine.UIElements.StyleSheet());
            UserScriptableObject newSo = null;
            ProbeOne("newUserSO", () =>
            {
                newSo = new UserScriptableObject();
                Put("newUserSO.awake", newSo.AwakeCalled.ToString());
                Put("newUserSO.onEnable", newSo.OnEnableCalled.ToString());
                Put("newUserSO.seenFieldInAwake", newSo.SeenFieldInAwake.ToString());
                Put("newUserSO.seenCtorValueInAwake", newSo.SeenCtorValueInAwake.ToString());
                return newSo;
            });
            ProbeNs.UserNamespacedSO nsSo = null;
            ProbeOne("newNamespacedSO", () =>
            {
                nsSo = new ProbeNs.UserNamespacedSO();
                Put("newNamespacedSO.awake", nsSo.AwakeCalled.ToString());
                Put("newNamespacedSO.onEnable", nsSo.OnEnableCalled.ToString());
                return nsSo;
            });
            ProbeOne("newNestedSO", () => new ProbeNs.OuterHolder.NestedSO());

            // Control: ScriptableObject.CreateInstance (no warning, Awake & OnEnable called).
            UserScriptableObject ciSo = null;
            ProbeOne("createInstanceSO", () =>
            {
                ciSo = ScriptableObject.CreateInstance<UserScriptableObject>();
                Put("createInstanceSO.awake", ciSo.AwakeCalled.ToString());
                Put("createInstanceSO.onEnable", ciSo.OnEnableCalled.ToString());
                Put("createInstanceSO.seenFieldInAwake", ciSo.SeenFieldInAwake.ToString());
                Put("createInstanceSO.seenCtorValueInAwake", ciSo.SeenCtorValueInAwake.ToString());
                return ciSo;
            });

#if UNITY_EDITOR
            // Control: ObjectFactory.CreateInstance for plain Object and user Object subclass.
            ProbeOne("factoryPlainObject", () => UnityEditor.ObjectFactory.CreateInstance(typeof(Object)));
            ProbeOne("factoryUserDirectObject", () => UnityEditor.ObjectFactory.CreateInstance(typeof(UserDirectObject)));
#endif

            // Worker-thread checks.
            string RunOnWorker(Action action)
            {
                string res = "ok";
                var t = new Thread(() =>
                {
                    try { action(); }
                    catch (Exception ex) { res = "ex:" + ex.GetType().FullName + ":" + ex.Message.Replace("\r", "").Replace("\n", "\\n"); }
                });
                t.Start();
                t.Join();
                return res;
            }
            Put("worker.newPlainObject", RunOnWorker(() => { _ = new Object(); }));
            Put("worker.newUserDirectObject", RunOnWorker(() => { _ = new UserDirectObject(); }));
            Put("worker.newUserSO", RunOnWorker(() => { _ = new UserScriptableObject(); }));
            Put("worker.newUserMonoBehaviour", RunOnWorker(() => { _ = new UserMonoBehaviour(); }));
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
        }

        rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), rows.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#endif
    }
}
