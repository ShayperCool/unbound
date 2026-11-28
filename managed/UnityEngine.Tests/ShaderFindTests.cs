using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Verifies <see cref="Shader.Find"/> excludes Editor-only shaders, non-shader
    /// built-ins, and unknown <c>Hidden/*</c> names while keeping built-in runtime shaders and
    /// private <see cref="BuiltinShaders.Internal"/> shaders working (measured in Unity 6000.0.71f1:
    /// <c>tests/projects/shaderfind</c>, <c>tests/projects/editorpreviewtexture</c>).</summary>
    [Collection("Engine")]
    public class ShaderFindTests
    {
        static readonly BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;
        static readonly Dictionary<string, Shader> s_PublicCache =
            (Dictionary<string, Shader>)typeof(Shader).GetField("s_ByName", PrivateStatic).GetValue(null);
        static readonly Dictionary<string, Shader> s_BuiltinCache =
            (Dictionary<string, Shader>)typeof(BuiltinShaders).GetField("s_Shaders", PrivateStatic).GetValue(null);
        static readonly Dictionary<string, Shader> s_InternalCache =
            (Dictionary<string, Shader>)typeof(BuiltinShaders).GetField("s_InternalShaders", PrivateStatic).GetValue(null);

        [Fact]
        public void EditorOnlyAndUnknownHiddenShadersReturnNullAndInternalLookupDoesNotLeak()
        {
            string[] editorAndMissing =
            {
                "Hidden/Preview Color2D",
                "Hidden/Preview Alpha",
                "Hidden/Preview Transparent",
                "Hidden/Preview Encoded Normals",
                "Hidden/Editor Gizmo",
                "Hidden/Editor Gizmo Lit",
                "Hidden/OpaqueSelection",
                "Hidden/SceneViewSelectedOutline",
                "Hidden/Internal-GUIButton",
                "Hidden/Internal-Clear",
                "Hidden/Unbound/Masked/Hidden/Internal-UIRDefault",
                "Hidden/DoesNotExist",
            };

            try
            {
                foreach (var name in editorAndMissing)
                {
                    Assert.Null(Shader.Find(name));
                    var internalShader = BuiltinShaders.Internal(name);
                    Assert.NotNull(internalShader);
                    Assert.Equal(name, internalShader.name);
                    // Loading an internal shader must not leak into Shader.Find.
                    Assert.Null(Shader.Find(name));
                }
            }
            finally
            {
                foreach (var name in editorAndMissing)
                {
                    s_PublicCache.Remove(name);
                    s_BuiltinCache.Remove(name);
                    if (s_InternalCache.Remove(name, out var s) && s != null)
                        Object.DestroyImmediate(s);
                }
            }
        }

        [Fact]
        public void BuiltinTableLookupRequiresShaderClassId48AndRejectsOtherClasses()
        {
            const long shaderId = 900001;
            const long meshId = 900002;
            const long materialId = 900003;
            const long fontId = 900004;
            const long spriteId = 900005;
            const string shaderName = "Tests/ShaderFind/BuiltinShader";
            const string meshName = "Tests/ShaderFind/Cube";
            const string materialName = "Tests/ShaderFind/Default-Material";
            const string fontName = "Tests/ShaderFind/LegacyRuntime";
            const string spriteName = "Tests/ShaderFind/UISprite";

            const string standaloneHiddenA = "Hidden/VideoComposite";
            const string standaloneHiddenB = "Hidden/Internal-Loading";

            s_PublicCache.Remove(standaloneHiddenA);
            s_PublicCache.Remove(standaloneHiddenB);
            if (s_BuiltinCache.Remove(standaloneHiddenA, out var oldA) && oldA != null) Object.DestroyImmediate(oldA);
            if (s_BuiltinCache.Remove(standaloneHiddenB, out var oldB) && oldB != null) Object.DestroyImmediate(oldB);

            BuiltinShaders.ExtraNames[shaderId] = shaderName;
            BuiltinObjects.ExtraClasses[shaderId] = 48;
            BuiltinShaders.DefaultNames[meshId] = meshName;
            BuiltinObjects.DefaultClasses[meshId] = 43;
            BuiltinShaders.ExtraNames[materialId] = materialName;
            BuiltinObjects.ExtraClasses[materialId] = 21;
            BuiltinShaders.DefaultNames[fontId] = fontName;
            BuiltinObjects.DefaultClasses[fontId] = 128;
            BuiltinShaders.ExtraNames[spriteId] = spriteName;
            BuiltinObjects.ExtraClasses[spriteId] = 213;

            try
            {
                Assert.True(BuiltinShaders.IsBuiltin(shaderName));
                var found = Shader.Find(shaderName);
                Assert.NotNull(found);
                Assert.Equal(shaderName, found.name);

                // Non-shader entries in unity_builtin_extra / unity default resources must not match.
                foreach (var nonShader in new[] { meshName, materialName, fontName, spriteName })
                {
                    Assert.False(BuiltinShaders.IsBuiltin(nonShader));
                    Assert.Null(Shader.Find(nonShader));
                }

                // When builtin tables are populated, standalone-hidden names absent from the
                // populated tables must return null rather than falling back to s_StandaloneRuntimeHidden.
                Assert.Null(Shader.Find(standaloneHiddenA));
                Assert.Null(Shader.Find(standaloneHiddenB));
            }
            finally
            {
                BuiltinShaders.ExtraNames.Remove(shaderId);
                BuiltinObjects.ExtraClasses.Remove(shaderId);
                BuiltinShaders.DefaultNames.Remove(meshId);
                BuiltinObjects.DefaultClasses.Remove(meshId);
                BuiltinShaders.ExtraNames.Remove(materialId);
                BuiltinObjects.ExtraClasses.Remove(materialId);
                BuiltinShaders.DefaultNames.Remove(fontId);
                BuiltinObjects.DefaultClasses.Remove(fontId);
                BuiltinShaders.ExtraNames.Remove(spriteId);
                BuiltinObjects.ExtraClasses.Remove(spriteId);
                s_PublicCache.Remove(shaderName);
                s_PublicCache.Remove(standaloneHiddenA);
                s_PublicCache.Remove(standaloneHiddenB);
                if (s_BuiltinCache.Remove(shaderName, out var s) && s != null)
                    Object.DestroyImmediate(s);
            }
        }
    }
}
