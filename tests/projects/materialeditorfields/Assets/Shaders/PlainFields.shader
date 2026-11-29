Shader "ProbeFields/Plain"
{
    Properties
    {
        _Color ("Color", Color) = (1,0.5,0.25,1)
        [HDR] _HdrColor ("HDR Color", Color) = (2,1,0.5,1)
        _EmissionColor ("Emission", Color) = (0,0,0,1)
        _Val ("Float Val", Float) = 1.5
        _Range ("Range Val", Range(0, 10)) = 5.0
        _InvRange ("Inv Range", Range(10, 0)) = 4.0
        _IntVal ("Int Val", Integer) = 7
        _Vec ("Vector Val", Vector) = (1,2,3,4)
        _MainTex ("Main Tex", 2D) = "white" {}
        [NoScaleOffset] _NoScaleTex ("NoScale Tex", 2D) = "white" {}
        [Normal] _BumpMap ("Bump Map", 2D) = "bump" {}
        [Normal] _CustomNormal ("Custom Normal", 2D) = "bump" {}
        _DetailNormalMap ("Detail Normal Map", 2D) = "bump" {}
        _NormalMap ("Normal Map", 2D) = "bump" {}
        _UnflaggedBump ("Unflagged Bump", 2D) = "bump" {}
        [NonModifiableTextureData] _NonModTex ("NonMod Tex", 2D) = "white" {}
        [PerRendererData] _PerRend ("Per Renderer", Float) = 2.0
        [HideInInspector] _Hidden ("Hidden", Float) = 1.0
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return 1; }
            ENDCG
        }
    }
}
