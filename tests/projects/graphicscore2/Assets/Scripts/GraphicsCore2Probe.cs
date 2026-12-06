using System;
using System.Collections;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
#if UNITY_EDITOR
using UnityEditor;
#endif

public sealed class GraphicsCore2Probe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("GraphicsCore2Probe").AddComponent<GraphicsCore2Probe>();

    void Rec(string k, object v)
    {
        string text = v == null ? "<null>" : Convert.ToString(v, Inv);
        text = text.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":\"").Append(text).Append("\"}\n");
    }

    void RecNum(string k, float v)
    {
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":").Append(v.ToString("R", Inv)).Append("}\n");
    }

    void RecEx(string k, Action action)
    {
        try
        {
            action();
            Rec(k, "none");
        }
        catch (Exception ex)
        {
            Rec(k, ex.GetType().Name);
        }
    }

    static string FmtVec2s(Vector2[] uvs)
    {
        if (uvs == null) return "<null>";
        var sb = new StringBuilder();
        sb.Append(uvs.Length).Append(':');
        for (int i = 0; i < uvs.Length; i++)
        {
            if (i > 0) sb.Append(';');
            sb.Append(uvs[i].x.ToString("F4", Inv)).Append(',').Append(uvs[i].y.ToString("F4", Inv));
        }
        return sb.ToString();
    }

    static string FmtColor(Color c) =>
        string.Format(Inv, "{0:F3},{1:F3},{2:F3},{3:F3}", c.r, c.g, c.b, c.a);

    static Texture2D ReadRt(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        var cpu = new Texture2D(rt.width, rt.height, TextureFormat.RGBAFloat, false, true);
        try
        {
            RenderTexture.active = rt;
            cpu.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0, false);
            cpu.Apply(false, false);
            return cpu;
        }
        finally
        {
            RenderTexture.active = prev;
        }
    }

    static Mesh MakeQuad()
    {
        var m = new Mesh();
        m.vertices = new[]
        {
            new Vector3(0, 0, 0),
            new Vector3(1, 0, 0),
            new Vector3(1, 1, 0),
            new Vector3(0, 1, 0),
        };
        m.normals = new[]
        {
            Vector3.back, Vector3.back, Vector3.back, Vector3.back,
        };
        m.tangents = new[]
        {
            new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1),
        };
        m.uv = new[]
        {
            new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1),
        };
        m.colors32 = new[]
        {
            new Color32(10, 20, 30, 255),
            new Color32(40, 50, 60, 255),
            new Color32(70, 80, 90, 255),
            new Color32(100, 110, 120, 255),
        };
        m.boneWeights = new[]
        {
            new BoneWeight { boneIndex0 = 0, weight0 = 1f },
            new BoneWeight { boneIndex0 = 1, weight0 = 1f },
            new BoneWeight { boneIndex0 = 2, weight0 = 1f },
            new BoneWeight { boneIndex0 = 3, weight0 = 1f },
        };
        m.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        return m;
    }

    static Mesh MakeWeldedCube()
    {
        var m = new Mesh();
        m.vertices = new[]
        {
            new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(1, 1, 0), new Vector3(0, 1, 0),
            new Vector3(0, 0, 1), new Vector3(1, 0, 1), new Vector3(1, 1, 1), new Vector3(0, 1, 1),
        };
        m.triangles = new[]
        {
            0, 2, 1, 0, 3, 2, // -Z
            4, 5, 6, 4, 6, 7, // +Z
            0, 1, 5, 0, 5, 4, // -Y
            2, 3, 7, 2, 7, 6, // +Y
            0, 4, 7, 0, 7, 3, // -X
            1, 2, 6, 1, 6, 5, // +X
        };
        return m;
    }

    static Mesh MakeTwoSubmeshLShape()
    {
        var m = new Mesh();
        m.vertices = new[]
        {
            new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(1, 1, 0), new Vector3(0, 1, 0),
            new Vector3(0, 0, 1), new Vector3(0, 1, 1),
        };
        m.subMeshCount = 2;
        m.SetTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 0);
        m.SetTriangles(new[] { 0, 3, 5, 0, 5, 4 }, 1);
        return m;
    }

    IEnumerator Start()
    {
        yield return null;
        int code = 0;
        string dir = Environment.GetEnvironmentVariable("GRAPHICS_CORE2_OUT");
        try
        {
            RunEquirect();
#if UNITY_EDITOR
            RunUnwrapping();
#endif
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            if (string.IsNullOrEmpty(dir)) Debug.Log(m_Out.ToString());
            else
            {
                Directory.CreateDirectory(dir);
                File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            }
        }
        catch (Exception e)
        {
            Debug.LogError("graphicscore2 probe failed: " + e);
            code = 1;
        }
        finally
        {
#if UNITY_EDITOR
            if (!string.IsNullOrEmpty(dir))
                EditorApplication.Exit(code);
#else
            Application.Quit(code);
#endif
        }
    }

    void RunEquirect()
    {
        // Build a 16x16 Cube RenderTexture with distinct colors per face, plus a directional
        // quadrant on +Z so we verify horizontal & vertical orientation unambiguously.
        var cube = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGBFloat)
        {
            dimension = TextureDimension.Cube,
            filterMode = FilterMode.Point,
            wrapMode = TextureWrapMode.Clamp,
        };
        cube.Create();
        var eq = new RenderTexture(64, 32, 0, RenderTextureFormat.ARGBFloat)
        {
            filterMode = FilterMode.Point,
            wrapMode = TextureWrapMode.Clamp,
        };
        eq.Create();
        var eqStereo = new RenderTexture(64, 32, 0, RenderTextureFormat.ARGBFloat)
        {
            filterMode = FilterMode.Point,
            wrapMode = TextureWrapMode.Clamp,
        };
        eqStereo.Create();
        var nonCube = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBFloat);
        nonCube.Create();
        var marker = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32);
        marker.Create();

        // Colors per CubemapFace: +X Red, -X Green, +Y Blue, -Y Yellow, +Z Cyan, -Z Magenta
        Color[] faceColors =
        {
            new Color(1f, 0f, 0f, 1f), // PositiveX
            new Color(0f, 1f, 0f, 1f), // NegativeX
            new Color(0f, 0f, 1f, 1f), // PositiveY
            new Color(1f, 1f, 0f, 1f), // NegativeY
            new Color(0f, 1f, 1f, 1f), // PositiveZ
            new Color(1f, 0f, 1f, 1f), // NegativeZ
        };

        var prev = RenderTexture.active;
        try
        {
            for (int f = 0; f < 6; f++)
            {
                Graphics.SetRenderTarget(cube, 0, (CubemapFace)f);
                GL.Clear(false, true, faceColors[f]);
            }

            // Paint a distinct gradient texture onto +Z so we verify +X/+Y orientation on +Z.
            var grad = new Texture2D(16, 16, TextureFormat.RGBAFloat, false, true);
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 16; x++)
                    grad.SetPixel(x, y, new Color(x / 15f, y / 15f, 0.5f, 1f));
            grad.Apply(false, false);
            Graphics.CopyTexture(grad, 0, 0, cube, (int)CubemapFace.PositiveZ, 0);
            UnityEngine.Object.DestroyImmediate(grad);

            // Verify RenderTexture.active behavior across ConvertToEquirect.
            RenderTexture.active = marker;
            cube.ConvertToEquirect(eq, Camera.MonoOrStereoscopicEye.Mono);
            Rec("equirect.activePreserved", ReferenceEquals(RenderTexture.active, marker));
            Rec("equirect.activeIsEq", ReferenceEquals(RenderTexture.active, eq));
            Rec("equirect.activeIsNull", RenderTexture.active == null);

            var cpu = ReadRt(eq);
            try
            {
                // Sample azimuths along equator (y = 16 -> v ~ 0.5) and poles (y = 2, y = 29).
                int[] xs = { 0, 8, 16, 24, 32, 40, 48, 56 };
                foreach (int x in xs)
                {
                    Color c = cpu.GetPixel(x, 16);
                    RecNum($"equirect.mono.eq.x{x}.r", c.r);
                    RecNum($"equirect.mono.eq.x{x}.g", c.g);
                    RecNum($"equirect.mono.eq.x{x}.b", c.b);
                }
                // Poles and intermediate latitudes along x = 32 (center) and x = 0
                int[] ys = { 1, 8, 14, 18, 24, 30 };
                foreach (int y in ys)
                {
                    Color c = cpu.GetPixel(32, y);
                    RecNum($"equirect.mono.meridian.y{y}.r", c.r);
                    RecNum($"equirect.mono.meridian.y{y}.g", c.g);
                    RecNum($"equirect.mono.meridian.y{y}.b", c.b);
                }
                // Off-center samples on +Z face to verify horizontal and vertical direction
                Color zLeft = cpu.GetPixel(28, 16);
                Color zRight = cpu.GetPixel(36, 16);
                Color zLow = cpu.GetPixel(32, 13);
                Color zHigh = cpu.GetPixel(32, 19);
                RecNum("equirect.mono.zLeft.r", zLeft.r);
                RecNum("equirect.mono.zRight.r", zRight.r);
                RecNum("equirect.mono.zLow.g", zLow.g);
                RecNum("equirect.mono.zHigh.g", zHigh.g);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(cpu);
            }

            // Stereo eyes: paint solid white for Left and solid orange for Right onto eqStereo.
            var cubeL = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBFloat) { dimension = TextureDimension.Cube };
            cubeL.Create();
            var cubeR = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBFloat) { dimension = TextureDimension.Cube };
            cubeR.Create();
            for (int f = 0; f < 6; f++)
            {
                Graphics.SetRenderTarget(cubeL, 0, (CubemapFace)f);
                GL.Clear(false, true, new Color(0.25f, 0.5f, 0.75f, 1f));
                Graphics.SetRenderTarget(cubeR, 0, (CubemapFace)f);
                GL.Clear(false, true, new Color(0.9f, 0.3f, 0.1f, 1f));
            }
            Graphics.SetRenderTarget(eqStereo);
            GL.Clear(false, true, Color.black);
            cubeL.ConvertToEquirect(eqStereo, Camera.MonoOrStereoscopicEye.Left);
            cubeR.ConvertToEquirect(eqStereo, Camera.MonoOrStereoscopicEye.Right);
            var cpuStereo = ReadRt(eqStereo);
            try
            {
                // y = 8 (bottom half) vs y = 24 (top half)
                Color bot = cpuStereo.GetPixel(32, 8);
                Color top = cpuStereo.GetPixel(32, 24);
                RecNum("equirect.stereo.bot.r", bot.r);
                RecNum("equirect.stereo.bot.g", bot.g);
                RecNum("equirect.stereo.bot.b", bot.b);
                RecNum("equirect.stereo.top.r", top.r);
                RecNum("equirect.stereo.top.g", top.g);
                RecNum("equirect.stereo.top.b", top.b);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(cpuStereo);
                UnityEngine.Object.DestroyImmediate(cubeL);
                UnityEngine.Object.DestroyImmediate(cubeR);
            }

            // Odd-height stereo target (16x33): check boundary rows y=15, 16, 17
            var eqOdd = new RenderTexture(16, 33, 0, RenderTextureFormat.ARGBFloat);
            var oddCubeL = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBFloat) { dimension = TextureDimension.Cube };
            var oddCubeR = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGBFloat) { dimension = TextureDimension.Cube };
            try
            {
                eqOdd.Create();
                oddCubeL.Create();
                oddCubeR.Create();
                for (int f = 0; f < 6; f++)
                {
                    Graphics.SetRenderTarget(oddCubeL, 0, (CubemapFace)f);
                    GL.Clear(false, true, new Color(0.25f, 0.5f, 0.75f, 1f));
                    Graphics.SetRenderTarget(oddCubeR, 0, (CubemapFace)f);
                    GL.Clear(false, true, new Color(0.9f, 0.3f, 0.1f, 1f));
                }
                Graphics.SetRenderTarget(eqOdd);
                GL.Clear(false, true, Color.black);
                oddCubeL.ConvertToEquirect(eqOdd, Camera.MonoOrStereoscopicEye.Left);
                oddCubeR.ConvertToEquirect(eqOdd, Camera.MonoOrStereoscopicEye.Right);
                var cpuOdd = ReadRt(eqOdd);
                try
                {
                    foreach (int y in new[] { 15, 16, 17 })
                    {
                        Color c = cpuOdd.GetPixel(8, y);
                        RecNum($"equirect.oddStereo.y{y}.r", c.r);
                        RecNum($"equirect.oddStereo.y{y}.g", c.g);
                    }
                }
                finally { UnityEngine.Object.DestroyImmediate(cpuOdd); }
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(eqOdd);
                UnityEngine.Object.DestroyImmediate(oddCubeL);
                UnityEngine.Object.DestroyImmediate(oddCubeR);
            }

            // Uncreated source cubemap + uncreated destination equirect
            var lazySrc = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
            var lazyDstForSrc = new RenderTexture(16, 8, 0, RenderTextureFormat.ARGB32);
            try
            {
                Rec("equirect.lazySrc.before", lazySrc.IsCreated());
                RecEx("equirect.lazySrc.call", () => lazySrc.ConvertToEquirect(lazyDstForSrc));
                Rec("equirect.lazySrc.after", lazySrc.IsCreated());
                Rec("equirect.lazySrc.dstAfter", lazyDstForSrc.IsCreated());
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(lazySrc);
                UnityEngine.Object.DestroyImmediate(lazyDstForSrc);
            }

            // Uncreated destination auto-creation check
            var lazyEq = new RenderTexture(16, 8, 0, RenderTextureFormat.ARGB32);
            try
            {
                bool createdBefore = lazyEq.IsCreated();
                cube.ConvertToEquirect(lazyEq);
                Rec("equirect.lazy.before", createdBefore);
                Rec("equirect.lazy.after", lazyEq.IsCreated());
            }
            finally
            {
                RenderTexture.active = prev;
                UnityEngine.Object.DestroyImmediate(lazyEq);
            }

            // Error cases
            RecEx("equirect.err.nullDest", () => cube.ConvertToEquirect(null));
            RecEx("equirect.err.srcNotCube", () => nonCube.ConvertToEquirect(eq));
            RecEx("equirect.err.destIsCube", () => cube.ConvertToEquirect(cube));
        }
        finally
        {
            RenderTexture.active = prev;
            UnityEngine.Object.DestroyImmediate(cube);
            UnityEngine.Object.DestroyImmediate(eq);
            UnityEngine.Object.DestroyImmediate(eqStereo);
            UnityEngine.Object.DestroyImmediate(nonCube);
            UnityEngine.Object.DestroyImmediate(marker);
        }
    }

