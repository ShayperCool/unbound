using System;
using System.Collections.Generic;
using Unbound.Runtime;
using R = Unbound.Runtime.ParticleRandom;

namespace UnityEngine
{
    // The lights module (measured on Unity 6000.0.71f1, tests/projects/particlelights):
    // - Birth assignment (StartLights) decides per-particle FlagHasLight using either the module's
    //   seeded RNG (advancing across all 4-lane batch slots when ratio != 0) or a fractional
    //   accumulator (advancing across live births only).
    // - UpdateModuleLights runs after both player-loop updates and Simulate(), requires an enabled
    //   ParticleSystemRenderer, copies from the template even when template.enabled == false or
    //   !template.gameObject.activeInHierarchy, skips Directional/Area/baked/empty-mask/sub-threshold
    //   templates, uses particle color directly when useParticleColor is set (instead of multiplying
    //   by template.color), scales range by cbrt(|emitterScale|) and sizeAffectsRange (1D x, 3D
    //   Billboard sqrt(x*y), 3D Mesh cbrt(x*y*z)), evaluates range/intensity curves with per-particle
    //   salts, and orients Spot lights along world-space total velocity (fallback +X in sim space).
    // - The copies live on detached GameObjects so scene queries (FindObjectsByType<Light>) see the
    //   template only.
    public sealed partial class ParticleSystem
    {
        // Per-particle LightsModule curve random salts (measured on Unity 6000.0.71f1,
        // tests/projects/particlelights curve.rangeTwoConst & curve.intensityTwoConst).
        const uint LightsRangeSalt = 0xaaa0982au;
        const uint LightsIntensitySalt = 0x5b5b290au;
        const float LightsMinRange = 1e-6f;
        const float LightsMinIntensity = 1e-6f;
        const float LightsScaleEpsilon = 1e-5f;

        internal readonly List<Light> m_ModuleLights = new List<Light>();
        Random.State m_LightsRandom;
        float m_LightAccumulator;

        public partial struct PlaybackState
        {
            internal Random.State m_LightsRandom;
            internal float m_LightAccumulator;
        }

        void ResetLightsRandom(uint seed)
        {
            m_LightsRandom = Random.State.FromSeed(unchecked((int)seed));
            m_LightAccumulator = 0f;
        }

        float ClampedLightsRatio() => float.IsFinite(m_Lights.ratio) ? Mathf.Clamp01(m_Lights.ratio) : 0f;

        void StampRandomLightFlag(int slot, float ratio)
        {
            if (m_LightsRandom.NextValue() <= ratio) m_Particles[slot].m_Flags |= Particle.FlagHasLight;
            else m_Particles[slot].m_Flags &= ~Particle.FlagHasLight;
        }

        void StampAccumulatorLightFlag(int slot, float ratio)
        {
            m_LightAccumulator += ratio;
            if (m_LightAccumulator >= 1f)
            {
                m_Particles[slot].m_Flags |= Particle.FlagHasLight;
                m_LightAccumulator -= 1f;
            }
            else
            {
                m_Particles[slot].m_Flags &= ~Particle.FlagHasLight;
            }
        }

        void StartLights(int fromIndex, int count, int paddedCount)
        {
            if (!m_Lights.enabled || count <= 0) return;
            if (!Compat.RenderingMeasured) return;
            EnsureModuleRandom();
            float ratio = ClampedLightsRatio();
            if (m_Lights.useRandomDistribution)
            {
                int total = Math.Max(count, paddedCount);
                for (int i = 0; i < total; i++)
                {
                    if (ratio == 0f)
                    {
                        if (i < count) m_Particles[fromIndex + i].m_Flags &= ~Particle.FlagHasLight;
                        continue;
                    }
                    if (i < count) StampRandomLightFlag(fromIndex + i, ratio);
                    else m_LightsRandom.NextValue();
                }
            }
            else
            {
                for (int i = 0; i < count; i++) StampAccumulatorLightFlag(fromIndex + i, ratio);
            }
        }

        void StartLightsForSlots(ReadOnlySpan<int> slots)
        {
            int count = slots.Length;
            if (!m_Lights.enabled || count <= 0) return;
            if (!Compat.RenderingMeasured) return;
            EnsureModuleRandom();
            float ratio = ClampedLightsRatio();
            if (m_Lights.useRandomDistribution)
            {
                int total = (count + 3) & ~3;
                for (int i = 0; i < total; i++)
                {
                    if (ratio == 0f)
                    {
                        if (i < count) m_Particles[slots[i]].m_Flags &= ~Particle.FlagHasLight;
                        continue;
                    }
                    if (i < count) StampRandomLightFlag(slots[i], ratio);
                    else m_LightsRandom.NextValue();
                }
            }
            else
            {
                for (int i = 0; i < count; i++) StampAccumulatorLightFlag(slots[i], ratio);
            }
        }

