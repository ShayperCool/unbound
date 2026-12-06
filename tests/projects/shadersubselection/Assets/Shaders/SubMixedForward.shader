Shader "Probe/SubSel/MixedForward"
{
    SubShader
    {
        Tags { "SubId"="mix_fwd0" "Queue"="Geometry+35" }
        Pass
        {
            Name "FwdBaseKeep"
            Tags { "LightMode"="ForwardBase" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "FwdAddDrop"
            Tags { "LightMode"="ForwardAdd" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma exclude_renderers glcore vulkan metal
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 160/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_fwd1" "Queue"="Geometry+36" }
        Pass
        {
            Name "FwdSub1Keep"
            Tags { "LightMode"="MixF1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
