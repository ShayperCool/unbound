Shader "Probe/TreeWindDump"
{
    Properties
    {
        _Color ("Main Color", Color) = (1,1,1,1)
        _MainTex ("Base (RGB)", 2D) = "white" {}
        _Cutoff ("Alpha cutoff", Range(0,1)) = 0.5
        _UserColor ("User Color", Color) = (0,0,0,0)
    }
    SubShader
    {
        Pass
        {
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            float4 _Wind;
            float4x4 _TerrainEngineBendTree;
            float4 _UserColor;

            struct appdata
            {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
            };

            v2f vert(appdata v)
            {
                v2f o;
                o.pos = float4(v.uv * 2.0 - 1.0, 0.5, 1.0);
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                int x = (int)i.pos.x;
                if (x == 0) return _Wind;
                if (x == 1) return _TerrainEngineBendTree[0];
                if (x == 2) return _TerrainEngineBendTree[1];
                if (x == 3) return _TerrainEngineBendTree[2];
                if (x == 4) return _TerrainEngineBendTree[3];
                return _UserColor;
            }
            ENDCG
        }
    }
    Dependency "BillboardShader" = "Probe/TreeWindBillboardStub"
}
