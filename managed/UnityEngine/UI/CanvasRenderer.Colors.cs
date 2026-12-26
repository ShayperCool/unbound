using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class CanvasRenderer
    {
        internal static readonly float[] s_ByteToFloat = BuildByteToFloatLut();
        internal static readonly float[] s_ByteToLinear = BuildByteToLinearLut();

        static float[] BuildByteToFloatLut()
        {
            var lut = new float[256];
            for (int i = 0; i < 256; i++) lut[i] = i / 255f;
            return lut;
        }

        static float[] BuildByteToLinearLut()
        {
            var lut = new float[256];
            for (int i = 0; i < 256; i++) lut[i] = Mathf.GammaToLinearSpace(i / 255f);
            return lut;
        }

        Mesh m_PreparedMesh;
        internal int m_MeshVersion;
        int m_PreparedVersion = -1, m_TransparentVersion = -1;
        bool m_MeshAllTransparent;
        Color m_PreparedTint;
        bool m_PreparedLinear;
        static readonly int s_GammaProperty = Shader.PropertyToID("_UIVertexColorAlwaysGammaSpace");
        Matrix4x4 m_PreparedCanvasFromRenderer;
        bool m_PreparedHasTransformKey;
        Transform m_PreparedRootTransform;
        int m_PreparedRootTransformVer;
        int m_PreparedSelfTransformVer;
        long m_PreparedHierarchyRev;

        /// <summary>Whether every vertex of the renderer's own mesh copy is fully transparent,
        /// cached per mesh version (the copy is only replaced in SetMesh / Clear).</summary>
        internal bool IsMeshAllTransparent()
        {
            if (m_TransparentVersion == m_MeshVersion) return m_MeshAllTransparent;
            m_TransparentVersion = m_MeshVersion;
            var mesh = m_Mesh;
            if (mesh.m_DeferredModel && !mesh.HasVertexAttribute(UnityEngine.Rendering.VertexAttribute.Color))
            {
                m_MeshAllTransparent = false;
                return false;
            }
            mesh.EnsureModelLoaded();
            var colors = mesh.m_Colors;
            if (colors == null || colors.Length == 0)
            {
                m_MeshAllTransparent = false;
                return false;
            }
            for (int i = 0; i < colors.Length; i++)
            {
                if (colors[i].a != 0)
                {
                    m_MeshAllTransparent = false;
                    return false;
                }
            }
            m_MeshAllTransparent = true;
            return true;
        }

        // Unity batches the renderer/group tint into byte vertex colors. Keeping the source
        // geometry intact lets flag, tint and alpha changes rebuild without repeated conversion.
        internal Mesh PrepareCanvasMesh(Color tint, bool convertToLinear, in Matrix4x4 canvasFromRenderer)
        {
            m_PreparedHasTransformKey = false;
            return PrepareCanvasMeshCore(tint, convertToLinear, in canvasFromRenderer, transformGuaranteedSame: false);
        }

        /// <summary>Transform-version-keyed overload used by <see cref="CanvasSystem"/> after a
        /// single <see cref="Transform.SyncJobs"/> at canvas start: avoids reading
        /// <see cref="Transform.localToWorldMatrix"/> and multiplying <c>root.FromWorld * localToWorld</c>
        /// on every static element whose transform and root versions have not changed.</summary>
        internal Mesh PrepareCanvasMesh(
            Color tint,
            bool convertToLinear,
            Transform self,
            Transform rootTransform,
            in Matrix4x4 rootFromWorld,
            int rootTransformVer,
            long hierarchyRev,
            bool rootIsIdentity)
        {
            int selfVer = self.m_Version;
            bool sameTransformKey = m_PreparedMesh != null
                && m_PreparedVersion == m_MeshVersion
                && m_PreparedHasTransformKey
                && ReferenceEquals(m_PreparedRootTransform, rootTransform)
                && m_PreparedRootTransformVer == rootTransformVer
                && m_PreparedSelfTransformVer == selfVer
                && m_PreparedHierarchyRev == hierarchyRev;
            if (sameTransformKey)
            {
                if (m_PreparedTint.Equals(tint) && m_PreparedLinear == convertToLinear)
                    return m_PreparedMesh;
                return PrepareCanvasMeshCore(tint, convertToLinear, in m_PreparedCanvasFromRenderer, transformGuaranteedSame: true);
            }

            var localToWorld = self.localToWorldMatrix;
            var canvasFromRenderer = rootIsIdentity ? localToWorld : rootFromWorld * localToWorld;
            var result = PrepareCanvasMeshCore(tint, convertToLinear, in canvasFromRenderer, transformGuaranteedSame: false);
            m_PreparedHasTransformKey = true;
            m_PreparedRootTransform = rootTransform;
            m_PreparedRootTransformVer = rootTransformVer;
            m_PreparedSelfTransformVer = self.m_Version;
            m_PreparedHierarchyRev = hierarchyRev;
            return result;
        }

        Mesh PrepareCanvasMeshCore(Color tint, bool convertToLinear, in Matrix4x4 canvasFromRenderer, bool transformGuaranteedSame)
        {
            var srcMesh = m_Mesh;
            if (srcMesh.m_DeferredModel) srcMesh.EnsureModelLoaded();
            bool meshChanged = m_PreparedMesh == null || m_PreparedVersion != m_MeshVersion;
            bool transformChanged = meshChanged || (!transformGuaranteedSame && !m_PreparedCanvasFromRenderer.Equals(canvasFromRenderer));
            bool colorInputsChanged = meshChanged || !m_PreparedTint.Equals(tint) || m_PreparedLinear != convertToLinear;
            if (!transformChanged && !colorInputsChanged)
                return m_PreparedMesh;

            if (m_PreparedMesh == null)
                using (ObjectRegistry.AsAssets())
                    m_PreparedMesh = new Mesh { name = "CanvasRenderer prepared colors", hideFlags = HideFlags.HideAndDontSave, m_SpriteBatchable = true };

            var prepared = m_PreparedMesh;
            var srcVerts = srcMesh.m_Vertices;
            int count = srcVerts.Length;

            if (meshChanged)
                prepared.CopyGeometryFrom(srcMesh, reuseArrays: true);

            if (transformChanged)
            {
                // Native batches into root Canvas coordinates, even across overrideSorting.
                // Transform the private snapshot, never the SetMesh source or retained geometry.
                var dstVerts = prepared.m_Vertices;
                Bounds bounds;
                if (count > 0)
                {
                    var v0 = canvasFromRenderer.MultiplyPoint3x4(srcVerts[0]);
                    dstVerts[0] = v0;
                    var min = v0;
                    var max = v0;
                    for (int i = 1; i < count; i++)
                    {
                        var v = canvasFromRenderer.MultiplyPoint3x4(srcVerts[i]);
                        dstVerts[i] = v;
                        min = Vector3.Min(min, v);
                        max = Vector3.Max(max, v);
                    }
                    bounds = Mesh.BoundsOf(min, max);
                }
                else
                {
                    bounds = default;
                }

                if (meshChanged)
                    prepared.SetCanvasTransformedBounds(bounds);
                else
                    prepared.MarkCanvasPositionsUpdated(bounds);

                m_PreparedCanvasFromRenderer = canvasFromRenderer;
            }

            m_PreparedVersion = m_MeshVersion;
            if (!colorInputsChanged)
                return prepared;

            m_PreparedTint = tint;
            m_PreparedLinear = convertToLinear;
            if (convertToLinear) tint = tint.linear;

            var source = srcMesh.m_Colors;
            var colors = prepared.m_Colors;
            bool colorsChanged = meshChanged || colors == null || colors.Length != count;
            if (colors == null || colors.Length != count) colors = new Color32[count];

            if (count > 0)
            {
                if (source == null || source.Length == 0)
                {
                    Color32 quantized = QuantizeCanvasColor(tint);
                    for (int i = 0; i < count; i++)
                    {
                        if (!colorsChanged && !colors[i].Equals(quantized)) colorsChanged = true;
                        colors[i] = quantized;
                    }
                }
                else if (!convertToLinear && tint.r == 1f && tint.g == 1f && tint.b == 1f && tint.a == 1f && source.Length >= count)
                {
                    if (!colorsChanged)
                    {
                        for (int i = 0; i < count; i++)
                        {
                            if (!colors[i].Equals(source[i])) { colorsChanged = true; break; }
                        }
                    }
                    if (colorsChanged)
                        Array.Copy(source, 0, colors, 0, count);
                }
                else
                {
                    var rgbLut = convertToLinear ? s_ByteToLinear : s_ByteToFloat;
                    var aLut = s_ByteToFloat;
                    float tr = tint.r, tg = tint.g, tb = tint.b, ta = tint.a;
                    int srcLen = source.Length;
                    int inRange = srcLen < count ? srcLen : count;
                    bool hasCached = false;
                    Color32 cachedSrc = default;
                    Color32 cachedOut = default;
                    for (int i = 0; i < inRange; i++)
                    {
                        Color32 src = source[i];
                        Color32 quantized;
                        if (hasCached && src.Equals(cachedSrc))
                        {
                            quantized = cachedOut;
                        }
                        else
                        {
                            quantized = new Color32(
                                VertexColors.Byte(rgbLut[src.r] * tr),
                                VertexColors.Byte(rgbLut[src.g] * tg),
                                VertexColors.Byte(rgbLut[src.b] * tb),
                                VertexColors.Byte(aLut[src.a] * ta));
                            cachedSrc = src;
                            cachedOut = quantized;
                            hasCached = true;
                        }
                        if (!colorsChanged && !colors[i].Equals(quantized)) colorsChanged = true;
                        colors[i] = quantized;
                    }
                    if (inRange < count)
                    {
                        Color32 fallback = QuantizeCanvasColor(tint);
                        for (int i = inRange; i < count; i++)
                        {
                            if (!colorsChanged && !colors[i].Equals(fallback)) colorsChanged = true;
                            colors[i] = fallback;
                        }
                    }
                }
            }

            prepared.m_Colors = colors;
            if (colorsChanged && !meshChanged) prepared.MarkCanvasColorsUpdated();
            else if (colorsChanged) prepared.m_Dirty = true;
            return prepared;
        }

        static Color32 QuantizeCanvasColor(Color color) => VertexColors.Bytes(color);
    }
}
