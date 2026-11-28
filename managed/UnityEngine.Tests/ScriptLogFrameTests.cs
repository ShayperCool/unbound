using System;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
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

        [Fact]
        public void ScriptOnlyKeepsManagedReflectionInvokeBetweenScriptCallersOnly()
        {
            // Load a byte-backed copy first (its module initializer runs on load) so its frames have
            // empty Location and are treated as script frames (unlike UnityEngine.Tests on disk,
            // which shares s_EngineDirectory).
            var loaded = Assembly.Load(File.ReadAllBytes(typeof(ScriptLogFrameTests).Assembly.Location));
            RuntimeHelpers.RunModuleConstructor(loaded.ManifestModule.ModuleHandle);
            var loadedType = loaded.GetType(typeof(ScriptLogFrameTests).FullName);
            Assert.NotNull(loadedType);
            var runDirect = loadedType.GetMethod(nameof(RunDirect), BindingFlags.Static | BindingFlags.NonPublic);
            var runReflected = loadedType.GetMethod(nameof(RunReflected), BindingFlags.Static | BindingFlags.NonPublic);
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
                Assert.Contains(nameof(RunDirect), trace);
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
                int outerIdx = trace.IndexOf(nameof(RunReflected), StringComparison.Ordinal);
                Assert.True(leafIdx >= 0, trace);
                Assert.True(invokeIdx > leafIdx, trace);
                Assert.True(outerIdx > invokeIdx, trace);
                Assert.DoesNotContain("RuntimeMethodInfo:Invoke", trace);
                Assert.DoesNotContain("MethodBaseInvoker", trace);
                Assert.DoesNotContain("InvokeStub_", trace);
            }
            finally
            {
                Application.logMessageReceivedThreaded -= receive;
                Application.SetStackTraceLogType(LogType.Log, priorPolicy);
                Debug.s_Logger = priorLogger;
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RunDirect() => WriteOuter(HandlerLeaf);

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RunReflected()
        {
            var leaf = typeof(ScriptLogFrameTests).GetMethod(nameof(HandlerLeaf), BindingFlags.Static | BindingFlags.NonPublic);
            WriteOuter(() => leaf.Invoke(null, null));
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
