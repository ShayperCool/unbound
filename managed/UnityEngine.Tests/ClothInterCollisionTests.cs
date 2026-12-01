using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class ClothInterCollisionTests
    {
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
        public void DynamicsManagerClothSettingsLoadOnMeasuredReleaseOnly()
        {
            float origDist = Physics.interCollisionDistance;
            float origStiff = Physics.interCollisionStiffness;
            bool origToggle = Physics.interCollisionSettingsToggle;
            Vector3 origGravity = Physics.clothGravity;
            try
            {
                Physics.interCollisionDistance = 0.1f;
                Physics.interCollisionStiffness = 0.2f;
                Physics.interCollisionSettingsToggle = false;
                Physics.clothGravity = new Vector3(0f, -9.81f, 0f);

                var body = MakeDynamicsManagerBody(0.35f, 0.75f, true, new Vector3(1.5f, -4.25f, 0.5f));

                // Unmeasured release family leaves prior defaults untouched.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Physics.ReadSettings(body);
                    Assert.Equal(0.1f, Physics.interCollisionDistance);
                    Assert.Equal(0.2f, Physics.interCollisionStiffness);
                    Assert.False(Physics.interCollisionSettingsToggle);
                    Assert.Equal(new Vector3(0f, -9.81f, 0f), Physics.clothGravity);
                }

                // Measured release family loads DynamicsManager cloth settings.
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Physics.ReadSettings(body);
                    Assert.Equal(0.35f, Physics.interCollisionDistance);
                    Assert.Equal(0.75f, Physics.interCollisionStiffness);
                    Assert.True(Physics.interCollisionSettingsToggle);
                    Assert.Equal(new Vector3(1.5f, -4.25f, 0.5f), Physics.clothGravity);
                }
            }
            finally
            {
                Physics.interCollisionDistance = origDist;
                Physics.interCollisionStiffness = origStiff;
                Physics.interCollisionSettingsToggle = origToggle;
                Physics.clothGravity = origGravity;
            }
        }
    }
}
