Shader "Probe/SubSel/MixedVertexLMRGBM"
{
    SubShader
    {
        Tags { "SubId"="mix_vlmr0" "Queue"="Geometry+50" }
        Pass
        {
            Name "VlmrDrop"
            Tags { "LightMode"="VertexLMRGBM" "PassRole"="vlmr0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "VlmrCustomSurvive"
            Tags { "LightMode"="CustomVlmr" "PassRole"="vlmr1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(80/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_vlmr1" "Queue"="Geometry+51" }
        Pass
        {
            Name "VlmrSub1Keep"
            Tags { "LightMode"="MixVlmr1" "PassRole"="vlmrs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
