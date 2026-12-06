Shader "Probe/SubSel/ExclWithFall"
{
    SubShader
    {
        Tags { "SubId"="own_excl" "ExclOnlyTag"="neverSeen" "Queue"="Geometry+31" }
        Pass
        {
            Name "OwnExcl"
            Tags { "LightMode"="OwnExclMode" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma exclude_renderers glcore vulkan metal
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(210/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/FallbackBase"
}
