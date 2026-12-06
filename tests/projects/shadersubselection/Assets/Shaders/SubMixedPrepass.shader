Shader "Probe/SubSel/MixedPrepass"
{
    SubShader
    {
        Tags { "SubId"="mix_pre0" "Queue"="Geometry+54" }
        Pass
        {
            Name "PreBaseDrop"
            Tags { "LightMode"="PrepassBase" "PassRole"="pre0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(176/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreBaseSame"
            Tags { "LightMode"="PrepassBase" "PassRole"="pre0b" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(184/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreFinalSib"
            Tags { "LightMode"="PrepassFinal" "PassRole"="pre1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreCustomKeep"
            Tags { "LightMode"="CustomPre" "PassRole"="pre2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(208/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_pre1" "Queue"="Geometry+55" }
        Pass
        {
            Name "PreSub1Keep"
            Tags { "LightMode"="MixPre1" "PassRole"="pres1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
