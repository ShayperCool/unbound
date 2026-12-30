using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine.Tilemaps
{
    /// <summary>
    /// Draws a tilemap's sprites with the renderer's material: each cell's sprite mesh at the cell
    /// center (the tile anchor), under the tilemap's orientation and the cell's transform, colored
    /// by the cell's and the tilemap's colors (their product, in the project's color space: in the
    /// vertices as bytes in Chunk mode; each cell's draw's own color in Individual mode, which a
    /// program declaring `unity_SpriteColor` takes as it is; tests/projects/vertexcolors tilemap.*). Chunk mode draws the whole tilemap as one sorted
    /// unit (a mesh per texture), its cells ordered by the sort order; Individual mode sorts each
    /// cell on its own at its center.
    /// </summary>
    [ClassId(483693784)]
    [RequireComponent(typeof(Tilemap))]
    public sealed partial class TilemapRenderer : Renderer
    {
        Vector3Int m_ChunkSize = new Vector3Int(32, 32, 32);
        Vector3 m_ChunkCullingBounds;
        int m_MaxChunkCount = 16;
        int m_MaxFrameAge = 16;
        SortOrder m_SortOrder;
        Mode m_Mode;
        DetectChunkCullingBounds m_DetectChunkCullingBounds;
        SpriteMaskInteraction m_MaskInteraction;

        /// <summary>The meshes drawn, rebuilt when the tilemap, its grid or the settings change, with the
        /// color each one's draw carries (white in Chunk mode, whose vertices carry the colors).</summary>
        readonly List<(Mesh Mesh, Texture Texture, Dictionary<int, object> Secondary, Vector3 Center, Color Tint)> m_Batches =
            new List<(Mesh, Texture, Dictionary<int, object>, Vector3, Color)>();
        (int Tilemap, int Grid, SortOrder Order, Mode Mode, ColorSpace Space, int AtlasVersion) m_BuiltFor = (-1, -1, default, default, default, -1);

        public TilemapRenderer() { InitializeBillboardDefaults(); }

        public Vector3Int chunkSize { get => m_ChunkSize; set => m_ChunkSize = value; }
        public Vector3 chunkCullingBounds { get => m_ChunkCullingBounds; set => m_ChunkCullingBounds = value; }
        public int maxChunkCount { get => m_MaxChunkCount; set => m_MaxChunkCount = value; }
        public int maxFrameAge { get => m_MaxFrameAge; set => m_MaxFrameAge = value; }
        public SortOrder sortOrder { get => m_SortOrder; set => m_SortOrder = value; }
        public Mode mode { get => m_Mode; set => m_Mode = value; }
        public DetectChunkCullingBounds detectChunkCullingBounds { get => m_DetectChunkCullingBounds; set => m_DetectChunkCullingBounds = value; }
        public SpriteMaskInteraction maskInteraction { get => m_MaskInteraction; set => m_MaskInteraction = value; }
        internal override SpriteMaskInteraction MaskInteraction => m_MaskInteraction;

        /// <summary>A renderer added by a script starts with the default 2D material
        /// (<see cref="BuiltinObjects.Default2D"/>).</summary>
        internal override void OnAttached()
        {
            base.OnAttached();
            var material = BuiltinObjects.Default2D;
            if (material != null) m_Materials = new[] { material };
        }

        internal override Bounds GetLocalBounds()
        {
            var tilemap = m_GameObject.GetComponent<Tilemap>();
            return tilemap != null ? tilemap.localBounds : default;
        }

        /// <summary>The cells in the order the sort order draws them (z first, then rows, then
        /// columns).</summary>
        List<KeyValuePair<Vector3Int, Tilemap.Cell>> OrderedCells(Tilemap tilemap)
        {
            var cells = new List<KeyValuePair<Vector3Int, Tilemap.Cell>>(tilemap.m_Cells);
            bool top = m_SortOrder == SortOrder.TopLeft || m_SortOrder == SortOrder.TopRight;
            bool right = m_SortOrder == SortOrder.BottomRight || m_SortOrder == SortOrder.TopRight;
            cells.Sort((a, b) =>
            {
                int c = a.Key.z.CompareTo(b.Key.z);
                if (c != 0) return c;
                c = a.Key.y.CompareTo(b.Key.y);
                if (c != 0) return top ? -c : c;
                c = a.Key.x.CompareTo(b.Key.x);
                return right ? -c : c;
            });
            return cells;
        }

        /// <summary>The cells one mesh draws, with the texture and secondary textures they share.</summary>
        sealed class Group
        {
            public Texture Texture;
            public Dictionary<int, object> Secondary;
            public readonly List<Vector3> Vertices = new List<Vector3>();
            public readonly List<Vector3> Normals = new List<Vector3>();
            public readonly List<Vector4> Tangents = new List<Vector4>();
            public readonly List<Vector2> Uvs = new List<Vector2>();
            public List<Color32> Colors;
            public readonly List<int> Triangles = new List<int>();
            public Vector3 Center;
            public Color Tint;
        }

        void Rebuild(Tilemap tilemap)
        {
            if (tilemap.HasEditorPreviewCells)
                Stubs.Ignored("TilemapRenderer editor preview tiles", "are kept and answered but not drawn");
            foreach (var batch in m_Batches) if (batch.Mesh != null) DestroyImmediate(batch.Mesh);
            m_Batches.Clear();
            var tint = tilemap.color;
            var orientation = tilemap.orientationMatrix;
            bool individual = m_Mode == Mode.Individual;
            var groups = new List<Group>();
            foreach (var pair in OrderedCells(tilemap))
            {
                var cell = pair.Value;
                var sprite = Tilemap.ShownSprite(cell);
                if (sprite == null || sprite.texture == null) continue;
                var center = tilemap.TileCenterLocal(pair.Key);
                var model = Matrix4x4.Translate(center) * orientation * cell.Transform;
                var color = VertexColors.InColorSpace(cell.Color * tint);
                var secondary = sprite.SecondaryProperties();
                int g = groups.Count - 1;
                // Chunk mode batches consecutive cells of one texture and one set of secondary
                // textures (a split where only the secondary textures change is ours: the Editor's
                // chunking of such cells is unmeasured); Individual mode draws each cell on its own.
                if (individual || g < 0 || groups[g].Texture != sprite.texture || !SameTextures(groups[g].Secondary, secondary))
                {
                    groups.Add(new Group
                    {
                        Texture = sprite.texture,
                        Secondary = secondary,
                        Colors = individual ? null : new List<Color32>(),
                        Center = center,
                        Tint = individual ? color : Color.white,
                    });
                    g++;
                }
                var group = groups[g];
                int start = group.Vertices.Count;
                var vertices = sprite.m_Vertices;
                var uvs = sprite.m_UV;
                // A sprite's vertex frame (towards the camera, along +x with a negative handedness;
                // Sprite.SpriteVertexFrames) turned with the cell, so that normal-mapped 2D lights
                // light the tile as its sprite renderer twin (matches the Unity 6000.0.71f1 Editor
                // for a rotated and a mirrored cell, tests/projects/tilemapsecondary tile.*; other
                // orientations follow the same linear map, unmeasured).
                var normal = model.MultiplyVector(new Vector3(0f, 0f, -1f)).normalized;
                var along = model.MultiplyVector(Vector3.right).normalized;
                var tangent = new Vector4(along.x, along.y, along.z, -1f);
                for (int i = 0; i < vertices.Length; i++)
                {
                    group.Vertices.Add(model.MultiplyPoint3x4(vertices[i]));
                    group.Normals.Add(normal);
                    group.Tangents.Add(tangent);
                    group.Uvs.Add(uvs[i]);
                    group.Colors?.Add(VertexColors.Bytes(color));
                }
                foreach (var t in sprite.m_Triangles) group.Triangles.Add(start + t);
            }
            foreach (var group in groups)
            {
                var mesh = new Mesh { name = "Tilemap", hideFlags = HideFlags.HideAndDontSave, m_SpriteBatchable = true };
                if (group.Vertices.Count > 65535) mesh.indexFormat = Rendering.IndexFormat.UInt32;
                mesh.SetVertices(group.Vertices);
                mesh.SetNormals(group.Normals);
                mesh.SetTangents(group.Tangents);
                mesh.SetUVs(0, group.Uvs);
                if (group.Colors != null) mesh.SetColors(group.Colors);
                mesh.SetTriangles(group.Triangles, 0);
                mesh.UpdateBounds();
                m_Batches.Add((mesh, group.Texture, group.Secondary, group.Center, group.Tint));
            }
        }

        internal override void CollectDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var tilemap = m_GameObject.GetComponent<Tilemap>();
            if (tilemap == null) return;
            var grid = tilemap.layoutGrid;
            var key = (tilemap.m_RenderVersion, grid != null ? grid.m_LayoutVersion : 0, m_SortOrder, m_Mode, QualitySettings.activeColorSpace, Sprite.s_AtlasBindVersion);
            if (!key.Equals(m_BuiltFor))
            {
                Rebuild(tilemap);
                m_BuiltFor = key;
            }
            if (m_Batches.Count == 0 || m_Materials.Length == 0) return;
            var model = transform.localToWorldMatrix;
            float chunkDistance = FrameBuilder.Distance(camera, bounds.center);
            var groups = FrameBuilder.GroupsOf(this, camera);
            int layer = SortingLayer.GetLayerValueFromID(m_SortingLayerID);
            bool individual = m_Mode == Mode.Individual;
            foreach (var batch in m_Batches)
            {
                ulong mesh = batch.Mesh.Sync();
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(batch.Mesh, 0, 1, out long tris, out long verts);
                ulong texture = TextureHandles.Of(batch.Texture);
                float distance = m_Mode == Mode.Individual ? FrameBuilder.Distance(camera, model.MultiplyPoint3x4(batch.Center)) : chunkDistance;
                for (int i = 0; i < m_Materials.Length; i++)
                {
                    var material = DrawnMaterial(i, m_Materials[i]);
                    if (material == null) continue;
                    into.Add(new FrameBuilder.DrawItem
                    {
                        Mesh = mesh,
                        Submesh = 0,
                        Triangles = tris,
                        Vertices = verts,
                        Material = material,
                        Model = model,
                        Color = batch.Tint,
                        Tint = individual ? DrawTint.Vertices : DrawTint.None,
                        MainTexture = texture,
                        Properties = batch.Secondary,
                        Queue = material.renderQueue,
                        SortingLayer = layer,
                        SortingOrder = m_SortingOrder,
                        Distance = distance,
                        Sequence = FrameBuilder.NextSequence(),
                        Masked = this,
                        Groups = groups,
                    });
                }
            }
        }

        /// <summary>The mesh of the batch at <paramref name="index"/> (tests).</summary>
        internal Mesh BatchMesh(int index) => m_Batches[index].Mesh;

        /// <summary>Whether two sprites' secondary textures are the same (an empty set is none).</summary>
        static bool SameTextures(Dictionary<int, object> a, Dictionary<int, object> b)
        {
            int count = b?.Count ?? 0;
            if ((a?.Count ?? 0) != count) return false;
            if (count == 0) return true;
            foreach (var pair in b)
                if (!a.TryGetValue(pair.Key, out var texture) || !ReferenceEquals(texture, pair.Value)) return false;
            return true;
        }

        internal override void OnEngineDestroy()
        {
            base.OnEngineDestroy();
            foreach (var batch in m_Batches) if (batch.Mesh != null) DestroyImmediate(batch.Mesh);
            m_Batches.Clear();
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            ReadRendererData(body, resolver);
            var chunk = body.Get("m_ChunkSize");
            if (chunk != null) m_ChunkSize = new Vector3Int(chunk.Int("x"), chunk.Int("y"), chunk.Int("z"));
            m_ChunkCullingBounds = body.Vector3("m_ChunkCullingBounds");
            m_MaxChunkCount = body.Int("m_MaxChunkCount", 16);
            m_MaxFrameAge = body.Int("m_MaxFrameAge", 16);
            m_SortOrder = (SortOrder)body.Int("m_SortOrder");
            m_Mode = (Mode)body.Int("m_Mode");
            m_DetectChunkCullingBounds = (DetectChunkCullingBounds)body.Int("m_DetectChunkCullingBounds");
            m_MaskInteraction = (SpriteMaskInteraction)body.Int("m_MaskInteraction");
        }

        internal override void WriteSerialized(UnityYamlWriter.Writer w)
        {
            WriteRendererData(w);
            w.Vector3Int("m_ChunkSize", m_ChunkSize);
            w.Vector3("m_ChunkCullingBounds", m_ChunkCullingBounds);
            w.Int("m_MaxChunkCount", m_MaxChunkCount);
            w.Int("m_MaxFrameAge", m_MaxFrameAge);
            w.Int("m_SortOrder", (int)m_SortOrder);
            w.Int("m_Mode", (int)m_Mode);
            w.Int("m_DetectChunkCullingBounds", (int)m_DetectChunkCullingBounds);
            w.Int("m_MaskInteraction", (int)m_MaskInteraction);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (TilemapRenderer)source;
            CopyRendererData(s, remap);
            m_ChunkSize = s.m_ChunkSize;
            m_ChunkCullingBounds = s.m_ChunkCullingBounds;
            m_MaxChunkCount = s.m_MaxChunkCount;
            m_MaxFrameAge = s.m_MaxFrameAge;
            m_SortOrder = s.m_SortOrder;
            m_Mode = s.m_Mode;
            m_DetectChunkCullingBounds = s.m_DetectChunkCullingBounds;
            m_MaskInteraction = s.m_MaskInteraction;
        }

        public enum SortOrder
        {
            BottomLeft = 0,
            BottomRight = 1,
            TopLeft = 2,
            TopRight = 3,
        }

        public enum Mode
        {
            Chunk = 0,
            Individual = 1,
            SRPBatch = 2,
        }

        public enum DetectChunkCullingBounds
        {
            Auto = 0,
            Manual = 1,
        }
    }
}
