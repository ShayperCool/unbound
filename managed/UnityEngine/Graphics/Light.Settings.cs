using System;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public sealed partial class Light
    {
        public LightUnit lightUnit { get; set; } = Compat.DefaultConstructorStateMeasured ? LightUnit.Candela : 0;
        public float luxAtDistance { get; set; } = Compat.DefaultConstructorStateMeasured ? 1f : 0f;
        public bool enableSpotReflector { get; set; } = Compat.DefaultConstructorStateMeasured;

        internal float[] m_LayerShadowCullDistances;

        /// <summary>Whether any per-layer shadow cull distance is nonzero.</summary>
        internal bool HasLayerShadowCullDistances
        {
            get
            {
                var d = m_LayerShadowCullDistances;
                if (d == null) return false;
                for (int i = 0; i < d.Length; i++)
                    if (d[i] != 0f) return true;
                return false;
            }
        }

        /// <summary>The per-layer shadow culling distances for directional lights: a fresh 32-float
        /// copy, all 0 until set; setting null or an empty array clears all distances, while any
        /// other non-32 length throws <see cref="ArgumentException"/> (measured on Unity 6000.0.71f1,
        /// tests/projects/lightlayershadowcull and tests/projects/defaultcontrols). Not copied by
        /// <see cref="Object.Instantiate(Object)"/>.</summary>
        public float[] layerShadowCullDistances
        {
            get
            {
                MainThreadCheck.Check("get_layerShadowCullDistances");
                ThrowIfDestroyed();
                if (!Compat.RenderingMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.Light.layerShadowCullDistances");
                    return Array.Empty<float>();
                }
                var result = new float[LayerCount];
                if (m_LayerShadowCullDistances != null)
                    Array.Copy(m_LayerShadowCullDistances, result, LayerCount);
                return result;
            }
            set
            {
                MainThreadCheck.Check("set_layerShadowCullDistances");
                ThrowIfDestroyed();
                if (!Compat.RenderingMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.Light.layerShadowCullDistances");
                    return;
                }
                if (value == null || value.Length == 0)
                {
                    m_LayerShadowCullDistances = null;
                    return;
                }
                if (value.Length != LayerCount)
                    throw new ArgumentException("Array needs to contain exactly 32 floats for layerShadowCullDistances (or 0/null to clear all distances).");
                m_LayerShadowCullDistances ??= new float[LayerCount];
                Array.Copy(value, m_LayerShadowCullDistances, LayerCount);
            }
        }

        /// <summary>The number of layers.</summary>
        const int LayerCount = 32;
        [Obsolete("light.attenuate was removed; all lights always attenuate now", true)]
        [Unbound.EditorFaithful("Removed setting ignores writes in Unity 6000.0.71f1, defaultstate setter controls")]
        public bool attenuate { get => Compat.DefaultConstructorStateMeasured; set { } }
        [Obsolete("Light.lightmappingMode has been deprecated. Use Light.lightmapBakeType instead (UnityUpgradable) -> lightmapBakeType", true)]
        [Unbound.EditorFaithful("Removed setting ignores writes in Unity 6000.0.71f1, defaultstate setter controls")]
        public LightmappingMode lightmappingMode { get => Compat.DefaultConstructorStateMeasured ? (LightmappingMode)4 : default; set { } }
        [System.ComponentModel.EditorBrowsable(System.ComponentModel.EditorBrowsableState.Never)]
        [Obsolete("Shadow softness is removed in Unity 5.0+", true)]
        [Unbound.EditorFaithful("Removed setting ignores writes in Unity 6000.0.71f1, defaultstate setter controls")]
        public float shadowSoftness { get => Compat.DefaultConstructorStateMeasured ? 4f : 0f; set { } }
        [System.ComponentModel.EditorBrowsable(System.ComponentModel.EditorBrowsableState.Never)]
        [Obsolete("Shadow softness is removed in Unity 5.0+", true)]
        [Unbound.EditorFaithful("Removed setting ignores writes in Unity 6000.0.71f1, defaultstate setter controls")]
        public float shadowSoftnessFade { get => Compat.DefaultConstructorStateMeasured ? 1f : 0f; set { } }
    }
}
