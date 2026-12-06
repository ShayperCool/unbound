Shader "Probe/SubSel/MixedSrp"
{
    SubShader
    {
        Tags { "SubId"="mix_srp0" "Queue"="Geometry+39" }
        Pass
        {
            Name "SrpDrop0"
            Tags { "LightMode"="CustomMode" "PassRole"="srp0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma exclude_renderers glcore vulkan metal
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 192/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SrpKeep1"
            Tags { "LightMode"="CustomMode" "PassRole"="srp1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SrpKeep2"
            Tags { "LightMode"="OtherMode" "PassRole"="srp2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 192/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