#if UNITY_EDITOR
    void RunUnwrapping()
    {
        // 1. UnwrapParam.SetDefaults
        UnwrapParam def = default;
        def.angleError = 99f;
        def.areaError = 99f;
        def.hardAngle = 99f;
        def.packMargin = 99f;
        UnwrapParam.SetDefaults(out def);
        RecNum("unwrap.def.angleError", def.angleError);
        RecNum("unwrap.def.areaError", def.areaError);
        RecNum("unwrap.def.hardAngle", def.hardAngle);
        RecNum("unwrap.def.packMargin", def.packMargin);
        var rvField = typeof(UnwrapParam).GetField("recollectVertices", BindingFlags.Instance | BindingFlags.NonPublic);
        Rec("unwrap.def.recollectVertices", rvField != null ? rvField.GetValue(def) : "<missing>");

        // 2. Error / empty cases
        RecEx("unwrap.gen.nullMesh", () => Unwrapping.GeneratePerTriangleUV(null));
        RecEx("unwrap.sec.nullMesh", () => Unwrapping.GenerateSecondaryUVSet(null));
        var empty = new Mesh();
        try
        {
            RecEx("unwrap.gen.empty", () =>
            {
                var emptyUvs = Unwrapping.GeneratePerTriangleUV(empty);
                Rec("unwrap.gen.emptyLen", emptyUvs == null ? -1 : emptyUvs.Length);
            });
            RecEx("unwrap.sec.empty", () =>
            {
                Rec("unwrap.sec.emptyRet", Unwrapping.GenerateSecondaryUVSet(empty));
            });
        }
        finally { UnityEngine.Object.DestroyImmediate(empty); }

        // 3. Quad per-triangle UV + GenerateSecondaryUVSet
        var quad = MakeQuad();
        try
        {
            var quadUvs = Unwrapping.GeneratePerTriangleUV(quad);
            Rec("unwrap.quad.len", quadUvs.Length);
            for (int i = 0; i < quadUvs.Length; i++)
            {
                RecNum($"unwrap.quad.u{i}", quadUvs[i].x);
                RecNum($"unwrap.quad.v{i}", quadUvs[i].y);
            }

            // Custom packMargin
            UnwrapParam custom = def;
            custom.packMargin = 0.05f;
            var customUvs = Unwrapping.GeneratePerTriangleUV(quad, custom);
            Rec("unwrap.quadCustom.len", customUvs.Length);
            RecNum("unwrap.quadCustom.u0", customUvs[0].x);
            RecNum("unwrap.quadCustom.v0", customUvs[0].y);
            RecNum("unwrap.quadCustom.u2", customUvs[2].x);
            RecNum("unwrap.quadCustom.v2", customUvs[2].y);

            // SetPerTriangleUV2 with shared UV2s (no seams -> should NOT split vertices!)
            var shared = new[]
            {
                new Vector2(0.1f, 0.2f), new Vector2(0.9f, 0.2f), new Vector2(0.9f, 0.8f),
                new Vector2(0.1f, 0.2f), new Vector2(0.9f, 0.8f), new Vector2(0.1f, 0.8f),
            };
            bool okShared = MeshUtility.SetPerTriangleUV2(quad, shared);
            Rec("setuv2.shared.ret", okShared);
            Rec("setuv2.shared.vcount", quad.vertexCount);
            Rec("setuv2.shared.uv2len", quad.uv2.Length);
            Rec("setuv2.shared.colorsPreserved", quad.colors32.Length == quad.vertexCount && quad.colors32[1].r == 40);
            Rec("setuv2.shared.uv0Preserved", quad.uv.Length == quad.vertexCount && Mathf.Approximately(quad.uv[2].x, 1f));

            // SetPerTriangleUV2 with seam along shared diagonal (v0 and v2 get different UV2s in tri 0 vs tri 1 -> MUST split!)
            var split = new[]
            {
                new Vector2(0.0f, 0.0f), new Vector2(0.4f, 0.0f), new Vector2(0.4f, 0.4f),
                new Vector2(0.6f, 0.6f), new Vector2(1.0f, 1.0f), new Vector2(0.6f, 1.0f),
            };
            bool okSplit = MeshUtility.SetPerTriangleUV2(quad, split);
            Rec("setuv2.split.ret", okSplit);
            Rec("setuv2.split.vcount", quad.vertexCount);
            Rec("setuv2.split.trilen", quad.triangles.Length);
            Rec("setuv2.split.uv2len", quad.uv2.Length);
            Rec("setuv2.split.colorsLen", quad.colors32.Length);
            Rec("setuv2.split.normalsLen", quad.normals.Length);
            Rec("setuv2.split.tangentsLen", quad.tangents.Length);
            Rec("setuv2.split.uv0Len", quad.uv.Length);
            Rec("setuv2.split.boneWeightsLen", quad.boneWeights.Length);
            // Verify each triangle corner has its requested UV2
            var tris = quad.triangles;
            var uv2 = quad.uv2;
            bool allMatch = tris.Length == 6;
            for (int i = 0; i < 6 && allMatch; i++)
                if (Vector2.Distance(uv2[tris[i]], split[i]) > 1e-5f) allMatch = false;
            Rec("setuv2.split.cornersMatch", allMatch);
            Rec("setuv2.split.bone0Match", quad.boneWeights.Length == quad.vertexCount && quad.boneWeights[tris[0]].boneIndex0 == 0 && quad.boneWeights[tris[3]].boneIndex0 == 0);

            // SetPerTriangleUV2 error cases
            RecEx("setuv2.err.nullMesh", () => MeshUtility.SetPerTriangleUV2(null, shared));
            RecEx("setuv2.err.nullUvs", () => Rec("setuv2.err.nullUvsRet", MeshUtility.SetPerTriangleUV2(quad, null)));
            Rec("setuv2.err.wrongLen", MeshUtility.SetPerTriangleUV2(quad, new Vector2[3]));
        }
        finally { UnityEngine.Object.DestroyImmediate(quad); }

        // 4. Welded 8-vertex cube -> GenerateSecondaryUVSet splits seam vertices!
        var cube = MakeWeldedCube();
        try
        {
            var cubeUvs = Unwrapping.GeneratePerTriangleUV(cube);
            Rec("unwrap.cube.len", cubeUvs.Length);
            bool secOk = Unwrapping.GenerateSecondaryUVSet(cube);
            Rec("unwrap.cube.secRet", secOk);
            Rec("unwrap.cube.vcountAfter", cube.vertexCount);
            Rec("unwrap.cube.uv2len", cube.uv2.Length);
            Rec("unwrap.cube.trilen", cube.triangles.Length);
            // Verify every UV2 in [0, 1]
            bool inRange = cube.uv2.Length == cube.vertexCount;
            foreach (var p in cube.uv2)
                if (p.x < -1e-4f || p.x > 1.0001f || p.y < -1e-4f || p.y > 1.0001f) inRange = false;
            Rec("unwrap.cube.inRange", inRange);

            // 2-arg GenerateSecondaryUVSet with custom packMargin
            UnwrapParam customCube = def;
            customCube.packMargin = 0.05f;
            bool secCustomOk = Unwrapping.GenerateSecondaryUVSet(cube, customCube);
            Rec("unwrap.cubeCustom.secRet", secCustomOk);
            Rec("unwrap.cubeCustom.vcountAfter", cube.vertexCount);
            Rec("unwrap.cubeCustom.uv2len", cube.uv2.Length);
        }
        finally { UnityEngine.Object.DestroyImmediate(cube); }

        // 5. Multi-submesh mesh -> preserves subMeshCount and triangle counts per submesh
        var multi = MakeTwoSubmeshLShape();
        try
        {
            var multiUvs = Unwrapping.GeneratePerTriangleUV(multi);
            Rec("unwrap.multi.len", multiUvs.Length);
            bool ok = Unwrapping.GenerateSecondaryUVSet(multi);
            Rec("unwrap.multi.secRet", ok);
            Rec("unwrap.multi.subMeshCount", multi.subMeshCount);
            Rec("unwrap.multi.sub0Len", multi.GetTriangles(0).Length);
            Rec("unwrap.multi.sub1Len", multi.GetTriangles(1).Length);
            Rec("unwrap.multi.vcountAfter", multi.vertexCount);
        }
        finally { UnityEngine.Object.DestroyImmediate(multi); }

        // 6. Degenerate (collinear) triangle mesh
        var degen = new Mesh();
        try
        {
            degen.vertices = new[] { Vector3.zero, Vector3.right, new Vector3(2f, 0f, 0f) };
            degen.triangles = new[] { 0, 1, 2 };
            RecEx("unwrap.degen.gen", () =>
            {
                var degenUvs = Unwrapping.GeneratePerTriangleUV(degen);
                Rec("unwrap.degen.isNull", degenUvs == null);
                Rec("unwrap.degen.len", degenUvs == null ? -1 : degenUvs.Length);
                if (degenUvs != null && degenUvs.Length >= 3)
                {
                    for (int i = 0; i < 3; i++)
                    {
                        RecNum($"unwrap.degen.uv{i}.x", degenUvs[i].x);
                        RecNum($"unwrap.degen.uv{i}.y", degenUvs[i].y);
                    }
                }
            });
            RecEx("unwrap.degen.sec", () =>
            {
                Rec("unwrap.degen.secRet", Unwrapping.GenerateSecondaryUVSet(degen));
            });
        }
        finally { UnityEngine.Object.DestroyImmediate(degen); }

        // 7. Non-triangle topology (Lines) & non-readable mesh
        var lines = new Mesh();
        try
        {
            lines.vertices = new[] { Vector3.zero, Vector3.right };
            lines.SetIndices(new[] { 0, 1 }, MeshTopology.Lines, 0);
            RecEx("unwrap.lines.gen", () =>
            {
                var uvs = Unwrapping.GeneratePerTriangleUV(lines);
                Rec("unwrap.lines.len", uvs == null ? -1 : uvs.Length);
            });
        }
        finally { UnityEngine.Object.DestroyImmediate(lines); }

        var nonRead = MakeQuad();
        try
        {
            nonRead.UploadMeshData(true);
            Rec("unwrap.nonRead.isReadable", nonRead.isReadable);
            Vector2[] nonReadUvs = null;
            RecEx("unwrap.nonRead.gen", () =>
            {
                nonReadUvs = Unwrapping.GeneratePerTriangleUV(nonRead);
                Rec("unwrap.nonRead.len", nonReadUvs == null ? -1 : nonReadUvs.Length);
            });
            RecEx("unwrap.nonRead.setuv2", () =>
            {
                bool ok = MeshUtility.SetPerTriangleUV2(nonRead, nonReadUvs);
                Rec("unwrap.nonRead.setuv2Ret", ok);
            });
            RecEx("unwrap.nonRead.sec", () =>
            {
                bool ok = Unwrapping.GenerateSecondaryUVSet(nonRead);
                Rec("unwrap.nonRead.secRet", ok);
            });
        }
        finally { UnityEngine.Object.DestroyImmediate(nonRead); }

        // 8. Unreferenced far-outlier vertex (check whether extent scaling ignores or includes it)
        var farMesh = new Mesh();
        try
        {
            farMesh.vertices = new[]
            {
                new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f),
                new Vector3(1f, 1f, 0f), new Vector3(0f, 1f, 0f),
                new Vector3(1e8f, 0f, 0f),
            };
            farMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            RecEx("unwrap.unused.far", () =>
            {
                var uvs = Unwrapping.GeneratePerTriangleUV(farMesh);
                Rec("unwrap.unused.far.len", uvs.Length);
                RecNum("unwrap.unused.far.uv0.x", uvs[0].x);
                RecNum("unwrap.unused.far.uv0.y", uvs[0].y);
                RecNum("unwrap.unused.far.uv2.x", uvs[2].x);
                RecNum("unwrap.unused.far.uv2.y", uvs[2].y);
            });
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(farMesh);
        }

        // 8b. Equal-sized mirror-symmetric charts (packing order control under default UnwrapParam)
        var mirrorCharts = new Mesh();
        try
        {
            mirrorCharts.vertices = new[]
            {
                new Vector3(0.2f, 0.1f, 0.0f),
                new Vector3(0.25f, 0.15f, 0.05f),
                new Vector3(0.35f, 0.95f, 0.45f),
                new Vector3(-0.2f, 0.1f, 0.0f),
                new Vector3(-0.35f, 0.95f, 0.45f),
                new Vector3(-0.25f, 0.15f, 0.05f),
            };
            mirrorCharts.triangles = new[] { 0, 1, 2, 3, 4, 5 };
            var uvs = Unwrapping.GeneratePerTriangleUV(mirrorCharts);
            Rec("unwrap.mirrorCharts.len", uvs.Length);
            for (int i = 0; i < uvs.Length; i++)
            {
                RecNum($"unwrap.mirrorCharts.uv{i}.x", uvs[i].x);
                RecNum($"unwrap.mirrorCharts.uv{i}.y", uvs[i].y);
            }
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(mirrorCharts);
        }

        // 9. Unreferenced vertex handling in SetPerTriangleUV2 (shared vs split)
        var unusedShared = new Mesh();
        var unusedSplit = new Mesh();
        try
        {
            var fiveVerts = new[]
            {
                new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f),
                new Vector3(1f, 1f, 0f), new Vector3(0f, 1f, 0f),
                new Vector3(9f, 9f, 0f), // unreferenced
            };
            unusedShared.vertices = fiveVerts;
            unusedShared.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            var shUvs = new[]
            {
                new Vector2(0.1f, 0.1f), new Vector2(0.9f, 0.1f), new Vector2(0.9f, 0.9f),
                new Vector2(0.1f, 0.1f), new Vector2(0.9f, 0.9f), new Vector2(0.1f, 0.9f),
            };
            Rec("setuv2.unusedShared.ret", MeshUtility.SetPerTriangleUV2(unusedShared, shUvs));
            Rec("setuv2.unusedShared.vcount", unusedShared.vertexCount);

            unusedSplit.vertices = fiveVerts;
            unusedSplit.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            var spUvs = new[]
            {
                new Vector2(0.0f, 0.0f), new Vector2(0.4f, 0.0f), new Vector2(0.4f, 0.4f),
                new Vector2(0.6f, 0.6f), new Vector2(1.0f, 1.0f), new Vector2(0.6f, 1.0f),
            };
            Rec("setuv2.unusedSplit.ret", MeshUtility.SetPerTriangleUV2(unusedSplit, spUvs));
            Rec("setuv2.unusedSplit.vcount", unusedSplit.vertexCount);
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(unusedShared);
            UnityEngine.Object.DestroyImmediate(unusedSplit);
        }

        // 10. UInt16 65536/65537 vertex-limit boundary & UInt32 control (all vertices referenced)
        Mesh MakeReferencedSplitMesh(int vertCount, int splitCount, IndexFormat fmt, out Vector2[] uvs)
        {
            var m = new Mesh { indexFormat = fmt };
            var verts = new Vector3[vertCount];
            for (int i = 0; i < vertCount; i++) verts[i] = new Vector3(i & 255, i >> 8, 0f);
            m.vertices = verts;
            int baseTris = (vertCount + 2) / 3;
            var tris = new int[(baseTris + 1) * 3];
            for (int t = 0; t < baseTris; t++)
            {
                int a = Math.Min(t * 3, vertCount - 1);
                int b = Math.Min(t * 3 + 1, vertCount - 1);
                int c = Math.Min(t * 3 + 2, vertCount - 1);
                tris[t * 3] = a;
                tris[t * 3 + 1] = b;
                tris[t * 3 + 2] = c;
            }
            // Extra triangle reusing (0, 1, 2) with distinct UVs on first splitCount corners
            int last = baseTris * 3;
            tris[last] = 0; tris[last + 1] = 1; tris[last + 2] = 2;
            m.triangles = tris;
            uvs = new Vector2[tris.Length];
            for (int i = 0; i < tris.Length; i++) uvs[i] = new Vector2(0.1f, 0.2f);
            for (int s = 0; s < splitCount; s++) uvs[last + s] = new Vector2(0.9f, 0.8f);
            return m;
        }
        // 65535 + 1 = 65536 (max 16-bit vertex count), 65535 + 2 = 65537 (exceeds 16-bit!)
        var u16Fit = MakeReferencedSplitMesh(65535, 1, IndexFormat.UInt16, out var u16FitUvs);
        var u16Over = MakeReferencedSplitMesh(65535, 2, IndexFormat.UInt16, out var u16OverUvs);
        var u32Over = MakeReferencedSplitMesh(65535, 2, IndexFormat.UInt32, out var u32OverUvs);
        try
        {
            bool fitOk = MeshUtility.SetPerTriangleUV2(u16Fit, u16FitUvs);
            Rec("setuv2.u16.fit65536.ret", fitOk);
            Rec("setuv2.u16.fit65536.vcount", u16Fit.vertexCount);
            Rec("setuv2.u16.fit65536.fmt", u16Fit.indexFormat.ToString());

            bool overOk = MeshUtility.SetPerTriangleUV2(u16Over, u16OverUvs);
            Rec("setuv2.u16.over65537.ret", overOk);
            Rec("setuv2.u16.over65537.vcount", u16Over.vertexCount);
            Rec("setuv2.u16.over65537.fmt", u16Over.indexFormat.ToString());
            Rec("setuv2.u16.over65537.uv2len", u16Over.uv2.Length);

            bool u32Ok = MeshUtility.SetPerTriangleUV2(u32Over, u32OverUvs);
            Rec("setuv2.u32.over65537.ret", u32Ok);
            Rec("setuv2.u32.over65537.vcount", u32Over.vertexCount);
            Rec("setuv2.u32.over65537.fmt", u32Over.indexFormat.ToString());
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(u16Fit);
            UnityEngine.Object.DestroyImmediate(u16Over);
            UnityEngine.Object.DestroyImmediate(u32Over);
        }

        // 11. HDR vertex colors across seam split
        var hdrQuad = MakeQuad();
        try
        {
            hdrQuad.colors = new[]
            {
                new Color(2f, 0.5f, 0f, 1f), new Color(3f, 0.25f, 0f, 1f),
                new Color(4f, 0.75f, 0f, 1f), new Color(5f, 1f, 0f, 1f),
            };
            var split = new[]
            {
                new Vector2(0.0f, 0.0f), new Vector2(0.4f, 0.0f), new Vector2(0.4f, 0.4f),
                new Vector2(0.6f, 0.6f), new Vector2(1.0f, 1.0f), new Vector2(0.6f, 1.0f),
            };
            bool hdrOk = MeshUtility.SetPerTriangleUV2(hdrQuad, split);
            Rec("setuv2.hdr.ret", hdrOk);
            Rec("setuv2.hdr.vcount", hdrQuad.vertexCount);
            RecNum("setuv2.hdr.c0.r", hdrQuad.colors[0].r);
            RecNum("setuv2.hdr.c4.r", hdrQuad.colors[hdrQuad.triangles[3]].r);
        }
        finally { UnityEngine.Object.DestroyImmediate(hdrQuad); }
    }
#endif
}