        void StartLightsRandom(int fromIndex, int lanes)
        {
            if (!m_Lights.enabled || !m_Lights.useRandomDistribution || lanes <= 0) return;
            if (!Compat.RenderingMeasured) return;
            EnsureModuleRandom();
            float ratio = ClampedLightsRatio();
            for (int i = 0; i < lanes; i++)
            {
                if (ratio == 0f)
                {
                    m_Particles[fromIndex + i].m_Flags &= ~Particle.FlagHasLight;
                    continue;
                }
                StampRandomLightFlag(fromIndex + i, ratio);
            }
        }

        void StartLightsNonRandom(int fromIndex, int count)
        {
            if (!m_Lights.enabled || m_Lights.useRandomDistribution || count <= 0) return;
            if (!Compat.RenderingMeasured) return;
            float ratio = ClampedLightsRatio();
            for (int i = 0; i < count; i++) StampAccumulatorLightFlag(fromIndex + i, ratio);
        }

        internal void DisableModuleLights()
        {
            for (int i = 0; i < m_ModuleLights.Count; i++)
                if (m_ModuleLights[i] != null) m_ModuleLights[i].enabled = false;
        }

        static Quaternion LookAlong(Vector3 worldDir)
        {
            float sqr = worldDir.sqrMagnitude;
            if (sqr <= 1e-10f) return Quaternion.identity;
            Vector3 fwd = worldDir / Mathf.Sqrt(sqr);
            Vector3 up = Vector3.Cross(Vector3.up, fwd).sqrMagnitude > 1e-10f ? Vector3.up : Vector3.right;
            return Quaternion.LookRotation(fwd, up);
        }

        internal void UpdateModuleLights()
        {
            if (!m_Lights.enabled && m_ModuleLights.Count == 0) return;
            if (!Compat.RenderingMeasured)
            {
                UpdateModuleLightsUnmeasured();
                return;
            }

            var L = m_Lights;
            var template = L.light as Light;
            int used = 0;
            if (L.enabled && template != null && !template.m_Destroyed && m_GameObject != null && m_GameObject.activeInHierarchy)
            {
                var psRenderer = CullingRenderer;
                bool templateTypeOk = template.type == LightType.Point || template.type == LightType.Spot;
                if (template.type == LightType.Box || template.type == LightType.Pyramid)
                    Stubs.Ignored("ParticleSystem.LightsModule Box/Pyramid template light",
                        "ParticleSystem.LightsModule with LightType.Box or LightType.Pyramid is unmeasured");
                bool templateValid = templateTypeOk
                    && !template.IsFullyBaked
                    && template.cullingMask != 0
                    && template.intensity >= LightImportance.MinimumVisibleIntensity;

                if (psRenderer != null && psRenderer.enabled && templateValid)
                {
                    var toWorld = SimulationToWorld();
                    Vector3 emitterScale = EmitterScale();
                    float rangeScale = Mathf.Max(LightsScaleEpsilon,
                        MathF.Cbrt(Mathf.Abs(emitterScale.x * emitterScale.y * emitterScale.z)));
                    bool isMeshRenderer = psRenderer.renderMode == ParticleSystemRenderMode.Mesh;
                    bool isSpot = template.type == LightType.Spot;
                    bool needColor = L.useParticleColor || L.alphaAffectsIntensity;
                    int limit = Mathf.Max(0, L.maxLights);
                    int candidates = 0;

                    for (int i = 0; i < m_Count && candidates < limit; i++)
                    {
                        ref var p = ref m_Particles[i];
                        if (p.IsTrailCarrier) continue;
                        if ((p.m_Flags & Particle.FlagHasLight) == 0) continue;
                        candidates++;

                        float age = p.Age01;
                        float rangeMult = L.range.Evaluate(age, ModuleValue(p.m_RandomSeed, LightsRangeSalt));
                        float intensityMult = L.intensity.Evaluate(age, ModuleValue(p.m_RandomSeed, LightsIntensitySalt));

                        Color32 pColor = needColor ? CurrentColor(ref p) : default;
                        Color lightColor = L.useParticleColor
                            ? new Color(pColor.r / 255f, pColor.g / 255f, pColor.b / 255f, pColor.a / 255f)
                            : template.color;

                        float intensity = template.intensity * intensityMult;
                        if (L.alphaAffectsIntensity) intensity *= pColor.a / 255f;

                        float range = template.range * rangeMult * rangeScale;
                        if (L.sizeAffectsRange)
                        {
                            var size = CurrentSize3D(ref p);
                            if (!m_Storage3DSize)
                                range *= size.x;
                            else if (isMeshRenderer)
                                range *= MathF.Cbrt(Mathf.Max(0f, size.x * size.y * size.z));
                            else
                                range *= Mathf.Sqrt(Mathf.Max(0f, size.x * size.y));
                        }

                        if (!(range >= LightsMinRange) || !(intensity >= LightsMinIntensity)) continue;

                        var light = ModuleLight(used++, template);
                        light.transform.position = toWorld.MultiplyPoint3x4(p.m_Position);
                        if (isSpot)
                        {
                            Vector3 vel = p.m_Velocity + p.m_AnimatedVelocity;
                            float speed = vel.magnitude;
                            Vector3 simDir = speed > LightsScaleEpsilon ? vel / speed : Vector3.right;
                            light.transform.rotation = LookAlong(toWorld.MultiplyVector(simDir));
                        }
                        else
                        {
                            light.transform.rotation = Quaternion.identity;
                        }
                        light.color = lightColor;
                        light.intensity = intensity;
                        light.range = range;
                        light.enabled = true;
                    }
                }
            }
            for (int i = used; i < m_ModuleLights.Count; i++)
                if (m_ModuleLights[i] != null) m_ModuleLights[i].enabled = false;
        }

