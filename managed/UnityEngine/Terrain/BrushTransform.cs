using Unbound.Runtime;
using UnityEngine.Scripting.APIUpdating;

namespace UnityEngine.TerrainTools
{
    /// <summary>Linear 2D transform between brush UV space and a target XY space
    /// (matches Unity 6000.0.71f1, <c>tests/projects/terrainpaintcontext</c>).</summary>
    [MovedFrom("UnityEngine.Experimental.TerrainAPI")]
    public partial struct BrushTransform
    {
        readonly Vector2 m_BrushOrigin;
        readonly Vector2 m_BrushU;
        readonly Vector2 m_BrushV;
        readonly Vector2 m_TargetOrigin;
        readonly Vector2 m_TargetX;
        readonly Vector2 m_TargetY;

        public readonly Vector2 brushOrigin
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.brushOrigin");
                    return default;
                }
                return m_BrushOrigin;
            }
        }

        public readonly Vector2 brushU
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.brushU");
                    return default;
                }
                return m_BrushU;
            }
        }

        public readonly Vector2 brushV
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.brushV");
                    return default;
                }
                return m_BrushV;
            }
        }

        public readonly Vector2 targetOrigin
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.targetOrigin");
                    return default;
                }
                return m_TargetOrigin;
            }
        }

        public readonly Vector2 targetX
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.targetX");
                    return default;
                }
                return m_TargetX;
            }
        }

        public readonly Vector2 targetY
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.targetY");
                    return default;
                }
                return m_TargetY;
            }
        }

        public BrushTransform(Vector2 brushOrigin, Vector2 brushU, Vector2 brushV)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.ctor");
                m_BrushOrigin = default;
                m_BrushU = default;
                m_BrushV = default;
                m_TargetOrigin = default;
                m_TargetX = default;
                m_TargetY = default;
                return;
            }
            float det = brushU.x * brushV.y - brushU.y * brushV.x;
            float invDet = Mathf.Approximately(det, 0.0f) ? 1.0f : 1.0f / det;
            Vector2 targetX = new Vector2(brushV.y, -brushU.y) * invDet;
            Vector2 targetY = new Vector2(-brushV.x, brushU.x) * invDet;
            Vector2 targetOrigin = -brushOrigin.x * targetX - brushOrigin.y * targetY;

            m_BrushOrigin = brushOrigin;
            m_BrushU = brushU;
            m_BrushV = brushV;
            m_TargetOrigin = targetOrigin;
            m_TargetX = targetX;
            m_TargetY = targetY;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public Rect GetBrushXYBounds()
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.GetBrushXYBounds");
                return default;
            }
            Vector2 pU = m_BrushOrigin + m_BrushU;
            Vector2 pV = m_BrushOrigin + m_BrushV;
            Vector2 pUV = m_BrushOrigin + m_BrushU + m_BrushV;

            float minX = Mathf.Min(Mathf.Min(m_BrushOrigin.x, pU.x), Mathf.Min(pV.x, pUV.x));
            float maxX = Mathf.Max(Mathf.Max(m_BrushOrigin.x, pU.x), Mathf.Max(pV.x, pUV.x));
            float minY = Mathf.Min(Mathf.Min(m_BrushOrigin.y, pU.y), Mathf.Min(pV.y, pUV.y));
            float maxY = Mathf.Max(Mathf.Max(m_BrushOrigin.y, pU.y), Mathf.Max(pV.y, pUV.y));

            return Rect.MinMaxRect(minX, minY, maxX, maxY);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static BrushTransform FromRect(Rect brushRect)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.FromRect");
                return default;
            }
            Vector2 origin = brushRect.min;
            Vector2 u = new Vector2(brushRect.width, 0.0f);
            Vector2 v = new Vector2(0.0f, brushRect.height);
            return new BrushTransform(origin, u, v);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public Vector2 ToBrushUV(Vector2 targetXY)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.ToBrushUV");
                return default;
            }
            return targetXY.x * m_TargetX + targetXY.y * m_TargetY + m_TargetOrigin;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public Vector2 FromBrushUV(Vector2 brushUV)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.BrushTransform.FromBrushUV");
                return default;
            }
            return brushUV.x * m_BrushU + brushUV.y * m_BrushV + m_BrushOrigin;
        }
    }
}
