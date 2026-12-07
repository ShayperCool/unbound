using System;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class SessionStateReloadTests
    {
        [Fact]
        public void ExportAndRestorePreservesAllTypesSpecialFloatsNullKeysAndBoolIntSharingOn6000()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                try
                {
                    SessionState.ClearAll();
                    Assert.Null(SessionState.ExportSnapshot());

                    SessionState.SetBool("guard", true);
                    SessionState.SetBool("bFalse", false);
                    SessionState.SetInt("iMin", int.MinValue);
                    SessionState.SetInt("iMax", int.MaxValue);
                    SessionState.SetInt("boolIntVal", 42);
                    SessionState.SetInt("boolIntZero", 0);
                    SessionState.SetInt("boolIntErased", 7);
                    SessionState.EraseBool("boolIntErased");

                    SessionState.SetFloat("fNegZero", -0.0f);
                    SessionState.SetFloat("fNan", float.NaN);
                    SessionState.SetFloat("fPosInf", float.PositiveInfinity);
                    SessionState.SetFloat("fNegInf", float.NegativeInfinity);
                    SessionState.SetFloat("fSub", float.Epsilon);

                    SessionState.SetString("sAscii", "hello\n\t\"world\"\\");
                    SessionState.SetString("sEmpty", "");
                    SessionState.SetString("sNull", null);
                    SessionState.SetString("sUnicode", "\u03B1\u03B2\u03B3 \u65E5\u672C\u8A9E \U0001F680");

                    SessionState.SetVector3("vSpecial", new Vector3(-0.0f, float.NaN, float.NegativeInfinity));

                    var src = new[] { int.MinValue, 0, int.MaxValue };
                    SessionState.SetIntArray("aVals", src);
                    src[0] = 999;
                    SessionState.SetIntArray("aEmpty", Array.Empty<int>());
                    SessionState.SetIntArray("aNull", null);

                    // Null keys alias "" on Unity 6000.0.
                    SessionState.SetInt(null, 555);
                    SessionState.SetString(null, "null-key");

                    // Cross-type independence for non-Bool/Int stores.
                    SessionState.SetInt("cross", 99);
                    SessionState.SetFloat("cross", 3.5f);
                    SessionState.SetString("cross", "cross-str");
                    SessionState.SetVector3("cross", new Vector3(1f, 2f, 3f));
                    SessionState.SetIntArray("cross", new[] { 5, 6 });

                    string snapshot = SessionState.ExportSnapshot();
                    Assert.False(string.IsNullOrEmpty(snapshot));

                    // Simulate process restart + dirty pre-existing state replaced by RestoreSnapshot.
                    SessionState.ClearAll();
                    SessionState.SetString("stale", "must-be-cleared");
                    SessionState.RestoreSnapshot(snapshot);

                    Assert.Equal("<gone>", SessionState.GetString("stale", "<gone>"));
                    Assert.True(SessionState.GetBool("guard", false));
                    Assert.Equal(1, SessionState.GetInt("guard", -1));
                    Assert.False(SessionState.GetBool("bFalse", true));
                    Assert.Equal(0, SessionState.GetInt("bFalse", -1));
                    Assert.Equal(int.MinValue, SessionState.GetInt("iMin", 0));
                    Assert.Equal(int.MaxValue, SessionState.GetInt("iMax", 0));
                    Assert.True(SessionState.GetBool("boolIntVal", false));
                    Assert.Equal(42, SessionState.GetInt("boolIntVal", -1));
                    Assert.False(SessionState.GetBool("boolIntZero", true));
                    Assert.Equal(0, SessionState.GetInt("boolIntZero", -1));
                    Assert.True(SessionState.GetBool("boolIntErased", true));
                    Assert.Equal(-9, SessionState.GetInt("boolIntErased", -9));

                    Assert.Equal(unchecked((int)0x80000000), BitConverter.SingleToInt32Bits(SessionState.GetFloat("fNegZero", 1f)));
                    Assert.True(float.IsNaN(SessionState.GetFloat("fNan", 1f)));
                    Assert.True(float.IsPositiveInfinity(SessionState.GetFloat("fPosInf", 1f)));
                    Assert.True(float.IsNegativeInfinity(SessionState.GetFloat("fNegInf", 1f)));
                    Assert.Equal(1, BitConverter.SingleToInt32Bits(SessionState.GetFloat("fSub", 1f)));

                    Assert.Equal("hello\n\t\"world\"\\", SessionState.GetString("sAscii", ""));
                    Assert.Equal("", SessionState.GetString("sEmpty", "<def>"));
                    Assert.Equal("", SessionState.GetString("sNull", "<def>"));
                    Assert.Equal("\u03B1\u03B2\u03B3 \u65E5\u672C\u8A9E \U0001F680", SessionState.GetString("sUnicode", ""));

                    var v = SessionState.GetVector3("vSpecial", Vector3.one);
                    Assert.Equal(unchecked((int)0x80000000), BitConverter.SingleToInt32Bits(v.x));
                    Assert.True(float.IsNaN(v.y));
                    Assert.True(float.IsNegativeInfinity(v.z));

                    var a = SessionState.GetIntArray("aVals", null);
                    Assert.Equal(new[] { int.MinValue, 0, int.MaxValue }, a);
                    a[0] = 123;
                    Assert.Equal(new[] { int.MinValue, 0, int.MaxValue }, SessionState.GetIntArray("aVals", null));
                    Assert.Empty(SessionState.GetIntArray("aEmpty", new[] { 9 }));
                    Assert.Empty(SessionState.GetIntArray("aNull", new[] { 9 }));

                    Assert.Equal(555, SessionState.GetInt(null, -1));
                    Assert.Equal(555, SessionState.GetInt("", -1));
                    Assert.Equal("null-key", SessionState.GetString(null, ""));
                    Assert.Equal("null-key", SessionState.GetString("", ""));

                    Assert.Equal(99, SessionState.GetInt("cross", -1));
                    Assert.Equal(3.5f, SessionState.GetFloat("cross", -1f));
                    Assert.Equal("cross-str", SessionState.GetString("cross", ""));
                    Assert.Equal(new Vector3(1f, 2f, 3f), SessionState.GetVector3("cross", Vector3.zero));
                    Assert.Equal(new[] { 5, 6 }, SessionState.GetIntArray("cross", null));
                }
                finally
                {
                    SessionState.ClearAll();
                }
            }
        }

        [Fact]
        public void ExportAndRestorePreservesUnmeasuredLegacyStoreAndHandlesInvalidSnapshots()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                try
                {
                    SessionState.ClearAll();
                    Assert.Null(SessionState.ExportSnapshot());

                    SessionState.SetBool("b", true);
                    SessionState.SetInt("i", -42);
                    SessionState.SetFloat("f", -0.0f);
                    SessionState.SetString("s", "legacy");
                    SessionState.SetString("sNull", null);
                    SessionState.SetVector3("v", new Vector3(1.5f, float.PositiveInfinity, -2.5f));
                    SessionState.SetIntArray("a", new[] { 7, 8 });
                    // Null keys are ignored in unmeasured fallback.
                    SessionState.SetInt(null, 999);

                    string snapshot = SessionState.ExportSnapshot();
                    Assert.False(string.IsNullOrEmpty(snapshot));

                    SessionState.ClearAll();
                    SessionState.RestoreSnapshot(snapshot);

                    Assert.True(SessionState.GetBool("b", false));
                    Assert.Equal(-42, SessionState.GetInt("i", 0));
                    Assert.Equal(unchecked((int)0x80000000), BitConverter.SingleToInt32Bits(SessionState.GetFloat("f", 1f)));
                    Assert.Equal("legacy", SessionState.GetString("s", ""));
                    Assert.Equal("def", SessionState.GetString("sNull", "def"));
                    var v = SessionState.GetVector3("v", Vector3.zero);
                    Assert.Equal(1.5f, v.x);
                    Assert.True(float.IsPositiveInfinity(v.y));
                    Assert.Equal(-2.5f, v.z);
                    Assert.Equal(new[] { 7, 8 }, SessionState.GetIntArray("a", null));
                    Assert.Equal(-1, SessionState.GetInt("", -1));

                    // Invalid or unknown-version snapshots clear state cleanly without throwing.
                    SessionState.RestoreSnapshot("{not valid json");
                    Assert.False(SessionState.GetBool("b", false));
                    SessionState.SetBool("b", true);
                    SessionState.RestoreSnapshot("{\"version\":99}");
                    Assert.False(SessionState.GetBool("b", false));
                }
                finally
                {
                    SessionState.ClearAll();
                }
            }
        }
    }
}
