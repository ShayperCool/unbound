using System;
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
