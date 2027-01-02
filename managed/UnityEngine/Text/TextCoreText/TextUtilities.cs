using System;
using System.Collections.Generic;

namespace UnityEngine.TextCore.Text
{
    internal static partial class TextUtilities
    {
        /// <summary>TextCore's case folding for hashes: ASCII letters to upper case, the ASCII
        /// characters that cannot be part of a name (controls, quotes, backslash, DEL) to '-', the
        /// rest unchanged.</summary>
        internal static char ToUpperFast(char c)
        {
            if (c > 127) return c;
            if (c < 32 || c == '"' || c == '\'' || c == '\\' || c == 127) return '-';
            return c >= 'a' && c <= 'z' ? (char)(c - 32) : c;
        }

        internal static char ToLowerFast(char c)
        {
            if (c > 127) return c;
            if (c < 32 || c == '"' || c == '\'' || c == '\\' || c == 127) return '-';
            return c >= 'A' && c <= 'Z' ? (char)(c + 32) : c;
        }

        internal static uint ToUpperASCIIFast(uint c) => c > 127 ? c : ToUpperFast((char)c);

        internal static uint ToLowerASCIIFast(uint c) => c > 127 ? c : ToLowerFast((char)c);

        /// <summary>The hash TextCore names things by: <c>h = (h &lt;&lt; 5) + h ^ upper(c)</c>.</summary>
        public static int GetHashCodeCaseInSensitive(string s)
        {
            int hash = 0;
            if (s == null) return 0;
            for (int i = 0; i < s.Length; i++) hash = ((hash << 5) + hash) ^ ToUpperFast(s[i]);
            return hash;
        }

        public static int GetHashCodeCaseSensitive(string s)
        {
            int hash = 0;
            if (s == null) return 0;
            for (int i = 0; i < s.Length; i++) hash = ((hash << 5) + hash) ^ s[i];
            return hash;
        }

        internal static int GetTextFontWeightIndex(TextFontWeight fontWeight) => fontWeight switch
        {
            TextFontWeight.Thin => 1,
            TextFontWeight.ExtraLight => 2,
            TextFontWeight.Light => 3,
            TextFontWeight.Regular => 4,
            TextFontWeight.Medium => 5,
            TextFontWeight.SemiBold => 6,
            TextFontWeight.Bold => 7,
            TextFontWeight.Heavy => 8,
            TextFontWeight.Black => 9,
            _ => 4,
        };
    }

    public static partial class TextShaderUtilities
    {
        public static int ID_MainTex;
        public static int ID_FaceDilate;
        public static int ID_WeightNormal;
        public static int ID_WeightBold;
        public static int ID_OutlineWidth;
        public static int ID_OutlineSoftness;
        public static int ID_Padding;
        public static int ID_GradientScale;
        public static int ID_ScaleX;
        public static int ID_ScaleY;
        public static int ID_Sharpness;
        public static int ID_TextureWidth;
        public static int ID_TextureHeight;
        public static int ID_ClipRect;
        public static bool isInitialized;

        internal static readonly string k_SDFText = "Hidden/TextCore/Distance Field SSD";
        internal static readonly string k_BitmapText = "Hidden/Internal-GUITextureClipText";
        internal static readonly string k_SpriteText = "Hidden/TextCore/Sprite";

        static Shader s_MobileSdf;
        static Shader s_MobileBitmap;
        static Shader s_Sprite;

        static TextShaderUtilities() => GetShaderPropertyIDs();

