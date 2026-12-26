using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Serialization;

namespace UnityEngine.TextCore.Text
{
    [Serializable]
    public partial class SpriteCharacter : TextElement
    {
        [SerializeField] string m_Name;

        public string name
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteCharacter.name");
                    return default;
                }
                return m_Name;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteCharacter.name");
                    return;
                }
                if (value == m_Name)
                    return;
                m_Name = value;
            }
        }

        public SpriteCharacter()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteCharacter.ctor");
                return;
            }
            m_ElementType = TextElementType.Sprite;
        }

        public SpriteCharacter(uint unicode, SpriteGlyph glyph)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteCharacter.ctor");
                return;
            }
            m_ElementType = TextElementType.Sprite;
            this.unicode = unicode;
            glyphIndex = glyph.index;
            this.glyph = glyph;
            scale = 1.0f;
        }

        public SpriteCharacter(uint unicode, SpriteAsset spriteAsset, SpriteGlyph glyph)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteCharacter.ctor");
                return;
            }
            m_ElementType = TextElementType.Sprite;
            textAsset = spriteAsset;
            this.unicode = unicode;
            this.glyph = glyph;
            glyphIndex = glyph.index;
            scale = 1.0f;
        }
    }

    [Serializable]
    public partial class SpriteGlyph : Glyph
    {
        public Sprite sprite;

        public SpriteGlyph()
        {
            if (!Compat.DefaultConstructorStateMeasured)
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteGlyph.ctor");
        }

        public SpriteGlyph(uint index, GlyphMetrics metrics, GlyphRect glyphRect, float scale, int atlasIndex)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteGlyph.ctor");
                return;
            }
            this.index = index;
            this.metrics = metrics;
            this.glyphRect = glyphRect;
            this.scale = scale;
            this.atlasIndex = atlasIndex;
        }

        public SpriteGlyph(uint index, GlyphMetrics metrics, GlyphRect glyphRect, float scale, int atlasIndex, Sprite sprite)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteGlyph.ctor");
                return;
            }
            this.index = index;
            this.metrics = metrics;
            this.glyphRect = glyphRect;
            this.scale = scale;
            this.atlasIndex = atlasIndex;
            this.sprite = sprite;
        }
    }

    [global::UnityEngine.@ExcludeFromPresetAttribute]
    [global::UnityEngine.@HelpURLAttribute("https://docs.unity3d.com/2023.3/Documentation/Manual/UIE-sprite.html")]
    public partial class SpriteAsset : TextAsset
    {
        internal Dictionary<int, int> m_NameLookup;
        internal Dictionary<uint, int> m_GlyphIndexLookup;

        [SerializeField] internal FaceInfo m_FaceInfo;
        [FormerlySerializedAs("spriteSheet")]
        [SerializeField] internal Texture m_SpriteAtlasTexture;
        [SerializeField] List<SpriteCharacter> m_SpriteCharacterTable = new List<SpriteCharacter>();
        internal Dictionary<uint, SpriteCharacter> m_SpriteCharacterLookup;
        [SerializeField] List<SpriteGlyph> m_SpriteGlyphTable = new List<SpriteGlyph>();
        internal Dictionary<uint, SpriteGlyph> m_SpriteGlyphLookup;
        [SerializeField] public List<SpriteAsset> fallbackSpriteAssets;
        internal bool m_IsSpriteAssetLookupTablesDirty;

        float m_Width;
        float m_Height;

        public FaceInfo faceInfo
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.faceInfo");
                    return default;
                }
                return m_FaceInfo;
            }
            [Unbound.ImplementedIn("6000.0")]
            internal set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.faceInfo");
                    return;
                }
                m_FaceInfo = value;
            }
        }

        public Texture spriteSheet
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteSheet");
                    return default;
                }
                return m_SpriteAtlasTexture;
            }
            [Unbound.ImplementedIn("6000.0")]
            internal set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteSheet");
                    return;
                }
                m_SpriteAtlasTexture = value;
                m_Width = m_SpriteAtlasTexture.width;
                m_Height = m_SpriteAtlasTexture.height;
            }
        }

        internal float width
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.width");
                    return default;
                }
                return m_Width;
            }
            private set => m_Width = value;
        }

        internal float height
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.height");
                    return default;
                }
                return m_Height;
            }
            private set => m_Height = value;
        }

        public List<SpriteCharacter> spriteCharacterTable
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterTable");
                    return new List<SpriteCharacter>();
                }
                if (m_GlyphIndexLookup == null)
                    UpdateLookupTables();
                return m_SpriteCharacterTable;
            }
            [Unbound.ImplementedIn("6000.0")]
            internal set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterTable");
                    return;
                }
                m_SpriteCharacterTable = value;
            }
        }

        public Dictionary<uint, SpriteCharacter> spriteCharacterLookupTable
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterLookupTable");
                    return new Dictionary<uint, SpriteCharacter>();
                }
                if (m_SpriteCharacterLookup == null)
                    UpdateLookupTables();
                return m_SpriteCharacterLookup;
            }
            [Unbound.ImplementedIn("6000.0")]
            internal set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterLookupTable");
                    return;
                }
                m_SpriteCharacterLookup = value;
            }
        }

        public List<SpriteGlyph> spriteGlyphTable
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteGlyphTable");
                    return new List<SpriteGlyph>();
                }
                return m_SpriteGlyphTable;
            }
            [Unbound.ImplementedIn("6000.0")]
            internal set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.spriteGlyphTable");
                    return;
                }
                m_SpriteGlyphTable = value;
            }
        }

        [Unbound.ImplementedIn("6000.0")]
        public void UpdateLookupTables()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.UpdateLookupTables");
                return;
            }
            m_Width = m_SpriteAtlasTexture.width;
            m_Height = m_SpriteAtlasTexture.height;

            if (m_GlyphIndexLookup == null)
                m_GlyphIndexLookup = new Dictionary<uint, int>();
            else
                m_GlyphIndexLookup.Clear();

            if (m_SpriteGlyphLookup == null)
                m_SpriteGlyphLookup = new Dictionary<uint, SpriteGlyph>();
            else
                m_SpriteGlyphLookup.Clear();

            for (int i = 0; i < m_SpriteGlyphTable.Count; i++)
            {
                SpriteGlyph spriteGlyph = m_SpriteGlyphTable[i];
                uint glyphIndex = spriteGlyph.index;

                if (!m_GlyphIndexLookup.ContainsKey(glyphIndex))
                    m_GlyphIndexLookup.Add(glyphIndex, i);

                if (!m_SpriteGlyphLookup.ContainsKey(glyphIndex))
                    m_SpriteGlyphLookup.Add(glyphIndex, spriteGlyph);
            }

            if (m_NameLookup == null)
                m_NameLookup = new Dictionary<int, int>();
            else
                m_NameLookup.Clear();

            if (m_SpriteCharacterLookup == null)
                m_SpriteCharacterLookup = new Dictionary<uint, SpriteCharacter>();
            else
                m_SpriteCharacterLookup.Clear();

            for (int i = 0; i < m_SpriteCharacterTable.Count; i++)
            {
                SpriteCharacter spriteCharacter = m_SpriteCharacterTable[i];
                if (spriteCharacter == null)
                    continue;

                uint glyphIndex = spriteCharacter.glyphIndex;
                if (!m_SpriteGlyphLookup.ContainsKey(glyphIndex))
                    continue;

                spriteCharacter.glyph = m_SpriteGlyphLookup[glyphIndex];
                spriteCharacter.textAsset = this;

                int nameHashCode = TextUtilities.GetHashCodeCaseInSensitive(spriteCharacter.name);
                if (!m_NameLookup.ContainsKey(nameHashCode))
                    m_NameLookup.Add(nameHashCode, i);

                uint unicode = spriteCharacter.unicode;
                if (unicode != 0xFFFE && !m_SpriteCharacterLookup.ContainsKey(unicode))
                    m_SpriteCharacterLookup.Add(unicode, spriteCharacter);
            }

            m_IsSpriteAssetLookupTablesDirty = false;
        }

        [Unbound.ImplementedIn("6000.0")]
        public int GetSpriteIndexFromHashcode(int hashCode)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromHashcode");
                return default;
            }
            if (m_NameLookup == null)
                UpdateLookupTables();
            return m_NameLookup.TryGetValue(hashCode, out int index) ? index : -1;
        }

        [Unbound.ImplementedIn("6000.0")]
        public int GetSpriteIndexFromUnicode(uint unicode)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromUnicode");
                return default;
            }
            if (m_SpriteCharacterLookup == null)
                UpdateLookupTables();
            return m_SpriteCharacterLookup.TryGetValue(unicode, out SpriteCharacter spriteCharacter)
                ? (int)spriteCharacter.glyphIndex
                : -1;
        }

        [Unbound.ImplementedIn("6000.0")]
        public int GetSpriteIndexFromName(string name)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromName");
                return default;
            }
            if (m_NameLookup == null)
                UpdateLookupTables();
            return GetSpriteIndexFromHashcode(TextUtilities.GetHashCodeCaseInSensitive(name));
        }

        [ThreadStatic] static HashSet<int> s_SearchedSpriteAssets;

        static HashSet<int> BeginSpriteSearch(int firstId)
        {
            var searched = s_SearchedSpriteAssets ??= new HashSet<int>();
            searched.Clear();
            searched.Add(firstId);
            return searched;
        }

        [Unbound.ImplementedIn("6000.0")]
        public static SpriteAsset SearchForSpriteByUnicode(SpriteAsset spriteAsset, uint unicode, bool includeFallbacks, out int spriteIndex)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.SearchForSpriteByUnicode");
                spriteIndex = default;
                return default;
            }
            if (spriteAsset == null) { spriteIndex = -1; return null; }

            spriteIndex = spriteAsset.GetSpriteIndexFromUnicode(unicode);
            if (spriteIndex != -1)
                return spriteAsset;

            if (includeFallbacks && spriteAsset.fallbackSpriteAssets != null && spriteAsset.fallbackSpriteAssets.Count > 0)
            {
                var searchedSpriteAssets = BeginSpriteSearch(spriteAsset.GetInstanceID());
                return SearchForSpriteByUnicodeInternal(spriteAsset.fallbackSpriteAssets, unicode, true, searchedSpriteAssets, out spriteIndex);
            }

            spriteIndex = -1;
            return null;
        }

        static SpriteAsset SearchForSpriteByUnicodeInternal(List<SpriteAsset> spriteAssets, uint unicode, bool includeFallbacks, HashSet<int> searchedSpriteAssets, out int spriteIndex)
        {
            for (int i = 0; i < spriteAssets.Count; i++)
            {
                SpriteAsset temp = spriteAssets[i];
                if (temp == null) continue;
                if (!searchedSpriteAssets.Add(temp.GetInstanceID()))
                    continue;

                temp = SearchForSpriteByUnicodeInternal(temp, unicode, includeFallbacks, searchedSpriteAssets, out spriteIndex);
                if (temp != null)
                    return temp;
            }
            spriteIndex = -1;
            return null;
        }

        static SpriteAsset SearchForSpriteByUnicodeInternal(SpriteAsset spriteAsset, uint unicode, bool includeFallbacks, HashSet<int> searchedSpriteAssets, out int spriteIndex)
        {
            spriteIndex = spriteAsset.GetSpriteIndexFromUnicode(unicode);
            if (spriteIndex != -1)
                return spriteAsset;

            if (includeFallbacks && spriteAsset.fallbackSpriteAssets != null && spriteAsset.fallbackSpriteAssets.Count > 0)
                return SearchForSpriteByUnicodeInternal(spriteAsset.fallbackSpriteAssets, unicode, true, searchedSpriteAssets, out spriteIndex);

            spriteIndex = -1;
            return null;
        }

        [Unbound.ImplementedIn("6000.0")]
        public static SpriteAsset SearchForSpriteByHashCode(SpriteAsset spriteAsset, int hashCode, bool includeFallbacks, out int spriteIndex, TextSettings textSettings = null)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.SearchForSpriteByHashCode");
                spriteIndex = default;
                return default;
            }
            if (spriteAsset == null) { spriteIndex = -1; return null; }

            spriteIndex = spriteAsset.GetSpriteIndexFromHashcode(hashCode);
            if (spriteIndex != -1)
                return spriteAsset;

            if (!includeFallbacks && textSettings == null)
            {
                spriteIndex = -1;
                return null;
            }

            int id = spriteAsset.GetHashCode();
            var searchedSpriteAssets = BeginSpriteSearch(id);

            SpriteAsset tempSpriteAsset;
            if (includeFallbacks && spriteAsset.fallbackSpriteAssets != null && spriteAsset.fallbackSpriteAssets.Count > 0)
            {
                tempSpriteAsset = SearchForSpriteByHashCodeInternal(spriteAsset.fallbackSpriteAssets, hashCode, true, searchedSpriteAssets, out spriteIndex);
                if (spriteIndex != -1)
                    return tempSpriteAsset;
            }

            if (textSettings == null)
            {
                spriteIndex = -1;
                return null;
            }

            if (includeFallbacks && textSettings.defaultSpriteAsset != null)
            {
                tempSpriteAsset = SearchForSpriteByHashCodeInternal(textSettings.defaultSpriteAsset, hashCode, true, searchedSpriteAssets, out spriteIndex);
                if (spriteIndex != -1)
                    return tempSpriteAsset;
            }

            searchedSpriteAssets.Clear();
            uint missingSpriteCharacterUnicode = textSettings.missingSpriteCharacterUnicode;

            spriteIndex = spriteAsset.GetSpriteIndexFromUnicode(missingSpriteCharacterUnicode);
            if (spriteIndex != -1)
                return spriteAsset;

            searchedSpriteAssets.Add(id);
            if (includeFallbacks && spriteAsset.fallbackSpriteAssets != null && spriteAsset.fallbackSpriteAssets.Count > 0)
            {
                tempSpriteAsset = SearchForSpriteByUnicodeInternal(spriteAsset.fallbackSpriteAssets, missingSpriteCharacterUnicode, true, searchedSpriteAssets, out spriteIndex);
                if (spriteIndex != -1)
                    return tempSpriteAsset;
            }

            if (includeFallbacks && textSettings.defaultSpriteAsset != null)
            {
                tempSpriteAsset = SearchForSpriteByUnicodeInternal(textSettings.defaultSpriteAsset, missingSpriteCharacterUnicode, true, searchedSpriteAssets, out spriteIndex);
                if (spriteIndex != -1)
                    return tempSpriteAsset;
            }

            spriteIndex = -1;
            return null;
        }

        static SpriteAsset SearchForSpriteByHashCodeInternal(List<SpriteAsset> spriteAssets, int hashCode, bool searchFallbacks, HashSet<int> searchedSpriteAssets, out int spriteIndex)
        {
            for (int i = 0; i < spriteAssets.Count; i++)
            {
                SpriteAsset temp = spriteAssets[i];
                if (temp == null) continue;
                if (!searchedSpriteAssets.Add(temp.GetHashCode()))
                    continue;

                temp = SearchForSpriteByHashCodeInternal(temp, hashCode, searchFallbacks, searchedSpriteAssets, out spriteIndex);
                if (temp != null)
                    return temp;
            }
            spriteIndex = -1;
            return null;
        }

        static SpriteAsset SearchForSpriteByHashCodeInternal(SpriteAsset spriteAsset, int hashCode, bool searchFallbacks, HashSet<int> searchedSpriteAssets, out int spriteIndex)
        {
            spriteIndex = spriteAsset.GetSpriteIndexFromHashcode(hashCode);
            if (spriteIndex != -1)
                return spriteAsset;

            if (searchFallbacks && spriteAsset.fallbackSpriteAssets != null && spriteAsset.fallbackSpriteAssets.Count > 0)
                return SearchForSpriteByHashCodeInternal(spriteAsset.fallbackSpriteAssets, hashCode, true, searchedSpriteAssets, out spriteIndex);

            spriteIndex = -1;
            return null;
        }

        static List<T> StableSortBy<T>(List<T> items, Func<T, uint> keySelector)
        {
            int count = items.Count;
            var entries = new (uint key, int order, T value)[count];
            for (int i = 0; i < count; i++)
                entries[i] = (keySelector(items[i]), i, items[i]);
            if (count > 1)
                Array.Sort(entries, static (a, b) =>
                {
                    int cmp = a.key.CompareTo(b.key);
                    return cmp != 0 ? cmp : a.order.CompareTo(b.order);
                });
            var sorted = new List<T>(count);
            for (int i = 0; i < count; i++)
                sorted.Add(entries[i].value);
            return sorted;
        }

        [Unbound.ImplementedIn("6000.0")]
        public void SortGlyphTable()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.SortGlyphTable");
                return;
            }
            if (m_SpriteGlyphTable == null || m_SpriteGlyphTable.Count == 0)
                return;
            m_SpriteGlyphTable = StableSortBy(m_SpriteGlyphTable, static item => item.index);
        }

        [Unbound.ImplementedIn("6000.0")]
        internal void SortCharacterTable()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.SortCharacterTable");
                return;
            }
            if (m_SpriteCharacterTable == null || m_SpriteCharacterTable.Count == 0)
                return;
            m_SpriteCharacterTable = StableSortBy(m_SpriteCharacterTable, static c => c.unicode);
        }

        [Unbound.ImplementedIn("6000.0")]
        internal void SortGlyphAndCharacterTables()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextCore.Text.SpriteAsset.SortGlyphAndCharacterTables");
                return;
            }
            SortGlyphTable();
            SortCharacterTable();
        }
    }
}
