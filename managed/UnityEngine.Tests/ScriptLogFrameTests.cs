using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class ScriptLogFrameTests
    {
        const string Marker = "full log frame control";

        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        public void FullFallbackKeepsLeafAndOuterCallers(string release)
        {
            using var family = TestRelease.Pin(release);
            var priorPolicy = Application.GetStackTraceLogType(LogType.Log);
            var priorLogger = Debug.s_Logger;
            string trace = null;
            Application.LogCallback receive = (message, stack, _) =>
            {
                if (message.EndsWith(Marker, StringComparison.Ordinal)) trace = stack;
            };
            Application.logMessageReceivedThreaded += receive;
            try
            {
                Debug.s_Logger = new Logger(new DebugLogHandler());
                Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.Full);

                WriteOuter(HandlerLeaf);
                Assert.Contains(nameof(HandlerLeaf), trace);
                Assert.Contains(nameof(WriteCaller), trace);
                Assert.Contains(nameof(WriteOuter), trace);

                trace = null;
                WriteOuter(TaggedLeaf);
                Assert.Contains(nameof(TaggedLeaf), trace);
                Assert.Contains(nameof(WriteCaller), trace);
                Assert.Contains(nameof(WriteOuter), trace);
            }
            finally
            {
                Application.logMessageReceivedThreaded -= receive;
                Application.SetStackTraceLogType(LogType.Log, priorPolicy);
                Debug.s_Logger = priorLogger;
            }
        }

        static readonly Lazy<Assembly> s_ScriptProbeAssembly = new Lazy<Assembly>(CompileScriptProbeAssembly);

        static Assembly CompileScriptProbeAssembly()
        {
            const string Source = @"
using System;
using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using UnityEngine;
using Object = UnityEngine.Object;

public static class ScriptLogFrameProbe
{
    const string Marker = ""full log frame control"";

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunDirect() => WriteOuter(HandlerLeaf);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunReflected()
    {
        var leaf = typeof(ScriptLogFrameProbe).GetMethod(nameof(HandlerLeaf), BindingFlags.Static | BindingFlags.NonPublic);
        WriteOuter(() => leaf.Invoke(null, null));
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunViaEngineSendMessage()
    {
        var go = new GameObject(""SendMessageLogProbe"");
        try
        {
            go.AddComponent<LoggingMessageReceiver>();
            go.SendMessage(nameof(LoggingMessageReceiver.OnProbeMessage));
        }
        finally
        {
            Object.DestroyImmediate(go);
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunViaEngineCreateInstance()
    {
        var so = ScriptableObject.CreateInstance<LoggingScriptableObject>();
        try
        {
            _ = so.name;
        }
        finally
        {
            Object.DestroyImmediate(so);
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunViaCustomMethodInfo()
    {
        MethodInfo custom = new CustomMethodInfo();
        custom.Invoke(null, BindingFlags.Default, null, null, null);
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void RunViaConstructorInvoke()
    {
        var ctor = typeof(LoggingCtorTarget).GetConstructor(Type.EmptyTypes);
        _ = ctor.Invoke(Array.Empty<object>());
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void WriteOuter(Action leaf) => WriteCaller(leaf);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void WriteCaller(Action leaf) => leaf();

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void HandlerLeaf() => Debug.unityLogger.logHandler.LogFormat(LogType.Log, null, Marker);

    sealed class LoggingMessageReceiver : MonoBehaviour
    {
        [MethodImpl(MethodImplOptions.NoInlining)]
        public void OnProbeMessage() => HandlerLeaf();
    }

    sealed class LoggingScriptableObject : ScriptableObject
    {
        [MethodImpl(MethodImplOptions.NoInlining)]
        public void OnEnable() => HandlerLeaf();
    }

    sealed class LoggingCtorTarget
    {
        [MethodImpl(MethodImplOptions.NoInlining)]
        public LoggingCtorTarget() => HandlerLeaf();
    }

    sealed class CustomMethodInfo : MethodInfo
    {
        [MethodImpl(MethodImplOptions.NoInlining)]
        public override object Invoke(object obj, BindingFlags invokeAttr, Binder binder, object[] parameters, CultureInfo culture)
        {
            HandlerLeaf();
            return null;
        }
        public override ICustomAttributeProvider ReturnTypeCustomAttributes => null;
        public override MethodAttributes Attributes => MethodAttributes.Public;
        public override RuntimeMethodHandle MethodHandle => default;
        public override Type DeclaringType => typeof(CustomMethodInfo);
        public override string Name => nameof(Invoke);
        public override Type ReflectedType => typeof(CustomMethodInfo);
        public override MethodInfo GetBaseDefinition() => this;
        public override object[] GetCustomAttributes(bool inherit) => Array.Empty<object>();
        public override object[] GetCustomAttributes(Type attributeType, bool inherit) => Array.Empty<object>();
        public override MethodImplAttributes GetMethodImplementationFlags() => MethodImplAttributes.IL;
        public override ParameterInfo[] GetParameters() => Array.Empty<ParameterInfo>();
        public override bool IsDefined(Type attributeType, bool inherit) => false;
    }
}
";
            var (image, pdb) = WideFloatsTests.Emit(WideFloatsTests.Compilation(Source, OptimizationLevel.Release, "ScriptLogFrameProbe", engine: true));
            return new AssemblyLoadContext("script log frames " + Guid.NewGuid())
                .LoadFromStream(new MemoryStream(image), new MemoryStream(pdb));
        }

        [Fact]
        public void ScriptOnlyKeepsManagedReflectionInvokeBetweenScriptCallersOnly()
        {
            // Compile a dedicated in-memory script probe assembly so its frames have empty Location
            // (treated as script frames, unlike UnityEngine.Tests on disk which shares
            // s_EngineDirectory) without loading a duplicate copy of UnityEngine.Tests into the
            // AppDomain (which would duplicate [UxmlElement] types for UxmlTypeIndex).
            var loaded = s_ScriptProbeAssembly.Value;
            var loadedType = loaded.GetType("ScriptLogFrameProbe");
            Assert.NotNull(loadedType);
            var runDirect = loadedType.GetMethod("RunDirect", BindingFlags.Static | BindingFlags.NonPublic);
            var runReflected = loadedType.GetMethod("RunReflected", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(runDirect);
            Assert.NotNull(runReflected);

            using var family = TestRelease.Pin(TestRelease.Measured);
            var priorPolicy = Application.GetStackTraceLogType(LogType.Log);
            var priorLogger = Debug.s_Logger;
            string trace = null;
            Application.LogCallback receive = (message, stack, _) =>
            {
                if (message.EndsWith(Marker, StringComparison.Ordinal)) trace = stack;
            };
            Application.logMessageReceivedThreaded += receive;
            try
            {
                Debug.s_Logger = new Logger(new DebugLogHandler());
                Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.ScriptOnly);

                // Direct script call (invoked via reflection from outside script frames): the outer
                // host/test reflection frame must NOT appear above RunDirect.
                runDirect.Invoke(null, null);
                Assert.NotNull(trace);
                Assert.Contains(nameof(HandlerLeaf), trace);
                Assert.Contains("RunDirect", trace);
                Assert.DoesNotContain("MethodBase:Invoke", trace);
                Assert.DoesNotContain("RuntimeMethodInfo:Invoke", trace);
                Assert.DoesNotContain("MethodBaseInvoker", trace);

                // Script -> MethodInfo.Invoke -> script: matches Unity 6000.0.71f1 log-controls
                // (keeps target, MethodBase:Invoke, and outer script caller; omits RuntimeMethodInfo
                // and internal CoreCLR MethodBaseInvoker / InvokeStub frames).
                trace = null;
                runReflected.Invoke(null, null);
                Assert.NotNull(trace);
                int leafIdx = trace.IndexOf(nameof(HandlerLeaf), StringComparison.Ordinal);
                int invokeIdx = trace.IndexOf("System.Reflection.MethodBase:Invoke (object,object[])", StringComparison.Ordinal);
                int outerIdx = trace.IndexOf("RunReflected", StringComparison.Ordinal);
                Assert.True(leafIdx >= 0, trace);
                Assert.True(invokeIdx > leafIdx, trace);
                Assert.True(outerIdx > invokeIdx, trace);
                Assert.DoesNotContain("RuntimeMethodInfo:Invoke", trace);
                Assert.DoesNotContain("MethodBaseInvoker", trace);
                Assert.DoesNotContain("InvokeStub_", trace);

                // Engine-internal reflection (GameObject.SendMessage / ScriptableObject.CreateInstance)
                // between two script frames must NOT leak System.Reflection.MethodBase:Invoke.
                var runSendMessage = loadedType.GetMethod("RunViaEngineSendMessage", BindingFlags.Static | BindingFlags.NonPublic);
                var runCreateInstance = loadedType.GetMethod("RunViaEngineCreateInstance", BindingFlags.Static | BindingFlags.NonPublic);
                var runCustomMethodInfo = loadedType.GetMethod("RunViaCustomMethodInfo", BindingFlags.Static | BindingFlags.NonPublic);
                var runConstructorInvoke = loadedType.GetMethod("RunViaConstructorInvoke", BindingFlags.Static | BindingFlags.NonPublic);
                Assert.NotNull(runSendMessage);
                Assert.NotNull(runCreateInstance);
                Assert.NotNull(runCustomMethodInfo);
                Assert.NotNull(runConstructorInvoke);

                trace = null;
                runSendMessage.Invoke(null, null);
                Assert.NotNull(trace);
                Assert.Contains("OnProbeMessage", trace);
                Assert.Contains("RunViaEngineSendMessage", trace);
                Assert.DoesNotContain("MethodBase:Invoke", trace);

                trace = null;
                runCreateInstance.Invoke(null, null);
                Assert.NotNull(trace);
                Assert.Contains("OnEnable", trace);
                Assert.Contains("RunViaEngineCreateInstance", trace);
                Assert.DoesNotContain("MethodBase:Invoke", trace);

                // A script subclass of MethodInfo keeps its own frame and source instead of being
                // rewritten to System.Reflection.MethodBase:Invoke.
                trace = null;
                runCustomMethodInfo.Invoke(null, null);
                Assert.NotNull(trace);
                Assert.Contains("CustomMethodInfo:Invoke", trace);
                Assert.Contains("RunViaCustomMethodInfo", trace);
                Assert.DoesNotContain("System.Reflection.MethodBase:Invoke", trace);

                // ConstructorInfo.Invoke(object[]) must not be rewritten to MethodBase:Invoke (object,object[]).
                trace = null;
                runConstructorInvoke.Invoke(null, null);
                Assert.NotNull(trace);
                Assert.Contains("LoggingCtorTarget:.ctor", trace);
                Assert.Contains("RunViaConstructorInvoke", trace);
                Assert.DoesNotContain("MethodBase:Invoke (object,object[])", trace);
            }
            finally
            {
                Application.logMessageReceivedThreaded -= receive;
                Application.SetStackTraceLogType(LogType.Log, priorPolicy);
                Debug.s_Logger = priorLogger;
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void WriteOuter(Action leaf) => WriteCaller(leaf);

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void WriteCaller(Action leaf) => leaf();

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void HandlerLeaf() => Debug.unityLogger.logHandler.LogFormat(LogType.Log, null, Marker);

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void TaggedLeaf() => Debug.unityLogger.Log(LogType.Log, "tag", Marker);
    }
}
