using System;
using Unbound.Runtime;
using UnityEngine.Rendering;
using UnityEngine.Scripting.APIUpdating;

namespace UnityEngine.TerrainTools
{
    /// <summary>Terrain paint context setup, brush transform math, material cache, quad drawing,
    /// and alphamap helpers (matches Unity 6000.0.71f1,
    /// <c>tests/projects/terrainpaintcontext</c>).</summary>
    [MovedFrom("UnityEngine.Experimental.TerrainAPI")]
    public static partial class TerrainPaintUtility
    {
        static Material s_BuiltinPaintMaterial;
        static Material s_BlitMaterial;
        static Material s_HeightBlitMaterial;
        static Material s_CopyTerrainLayerMaterial;

        internal static void ClearDomainState()
        {
            s_BuiltinPaintMaterial = null;
            s_BlitMaterial = null;
            s_HeightBlitMaterial = null;
            s_CopyTerrainLayerMaterial = null;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static Material GetBuiltinPaintMaterial()
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetBuiltinPaintMaterial");
                return default;
            }
            if (s_BuiltinPaintMaterial == null)
                s_BuiltinPaintMaterial = new Material(Shader.Find("Hidden/TerrainEngine/PaintHeight"));
            return s_BuiltinPaintMaterial;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void GetBrushWorldSizeLimits(
            out float minBrushWorldSize,
            out float maxBrushWorldSize,
            float terrainTileWorldSize,
            int terrainTileTextureResolutionPixels,
            int minBrushResolutionPixels = PaintContext.k_MinimumResolution,
            int maxBrushResolutionPixels = PaintContext.k_MaximumResolution)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                minBrushWorldSize = default;
                maxBrushWorldSize = default;
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetBrushWorldSizeLimits");
                return;
            }
            if (terrainTileTextureResolutionPixels <= 0)
            {
                minBrushWorldSize = terrainTileWorldSize;
                maxBrushWorldSize = terrainTileWorldSize;
            }
            else
            {
                float pixelSize = terrainTileWorldSize / terrainTileTextureResolutionPixels;
                minBrushWorldSize = minBrushResolutionPixels * pixelSize;
                float maxResolution = Mathf.Min(maxBrushResolutionPixels, SystemInfo.maxTextureSize);
                maxBrushWorldSize = maxResolution * pixelSize;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static BrushTransform CalculateBrushTransform(
            Terrain terrain, Vector2 brushCenterTerrainUV, float brushSize, float brushRotationDegrees)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.CalculateBrushTransform");
                return default;
            }
            float rotationRadians = brushRotationDegrees * Mathf.Deg2Rad;
            float cos = Mathf.Cos(rotationRadians);
            float sin = Mathf.Sin(rotationRadians);
            Vector2 brushU = new Vector2(cos, -sin) * brushSize;
            Vector2 brushV = new Vector2(sin, cos) * brushSize;

            Vector3 terrainSize = terrain.terrainData.size;
            Vector2 brushCenterTerrainSpace = brushCenterTerrainUV * new Vector2(terrainSize.x, terrainSize.z);
            Vector2 brushOrigin = brushCenterTerrainSpace - 0.5f * brushU - 0.5f * brushV;

