Shader "Probe/SubSel/PipelineNoFallback"
{
    SubShader
    {
        LOD 200
        Tags { "RenderPipeline"="AlphaRP" "SubId"="nf_alpha" "Queue"="Geometry+15" }
        Pass
        {
            Name "NfAlpha0"
            Tags { "LightMode"="NfModeA0" "PassRole"="nfa0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 64/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "NfAlpha1"
            Tags { "LightMode"="NfModeA1" "PassRole"="nfa1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 96/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        LOD 100
        Tags { "RenderPipeline"="BetaRP" "SubId"="nf_beta" "Queue"="Geometry+16" }
        Pass
        {
            Name "NfBeta0"
            Tags { "LightMode"="NfModeB0" "PassRole"="nfb0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 64/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
