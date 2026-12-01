using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// Static callbacks invoked when a <see cref="TerrainData"/>'s heightmap or terrain textures
    /// (alphamap, holes) change or synchronize (measured: tests/projects/terraincallbacks on Unity
    /// 6000.0.71f1).
    /// </summary>
    public static partial class TerrainCallbacks
    {
        public delegate void HeightmapChangedCallback(Terrain terrain, RectInt heightRegion, bool synched);
        public delegate void TextureChangedCallback(Terrain terrain, string textureName, RectInt texelRegion, bool synched);

        static HeightmapChangedCallback s_HeightmapChanged;
        static TextureChangedCallback s_TextureChanged;

        public static event HeightmapChangedCallback heightmapChanged
        {
            add
            {
                if (!Compat.TerrainCallbacksMeasured)
                    Stubs.Ignored("UnityEngine.TerrainCallbacks.heightmapChanged", "TerrainCallbacks are unmeasured for this Unity release family");
                s_HeightmapChanged += value;
            }
            remove => s_HeightmapChanged -= value;
        }

        public static event TextureChangedCallback textureChanged
        {
            add
            {
                if (!Compat.TerrainCallbacksMeasured)
                    Stubs.Ignored("UnityEngine.TerrainCallbacks.textureChanged", "TerrainCallbacks are unmeasured for this Unity release family");
                s_TextureChanged += value;
            }
            remove => s_TextureChanged -= value;
        }

        internal static void InvokeHeightmapChangedCallback(TerrainData terrainData, RectInt heightRegion, bool synched)
        {
            if (!Compat.TerrainCallbacksMeasured || terrainData == null) return;
            var cb = s_HeightmapChanged;
            if (cb == null) return;
            var terrains = terrainData.users;
            for (int i = 0; i < terrains.Length; i++)
                if (terrains[i] != null && terrains[i].IsActiveAndEnabledNoThrow)
                    cb.Invoke(terrains[i], heightRegion, synched);
        }

        internal static void InvokeTextureChangedCallback(TerrainData terrainData, string textureName, RectInt texelRegion, bool synched)
        {
            if (!Compat.TerrainCallbacksMeasured || terrainData == null) return;
            var cb = s_TextureChanged;
            if (cb == null) return;
            var terrains = terrainData.users;
            for (int i = 0; i < terrains.Length; i++)
                if (terrains[i] != null && terrains[i].IsActiveAndEnabledNoThrow)
                    cb.Invoke(terrains[i], textureName, texelRegion, synched);
        }
    }
}