            return new BrushTransform(brushOrigin, brushU, brushV);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void BuildTransformPaintContextUVToPaintContextUV(PaintContext src, PaintContext dst, out Vector4 scaleOffset)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                scaleOffset = default;
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.BuildTransformPaintContextUVToPaintContextUV");
                return;
            }
            float srcOriginX = (src.pixelRect.xMin - 0.5f) * src.pixelSize.x;
            float srcOriginZ = (src.pixelRect.yMin - 0.5f) * src.pixelSize.y;
            float srcSizeX = src.pixelRect.width * src.pixelSize.x;
            float srcSizeZ = src.pixelRect.height * src.pixelSize.y;

            float dstOriginX = (dst.pixelRect.xMin - 0.5f) * dst.pixelSize.x;
            float dstOriginZ = (dst.pixelRect.yMin - 0.5f) * dst.pixelSize.y;
            float dstSizeX = dst.pixelRect.width * dst.pixelSize.x;
            float dstSizeZ = dst.pixelRect.height * dst.pixelSize.y;

            scaleOffset = new Vector4(
                srcSizeX / dstSizeX,
                srcSizeZ / dstSizeZ,
                (srcOriginX - dstOriginX) / dstSizeX,
                (srcOriginZ - dstOriginZ) / dstSizeZ);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void SetupTerrainToolMaterialProperties(PaintContext paintContext, in BrushTransform brushXform, Material material)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.SetupTerrainToolMaterialProperties");
                return;
            }
            float pcOriginX = (paintContext.pixelRect.xMin - 0.5f) * paintContext.pixelSize.x;
            float pcOriginZ = (paintContext.pixelRect.yMin - 0.5f) * paintContext.pixelSize.y;
            float pcSizeX = paintContext.pixelRect.width * paintContext.pixelSize.x;
            float pcSizeZ = paintContext.pixelRect.height * paintContext.pixelSize.y;

            Vector2 scaleU = pcSizeX * brushXform.targetX;
            Vector2 scaleV = pcSizeZ * brushXform.targetY;
            Vector2 offset = brushXform.targetOrigin + pcOriginX * brushXform.targetX + pcOriginZ * brushXform.targetY;
            material.SetVector("_PCUVToBrushUVScales", new Vector4(scaleU.x, scaleU.y, scaleV.x, scaleV.y));
            material.SetVector("_PCUVToBrushUVOffset", new Vector4(offset.x, offset.y, 0.0f, 0.0f));
        }

        internal static bool paintTextureUsesCopyTexture
        {
            [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
            get
            {
                if (!Compat.EditorTerrainPaintContextMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.paintTextureUsesCopyTexture");
                    return default;
                }
                const CopyTextureSupport RT2TexAndTex2RT = CopyTextureSupport.RTToTexture | CopyTextureSupport.TextureToRT;
                return (SystemInfo.copyTextureSupport & RT2TexAndTex2RT) == RT2TexAndTex2RT;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static PaintContext InitializePaintContext(
            Terrain terrain, int targetWidth, int targetHeight, RenderTextureFormat pcFormat, Rect boundsInTerrainSpace,
            int extraBorderPixels = 0, bool sharedBoundaryTexel = true, bool fillOutsideTerrain = true)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.InitializePaintContext");
                return default;
            }
            PaintContext ctx = PaintContext.CreateFromBounds(terrain, boundsInTerrainSpace, targetWidth, targetHeight,
                extraBorderPixels, sharedBoundaryTexel, fillOutsideTerrain);
            ctx.CreateRenderTargets(pcFormat);
            return ctx;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void ReleaseContextResources(PaintContext ctx)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.ReleaseContextResources");
                return;
            }
            ctx.Cleanup();
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static PaintContext BeginPaintHeightmap(Terrain terrain, Rect boundsInTerrainSpace,
            int extraBorderPixels = 0, bool fillOutsideTerrain = true)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.BeginPaintHeightmap");
                return default;
            }
            int heightmapResolution = terrain.terrainData.heightmapResolution;
            PaintContext ctx = InitializePaintContext(terrain, heightmapResolution, heightmapResolution,
                Terrain.heightmapRenderTextureFormat, boundsInTerrainSpace, extraBorderPixels,
                true, fillOutsideTerrain);
            ctx.GatherHeightmap();
            return ctx;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void EndPaintHeightmap(PaintContext ctx, string editorUndoName)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.EndPaintHeightmap");
                return;
            }
            ctx.ScatterHeightmap(editorUndoName);
            ctx.Cleanup();
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static PaintContext BeginPaintHoles(Terrain terrain, Rect boundsInTerrainSpace,
            int extraBorderPixels = 0, bool fillOutsideTerrain = true)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.BeginPaintHoles");
                return default;
            }
            int holesResolution = terrain.terrainData.holesResolution;
            PaintContext ctx = InitializePaintContext(terrain, holesResolution, holesResolution,
                Terrain.holesRenderTextureFormat, boundsInTerrainSpace, extraBorderPixels,
                false, fillOutsideTerrain);
            ctx.GatherHoles();
            return ctx;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void EndPaintHoles(PaintContext ctx, string editorUndoName)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.EndPaintHoles");
                return;
            }
            ctx.ScatterHoles(editorUndoName);
            ctx.Cleanup();
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static PaintContext CollectNormals(Terrain terrain, Rect boundsInTerrainSpace,
            int extraBorderPixels = 0, bool fillOutsideTerrain = true)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.CollectNormals");
                return default;
            }
            int heightmapResolution = terrain.terrainData.heightmapResolution;
            PaintContext ctx = InitializePaintContext(terrain, heightmapResolution, heightmapResolution,
                Terrain.normalmapRenderTextureFormat, boundsInTerrainSpace, extraBorderPixels,
                true, fillOutsideTerrain);
            ctx.GatherNormals();
            return ctx;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static PaintContext BeginPaintTexture(Terrain terrain, Rect boundsInTerrainSpace, TerrainLayer inputLayer,
            int extraBorderPixels = 0, bool fillOutsideTerrain = true)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.BeginPaintTexture");
                return default;
            }
            if (inputLayer == null)
                return null;

            int resolution = terrain.terrainData.alphamapResolution;
            PaintContext ctx = InitializePaintContext(terrain, resolution, resolution,
                RenderTextureFormat.R8, boundsInTerrainSpace, extraBorderPixels, true, fillOutsideTerrain);
            ctx.GatherAlphamap(inputLayer, true);
            return ctx;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static void EndPaintTexture(PaintContext ctx, string editorUndoName)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.EndPaintTexture");
                return;
            }
            ctx.ScatterAlphamap(editorUndoName);
            ctx.Cleanup();
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static Material GetBlitMaterial()
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetBlitMaterial");
                return default;
            }
            if (!s_BlitMaterial)
                s_BlitMaterial = new Material(Shader.Find("Hidden/TerrainEngine/TerrainBlitCopyZWrite"));
            return s_BlitMaterial;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static Material GetHeightBlitMaterial()
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetHeightBlitMaterial");
                return default;
            }
            if (!s_HeightBlitMaterial)
                s_HeightBlitMaterial = new Material(Shader.Find("Hidden/TerrainEngine/HeightBlitCopy"));
            return s_HeightBlitMaterial;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static Material GetCopyTerrainLayerMaterial()
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetCopyTerrainLayerMaterial");
                return default;
            }
            if (!s_CopyTerrainLayerMaterial)
                s_CopyTerrainLayerMaterial = new Material(Shader.Find("Hidden/TerrainEngine/TerrainLayerUtils"));
            return s_CopyTerrainLayerMaterial;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static void DrawQuad(RectInt destinationPixels, RectInt sourcePixels, Texture sourceTexture)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.DrawQuad");
                return;
            }
            DrawQuad2(destinationPixels, sourcePixels, sourceTexture, sourcePixels, sourceTexture);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static void DrawQuad2(RectInt destinationPixels, RectInt sourcePixels, Texture sourceTexture, RectInt sourcePixels2, Texture sourceTexture2)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.DrawQuad2");
                return;
            }
            if (destinationPixels.width > 0 && destinationPixels.height > 0)
            {
                Rect sourceUVs = new Rect(
                    sourcePixels.x / (float)sourceTexture.width,
                    sourcePixels.y / (float)sourceTexture.height,
                    sourcePixels.width / (float)sourceTexture.width,
                    sourcePixels.height / (float)sourceTexture.height);

                Rect sourceUVs2 = new Rect(
                    sourcePixels2.x / (float)sourceTexture2.width,
                    sourcePixels2.y / (float)sourceTexture2.height,
                    sourcePixels2.width / (float)sourceTexture2.width,
                    sourcePixels2.height / (float)sourceTexture2.height);

                GL.Begin(GL.QUADS);
                GL.Color(new Color(1.0f, 1.0f, 1.0f, 1.0f));
                GL.MultiTexCoord2(0, sourceUVs.x, sourceUVs.y);
                GL.MultiTexCoord2(1, sourceUVs2.x, sourceUVs2.y);
                GL.Vertex3(destinationPixels.x, destinationPixels.y, 0.0f);
                GL.MultiTexCoord2(0, sourceUVs.x, sourceUVs.yMax);
                GL.MultiTexCoord2(1, sourceUVs2.x, sourceUVs2.yMax);
                GL.Vertex3(destinationPixels.x, destinationPixels.yMax, 0.0f);
                GL.MultiTexCoord2(0, sourceUVs.xMax, sourceUVs.yMax);
                GL.MultiTexCoord2(1, sourceUVs2.xMax, sourceUVs2.yMax);
                GL.Vertex3(destinationPixels.xMax, destinationPixels.yMax, 0.0f);
                GL.MultiTexCoord2(0, sourceUVs.xMax, sourceUVs.y);
                GL.MultiTexCoord2(1, sourceUVs2.xMax, sourceUVs2.y);
                GL.Vertex3(destinationPixels.xMax, destinationPixels.y, 0.0f);
                GL.End();
            }
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static void DrawQuadPadded(RectInt destinationPixels, RectInt destinationPixelsPadded,
            RectInt sourcePixels, RectInt sourcePixelsPadded, Texture sourceTexture)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.DrawQuadPadded");
                return;
            }
            GL.Begin(GL.QUADS);
            GL.Color(new Color(1.0f, 1.0f, 1.0f, 1.0f));

            for (int yi = 0; yi < 3; yi++)
            {
                Vector2Int sourceY, destY;
                Vector2 yEdgeZ;
                if (yi == 0)
                {
                    sourceY = new Vector2Int(sourcePixelsPadded.yMin, sourcePixels.yMin);
                    destY = new Vector2Int(destinationPixelsPadded.yMin, destinationPixels.yMin);
                    yEdgeZ = new Vector2(-1f, 0f);
                }
                else if (yi == 1)
                {
                    sourceY = new Vector2Int(sourcePixels.yMin, sourcePixels.yMax);
                    destY = new Vector2Int(destinationPixels.yMin, destinationPixels.yMax);
                    yEdgeZ = new Vector2(0f, 0f);
                }
                else
                {
                    sourceY = new Vector2Int(sourcePixels.yMax, sourcePixelsPadded.yMax);
                    destY = new Vector2Int(destinationPixels.yMax, destinationPixelsPadded.yMax);
                    yEdgeZ = new Vector2(0f, -1f);
                }

                if (sourceY[0] >= sourceY[1]) continue;

                for (int xi = 0; xi < 3; xi++)
                {
                    Vector2Int sourceX, destX;
                    Vector2 xEdgeZ;
                    if (xi == 0)
                    {
                        sourceX = new Vector2Int(sourcePixelsPadded.xMin, sourcePixels.xMin);
                        destX = new Vector2Int(destinationPixelsPadded.xMin, destinationPixels.xMin);
                        xEdgeZ = new Vector2(-1f, 0f);
                    }
                    else if (xi == 1)
                    {
                        sourceX = new Vector2Int(sourcePixels.xMin, sourcePixels.xMax);
                        destX = new Vector2Int(destinationPixels.xMin, destinationPixels.xMax);
                        xEdgeZ = new Vector2(0f, 0f);
                    }
                    else
                    {
                        sourceX = new Vector2Int(sourcePixels.xMax, sourcePixelsPadded.xMax);
                        destX = new Vector2Int(destinationPixels.xMax, destinationPixelsPadded.xMax);
                        xEdgeZ = new Vector2(0f, -1f);
                    }

                    if (sourceX[0] >= sourceX[1]) continue;

                    Rect sourceUVs = new Rect(
                        sourceX[0] / (float)sourceTexture.width,
                        sourceY[0] / (float)sourceTexture.height,
                        (sourceX[1] - sourceX[0]) / (float)sourceTexture.width,
                        (sourceY[1] - sourceY[0]) / (float)sourceTexture.height);

                    GL.TexCoord2(sourceUVs.x, sourceUVs.y);
                    GL.Vertex3(destX[0], destY[0], 0.5f * (xEdgeZ[0] + yEdgeZ[0]));
                    GL.TexCoord2(sourceUVs.x, sourceUVs.yMax);
                    GL.Vertex3(destX[0], destY[1], 0.5f * (xEdgeZ[0] + yEdgeZ[1]));
                    GL.TexCoord2(sourceUVs.xMax, sourceUVs.yMax);
                    GL.Vertex3(destX[1], destY[1], 0.5f * (xEdgeZ[1] + yEdgeZ[1]));
                    GL.TexCoord2(sourceUVs.xMax, sourceUVs.y);
                    GL.Vertex3(destX[1], destY[0], 0.5f * (xEdgeZ[1] + yEdgeZ[0]));
                }
            }
            GL.End();
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static RectInt CalcPixelRectFromBounds(
            Terrain terrain, Rect boundsInTerrainSpace, int textureWidth, int textureHeight,
            int extraBorderPixels, bool sharedBoundaryTexel)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.CalcPixelRectFromBounds");
                return default;
            }
            float scaleX = (textureWidth - (sharedBoundaryTexel ? 1.0f : 0.0f)) / terrain.terrainData.size.x;
            float scaleY = (textureHeight - (sharedBoundaryTexel ? 1.0f : 0.0f)) / terrain.terrainData.size.z;
            int xMin = Mathf.FloorToInt(boundsInTerrainSpace.xMin * scaleX) - extraBorderPixels;
            int yMin = Mathf.FloorToInt(boundsInTerrainSpace.yMin * scaleY) - extraBorderPixels;
            int xMax = Mathf.CeilToInt(boundsInTerrainSpace.xMax * scaleX) + extraBorderPixels;
            int yMax = Mathf.CeilToInt(boundsInTerrainSpace.yMax * scaleY) + extraBorderPixels;
            int width = PaintContext.ClampContextResolution(xMax - xMin + 1);
            int height = PaintContext.ClampContextResolution(yMax - yMin + 1);
            return new RectInt(xMin, yMin, width, height);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static Texture2D GetTerrainAlphaMapChecked(Terrain terrain, int mapIndex)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.GetTerrainAlphaMapChecked");
                return default;
            }
            if (mapIndex >= terrain.terrainData.alphamapTextureCount)
                throw new ArgumentException("Trying to access out-of-bounds terrain alphamap information.");
            return terrain.terrainData.GetAlphamapTexture(mapIndex);
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        public static int FindTerrainLayerIndex(Terrain terrain, TerrainLayer inputLayer)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.FindTerrainLayerIndex");
                return default;
            }
            var terrainLayers = terrain.terrainData.terrainLayers;
            for (int i = 0; i < terrainLayers.Length; i++)
            {
                if (terrainLayers[i] == inputLayer)
                    return i;
            }
            return -1;
        }

        [Unbound.ImplementedIn(Compat.EditorTerrainPaintContextFamily)]
        internal static int AddTerrainLayer(Terrain terrain, TerrainLayer inputLayer)
        {
            if (!Compat.EditorTerrainPaintContextMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TerrainTools.TerrainPaintUtility.AddTerrainLayer");
                return default;
            }
            var oldArray = terrain.terrainData.terrainLayers;
            int newIndex = oldArray.Length;
            var newArray = new TerrainLayer[newIndex + 1];
            Array.Copy(oldArray, 0, newArray, 0, newIndex);
            newArray[newIndex] = inputLayer;
            terrain.terrainData.terrainLayers = newArray;
            return newIndex;
        }
    }
}