        void UpdateModuleLightsUnmeasured()
        {
            var L = m_Lights;
            var template = L.light as Light;
            int used = 0;
            if (L.enabled && template != null && m_GameObject != null && m_GameObject.activeInHierarchy)
            {
                var toWorld = SimulationToWorld();
                int limit = Mathf.Max(0, L.maxLights);
                float ratio = Mathf.Clamp01(L.ratio);
                int every = ratio > 0f ? Mathf.Max(1, Mathf.RoundToInt(1f / ratio)) : int.MaxValue;
                for (int i = 0; i < m_Count && used < limit; i++)
                {
                    ref var p = ref m_Particles[i];
                    if (p.IsTrailCarrier) continue;
                    bool lit = L.useRandomDistribution ? R.Value(p.m_RandomSeed, R.Light) < ratio : ratio > 0f && i % every == 0;
                    if (!lit) continue;
                    var light = ModuleLight(used++, template);
                    float age = p.Age01;
                    Color color = L.useParticleColor ? (Color)CurrentColor(ref p) : Color.white;
                    var size = CurrentSize3D(ref p);
                    light.transform.position = toWorld.MultiplyPoint3x4(p.m_Position);
                    light.color = template.color * new Color(color.r, color.g, color.b, 1f);
                    float intensity = template.intensity * L.intensity.Evaluate(age, R.Value(p.m_RandomSeed, R.Light + 1));
                    light.intensity = L.alphaAffectsIntensity ? intensity * color.a : intensity;
                    float range = template.range * L.range.Evaluate(age, R.Value(p.m_RandomSeed, R.Light + 2));
                    light.range = L.sizeAffectsRange ? range * Mathf.Max(size.x, Mathf.Max(size.y, size.z)) : range;
                    light.enabled = true;
                }
            }
            for (int i = used; i < m_ModuleLights.Count; i++)
                if (m_ModuleLights[i] != null) m_ModuleLights[i].enabled = false;
        }

        Light ModuleLight(int index, Light template)
        {
            while (m_ModuleLights.Count <= index) m_ModuleLights.Add(null);
            var light = m_ModuleLights[index];
            if (light == null)
            {
                var go = GameObject.CreateDetached("Particle System Light");
                light = go.AddComponent<Light>();
                m_ModuleLights[index] = light;
            }
            light.type = template.type;
            light.spotAngle = template.spotAngle;
            light.innerSpotAngle = template.innerSpotAngle;
            light.shadows = template.shadows;
            light.shadowStrength = template.shadowStrength;
            light.shadowBias = template.shadowBias;
            light.shadowNormalBias = template.shadowNormalBias;
            light.shadowNearPlane = template.shadowNearPlane;
            light.cullingMask = template.cullingMask;
            light.renderingLayerMask = template.renderingLayerMask;
            light.renderMode = template.renderMode;
            light.bounceIntensity = template.bounceIntensity;
            light.cookie = template.cookie;
            light.cookieSize = template.cookieSize;
            light.colorTemperature = template.colorTemperature;
            light.useColorTemperature = template.useColorTemperature;
            light.lightmapBakeType = template.lightmapBakeType;
            light.bakingOutput = template.bakingOutput;
            return light;
        }

        internal void DestroyModuleLights()
        {
            foreach (var light in m_ModuleLights)
                if (light != null) DestroyImmediate(light.gameObject);
            m_ModuleLights.Clear();
        }
    }
}
