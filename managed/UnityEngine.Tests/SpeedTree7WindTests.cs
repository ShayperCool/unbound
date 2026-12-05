using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class SpeedTree7WindTests
    {
        static SpeedTreeWindConfig8 MakeConfig8()
        {
            var cfg = new SpeedTreeWindConfig8
            {
                DirectionResponse = 2.5f,
                StrengthResponse = 5f,
                GlobalHeight = 10f,
                GlobalHeightExponent = 1f,
                GlobalDistance = new float[10],
                GlobalDirectionAdherence = new float[10],
                FrondRippleDistance = new float[10],
                Options = new bool[32],
                Oscillation = new float[10][],
                BranchLevels = new[]
                {
                    new SpeedTreeWindConfig8.Branch
                    {
                        Distance = new float[10],
                        DirectionAdherence = new float[10],
                        Whip = new float[10],
                    },
                    new SpeedTreeWindConfig8.Branch
                    {
                        Distance = new float[10],
                        DirectionAdherence = new float[10],
                        Whip = new float[10],
                    },
                },
                LeafGroups = new[]
                {
                    new SpeedTreeWindConfig8.Leaf
                    {
                        RippleDistance = new float[10],
                        TumbleFlip = new float[10],
                        TumbleTwist = new float[10],
                        TumbleDirectionAdherence = new float[10],
                        TwitchThrow = new float[10],
                    },
                    new SpeedTreeWindConfig8.Leaf
                    {
                        RippleDistance = new float[10],
                        TumbleFlip = new float[10],
                        TumbleTwist = new float[10],
                        TumbleDirectionAdherence = new float[10],
                        TwitchThrow = new float[10],
                    },
                },
            };
            for (int i = 0; i < 10; i++)
            {
                cfg.GlobalDistance[i] = i * 0.1f;
                cfg.Oscillation[i] = new float[10];
                for (int j = 0; j < 10; j++) cfg.Oscillation[i][j] = 1f;
            }
            return cfg;
        }

        [Fact]
        public void BillboardWrappedYawWrapsPositiveAndNegativeAnglesIntoTwoPi()
        {
            float yaw45 = BillboardRenderer.WrappedYawRadians(Quaternion.Euler(0f, 45f, 0f));
            Assert.InRange(yaw45, MathF.PI * 0.25f - 1e-4f, MathF.PI * 0.25f + 1e-4f);

            float yawNeg30 = BillboardRenderer.WrappedYawRadians(Quaternion.Euler(0f, -30f, 0f));
            float expected330 = 330f * Mathf.Deg2Rad;
            Assert.InRange(yawNeg30, expected330 - 1e-4f, expected330 + 1e-4f);

            float yawZero = BillboardRenderer.WrappedYawRadians(Quaternion.identity);
            Assert.Equal(0f, yawZero);
        }

        [Fact]
        public void StandaloneBillboardRendererSkipsSpeedTreeWindOnMeasuredRelease()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var asset = new SpeedTreeWindAsset(MakeConfig8());
            var zoneGo = new GameObject("DirWind");
            var zone = zoneGo.AddComponent<WindZone>();
            zone.mode = WindZoneMode.Directional;
            zone.windMain = 1f;
            var bbGo = new GameObject("BbTree");
            var br = bbGo.AddComponent<BillboardRenderer>();
            var tree = bbGo.AddComponent<Tree>();
            tree.windAsset = asset;
            try
            {
                Time.s_Time = 0.5;
                SpeedTreeWindSystem.Update();
                using (DrawPropertyPool.Begin())
                {
                    var initial = new Dictionary<int, object>();
                    var drawn = SpeedTreeWindSystem.Apply(br, null, initial);
                    Assert.Same(initial, drawn);
                    Assert.Empty(drawn);
                }
            }
            finally
            {
                Object.DestroyImmediate(bbGo);
                Object.DestroyImmediate(zoneGo);
                Object.DestroyImmediate(asset);
            }
        }

        [Fact]
        public void ShouldDisableTerrainWindRespectsMaterialFlagsForSpeedTree8And9()
        {
            var shader8 = Shader.Create("Tests/ST8WindQuality", 2000);
            var shader9 = Shader.Create("Tests/ST9WindFlags", 2000);
            var asset8 = new SpeedTreeWindAsset(MakeConfig8());
            var asset9 = new SpeedTreeWindAsset(1, new SpeedTreeWindConfig9());
            var mat = new Material(shader8);
            var mat9 = new Material(shader9);
            try
            {
                // Missing _WindQuality disables SpeedTree 7/8 terrain wind.
                Assert.True(SpeedTreeWindSystem.ShouldDisableTerrainWind(null, asset8));
                Assert.True(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat, asset8));

                // _WindQuality == 0 disables; non-zero enables.
                mat.SetFloat("_WindQuality", 0f);
                Assert.True(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat, asset8));
                mat.SetFloat("_WindQuality", 4f);
                Assert.False(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat, asset8));

                // SpeedTree 9 checks all four wind-part flags.
                Assert.True(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat9, asset9));
                mat9.SetFloat("_WIND_SHARED", 0f);
                mat9.SetFloat("_WIND_BRANCH1", 0f);
                mat9.SetFloat("_WIND_BRANCH2", 0f);
                mat9.SetFloat("_WIND_RIPPLE", 0f);
                Assert.True(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat9, asset9));
                mat9.SetFloat("_WIND_RIPPLE", 1f);
                Assert.False(SpeedTreeWindSystem.ShouldDisableTerrainWind(mat9, asset9));
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(mat9);
                Object.DestroyImmediate(asset8);
                Object.DestroyImmediate(asset9);
                Object.DestroyImmediate(shader8);
                Object.DestroyImmediate(shader9);
            }
        }

        [Fact]
        public void TerrainSpeedTreeWindBindsImmediatelySupportsSphericalAndRespectsUnmeasuredFallback()
        {
            var shader = Shader.Create("Tests/TerrainST7", 2000);
            var matOn = new Material(shader);
            matOn.SetFloat("_WindQuality", 4f);
            var matOff = new Material(shader);
            matOff.SetFloat("_WindQuality", 0f);
            var asset = new SpeedTreeWindAsset(MakeConfig8());
            var instance = new SpeedTreeWindSystem.TerrainTreeWind(asset, new Bounds(new Vector3(10f, 5f, 0f), new Vector3(4f, 10f, 4f)));
            var sphereGo = new GameObject("SphericalZone");
            var sphere = sphereGo.AddComponent<WindZone>();
            sphere.mode = WindZoneMode.Spherical;
            sphere.radius = 12f;
            sphere.windMain = 1.2f;
            sphereGo.transform.position = new Vector3(8f, 0f, 0f);
            sphereGo.SetActive(false);

            int windGlobalId = Shader.PropertyToID("_ST_WindGlobal");
            int windVectorId = Shader.PropertyToID("_ST_WindVector");
            int windVectorHistId = Shader.PropertyToID("_ST_WindVectorHistory");
            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Even with zero WindZones, Terrain mesh LOD binds wind constants immediately.
                    Time.s_Time = 0.033333335;
                    SpeedTreeWindSystem.Update();
                    using (DrawPropertyPool.Begin())
                    {
                        var meshProps = SpeedTreeWindSystem.ApplyTerrain(instance, matOn, isBillboard: false, MotionVectorGenerationMode.Camera, null);
                        Assert.NotNull(meshProps);
                        Assert.True(meshProps.ContainsKey(windGlobalId));
                        Assert.False(meshProps.ContainsKey(windVectorHistId));
                        Assert.InRange(((Vector4)meshProps[windGlobalId]).z, 0.099f, 0.101f);

                        // Disabled-wind material control skips binding.
                        var noWindProps = SpeedTreeWindSystem.ApplyTerrain(instance, matOff, isBillboard: false, MotionVectorGenerationMode.Camera, null);
                        Assert.Null(noWindProps);

                        // Terrain billboard LOD skips wind binding on 6000.0.
                        var bbProps = SpeedTreeWindSystem.ApplyTerrain(instance, matOn, isBillboard: true, MotionVectorGenerationMode.Camera, null);
                        Assert.Null(bbProps);
                    }

                    // Activating a spherical WindZone after PreUpdate.WindUpdate immediately starts
                    // a per-instance local wind at draw time, which advances on the next update.
                    sphereGo.SetActive(true);
                    using (DrawPropertyPool.Begin())
                        SpeedTreeWindSystem.ApplyTerrain(instance, matOn, isBillboard: false, MotionVectorGenerationMode.Camera, null);
                    Assert.NotNull(instance.Local);

                    Time.s_Time = 0.5;
                    SpeedTreeWindSystem.Update();
                    Time.s_Time = 1.0;
                    SpeedTreeWindSystem.Update();
                    using (DrawPropertyPool.Begin())
                    {
                        var localProps = SpeedTreeWindSystem.ApplyTerrain(instance, matOn, isBillboard: false, MotionVectorGenerationMode.Object, null);
                        var vec = (Vector4)localProps[windVectorId];
                        Assert.True(vec.w > 0f);
                        Assert.True(localProps.ContainsKey(windVectorHistId));
                    }

                    SpeedTreeWindSystem.DetachTerrain(instance);
                    Assert.Null(instance.Local);
                }

                // Unmeasured release family skips Terrain SpeedTree wind binding.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                using (DrawPropertyPool.Begin())
                {
                    var unmeasured = SpeedTreeWindSystem.ApplyTerrain(instance, matOn, isBillboard: false, MotionVectorGenerationMode.Camera, null);
                    Assert.Null(unmeasured);
                }
            }
            finally
            {
                SpeedTreeWindSystem.DetachTerrain(instance);
                Object.DestroyImmediate(sphereGo);
                Object.DestroyImmediate(matOn);
                Object.DestroyImmediate(matOff);
                Object.DestroyImmediate(asset);
                Object.DestroyImmediate(shader);
            }
        }
    }
}
