using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class ClothInterCollisionTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(logType + ":" + string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Lines.Add("Exception:" + exception.Message);
        }

        static YNode MakeDynamicsManagerBody(float distance, float stiffness, bool toggle, Vector3 clothGravity) =>
            YNode.MakeMap(
                ("m_ClothInterCollisionDistance", YNode.MakeScalar(distance.ToString("R", System.Globalization.CultureInfo.InvariantCulture))),
                ("m_ClothInterCollisionStiffness", YNode.MakeScalar(stiffness.ToString("R", System.Globalization.CultureInfo.InvariantCulture))),
                ("m_ClothInterCollisionSettingsToggle", YNode.MakeScalar(toggle ? "1" : "0")),
                ("m_ClothGravity", YNode.MakeMap(
                    ("x", YNode.MakeScalar(clothGravity.x.ToString("R", System.Globalization.CultureInfo.InvariantCulture))),
                    ("y", YNode.MakeScalar(clothGravity.y.ToString("R", System.Globalization.CultureInfo.InvariantCulture))),
                    ("z", YNode.MakeScalar(clothGravity.z.ToString("R", System.Globalization.CultureInfo.InvariantCulture))))));

        [Fact]
        public void DynamicsManagerClothSettingsLoadOnMeasuredReleaseOnlyAndWarnWhenUnmeasured()
        {
            float origDist = Physics.interCollisionDistance;
            float origStiff = Physics.interCollisionStiffness;
            bool origToggle = Physics.interCollisionSettingsToggle;
            Vector3 origGravity = Physics.clothGravity;
            Vector3 origPhysGrav = Physics.gravity;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
            Stubs.Forget("UnityEngine.Physics.clothGravity");
            try
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);
                Physics.interCollisionDistance = 0.1f;
                Physics.interCollisionStiffness = 0.2f;
                Physics.interCollisionSettingsToggle = false;
                Physics.clothGravity = new Vector3(0f, -9.81f, 0f);

                var body = MakeDynamicsManagerBody(0.35f, 0.75f, true, new Vector3(1.5f, -4.25f, 0.5f));

                // Unmeasured release family leaves prior defaults untouched and emits loud Stubs.Ignored notices.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Physics.ReadSettings(body);
                    Assert.Equal(0.1f, Physics.interCollisionDistance);
                    Assert.Equal(0.2f, Physics.interCollisionStiffness);
                    Assert.False(Physics.interCollisionSettingsToggle);
                    Assert.Equal(new Vector3(0f, -9.81f, 0f), Physics.clothGravity);
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.Physics.interCollisionSettingsToggle"));
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.Physics.clothGravity"));
                }

                // Measured release family loads DynamicsManager cloth settings silently.
                capture.Lines.Clear();
                Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
                Stubs.Forget("UnityEngine.Physics.clothGravity");
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Physics.ReadSettings(body);
                    Assert.Equal(0.35f, Physics.interCollisionDistance);
                    Assert.Equal(0.75f, Physics.interCollisionStiffness);
                    Assert.True(Physics.interCollisionSettingsToggle);
                    Assert.Equal(new Vector3(1.5f, -4.25f, 0.5f), Physics.clothGravity);
                    Assert.Empty(capture.Lines);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
                Stubs.Forget("UnityEngine.Physics.clothGravity");
                Physics.gravity = origPhysGrav;
                Physics.interCollisionDistance = origDist;
                Physics.interCollisionStiffness = origStiff;
                Physics.interCollisionSettingsToggle = origToggle;
                Physics.clothGravity = origGravity;
            }
        }

        [Fact]
        public void EffectiveGravityAndInterCollisionParamsClampAndWarnWhenUnmeasured()
        {
            float origDist = Physics.interCollisionDistance;
            float origStiff = Physics.interCollisionStiffness;
            bool origToggle = Physics.interCollisionSettingsToggle;
            Vector3 origClothGrav = Physics.clothGravity;
            Vector3 origPhysGrav = Physics.gravity;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
            Stubs.Forget("UnityEngine.Physics.clothGravity");
            try
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);
                Physics.clothGravity = new Vector3(4f, -5f, 2f);

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Assert.Equal(Vector3.zero, Cloth.EffectiveGravity(false));
                    Assert.Equal(new Vector3(4f, -5f, 2f), Cloth.EffectiveGravity(true));
                    Assert.Empty(capture.Lines);

                    // Valid parameters pass through.
                    Physics.interCollisionSettingsToggle = true;
                    Physics.interCollisionDistance = 0.25f;
                    Physics.interCollisionStiffness = 0.6f;
                    ClothWorld.ResolveInterCollisionParams(out float d, out float s, out int it);
                    Assert.Equal(0.25f, d);
                    Assert.Equal(0.6f, s);
                    Assert.Equal(1, it);

                    // Negative, >1, NaN, and +Infinity inputs clamp cleanly.
                    Physics.interCollisionDistance = float.NaN;
                    Physics.interCollisionStiffness = float.NaN;
                    ClothWorld.ResolveInterCollisionParams(out d, out s, out it);
                    Assert.Equal(0f, d);
                    Assert.Equal(0f, s);
                    Assert.Equal(1, it);

                    Physics.interCollisionDistance = float.PositiveInfinity;
                    Physics.interCollisionStiffness = 1.75f;
                    ClothWorld.ResolveInterCollisionParams(out d, out s, out it);
                    Assert.Equal(0f, d);
                    Assert.Equal(1f, s);

                    Physics.interCollisionDistance = -2f;
                    Physics.interCollisionStiffness = -0.5f;
                    Physics.interCollisionSettingsToggle = false;
                    ClothWorld.ResolveInterCollisionParams(out d, out s, out it);
                    Assert.Equal(0f, d);
                    Assert.Equal(0f, s);
                    Assert.Equal(0, it);
                }

                // Unmeasured release falls back to Physics.gravity and disables inter-collision with loud Stubs.Ignored logs.
                capture.Lines.Clear();
                Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
                Stubs.Forget("UnityEngine.Physics.clothGravity");
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.Equal(new Vector3(0f, -9.81f, 0f), Cloth.EffectiveGravity(true));
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.Physics.clothGravity"));

                    Physics.interCollisionSettingsToggle = true;
                    Physics.interCollisionDistance = 0.2f;
                    Physics.interCollisionStiffness = 1f;
                    ClothWorld.ResolveInterCollisionParams(out float d, out float s, out int it);
                    Assert.Equal(0f, d);
                    Assert.Equal(0f, s);
                    Assert.Equal(0, it);
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.Physics.interCollisionSettingsToggle"));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("UnityEngine.Physics.interCollisionSettingsToggle");
                Stubs.Forget("UnityEngine.Physics.clothGravity");
                Physics.gravity = origPhysGrav;
                Physics.clothGravity = origClothGrav;
                Physics.interCollisionDistance = origDist;
                Physics.interCollisionStiffness = origStiff;
                Physics.interCollisionSettingsToggle = origToggle;
            }
        }
    }
}