        internal static void GetShaderPropertyIDs()
        {
            if (isInitialized) return;
            isInitialized = true;
            ID_MainTex = Shader.PropertyToID("_MainTex");
            ID_FaceDilate = Shader.PropertyToID("_FaceDilate");
            ID_WeightNormal = Shader.PropertyToID("_WeightNormal");
            ID_WeightBold = Shader.PropertyToID("_WeightBold");
            ID_OutlineWidth = Shader.PropertyToID("_OutlineWidth");
            ID_OutlineSoftness = Shader.PropertyToID("_OutlineSoftness");
            ID_Padding = Shader.PropertyToID("_Padding");
            ID_GradientScale = Shader.PropertyToID("_GradientScale");
            ID_ScaleX = Shader.PropertyToID("_ScaleX");
            ID_ScaleY = Shader.PropertyToID("_ScaleY");
            ID_Sharpness = Shader.PropertyToID("_Sharpness");
            ID_TextureWidth = Shader.PropertyToID("_TextureWidth");
            ID_TextureHeight = Shader.PropertyToID("_TextureHeight");
            ID_ClipRect = Shader.PropertyToID("_ClipRect");
        }

        /// <summary>The shaders of font asset materials. UI Toolkit draws text with its own shader
        /// (reading the material's atlas and properties); when the Editor resource shader is not
        /// available a placeholder of the same name stands in.</summary>
        internal static Shader ShaderRef_MobileSDF => s_MobileSdf ??= FindOrCreate(k_SDFText);

        internal static Shader ShaderRef_MobileBitmap => s_MobileBitmap ??= FindOrCreate(k_BitmapText);

        internal static Shader ShaderRef_Sprite => s_Sprite ??= FindOrCreate(k_SpriteText);

        static Shader FindOrCreate(string name)
        {
            Shader shader = null;
            try
            {
                shader = Shader.Find(name);
            }
            catch (Exception)
            {
            }
            if (shader != null) return shader;
            shader = Shader.Create(name, 3000);
            Shader.Register(shader);
            return shader;
        }
    }

    /// <summary>The font assets in use, by name and by family and style
    /// (measured on Unity 6000.0.71f1 in <c>tests/projects/textcoreevents</c> <c>trm.*</c>).</summary>
    internal partial class TextResourceManager
    {
        struct FontAssetRef
        {
            public int nameHashCode;
            public int familyNameHashCode;
            public int styleNameHashCode;
            public long familyNameAndStyleHashCode;
            public readonly FontAsset fontAsset;

            public FontAssetRef(int nameHashCode, int familyNameHashCode, int styleNameHashCode, FontAsset fontAsset, bool useFamilyNameFallback)
            {
                this.nameHashCode = useFamilyNameFallback && nameHashCode == 0 ? familyNameHashCode : nameHashCode;
                this.familyNameHashCode = familyNameHashCode;
                this.styleNameHashCode = styleNameHashCode;
                this.familyNameAndStyleHashCode = FamilyKey(familyNameHashCode, styleNameHashCode);
                this.fontAsset = fontAsset;
            }
        }

        static readonly Dictionary<int, FontAssetRef> s_FontAssetReferences = new Dictionary<int, FontAssetRef>();
        static readonly Dictionary<int, FontAsset> s_ByName = new Dictionary<int, FontAsset>();
        static readonly Dictionary<long, FontAsset> s_ByFamily = new Dictionary<long, FontAsset>();
        static readonly List<int> s_RemovalList = new List<int>(16);
        static readonly int k_RegularStyleHashCode = TextUtilities.GetHashCodeCaseInSensitive("Regular");

