using System;
using System.Buffers;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Experimental.Rendering;
using System.Runtime.InteropServices;
using System.Text;

namespace Unbound.Runtime
{
    internal static partial class FrameBuilder
    {
        /// <summary>Whether <paramref name="material"/> qualifies as a background/skybox material
        /// (renderQueue &lt;= Background, RenderType=Background, PreviewType=Skybox, or shader name
        /// containing "Skybox"), matching Unity 6000.0.71f1.</summary>
        internal static bool IsBackgroundSkyboxMaterial(Material material)
        {
            if (material == null) return false;
            if (material.SilentRenderQueue() <= 1000) return true;
            if (string.Equals(material.SilentSubShaderTag("RenderType"), "Background", StringComparison.Ordinal))
                return true;
            if (string.Equals(material.SilentSubShaderTag("PreviewType"), "Skybox", StringComparison.Ordinal))
                return true;
            var shader = material.shader;
            return shader != null && shader.name != null && shader.name.Contains("Skybox", StringComparison.Ordinal);
        }

        /// <summary>Returns the active pass count of <paramref name="material"/> without emitting
        /// stub warnings, and whether the skybox should be drawn as a 6-face cube (one pass per
        /// face) rather than the skybox sphere mesh.</summary>
        internal static bool UseSixFaceSkybox(Material material, out int passCount)
        {
            passCount = 0;
            if (material == null) return false;
            var shader = material.shader;
            if (shader == null) return false;
            var active = shader.ActiveSubShader(null, null);
            passCount = active != null
                ? active.Passes.Count
                : Unbound.Runtime.ShaderPassInfo.Of(shader)?.Passes.Count ?? 1;
            return passCount == 6 && IsBackgroundSkyboxMaterial(material);
        }

        /// <summary>Whether pass <paramref name="pass"/> of a non-6-face skybox shader is eligible
        /// to draw in the skybox pass (untagged, Always, Vertex, or ForwardBase LightMode).</summary>
        internal static bool IsSkyboxPassEligible(Shader shader, int pass)
        {
            if (shader == null) return false;
            return IsSkyboxPassEligible(shader.ActiveSubShader(null, null), Unbound.Runtime.ShaderPassInfo.Of(shader), pass);
        }

