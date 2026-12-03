Shader "Probe/TreeWindBillboardStub"
{
    Properties
    {
        _Color ("Main Color", Color) = (1,1,1,1)
        _MainTex ("Base (RGB)", 2D) = "white" {}
        _Cutoff ("Alpha cutoff", Range(0,1)) = 0.5
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; };
            float4 vert(appdata v) : SV_POSITION { return UnityObjectToClipPos(v.vertex); }
            float4 frag() : SV_Target { return float4(1, 1, 1, 1); }
            ENDCG
        }
    }
}
