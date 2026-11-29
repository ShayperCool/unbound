using System;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Assertions;
using UnityEngine.Rendering;

namespace UnityEditor.Rendering
{
    public enum ShaderType
    {
        Vertex = 1,
        Fragment = 2,
        Geometry = 3,
        Hull = 4,
        Domain = 5,
        RayTracing = 6,
        [Obsolete("Please use ShaderType.RayTracing instead. ShaderType.Surface was added incorrectly, and is not supposed to be part of this enumeration. (UnityUpgradable) -> ShaderType.RayTracing", false)]
        Surface = 6,
        Count = 7,
    }
}

namespace UnityEditor
{
    [Serializable]
    public partial struct ShaderInfo
    {
        [SerializeField] internal string m_Name;
        [SerializeField] internal bool m_Supported;
        [SerializeField] internal bool m_HasErrors;
        [SerializeField] internal bool m_HasWarnings;

        public string name => m_Name;
        public bool supported => m_Supported;
        public bool hasErrors => m_HasErrors;
        public bool hasWarnings => m_HasWarnings;
    }

    /// <summary>
    /// Editor shader metadata wrapper exposing subshaders, passes, tags, LOD, stages, and source code
    /// (Unity 6000.0 <c>ShaderData</c>, measured in tests/projects/graphicsrest).
    /// </summary>
    public partial class ShaderData
    {
        public partial class Subshader
        {
            internal enum Type
            {
                Runtime = 0,
                Serialized = 1,
            }

            internal ShaderData m_Data;
            internal int m_SubshaderIndex;
            readonly Func<Shader, int, ShaderTagId, ShaderTagId> m_FindTagValue;

            internal Subshader(ShaderData data, int subshaderIndex, Type type = Type.Runtime)
            {
                m_Data = data;
                m_SubshaderIndex = subshaderIndex;
                m_FindTagValue = type == Type.Serialized ? s_SerializedFindTagValue : s_RuntimeFindTagValue;
            }

            internal Shader SourceShader => m_Data.SourceShader;

            public int PassCount => ShaderUtil.GetShaderTotalPassCount(m_Data.SourceShader, m_SubshaderIndex);

            public int LevelOfDetail => ShaderUtil.GetSubshaderLOD(m_Data.SourceShader, m_SubshaderIndex);

            static readonly Func<Shader, int, ShaderTagId, ShaderTagId> s_SerializedFindTagValue = (sourceShader, subshaderIndex, tag) =>
                new ShaderTagId { id = ShaderUtil.FindSerializedSubShaderTagValue(sourceShader, subshaderIndex, tag.id) };

            static readonly Func<Shader, int, ShaderTagId, ShaderTagId> s_RuntimeFindTagValue = (sourceShader, subshaderIndex, tag) =>
            {
                if (subshaderIndex < 0 || subshaderIndex >= sourceShader.subshaderCount)
                {
                    Debug.LogErrorFormat("Subshader index is incorrect: {0}, shader {1} has {2} subshaders.", subshaderIndex, sourceShader, sourceShader.subshaderCount);
                    return ShaderTagId.none;
                }
                return sourceShader.FindSubshaderTagValue(subshaderIndex, tag);
            };

            public ShaderTagId FindTagValue(ShaderTagId tag) => m_FindTagValue(SourceShader, m_SubshaderIndex, tag);

            public Pass GetPass(int passIndex)
            {
                if (passIndex < 0 || passIndex >= PassCount)
                {
                    Debug.LogErrorFormat("Pass index is incorrect: {0}, shader {1} has {2} passes.", passIndex, SourceShader, PassCount);
                    return null;
                }
                return new Pass(this, passIndex);
            }
        }

        public partial class Pass
        {
            readonly Subshader m_Subshader;
            readonly int m_PassIndex;

            internal static GraphicsTier kNoGraphicsTier = (GraphicsTier)(-1);

            internal Pass(Subshader subshader, int passIndex)
            {
                m_Subshader = subshader;
                m_PassIndex = passIndex;
            }

            internal Shader SourceShader => m_Subshader.m_Data.SourceShader;
            internal int SubshaderIndex => m_Subshader.m_SubshaderIndex;

            public string SourceCode => ShaderUtil.GetShaderPassSourceCode(SourceShader, SubshaderIndex, m_PassIndex);
            public string Name => ShaderUtil.GetShaderPassName(SourceShader, SubshaderIndex, m_PassIndex);
            public bool IsGrabPass => ShaderUtil.IsGrabPass(SourceShader, SubshaderIndex, m_PassIndex);

            public ShaderTagId FindTagValue(ShaderTagId tagName)
            {
                int id = ShaderUtil.FindPassTagValue(SourceShader, m_Subshader.m_SubshaderIndex, m_PassIndex, tagName.id);
                return new ShaderTagId { id = id };
            }

            public bool HasShaderStage(ShaderType shaderType) =>
                ShaderUtil.PassHasShaderStage(SourceShader, SubshaderIndex, m_PassIndex, shaderType);
        }

        public int ActiveSubshaderIndex => ShaderUtil.GetShaderActiveSubshaderIndex(SourceShader);
        public int SubshaderCount => ShaderUtil.GetShaderSubshaderCount(SourceShader);
        public int SerializedSubshaderCount => ShaderUtil.GetShaderSerializedSubshaderCount(SourceShader);

        public Shader SourceShader { get; private set; }

        public Subshader ActiveSubshader
        {
            get
            {
                var index = ActiveSubshaderIndex;
                if (index < 0 || index >= SubshaderCount) return null;
                return new Subshader(this, index);
            }
        }

        internal ShaderData(Shader sourceShader)
        {
            Assert.IsNotNull(sourceShader);
            SourceShader = sourceShader;
        }

        public Subshader GetSubshader(int index)
        {
            if (index < 0 || index >= SubshaderCount)
            {
                Debug.LogErrorFormat("Subshader index is incorrect: {0}, shader {1} has {2} subshaders.", index, SourceShader, SubshaderCount);
                return null;
            }
            return new Subshader(this, index);
        }

        public Subshader GetSerializedSubshader(int index)
        {
            if (index < 0 || index >= SerializedSubshaderCount)
            {
                Debug.LogErrorFormat("Serialized Subshader index is incorrect: {0}, shader {1} has {2} serialized subshaders.", index, SourceShader, SerializedSubshaderCount);
                return null;
            }
            return new Subshader(this, index, Subshader.Type.Serialized);
        }
    }
}
