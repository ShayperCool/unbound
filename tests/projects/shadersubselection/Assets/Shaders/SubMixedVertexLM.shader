Shader "Probe/SubSel/MixedVertexLM"
{
    SubShader
    {
        Tags { "SubId"="mix_vlm0" "Queue"="Geometry+48" }
        Pass
        {
            Name "VlmDrop"
            Tags { "LightMode"="VertexLM" "PassRole"="vlm0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(16/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "VlmCustomSurvive"
            Tags { "LightMode"="CustomVlm" "PassRole"="vlm1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_vlm1" "Queue"="Geometry+49" }
        Pass
        {
            Name "VlmSub1Keep"
            Tags { "LightMode"="MixVlm1" "PassRole"="vlms1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(48/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
