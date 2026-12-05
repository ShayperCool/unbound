using System;
using System.Collections.Generic;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>A class deriving directly from Object outside the engine (Unity 6000.0.71f1,
    /// tests/projects/objectnew: uncreated wrapper when constructed with <c>new</c>).</summary>
    public class PlainObjectSubclass : Object
    {
    }

    public class DirectNewScriptableObject : ScriptableObject
    {
        public int FieldInit = 42;
        public int CtorValue;
        public int SeenFieldInAwake;
        public int SeenCtorValueInAwake;
        public bool AwakeCalled;
        public bool OnEnableCalled;
        public DirectNewScriptableObject() { CtorValue = 99; }
        void Awake() { AwakeCalled = true; SeenFieldInAwake = FieldInit; SeenCtorValueInAwake = CtorValue; }
        void OnEnable() => OnEnableCalled = true;
    }

    /// <summary>Objects and ScriptableObjects made with <c>new</c> (Unity 6000.0.71f1,
    /// tests/projects/defaultstate and tests/projects/objectnew).</summary>
    [Collection("Serial")]
    public class PlainObjectWrapperTests : IDisposable
    {
        readonly IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);

        public void Dispose() => m_Release.Dispose();

        sealed class NestedScriptable : ScriptableObject { }

        sealed class ThrowingScriptable : ScriptableObject
        {
            public ThrowingScriptable() => throw new InvalidOperationException("boom from ctor");
        }

        sealed class ReentrantScriptable : ScriptableObject
        {
            public readonly ScriptableObject InnerInField = new ScriptableObject();
            public readonly ScriptableObject InnerInCtor;
            public ReentrantScriptable() { InnerInCtor = new ScriptableObject(); }
        }

        sealed class CaptureLogs : ILogHandler
        {
            internal readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Entries.Add((type, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void PlainAndUserDerivedObjectsMadeWithNewAreUncreated()
        {
            var o = new Object();
            Assert.Throws<NullReferenceException>(() => o.name);
            Assert.Throws<NullReferenceException>(() => o.hideFlags);
            Assert.Throws<NullReferenceException>(() => o.name = "x");
            Assert.True(o == null);
            Assert.Equal(0, o.GetInstanceID());
            Assert.Equal("null", o.ToString());

            // Non-engine classes deriving directly from UnityEngine.Object are also uncreated wrappers
            // when made with `new` (tests/projects/objectnew).
            var subclass = new PlainObjectSubclass();
            Assert.Throws<NullReferenceException>(() => subclass.name);
            Assert.Throws<NullReferenceException>(() => subclass.hideFlags);
            Assert.True(subclass == null);
            Assert.True(o == subclass);
            Assert.Equal(0, subclass.GetInstanceID());
            Assert.Equal("null", subclass.ToString());
            Object.DestroyImmediate(subclass);

            // Unmeasured release families retain the legacy live wrapper behavior.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var unmeasured = new PlainObjectSubclass();
                Assert.False(unmeasured == null);
                Assert.Equal("", unmeasured.name);
                Object.DestroyImmediate(unmeasured);
            }
        }

        [Fact]
        public void TheEnginesOwnPlainObjectsAreLiveAndObjectFactoryRejectsDirectObjectTypes()
        {
            // PrefabUtility.GetPrefabInstanceHandle's object (tests/projects/editorcallbacks: a live
            // handle) is made by the engine with backing.
            foreach (bool inAsset in new[] { false, true })
            {
                var handle = new Unbound.Runtime.PrefabInstanceData { InAsset = inAsset }.Handle;
                Assert.False(handle == null);
                Assert.NotEqual(0, handle.GetInstanceID());
                Assert.Equal(inAsset, handle.GetInstanceID() > 0);
                Assert.Equal("", handle.name);
                Object.DestroyImmediate(handle, true);
            }
            // ObjectFactory.CreateInstance refuses UnityEngine.Object and direct subclasses
            // (tests/projects/objectnew factoryPlainObject / factoryUserDirectObject).
            foreach (var type in new[] { typeof(Object), typeof(PlainObjectSubclass) })
            {
                var ex = Assert.Throws<ArgumentException>(() => UnityEditor.ObjectFactory.CreateInstance(type));
                Assert.Equal("Creating instances of types that inherit from UnityEngine.Object is not supported.", ex.Message);
            }
        }

        [Fact]
        public void DirectNewScriptableObjectWarnsRunsLifecycleInsideBaseCtorAndChecksMainThread()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var logs = new CaptureLogs();
            Debug.unityLogger.logHandler = logs;
            try
            {
                var direct = new DirectNewScriptableObject();
                try
                {
                    Assert.False(direct == null);
                    Assert.NotEqual(0, direct.GetInstanceID());
                    Assert.True(direct.AwakeCalled);
                    Assert.True(direct.OnEnableCalled);
                    Assert.Equal(42, direct.SeenFieldInAwake);
                    Assert.Equal(0, direct.SeenCtorValueInAwake);
                    Assert.Equal(99, direct.CtorValue);
                    var warn = Assert.Single(logs.Entries);
                    Assert.Equal(LogType.Warning, warn.Type);
                    Assert.Equal(
                        "UnityEngine.Tests.DirectNewScriptableObject must be instantiated using the ScriptableObject.CreateInstance method instead of new DirectNewScriptableObject.",
                        warn.Message);
                }
                finally { Object.DestroyImmediate(direct); }

                // Nested types report bare Type.Name in warning and ToString() (tests/projects/objectnew).
                logs.Entries.Clear();
                var nested = new NestedScriptable();
                try
                {
                    nested.name = "N";
                    Assert.Equal("N (NestedScriptable)", nested.ToString());
                    var warn = Assert.Single(logs.Entries);
                    Assert.Equal(LogType.Warning, warn.Type);
                    Assert.Equal(
                        "NestedScriptable must be instantiated using the ScriptableObject.CreateInstance method instead of new NestedScriptable.",
                        warn.Message);
                }
                finally { Object.DestroyImmediate(nested); }

                // CreateInstance emits no warning and runs Awake after the derived constructor body.
                logs.Entries.Clear();
                var created = ScriptableObject.CreateInstance<DirectNewScriptableObject>();
                try
                {
                    Assert.Empty(logs.Entries);
                    Assert.True(created.AwakeCalled);
                    Assert.True(created.OnEnableCalled);
                    Assert.Equal(42, created.SeenFieldInAwake);
                    Assert.Equal(99, created.SeenCtorValueInAwake);
                }
                finally { Object.DestroyImmediate(created); }

                // GUISkin controls: CreateInstance<GUISkin>() emits zero logs; new GUISkin() warns
                // and logs "custom styles is null"; setting customStyles = null logs "custom styles is null".
                logs.Entries.Clear();
                var createdSkin = ScriptableObject.CreateInstance<GUISkin>();
                try
                {
                    Assert.Empty(logs.Entries);
                    createdSkin.customStyles = null;
                    var nullLog = Assert.Single(logs.Entries);
                    Assert.Equal(LogType.Log, nullLog.Type);
                    Assert.Equal("custom styles is null", nullLog.Message);
                }
                finally { Object.DestroyImmediate(createdSkin); }

                logs.Entries.Clear();
                var directSkin = new GUISkin();
                try
                {
                    Assert.Equal(2, logs.Entries.Count);
                    Assert.Equal(LogType.Warning, logs.Entries[0].Type);
                    Assert.Contains("UnityEngine.GUISkin must be instantiated using the ScriptableObject.CreateInstance method", logs.Entries[0].Message);
                    Assert.Equal(LogType.Log, logs.Entries[1].Type);
                    Assert.Equal("custom styles is null", logs.Entries[1].Message);
                }
                finally { Object.DestroyImmediate(directSkin); }

                // Re-entrant `new ScriptableObject()` inside field initializer and ctor body during
                // CreateInstance: inner direct `new` throws MainThreadCheck during construction (matching
                // CreateInstance's construction scope) or warns without stealing the outer instance's backing.
                logs.Entries.Clear();
                var reentrant = new ReentrantScriptable();
                try
                {
                    Assert.Equal(3, logs.Entries.Count);
                    Assert.All(logs.Entries, e => Assert.Equal(LogType.Warning, e.Type));
                    Assert.Contains("UnityEngine.ScriptableObject must be instantiated", logs.Entries[0].Message);
                    Assert.Contains("ReentrantScriptable must be instantiated", logs.Entries[1].Message);
                    Assert.Contains("UnityEngine.ScriptableObject must be instantiated", logs.Entries[2].Message);
                }
                finally
                {
                    Object.DestroyImmediate(reentrant.InnerInField);
                    Object.DestroyImmediate(reentrant.InnerInCtor);
                    Object.DestroyImmediate(reentrant);
                }

                // Constructor exception propagates through ObjectConstruction.CreateScriptable.
                var ctorEx = Assert.Throws<InvalidOperationException>(() => ScriptableObject.CreateInstance<ThrowingScriptable>());
                Assert.Equal("boom from ctor", ctorEx.Message);

                // Calling `new ScriptableObject()` inside a ScriptableObject's field initializer during
                // CreateInstance does not steal the outer instance's backing and hits MainThreadCheck.
                var reentrantEx = Assert.Throws<UnityException>(() => ScriptableObject.CreateInstance<ReentrantScriptable>());
                Assert.Contains("ScriptableObject.ctor is not allowed to be called from a ScriptableObject constructor", reentrantEx.Message);

                // Main-thread check on direct `new ScriptableObject()`.
                var mainThreadField = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
                int prevMainThread = (int)mainThreadField.GetValue(null);
                mainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
                try
                {
                    Exception workerEx = null;
                    var worker = new Thread(() =>
                    {
                        try { _ = new DirectNewScriptableObject(); }
                        catch (Exception ex) { workerEx = ex; }
                    });
                    worker.Start();
                    worker.Join();
                    Assert.IsType<UnityException>(workerEx);
                    Assert.Contains("ScriptableObject.ctor can only be called from the main thread.", workerEx.Message);
                }
                finally
                {
                    mainThreadField.SetValue(null, prevMainThread);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void EngineObjectsAreStillCreated()
        {
            var material = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "made" };
            var asset = ScriptableObject.CreateInstance<ScriptableObject>();
            try
            {
                Assert.Equal("made", material.name);
                Assert.Equal(HideFlags.None, asset.hideFlags);
                Assert.False(material == null);
                Assert.NotEqual(0, asset.GetInstanceID());
            }
            finally
            {
                Object.DestroyImmediate(material);
                Object.DestroyImmediate(asset);
            }
        }
    }
}
