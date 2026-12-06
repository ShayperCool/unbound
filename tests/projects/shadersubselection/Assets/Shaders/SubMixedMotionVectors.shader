Shader "Probe/SubSel/MixedMotionVectors"
{
    SubShader
    {
        Tags { "SubId"="mix_mv0" "Queue"="Geometry+62" }
        Pass
        {
            Name "MvDrop"
            Tags { "LightMode"="MotionVectors" "PassRole"="mv0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(208/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "MvSib"
            Tags { "LightMode"="MotionVectors" "PassRole"="mv1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "MvCustomKeep"
            Tags { "LightMode"="CustomMv" "PassRole"="mv2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(16/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_mv1" "Queue"="Geometry+63" }
        Pass
        {
            Name "MvSub1Keep"
            Tags { "LightMode"="MixMv1" "PassRole"="mvs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
