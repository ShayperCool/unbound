using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class SpriteRendererTiledTests
    {
        [Fact]
        public void TiledAdaptiveSqueezedBordersPreserveFullBorderUvs_WhileContinuousCuts()
        {
            var tex = new Texture2D(100, 102, TextureFormat.RGBA32, false);
            var sprite = Sprite.Create(
                tex,
                new Rect(0, 0, 100, 102),
                new Vector2(0.5f, 0.5f),
                64f,
                0,
                SpriteMeshType.FullRect,
                new Vector4(29f, 39f, 30f, 36f));
            var go = new GameObject("TiledAdaptiveRug");
            var sr = go.AddComponent<SpriteRenderer>();
            sr.sprite = sprite;
            // Y size (0.79) is smaller than bottom + top borders (39 + 36) / 64 = 1.171875,
            // while X size (3.68) exceeds left + right borders (29 + 30) / 64 = 0.921875.
            sr.size = new Vector2(3.68f, 0.79f);
            try
            {
                // 1. Tiled + Adaptive squeezes both borders without clipping their UVs.
                sr.drawMode = SpriteDrawMode.Tiled;
                sr.tileMode = SpriteTileMode.Adaptive;
                var adaptiveMesh = sr.SlicedMesh();
                var adaptiveUvs = adaptiveMesh.uv;
                float minV = float.MaxValue, maxV = float.MinValue;
                bool hasBottomBorderTopUv = false, hasTopBorderBottomUv = false;
                foreach (var uv in adaptiveUvs)
                {
                    if (uv.y < minV) minV = uv.y;
                    if (uv.y > maxV) maxV = uv.y;
                    if (Mathf.Abs(uv.y - (39f / 102f)) < 1e-4f) hasBottomBorderTopUv = true;
                    if (Mathf.Abs(uv.y - ((102f - 36f) / 102f)) < 1e-4f) hasTopBorderBottomUv = true;
                }
                Assert.InRange(minV, -1e-4f, 1e-4f);
                Assert.InRange(maxV, 1f - 1e-4f, 1f + 1e-4f);
                Assert.True(hasBottomBorderTopUv, "Adaptive bottom border must cover full border.y UV span");
                Assert.True(hasTopBorderBottomUv, "Adaptive top border must cover full border.w UV span");

                // 2. Negative control: Tiled + Continuous cuts the borders proportionally to size / (loU + hiU).
                sr.tileMode = SpriteTileMode.Continuous;
                var contMesh = sr.SlicedMesh();
                var contUvs = contMesh.uv;
                float contMaxV = float.MinValue;
                foreach (var uv in contUvs)
                    if (uv.y > contMaxV) contMaxV = uv.y;
                float expectedTopEnd = ((102f - 36f) + 36f * (0.79f / ((39f + 36f) / 64f))) / 102f;
                Assert.InRange(contMaxV, expectedTopEnd - 1e-3f, expectedTopEnd + 1e-3f);
                Assert.True(contMaxV < 0.95f, "Continuous top border must be cut below full texture height");

                // 3. Control: Sliced also preserves full border UV spans when borders squeeze.
                sr.drawMode = SpriteDrawMode.Sliced;
                var slicedMesh = sr.SlicedMesh();
                float slicedMaxV = float.MinValue;
                foreach (var uv in slicedMesh.uv)
                    if (uv.y > slicedMaxV) slicedMaxV = uv.y;
                Assert.InRange(slicedMaxV, 1f - 1e-4f, 1f + 1e-4f);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }
    }
}
