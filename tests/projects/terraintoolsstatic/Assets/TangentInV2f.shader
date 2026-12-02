Shader "Probe/TangentInV2f"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        Tags { "RenderType"="Opaque" "TerrainCompatible"="True" }
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; float4 t : TANGENT; };
            v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); o.t = float4(1,0,0,1); return o; }
            fixed4 frag(v2f i) : SV_Target { return i.t; }
            ENDCG
        }
    }
}