        internal static void AddFontAsset(FontAsset fontAsset)
        {
            if (fontAsset == null) return;
            bool measured = Unbound.Runtime.Compat.TextCoreAndAnimationEventsMeasured;
            int instanceID = fontAsset.instanceID;
            if (!s_FontAssetReferences.TryGetValue(instanceID, out var fontAssetRef))
            {
                fontAssetRef = new FontAssetRef(fontAsset.hashCode, fontAsset.familyNameHashCode, fontAsset.styleNameHashCode, fontAsset, measured);
                s_FontAssetReferences.Add(instanceID, fontAssetRef);
                s_ByName.TryAdd(fontAssetRef.nameHashCode, fontAsset);
                s_ByFamily.TryAdd(fontAssetRef.familyNameAndStyleHashCode, fontAsset);
                return;
            }

            if (!measured) return;

            if (fontAssetRef.nameHashCode == fontAsset.hashCode
                && fontAssetRef.familyNameHashCode == fontAsset.familyNameHashCode
                && fontAssetRef.styleNameHashCode == fontAsset.styleNameHashCode)
                return;

            if (fontAssetRef.nameHashCode != fontAsset.hashCode)
            {
                if (s_ByName.TryGetValue(fontAssetRef.nameHashCode, out var named) && named == fontAsset)
                    s_ByName.Remove(fontAssetRef.nameHashCode);
                fontAssetRef.nameHashCode = fontAsset.hashCode;
                s_ByName.TryAdd(fontAssetRef.nameHashCode, fontAsset);
            }

            if (fontAssetRef.familyNameHashCode != fontAsset.familyNameHashCode
                || fontAssetRef.styleNameHashCode != fontAsset.styleNameHashCode)
            {
                if (s_ByFamily.TryGetValue(fontAssetRef.familyNameAndStyleHashCode, out var family) && family == fontAsset)
                    s_ByFamily.Remove(fontAssetRef.familyNameAndStyleHashCode);
                fontAssetRef.familyNameHashCode = fontAsset.familyNameHashCode;
                fontAssetRef.styleNameHashCode = fontAsset.styleNameHashCode;
                fontAssetRef.familyNameAndStyleHashCode = FamilyKey(fontAsset.familyNameHashCode, fontAsset.styleNameHashCode);
                s_ByFamily.TryAdd(fontAssetRef.familyNameAndStyleHashCode, fontAsset);
            }

            s_FontAssetReferences[instanceID] = fontAssetRef;
        }

        public static void RemoveFontAsset(FontAsset fontAsset)
        {
            if (fontAsset == null) return;
            int instanceID = fontAsset.instanceID;
            if (!s_FontAssetReferences.TryGetValue(instanceID, out var reference)) return;
            if (s_ByName.TryGetValue(reference.nameHashCode, out var named) && named == fontAsset)
                s_ByName.Remove(reference.nameHashCode);
            if (s_ByFamily.TryGetValue(reference.familyNameAndStyleHashCode, out var family) && family == fontAsset)
                s_ByFamily.Remove(reference.familyNameAndStyleHashCode);
            s_FontAssetReferences.Remove(instanceID);
        }

        internal static bool TryGetFontAssetByName(int nameHashcode, out FontAsset fontAsset) => s_ByName.TryGetValue(nameHashcode, out fontAsset);

        internal static bool TryGetFontAssetByFamilyName(int familyNameHashCode, int styleNameHashCode, out FontAsset fontAsset)
        {
            if (styleNameHashCode == 0 && Unbound.Runtime.Compat.TextCoreAndAnimationEventsMeasured)
                styleNameHashCode = k_RegularStyleHashCode;
            return s_ByFamily.TryGetValue(FamilyKey(familyNameHashCode, styleNameHashCode), out fontAsset);
        }

        public static void ClearFontAssetGlyphCache()
        {
            if (!Unbound.Runtime.Compat.TextCoreAndAnimationEventsMeasured)
            {
                Unbound.Runtime.Stubs.NotImplemented("UnityEngine.TextCore.Text.TextResourceManager.ClearFontAssetGlyphCache");
                return;
            }
            RebuildFontAssetCache();
        }

        internal static void RebuildFontAssetCache()
        {
            if (!Unbound.Runtime.Compat.TextCoreAndAnimationEventsMeasured)
            {
                Unbound.Runtime.Stubs.NotImplemented("UnityEngine.TextCore.Text.TextResourceManager.RebuildFontAssetCache");
                return;
            }

            foreach (var pair in s_FontAssetReferences)
            {
                var fontAssetRef = pair.Value;
                var fontAsset = fontAssetRef.fontAsset;
                if (fontAsset == null)
                {
                    s_ByName.Remove(fontAssetRef.nameHashCode);
                    s_ByFamily.Remove(fontAssetRef.familyNameAndStyleHashCode);
                    s_RemovalList.Add(pair.Key);
                    continue;
                }

                fontAsset.InitializeCharacterLookupDictionary();
                fontAsset.AddSynthesizedCharactersAndFaceMetrics();
            }

            for (int i = 0; i < s_RemovalList.Count; i++)
                s_FontAssetReferences.Remove(s_RemovalList[i]);
            s_RemovalList.Clear();

            TextEventManager.ON_FONT_PROPERTY_CHANGED(true, null);
        }

