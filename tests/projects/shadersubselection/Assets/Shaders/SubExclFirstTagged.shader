Shader "Probe/SubSel/ExclFirstTagged"
{
    SubShader
    {
        Tags { "SubId"="excl0" "ExclOnlyTag"="shouldNotBeSeen" "Queue"="Geometry+31" }
        Pass
        {
            Name "ExclP0"
            Tags { "LightMode"="ExclLm0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(230/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="kept1" "KeptTag"="fromKept1" "Queue"="Geometry+32" }
        Pass
        {
            Name "KeptP0"
            Tags { "LightMode"="KeptLm0" "PassRole"="kept0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "KeptP1"
            Tags { "LightMode"="KeptLm1" "PassRole"="kept1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 160/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
