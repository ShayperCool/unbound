Shader "Probe/SubSel/Pipeline"
{
    SubShader
    {
        LOD 300
        Tags { "RenderPipeline"="AlphaRP,BetaRP" "SubId"="ab" "Queue"="Geometry+10" }
        Pass
        {
            Name "AB_First"
            Tags { "LightMode"="ModeAB0" "PassRole"="ab0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 64/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "AB_Second"
            Tags { "LightMode"="ModeAB1" "PassRole"="ab1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 96/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Tags { "LightMode"="ModeAB2" "PassRole"="ab2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        LOD 200
        Tags { "RenderPipeline"="GammaRP" "SubId"="gamma" "Queue"="Geometry+11" }
        Pass
        {
            Name "GammaOnly"
            Tags { "LightMode"="ModeGamma" "PassRole"="gamma0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 64/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        LOD 100
        Tags { "RenderPipeline"="" "SubId"="emptyTag" "Queue"="Geometry+12" }
        Pass
        {
            Name "EmptyTagPass"
            Tags { "LightMode"="ModeEmpty" "PassRole"="empty0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 64/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/FallbackBase"
}
