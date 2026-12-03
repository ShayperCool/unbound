using UnityEngine;
using UnityEngine.TextCore.LowLevel;

public class DummyMaterialTarget : ScriptableObject
{
    [SerializeField] internal GlyphRenderMode m_AtlasRenderMode = GlyphRenderMode.SDFAA;
    [SerializeField] internal int m_AtlasPadding = 5;
}
