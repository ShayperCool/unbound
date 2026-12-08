using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>A billboard's shape (vertices in 0..1 over its width and height), the images of the
    /// views it was rendered from, its size and material.</summary>
    [ClassId(226)]
    public sealed partial class BillboardAsset : Object
    {
        float m_Width = Compat.DefaultConstructorStateMeasured ? 0f : 1f, m_Height = Compat.DefaultConstructorStateMeasured ? 0f : 1f, m_Bottom;
        Vector4[] m_ImageTexCoords = Array.Empty<Vector4>();
        Vector2[] m_Vertices = Array.Empty<Vector2>();
        ushort[] m_Indices = Array.Empty<ushort>();
        Material m_Material;
        internal int m_Version;

        public BillboardAsset() { }

        public float width { get => m_Width; set { m_Width = value; m_Version++; } }
        public float height { get => m_Height; set { m_Height = value; m_Version++; } }
        public float bottom { get => m_Bottom; set { m_Bottom = value; m_Version++; } }
        public int imageCount => m_ImageTexCoords.Length;
        public int vertexCount => m_Vertices.Length;
        public int indexCount => m_Indices.Length;
        public Material material { get => m_Material; set => m_Material = value; }

        public Vector4[] GetImageTexCoords() => (Vector4[])m_ImageTexCoords.Clone();
        public void GetImageTexCoords(List<Vector4> imageTexCoords) { imageTexCoords.Clear(); imageTexCoords.AddRange(m_ImageTexCoords); }
        public void SetImageTexCoords(Vector4[] imageTexCoords) { m_ImageTexCoords = (Vector4[])imageTexCoords.Clone(); m_Version++; }
        public void SetImageTexCoords(List<Vector4> imageTexCoords) { m_ImageTexCoords = imageTexCoords.ToArray(); m_Version++; }
        public Vector2[] GetVertices() => (Vector2[])m_Vertices.Clone();
        public void GetVertices(List<Vector2> vertices) { vertices.Clear(); vertices.AddRange(m_Vertices); }
        public void SetVertices(Vector2[] vertices) { m_Vertices = (Vector2[])vertices.Clone(); m_Version++; }
        public void SetVertices(List<Vector2> vertices) { m_Vertices = vertices.ToArray(); m_Version++; }
        public ushort[] GetIndices() => (ushort[])m_Indices.Clone();
        public void GetIndices(List<ushort> indices) { indices.Clear(); indices.AddRange(m_Indices); }
        public void SetIndices(ushort[] indices) { m_Indices = (ushort[])indices.Clone(); m_Version++; }
        public void SetIndices(List<ushort> indices) { m_Indices = indices.ToArray(); m_Version++; }

        internal Vector4[] ImageTexCoords => m_ImageTexCoords;
        internal Vector2[] Vertices => m_Vertices;
        internal ushort[] Indices => m_Indices;

        internal void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_Width = body.Float("width", 1f);
            m_Height = body.Float("height", 1f);
            m_Bottom = body.Float("bottom");
            var coords = new List<Vector4>();
            foreach (var c in body.Get("imageTexCoords")?.Seq() ?? Array.Empty<YNode>())
                coords.Add(new Vector4(c.Float("x"), c.Float("y"), c.Float("z"), c.Float("w")));
            m_ImageTexCoords = coords.ToArray();
            var vertices = new List<Vector2>();
            foreach (var v in body.Get("vertices")?.Seq() ?? Array.Empty<YNode>())
                vertices.Add(new Vector2(v.Float("x"), v.Float("y")));
            m_Vertices = vertices.ToArray();
            // Indices: a hex string of little-endian 16-bit values.
            var hex = body.Str("indices");
            var bytes = string.IsNullOrEmpty(hex) ? Array.Empty<byte>() : Convert.FromHexString(hex);
            m_Indices = new ushort[bytes.Length / 2];
            for (int i = 0; i < m_Indices.Length; i++) m_Indices[i] = (ushort)(bytes[2 * i] | bytes[2 * i + 1] << 8);
            var material = body.Ref("material");
            m_Material = material.IsNull ? null : resolver.Resolve(material, typeof(Material)) as Material;
            m_Version++;
        }
    }

    /// <summary>Draws a BillboardAsset at the object's position, turned to the camera by Unity's
    /// billboard shaders (SpeedTreeBillboardCommon.cginc reads the per-camera and per-billboard
    /// variables set here).</summary>
    [ClassId(227)]
    public sealed partial class BillboardRenderer : Renderer
    {
        BillboardAsset m_Billboard;
        Mesh m_Mesh;
        (BillboardAsset, int, Vector3, float) m_MeshKey;
        Vector4[] m_Coords;
        int m_CoordsVersion = -1;
        BillboardAsset m_CoordsAsset;
        readonly Dictionary<int, object> m_BillboardProperties = new Dictionary<int, object>(8);
        readonly BoxedVectors m_BillboardBoxes = new BoxedVectors(5);

        public BillboardRenderer() { InitializeBillboardDefaults(); }

        /// <summary>Its materials are none, also when a material is set (Unity 6000.0.71f1,
        /// tests/projects/defaultcontrols materials.billboard*; other releases unmeasured, the shared
        /// materials' instances). Its material stays an instance of the shared one: the Editor puts
        /// an instance of the default material in the slot, and how the billboard then draws is not
        /// measured (a residual of defaultcontrols).</summary>
        internal override bool NoMaterialInstances => Compat.DefaultConstructorStateMeasured;

        /// <summary>The billboard asset. Setting it does not populate <c>sharedMaterials</c> (which
        /// stays <c>[null]</c> in Unity 6000.0.71f1), while <c>sharedMaterial</c> and drawing fall
        /// back to <see cref="BillboardAsset.material"/>.</summary>
        public BillboardAsset billboard
        {
            get => m_Billboard;
            set => m_Billboard = value;
        }

        internal override Material GetSharedMaterial() =>
            m_Materials.Length > 0 && m_Materials[0] != null ? m_Materials[0] : m_Billboard?.material;

        internal override Material DrawnMaterial(int i, Material material) =>
            base.DrawnMaterial(i, material ?? m_Billboard?.material);

        /// <summary>The billboard's box at the object's position, unrotated: width by height by
        /// width from its bottom (measured: tests/projects/builtinfx billboard.bounds).</summary>
        internal override Bounds GetLocalBounds()
        {
            if (m_Billboard == null) return default;
            var s = transform.lossyScale;
            return new Bounds(new Vector3(0f, (m_Billboard.bottom + m_Billboard.height * 0.5f) * s.y, 0f),
                new Vector3(m_Billboard.width * s.x, m_Billboard.height * s.y, m_Billboard.width * s.x));
        }

        internal override Matrix4x4 BoundsMatrix => Matrix4x4.Translate(transform.position);

        static readonly int s_Info = Shader.PropertyToID("unity_BillboardInfo");
        static readonly int s_Size = Shader.PropertyToID("unity_BillboardSize");
        static readonly int s_ImageTexCoords = Shader.PropertyToID("unity_BillboardImageTexCoords");
        static readonly int s_Normal = Shader.PropertyToID("unity_BillboardNormal");
        static readonly int s_Tangent = Shader.PropertyToID("unity_BillboardTangent");
        static readonly int s_CameraParams = Shader.PropertyToID("unity_BillboardCameraParams");

        /// <summary>The world yaw of <paramref name="rotation"/> wrapped into <c>[0, 2*pi)</c>
        /// radians, matching the billboard vertex <c>texcoord1.z</c> in Unity 6000.0.71f1
        /// (<c>tests/projects/speedtree7wind</c>).</summary>
        internal static float WrappedYawRadians(Quaternion rotation)
        {
            const float TwoPi = 2f * MathF.PI;
            float yaw = Quaternion.ToEulerRad(rotation).y;
            return yaw - MathF.Floor(yaw / TwoPi) * TwoPi;
        }

        /// <summary>Builds the billboard geometry for <paramref name="asset"/> with vertex
        /// <c>texcoord1 = (widthScale, heightScale, rotationRad, 0)</c> (shared by standalone
        /// <see cref="BillboardRenderer"/> and Terrain billboard tree LODs).</summary>
        internal static void PopulateBillboardMesh(Mesh mesh, BillboardAsset asset, float widthScale, float heightScale, float rotationRad, Bounds localBounds)
        {
            mesh.Clear();
            var source = asset.Vertices;
            var vertices = new Vector3[source.Length];
            var uv0 = new Vector2[source.Length];
            var uv1 = new List<Vector4>(source.Length);
            var normals = new Vector3[source.Length];
            var tangents = new Vector4[source.Length];
            var tc1 = new Vector4(widthScale, heightScale, rotationRad, 0f);
            for (int i = 0; i < source.Length; i++)
            {
                uv0[i] = source[i];
                uv1.Add(tc1);
                normals[i] = Vector3.forward;
                tangents[i] = new Vector4(1f, 0f, 0f, -1f);
            }
            mesh.vertices = vertices;
            mesh.uv = uv0;
            mesh.SetUVs(1, uv1);
            mesh.normals = normals;
            mesh.tangents = tangents;
            var indices = asset.Indices;
            var triangles = new int[indices.Length];
            for (int i = 0; i < indices.Length; i++) triangles[i] = indices[i];
            mesh.SetTriangles(triangles, 0, true);
            mesh.bounds = localBounds;
        }

        /// <summary>Populates the per-camera and per-batch billboard shader properties onto draws
        /// <paramref name="from"/>..<c>into.Count</c> using caller-owned cached storage to avoid
        /// per-frame allocations.</summary>
        internal static void ApplyBillboardProperties(BillboardAsset asset, FrameBuilder.CameraContext camera,
            List<FrameBuilder.DrawItem> into, int from, ref Vector4[] coords, ref BillboardAsset coordsAsset, ref int coordsVersion,
            Dictionary<int, object> cachedProperties, BoxedVectors boxes)
        {
            if (from >= into.Count) return;
            // The view the billboard turns to: from the camera's forward in the XZ plane.
            var eye = -camera.Forward;
            var tangent = new Vector3(-eye.z, 0f, eye.x).normalized;
            var normal = new Vector3(tangent.z, 0f, -tangent.x);
            float angle = Mathf.Atan2(normal.z, normal.x);
            if (angle < 0f) angle += 2f * Mathf.PI;
            if (coords == null || !ReferenceEquals(coordsAsset, asset) || coordsVersion != asset.m_Version)
            {
                coords ??= new Vector4[16];
                Array.Clear(coords, 0, coords.Length);
                Array.Copy(asset.ImageTexCoords, coords, Math.Min(16, asset.imageCount));
                coordsAsset = asset;
                coordsVersion = asset.m_Version;
            }
            var info = boxes.Box(0, new Vector4(asset.imageCount, asset.imageCount / (2f * Mathf.PI), 0f, 0f));
            var size = boxes.Box(1, new Vector4(asset.width, asset.height, asset.bottom, 0f));
            var nrm = boxes.Box(2, (Vector4)normal);
            var tan = boxes.Box(3, (Vector4)tangent);
            var cam = boxes.Box(4, new Vector4(camera.Position.x, camera.Position.y, camera.Position.z, angle));
            int count = into.Count - from;
            for (int i = from; i < into.Count; i++)
            {
                var item = into[i];
                Dictionary<int, object> properties;
                if (count == 1 && cachedProperties != null)
                {
                    cachedProperties.Clear();
                    if (item.Properties != null)
                        foreach (var pair in item.Properties) cachedProperties[pair.Key] = pair.Value;
                    properties = cachedProperties;
                }
                else
                {
                    properties = item.Properties != null ? new Dictionary<int, object>(item.Properties) : new Dictionary<int, object>(6);
                }
                properties[s_Info] = info;
                properties[s_Size] = size;
                properties[s_ImageTexCoords] = coords;
                properties[s_Normal] = nrm;
                properties[s_Tangent] = tan;
                properties[s_CameraParams] = cam;
                item.Properties = properties;
                into[i] = item;
            }
        }

        internal override void CollectDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var asset = m_Billboard;
            if (asset == null || asset.vertexCount == 0 || asset.indexCount == 0) return;
            var scale = transform.lossyScale;
            float rotationRad = Compat.RenderingMeasured ? WrappedYawRadians(transform.rotation) : 0f;
            var key = (asset, asset.m_Version, scale, rotationRad);
            if (m_Mesh == null || m_MeshKey != key)
            {
                if (m_Mesh == null)
                    using (ObjectRegistry.AsAssets())
                        m_Mesh = new Mesh { name = "Billboard", hideFlags = HideFlags.HideAndDontSave };
                PopulateBillboardMesh(m_Mesh, asset, scale.x, scale.y, rotationRad, GetLocalBounds());
                m_MeshKey = key;
            }
            int from = into.Count;
            FrameBuilder.AddMeshDraws(this, m_Mesh, Matrix4x4.Translate(transform.position), Color.white, camera, into,
                fallbackSingleMaterial: asset.material != null);
            ApplyBillboardProperties(asset, camera, into, from, ref m_Coords, ref m_CoordsAsset, ref m_CoordsVersion,
                m_BillboardProperties, m_BillboardBoxes);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            CopyRendererData((Renderer)source);
            m_Billboard = remap(((BillboardRenderer)source).m_Billboard) as BillboardAsset;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            ReadRendererData(body, resolver);
            var billboard = body.Ref("m_Billboard");
            m_Billboard = billboard.IsNull ? null : resolver.Resolve(billboard, typeof(BillboardAsset)) as BillboardAsset;
        }

        internal override void WriteSerialized(UnityYamlWriter.Writer w)
        {
            WriteRendererData(w);
            w.Ref("m_Billboard", m_Billboard);
        }
    }

    /// <summary>Static batching, as far as it shows: the renderers under a root become part of a
    /// static batch and stay where they were, relative to the root (which may still move them;
    /// measured: tests/projects/builtinfx static_batching_*). Unbound keeps drawing each renderer's
    /// own mesh instead of combining them.</summary>
    public sealed partial class StaticBatchingUtility
    {
        public StaticBatchingUtility() { }

        public static void Combine(GameObject staticBatchRoot)
        {
            if (staticBatchRoot == null) return;
            Combine(Array.ConvertAll(staticBatchRoot.GetComponentsInChildren<MeshFilter>(), f => f.gameObject), staticBatchRoot);
        }

        /// <summary>Combines the enabled mesh renderers whose meshes have the same vertex
        /// channels, in groups of two or more (a renderer alone with its vertex layout is left as
        /// it is, measured: a plane next to spheres is not combined, two planes are).</summary>
        public static void Combine(GameObject[] gos, GameObject staticBatchRoot)
        {
            if (gos == null) return;
            var root = staticBatchRoot != null ? staticBatchRoot.transform : null;
            var toRoot = root != null ? root.worldToLocalMatrix : Matrix4x4.identity;
            var groups = new Dictionary<int, List<MeshRenderer>>();
            foreach (var go in gos)
            {
                if (go == null) continue;
                var renderer = go.GetComponent<MeshRenderer>();
                var filter = go.GetComponent<MeshFilter>();
                var mesh = filter != null ? filter.sharedMesh : null;
                if (renderer == null || !renderer.enabled || mesh == null || mesh.vertexCount == 0 || renderer.m_StaticBatched) continue;
                int key = Channels(mesh);
                if (!groups.TryGetValue(key, out var list)) groups[key] = list = new List<MeshRenderer>();
                if (!list.Contains(renderer)) list.Add(renderer);
            }
            foreach (var list in groups.Values)
            {
                if (list.Count < 2) continue;
                foreach (var renderer in list)
                {
                    renderer.m_StaticBatchLocal = toRoot * renderer.transform.localToWorldMatrix;
                    renderer.m_StaticBatchRoot = root;
                    renderer.m_StaticBatched = true;
                    if (renderer.m_NativeRenderSlot >= 0) RenderWorldNative.UpdateRendererMeta(renderer);
                }
            }
        }

        /// <summary>A mesh's vertex channels as bits.</summary>
        static int Channels(Mesh mesh)
        {
            int bits = 0;
            if (mesh.vertexCount == 0) return bits;
            if (mesh.HasVertexAttribute(Rendering.VertexAttribute.Normal)) bits |= 1;
            if (mesh.HasVertexAttribute(Rendering.VertexAttribute.Tangent)) bits |= 2;
            if (mesh.HasVertexAttribute(Rendering.VertexAttribute.Color)) bits |= 4;
            for (int i = 0; i < 8; i++)
                if (mesh.HasVertexAttribute(Rendering.VertexAttribute.TexCoord0 + i)) bits |= (8 << i) | (mesh.m_UVDimensions[i] << (16 + 2 * i));
            return bits;
        }
    }
}