        static bool IsSkyboxPassEligible(Unbound.Runtime.ShaderDeclarations.SubShader active, Unbound.Runtime.ShaderPassInfo info, int pass)
        {
            string lightMode = null;
            if (active != null && (uint)pass < (uint)active.Passes.Count)
            {
                active.Passes[pass].TryGetValue("LightMode", out lightMode);
            }
            else if (info != null && (uint)pass < (uint)info.Passes.Count)
            {
                info.Passes[pass].Tags?.TryGetValue("LightMode", out lightMode);
            }
            return string.IsNullOrEmpty(lightMode)
                || string.Equals(lightMode, "Always", StringComparison.OrdinalIgnoreCase)
                || string.Equals(lightMode, "Vertex", StringComparison.OrdinalIgnoreCase)
                || string.Equals(lightMode, "ForwardBase", StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>Builds the skybox projection matrix with infinite-far depth mapping so perspective
        /// skies render at the far plane without clipping corners or occluding scene geometry.
        /// Orthographic cameras start from identity (keeping m00=1, m11=1, m33=1 regardless of
        /// aspect or custom projection), matching Unity 6000.0.71f1 (tests/projects/skybox6sided
        /// ortho.far1.*, ortho.wide.*, srp.customMatrices.orthoCam.*).</summary>
        internal static Matrix4x4 BuildSkyboxProjection(Camera camera, in Matrix4x4 currentProjection)
        {
            Matrix4x4 skyProj;
            if (camera.orthographic)
            {
                skyProj = Matrix4x4.identity;
            }
            else
            {
                skyProj = (currentProjection.m00 == 0f && currentProjection.m11 == 0f)
                    ? camera.projectionMatrix
                    : currentProjection;
            }
            float skyNear = MathF.Max(camera.nearClipPlane, 1e-4f) * 0.01f;
            skyProj.m20 = 0f;
            skyProj.m21 = 0f;
            skyProj.m22 = -1f;
            skyProj.m23 = -2f * skyNear;
            skyProj.m30 = 0f;
            skyProj.m31 = 0f;
            skyProj.m32 = -1f;
            if (!camera.orthographic) skyProj.m33 = 0f;
            return skyProj;
        }

        /// <summary>The sky the camera sees (its Skybox's, else RenderSettings.skybox). Background
        /// materials with 6 passes (such as Skybox/6 Sided) draw one face of a unit cube per pass
        /// (0=+Z, 1=-Z, 2=+X, 3=-X, 4=+Y, 5=-Y); other skybox materials draw on the subdivided sky
        /// sphere (<see cref="SkyboxTriangles"/>). Non-stereo skybox draws keep the active device
        /// view matrix and apply <paramref name="customProjection"/> when non-orthographic
        /// (tests/projects/skybox6sided srp.customMatrices.*).</summary>
        internal static void DrawSkybox(Camera camera, Matrix4x4? customView = null, Matrix4x4? customProjection = null)
        {
            var material = Skybox.Of(camera);
            if (material == null || camera == null) return;
            bool sixFace = UseSixFaceSkybox(material, out int passCount);
            var saved = GfxStream.Current;
            var skyView = saved.View;
            var skyProj = BuildSkyboxProjection(camera, customProjection ?? saved.Projection);
            float radius = MathF.Max(camera.farClipPlane, 1f) * 10f;
            var model = Matrix4x4.TRS(camera.transform.position, Quaternion.identity, new Vector3(radius, radius, radius));
            ulong materialHandle = material.Sync();
            var skyProps = SkyboxLightProperties(camera, material);
            GfxStream.Camera(skyView, skyProj, saved.Flags);
            try
            {
                if (sixFace)
                {
                    var cube = s_SkyboxCubeMesh ??= SkyboxCubeMesh();
                    ulong meshHandle = cube.Sync();
                    for (int face = 0; face < 6; face++)
                    {
                        Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(cube, face);
                        GfxStream.Draw(meshHandle, face, materialHandle, face, model, Color.white,
                            properties: skyProps);
                    }
                }
                else
                {
                    var mesh = s_SkyboxMesh ??= SkyboxMesh();
                    ulong meshHandle = mesh.Sync();
                    if (passCount <= 1)
                    {
                        Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(mesh, 0);
                        GfxStream.Draw(meshHandle, 0, materialHandle, 0, model, Color.white,
                            properties: skyProps);
                    }
                    else
                    {
                        var shader = material.shader;
                        var active = shader?.ActiveSubShader(null, null);
                        var info = active == null && shader != null ? Unbound.Runtime.ShaderPassInfo.Of(shader) : null;
                        for (int pass = 0; pass < passCount; pass++)
                        {
                            if (!IsSkyboxPassEligible(active, info, pass)) continue;
                            Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(mesh, 0);
                            GfxStream.Draw(meshHandle, 0, materialHandle, pass, model, Color.white,
                                properties: skyProps);
                        }
                    }
                }
            }
            finally
            {
                GfxStream.Camera(saved.View, saved.Projection, saved.Flags, saved.NearClip, saved.FarClip, saved.HasClipPlanes);
            }
        }

        internal static Dictionary<int, object> SkyboxLightProperties(Camera camera, Material material)
        {
            // The sky's sun is RenderSettings.sun (SkySun), under the built-in pipeline and a
            // render pipeline alike, which need not be the main light the globals hold: without
            // one, the direction (0, 0, -1) and no colour (tests/projects/rendersettingssun,
            // tests/projects/urpsunscenes). During deferred automatic skybox baking, use the
            // scene-load serialized sun snapshot so runtime-spawned directional lights do not
            // alter the baked environment.
            Vector3 toSun;
            Vector4 color;
            if (LightingGlobals.s_AutoSkyboxSunOverride is { } sunOverride)
            {
                toSun = sunOverride.HasSun ? sunOverride.ToSun : LightingGlobals.SkyWithoutSun;
                color = !sunOverride.HasSun || (camera.m_EnvironmentCapture && Compat.SkyAmbientWithoutLightColor)
                    ? Vector4.zero
                    : (Vector4)(QualitySettings.activeColorSpace == ColorSpace.Linear
                        ? sunOverride.LinearFinalColor
                        : sunOverride.GammaFinalColor);
            }
            else
            {
                var sun = LightingGlobals.SkySun();
                toSun = sun != null ? -sun.transform.forward : LightingGlobals.SkyWithoutSun;
                // The ambient projection leaves out the light's colour, whatever the sky's shader
                // (Compat.SkyAmbientWithoutLightColor).
                color = sun == null || (camera.m_EnvironmentCapture && Compat.SkyAmbientWithoutLightColor)
                    ? Vector4.zero
                    : (Vector4)sun.FinalColor(QualitySettings.activeColorSpace == ColorSpace.Linear);
            }
            SetSkyVector(s_WorldSpaceLightPos0Id, new Vector4(toSun.x, toSun.y, toSun.z, 0f));
            SetSkyVector(s_LightColor0Id, color);
            return s_SkyLight;
        }

        /// <summary>Boxes a sky vector again only when it changed.</summary>
        static void SetSkyVector(int id, Vector4 value)
        {
            if (s_SkyLight.TryGetValue(id, out var held) && held is Vector4 old && old.Equals(value)) return;
            s_SkyLight[id] = value;
        }

        /// <summary>The middle of two points of the unit sphere, on the sphere.</summary>
        static Vector3 SkyMiddle(Vector3 a, Vector3 b)
        {
            float x = a.x * 0.5f + b.x * 0.5f, y = a.y * 0.5f + b.y * 0.5f, z = a.z * 0.5f + b.z * 0.5f;
            float length = Mathf.Sqrt(x * x + y * y + z * z);
            return new Vector3(x / length, y / length, z / length);
        }

        static float SkyDistance(Vector3 a, Vector3 b)
        {
            float x = a.x - b.x, y = a.y - b.y, z = a.z - b.z;
            return x * x + y * y + z * z;
        }

        /// <summary>The sky mesh's triangles, three points each: an octahedron whose triangles
        /// are split in four three times, edge midpoints pushed onto the unit sphere, then
        /// twice more near the horizon, where a triangle with no corner higher or lower than a
        /// limit (a half, then a quarter) is cut across the two edges that climb most into a
        /// triangle and a quadrilateral, the latter halved along its shorter diagonal. The
        /// procedural sky computes its colours per vertex: the mesh shows in what it draws
        /// (matches the Unity 6000.0.71f1 Editor: tests/projects/bakedbuffers sky, the faces a
        /// bake takes; every vertex a camera's sky shows in tests/projects/urp `sky-mesh.jsonl`
        /// is one of the mesh's).</summary>
        internal static List<Vector3> SkyboxTriangles()
        {
            var points = new List<Vector3>(s_SkyOctahedron);
            for (int pass = 0; pass < 3; pass++)
            {
                var old = points;
                points = new List<Vector3>(old.Count * 4);
                for (int t = 0; t < old.Count; t += 3)
                {
                    Vector3 a = old[t], b = old[t + 1], c = old[t + 2];
                    Vector3 ab = SkyMiddle(a, b), bc = SkyMiddle(b, c), ca = SkyMiddle(a, c);
                    points.AddRange(new[] { a, ab, ca, ab, b, bc, bc, ca, ab, c, ca, bc });
                }
            }
            for (int pass = 0; pass < 2; pass++)
            {
                float limit = pass == 0 ? 0.5f : 0.25f;
                var old = points;
                points = new List<Vector3>(old.Count * 2);
                for (int t = 0; t < old.Count; t += 3)
                {
                    Vector3 a = old[t], b = old[t + 1], c = old[t + 2];
                    if (Mathf.Max(Mathf.Max(Mathf.Abs(a.y), Mathf.Abs(b.y)), Mathf.Abs(c.y)) > limit)
                    {
                        points.Add(a); points.Add(b); points.Add(c);
                        continue;
                    }
                    // The corner opposite the edge that climbs least stays whole.
                    float ab = Mathf.Abs(b.y - a.y), bc = Mathf.Abs(b.y - c.y), ca = Mathf.Abs(c.y - a.y);
                    Vector3 apex, first, second;
                    if (bc > ab && ca > ab) (apex, first, second) = (c, a, b);
                    else if (ab > bc && ca > bc) (apex, first, second) = (a, b, c);
                    else (apex, first, second) = (b, c, a);
                    Vector3 m1 = SkyMiddle(apex, first), m2 = SkyMiddle(apex, second);
                    points.Add(apex); points.Add(m1); points.Add(m2);
                    if (SkyDistance(m2, first) <= SkyDistance(m1, second))
                        points.AddRange(new[] { m2, m1, first, m2, first, second });
                    else
                        points.AddRange(new[] { m1, first, second, m2, m1, second });
                }
            }
            return points;
        }

        static Mesh SkyboxMesh()
        {
            var vertices = new List<Vector3>();
            var index = new Dictionary<Vector3, int>();
            var triangles = new List<int>();
            foreach (var v in SkyboxTriangles())
            {
                if (!index.TryGetValue(v, out var i))
                {
                    index[v] = i = vertices.Count;
                    vertices.Add(v);
                }
                triangles.Add(i);
            }
            Mesh mesh;
            using (ObjectRegistry.AsAssets()) mesh = new Mesh { name = "Unbound Skybox", indexFormat = UnityEngine.Rendering.IndexFormat.UInt32 };
            mesh.SetVertices(vertices);
            mesh.SetTriangles(triangles, 0);
            return mesh;
        }

        /// <summary>Six-submesh inward-facing unit cube for 6-pass skybox shaders (such as
        /// Skybox/6 Sided), matching Unity 6000.0.71f1 face placement and UV orientation:
        /// submesh 0 = Front (+Z), 1 = Back (-Z), 2 = Left (+X), 3 = Right (-X), 4 = Up (+Y),
        /// 5 = Down (-Y).</summary>
        internal static Mesh SkyboxCubeMesh()
        {
            var vertices = new Vector3[24]
            {
                // Submesh / Pass 0: Front (+Z)
                new Vector3(-1f,  1f,  1f), new Vector3( 1f,  1f,  1f), new Vector3( 1f, -1f,  1f), new Vector3(-1f, -1f,  1f),
                // Submesh / Pass 1: Back (-Z)
                new Vector3( 1f,  1f, -1f), new Vector3(-1f,  1f, -1f), new Vector3(-1f, -1f, -1f), new Vector3( 1f, -1f, -1f),
                // Submesh / Pass 2: Left (+X)
                new Vector3( 1f,  1f,  1f), new Vector3( 1f,  1f, -1f), new Vector3( 1f, -1f, -1f), new Vector3( 1f, -1f,  1f),
                // Submesh / Pass 3: Right (-X)
                new Vector3(-1f,  1f, -1f), new Vector3(-1f,  1f,  1f), new Vector3(-1f, -1f,  1f), new Vector3(-1f, -1f, -1f),
                // Submesh / Pass 4: Up (+Y)
                new Vector3(-1f,  1f, -1f), new Vector3( 1f,  1f, -1f), new Vector3( 1f,  1f,  1f), new Vector3(-1f,  1f,  1f),
                // Submesh / Pass 5: Down (-Y)
                new Vector3(-1f, -1f,  1f), new Vector3( 1f, -1f,  1f), new Vector3( 1f, -1f, -1f), new Vector3(-1f, -1f, -1f),
            };
            var uvs = new Vector2[24];
            var colors = new Color32[24];
            var white = new Color32(255, 255, 255, 255);
            for (int face = 0; face < 6; face++)
            {
                int b = face * 4;
                uvs[b + 0] = new Vector2(0f, 1f);
                uvs[b + 1] = new Vector2(1f, 1f);
                uvs[b + 2] = new Vector2(1f, 0f);
                uvs[b + 3] = new Vector2(0f, 0f);
                colors[b + 0] = white;
                colors[b + 1] = white;
                colors[b + 2] = white;
                colors[b + 3] = white;
            }
            Mesh mesh;
            using (ObjectRegistry.AsAssets()) mesh = new Mesh { name = "Unbound Skybox Cube", subMeshCount = 6 };
            mesh.vertices = vertices;
            mesh.uv = uvs;
            mesh.colors32 = colors;
            for (int face = 0; face < 6; face++)
            {
                int b = face * 4;
                mesh.SetTriangles(new[] { b, b + 1, b + 2, b, b + 2, b + 3 }, face, false);
            }
            mesh.bounds = new Bounds(Vector3.zero, new Vector3(2f, 2f, 2f));
            return mesh;
        }
    }
}
