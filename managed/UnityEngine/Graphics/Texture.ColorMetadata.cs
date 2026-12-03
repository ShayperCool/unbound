using UnityEngine.Experimental.Rendering;

namespace UnityEngine
{
    public partial class Texture
    {
        /// <summary>The texture's colour space, which a gamma project's GPU format does not show:
        /// an sRGB cubemap's format is UNorm there (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/lightmapencoding Android gamma profiles).</summary>
        public bool isDataSRGB => this switch
        {
            Texture2D texture => !texture.m_Linear,
            Cubemap cube => !cube.m_Linear,
            Texture2DArray array => !array.m_Linear,
            CubemapArray cubeArray => !cubeArray.m_Linear,
            Texture3D volume => !volume.m_Linear,
            WebCamTexture webcam when Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured => webcam.IsDataSrgb(),
            _ => GraphicsFormatUtility.IsSRGBFormat(GraphicsFormatOf()),
        };
    }
}
