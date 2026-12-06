Shader "Probe/SubSel/MixedUntagged"
{
    SubShader
    {
        Tags { "SubId"="mix_untag0" "Queue"="Geometry+33" }
        Pass
        {
            Name "DropUntagged"
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma exclude_renderers glcore vulkan metal
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SurviveUntagged"
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 160/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_untag1" "Queue"="Geometry+34" }
        Pass
        {
            Name "Sub1Keep"
            Tags { "LightMode"="MixU1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
