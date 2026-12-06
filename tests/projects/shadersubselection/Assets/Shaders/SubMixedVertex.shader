Shader "Probe/SubSel/MixedVertex"
{
    SubShader
    {
        Tags { "SubId"="mix_vtx0" "Queue"="Geometry+41" }
        Pass
        {
            Name "VtxDrop"
            Tags { "LightMode"="Vertex" "PassRole"="vtx0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "VtxCustomSurvive"
            Tags { "LightMode"="CustomVtx" "PassRole"="vtx1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(80/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_vtx1" "Queue"="Geometry+42" }
        Pass
        {
            Name "VtxSub1Keep"
            Tags { "LightMode"="MixV1" "PassRole"="vtxs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(112/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
