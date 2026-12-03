using System.Collections.Generic;
using UnityEngine;
using UnityEngine.TextCore;

public class DummyGlyphContainer : ScriptableObject
{
    [SerializeField] internal List<Glyph> m_GlyphTable = new List<Glyph>();
    [SerializeField] internal Texture2D[] m_AtlasTextures;
    [SerializeField] internal Material m_Material;
    [SerializeField] internal int m_OtherInt;
}