        static long FamilyKey(int family, int style) => ((long)style << 32) | (uint)family;
    }

    /// <summary>The materials of a font asset's other atlas textures (and of fallback fonts in a
    /// font asset's preset): copies of the source material with that atlas, made once.</summary>
    internal static partial class MaterialManager
    {
        static readonly Dictionary<long, Material> s_FallbackMaterials = new Dictionary<long, Material>();
        static readonly List<long> s_PruneFallbackKeys = new List<long>();

        /// <summary>Removes destroyed fallback materials from the static cache so long-running
        /// sessions do not retain dead entries.</summary>
        internal static int PruneDestroyedFallbackMaterials()
        {
            if (s_FallbackMaterials.Count == 0) return 0;
            s_PruneFallbackKeys.Clear();
            foreach (var pair in s_FallbackMaterials)
            {
                if (pair.Value == null || pair.Value.m_Destroyed)
                    s_PruneFallbackKeys.Add(pair.Key);
            }
            int removed = s_PruneFallbackKeys.Count;
            for (int i = 0; i < removed; i++)
                s_FallbackMaterials.Remove(s_PruneFallbackKeys[i]);
            s_PruneFallbackKeys.Clear();
            return removed;
        }

        public static Material GetFallbackMaterial(Material sourceMaterial, Material targetMaterial)
        {
            long key = ((long)sourceMaterial.GetHashCode() << 32) | (uint)targetMaterial.GetHashCode();
            if (s_FallbackMaterials.TryGetValue(key, out var material) && material != null) return material;
            if (sourceMaterial.HasProperty(TextShaderUtilities.ID_GradientScale) && targetMaterial.HasProperty(TextShaderUtilities.ID_GradientScale))
            {
                var texture = targetMaterial.GetTexture(TextShaderUtilities.ID_MainTex);
                material = new Material(sourceMaterial) { hideFlags = HideFlags.HideAndDontSave };
                material.name = material.name + " + " + (texture != null ? texture.name : "");
                material.SetTexture(TextShaderUtilities.ID_MainTex, texture);
                material.SetFloat(TextShaderUtilities.ID_GradientScale, targetMaterial.GetFloat(TextShaderUtilities.ID_GradientScale));
                material.SetFloat(TextShaderUtilities.ID_TextureWidth, targetMaterial.GetFloat(TextShaderUtilities.ID_TextureWidth));
                material.SetFloat(TextShaderUtilities.ID_TextureHeight, targetMaterial.GetFloat(TextShaderUtilities.ID_TextureHeight));
                material.SetFloat(TextShaderUtilities.ID_WeightNormal, targetMaterial.GetFloat(TextShaderUtilities.ID_WeightNormal));
                material.SetFloat(TextShaderUtilities.ID_WeightBold, targetMaterial.GetFloat(TextShaderUtilities.ID_WeightBold));
            }
            else
            {
                material = new Material(targetMaterial);
            }
            s_FallbackMaterials[key] = material;
            return material;
        }

        public static Material GetFallbackMaterial(FontAsset fontAsset, Material sourceMaterial, int atlasIndex)
        {
            Texture texture = fontAsset.atlasTextures[atlasIndex];
            long key = ((long)sourceMaterial.GetHashCode() << 32) | (uint)texture.GetHashCode();
            if (s_FallbackMaterials.TryGetValue(key, out var material) && material != null) return material;
            material = new Material(sourceMaterial) { hideFlags = HideFlags.HideAndDontSave };
            material.SetTexture(TextShaderUtilities.ID_MainTex, texture);
            material.name = material.name + " + " + texture.name;
            s_FallbackMaterials[key] = material;
            return material;
        }
    }
}
