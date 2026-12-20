using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>A packed sprite's secondary textures: the packed properties bind its atlas page's
    /// secondary pages, the others stay its own, and each bind starts again from its own (measured
    /// in the Unity 6000.0.71f1 Editor, tests/projects/spriteatlassecondary).</summary>
    public class SpriteAtlasSecondaryTests : IDisposable
    {
        readonly List<Object> m_Made = new List<Object>();

        public void Dispose()
        {
            foreach (var o in m_Made) if (o) Object.DestroyImmediate(o);
        }

        Texture2D Texture(string name)
        {
            var t = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = name };
            m_Made.Add(t);
            return t;
        }

        static Dictionary<string, Texture2D> Secondary(Sprite sprite)
        {
            var list = new SecondarySpriteTexture[sprite.GetSecondaryTextureCount()];
            sprite.GetSecondaryTextures(list);
            var result = new Dictionary<string, Texture2D>();
            foreach (var s in list) result[s.name] = s.texture;
            return result;
        }

        [Fact]
        public void PackedPropertiesBindThePagesAndEachBindStartsFromTheSpritesOwn()
        {
            var normals = Texture("normals");
            var mask = Texture("mask");
            var sprite = Sprite.Create(Texture("main"), new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f, 0, SpriteMeshType.FullRect,
                Vector4.zero, false, new[]
                {
                    new SecondarySpriteTexture { name = "_NormalMap", texture = normals },
                    new SecondarySpriteTexture { name = "_MaskTex", texture = mask },
                });
            m_Made.Add(sprite);
            var normalsPage = Texture("page?_NormalMap");
            var maskPage = Texture("page?_MaskTex");
            Texture2D PageOf(string property) => property == "_NormalMap" ? normalsPage : property == "_MaskTex" ? maskPage : null;

            // Only the packed property takes the page's; the other stays the sprite's own.
            sprite.BindAtlasSecondary(new[] { "_NormalMap" }, PageOf);
            var bound = Secondary(sprite);
            Assert.Same(normalsPage, bound["_NormalMap"]);
            Assert.Same(mask, bound["_MaskTex"]);
            Assert.Same(normalsPage, sprite.SecondaryProperties()[Shader.PropertyToID("_NormalMap")]);

            // A second bind starts again from the sprite's own textures, not from the first bind's.
            sprite.BindAtlasSecondary(new[] { "_MaskTex" }, PageOf);
            bound = Secondary(sprite);
            Assert.Same(normals, bound["_NormalMap"]);
            Assert.Same(maskPage, bound["_MaskTex"]);

            // A packed property without a page keeps the sprite's own.
            sprite.BindAtlasSecondary(new[] { "_NormalMap", "_MaskTex" }, p => p == "_MaskTex" ? maskPage : null);
            bound = Secondary(sprite);
            Assert.Same(normals, bound["_NormalMap"]);
            Assert.Same(maskPage, bound["_MaskTex"]);

            // None packed (a page without secondary pages) restores them.
            sprite.BindAtlasSecondary(Array.Empty<string>(), PageOf);
            bound = Secondary(sprite);
            Assert.Same(normals, bound["_NormalMap"]);
            Assert.Same(mask, bound["_MaskTex"]);
            Assert.Same(normals, sprite.SecondaryProperties()[Shader.PropertyToID("_NormalMap")]);
        }

        [Fact]
        public void ASpriteNeverBoundIsLeftAsItIs()
        {
            var normals = Texture("normals");
            var sprite = Sprite.Create(Texture("main"), new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f, 0, SpriteMeshType.FullRect,
                Vector4.zero, false, new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = normals } });
            m_Made.Add(sprite);
            var before = sprite.SecondaryProperties();
            sprite.BindAtlasSecondary(Array.Empty<string>(), _ => throw new InvalidOperationException("no page is asked for"));
            Assert.Same(before, sprite.SecondaryProperties());
        }

        sealed class SingleTextureResolver : IReferenceResolver
        {
            readonly Texture2D m_Texture;
            public SingleTextureResolver(Texture2D texture) => m_Texture = texture;
            public Object Resolve(ObjectRef reference, Type expected) => expected == typeof(Texture2D) ? m_Texture : null;
        }

        [Fact]
        public void ImportedSecondaryGuidsBindPagesWithoutLoadingReplacedTexturesAndResetOnDeserialize()
        {
            var main = Texture("main");
            var sprite = Sprite.Create(main, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f);
            m_Made.Add(sprite);
            sprite.SetImportedSecondaryTextures(new[]
            {
                ("_NormalMap", "11111111111111111111111111111111"),
                ("_MaskTex", "22222222222222222222222222222222"),
            });
            var normalsPage = Texture("page?_NormalMap");
            var maskPage = Texture("page?_MaskTex");
            Texture2D PageOf(string property) => property == "_NormalMap" ? normalsPage : property == "_MaskTex" ? maskPage : null;

            sprite.BindAtlasSecondary(new[] { "_NormalMap", "_MaskTex" }, PageOf);
            var bound = Secondary(sprite);
            Assert.Same(normalsPage, bound["_NormalMap"]);
            Assert.Same(maskPage, bound["_MaskTex"]);
            Assert.Same(normalsPage, sprite.SecondaryProperties()[Shader.PropertyToID("_NormalMap")]);

            // Rebinding to a subset starts from the original GUID list; an unresolvable own GUID resolves to null.
            sprite.BindAtlasSecondary(new[] { "_MaskTex" }, PageOf);
            bound = Secondary(sprite);
            Assert.Null(bound["_NormalMap"]);
            Assert.Same(maskPage, bound["_MaskTex"]);

            // Restoring with empty packed list restores the lazy GUID table cleanly.
            sprite.BindAtlasSecondary(Array.Empty<string>(), PageOf);
            Assert.Equal(2, sprite.GetSecondaryTextureCount());

            // ReadSerialized resets prior atlas secondary bindings cleanly (including m_OwnSecondaryGuids
            // and m_SecondaryBound so a subsequent empty BindAtlasSecondary cannot restore old entries).
            var imported = new Texture2D(64, 64, TextureFormat.RGBA32, false) { name = "Imported" };
            m_Made.Add(imported);
            var yaml = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "SpriteFixtures", "Rectangle.asset"));
            var doc = UnityYamlText.Parse(yaml)[0];
            sprite.ReadSerialized(doc.Body.ToNode(), new SingleTextureResolver(imported));
            Assert.Equal(0, sprite.GetSecondaryTextureCount());
            Assert.Null(sprite.SecondaryProperties());
            sprite.BindAtlasSecondary(Array.Empty<string>(), PageOf);
            Assert.Equal(0, sprite.GetSecondaryTextureCount());
            Assert.Null(sprite.SecondaryProperties());
        }

        [Fact]
        public void SetSecondaryTexturesNormalizesNamesPreservesOrderDuplicatesAndNullTextures()
        {
            var main = Texture("main");
            var normA = Texture("normA");
            var normB = Texture("normB");
            var mask = Texture("mask");
            var sprite = Sprite.Create(main, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f);
            m_Made.Add(sprite);

            var input = new[]
            {
                new SecondarySpriteTexture { name = "_NormalMap", texture = normA },
                new SecondarySpriteTexture { name = null, texture = mask },
                new SecondarySpriteTexture { name = "_MaskTex", texture = null },
                new SecondarySpriteTexture { name = "_NormalMap", texture = normB },
            };
            sprite.SetSecondaryTextures(input);
            // Mutating the caller's array after SetSecondaryTextures must not affect the sprite.
            input[0] = new SecondarySpriteTexture { name = "Mutated", texture = null };

            Assert.Equal(4, sprite.GetSecondaryTextureCount());
            var got = new SecondarySpriteTexture[4];
            Assert.Equal(4, sprite.GetSecondaryTextures(got));
            Assert.Equal("_NormalMap", got[0].name);
            Assert.Same(normA, got[0].texture);
            Assert.Equal("", got[1].name);
            Assert.Same(mask, got[1].texture);
            Assert.Equal("_MaskTex", got[2].name);
            Assert.Null(got[2].texture);
            Assert.Equal("_NormalMap", got[3].name);
            Assert.Same(normB, got[3].texture);

            var props = sprite.SecondaryProperties();
            Assert.NotNull(props);
            Assert.Single(props);
            Assert.Same(normB, props[Shader.PropertyToID("_NormalMap")]);

            // Clearing resets both counts and cached properties.
            sprite.SetSecondaryTextures(Array.Empty<SecondarySpriteTexture>());
            Assert.Equal(0, sprite.GetSecondaryTextureCount());
            Assert.Null(sprite.SecondaryProperties());
        }

        [Fact]
        public void ParseImportedSpritesAotPreservesSecondaryTexturesAndControlOmitsThem()
        {
            var tex = Texture("Sheet");
            const string json =
                "{\"name\":\"Sheet\",\"sprites\":[" +
                "{\"fileId\":21300000,\"name\":\"Lit\",\"spriteId\":\"0123456789abcdef0123456789abcdef\"," +
                "\"rect\":[0,0,16,16],\"pivot\":[0.5,0.5],\"border\":[0,0,0,0],\"pixelsPerUnit\":128,\"meshType\":1,\"polygon\":true," +
                "\"secondaryTextures\":[{\"name\":\"_NormalMap\",\"guid\":\"bd51d1c95d93f4c4ea80ec06b313d738\"},{\"name\":\"_MaskTex\",\"guid\":\"b43702050f984184a89e05e555594533\"}]}," +
                "{\"fileId\":21300002,\"name\":\"Plain\",\"rect\":[0,0,8,8],\"pivot\":[0.5,0.5],\"border\":[0,0,0,0],\"pixelsPerUnit\":100,\"meshType\":0,\"polygon\":false}" +
                "]}";

            var parsed = AssetImporters.ParseImportedSpritesAot(tex, "Fallback", json);
            Assert.Equal(2, parsed.Count);

            var lit = parsed[0].Sprite;
            m_Made.Add(lit);
            Assert.Equal(21300000, parsed[0].FileId);
            Assert.Equal("Lit", lit.name);
            Assert.True(lit.m_IsPolygon);
            Assert.Equal("0123456789abcdef0123456789abcdef", lit.m_SpriteID.ToString());
            var normalsPage = Texture("page?_NormalMap");
            var maskPage = Texture("page?_MaskTex");
            Texture2D PageOf(string property) => property == "_NormalMap" ? normalsPage : property == "_MaskTex" ? maskPage : null;
            lit.BindAtlasSecondary(new[] { "_NormalMap", "_MaskTex" }, PageOf);
            var bound = Secondary(lit);
            Assert.Equal(2, bound.Count);
            Assert.Same(normalsPage, bound["_NormalMap"]);
            Assert.Same(maskPage, bound["_MaskTex"]);

            var plain = parsed[1].Sprite;
            m_Made.Add(plain);
            Assert.Equal(21300002, parsed[1].FileId);
            Assert.False(plain.m_IsPolygon);
            Assert.Equal(0, plain.GetSecondaryTextureCount());
        }
    }
}
