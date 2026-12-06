Shader "Probe/SubSel/MixedSubTagConflict"
{
    SubShader
    {
        Tags { "LightMode"="Meta" "SubId"="mix_subtag0" "Queue"="Geometry+66" }
        Pass
        {
            Name "SubTagUntaggedDrop"
            Tags { "PassRole"="subtag0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(112/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SubTagCustomKeep"
            Tags { "LightMode"="CustomSubTag" "PassRole"="subtag1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_subtag1" "Queue"="Geometry+67" }
        Pass
        {
            Name "SubTagSub1Keep"
            Tags { "LightMode"="MixSubTag1" "PassRole"="subtags1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(144/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
