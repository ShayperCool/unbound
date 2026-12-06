Shader "Probe/SubSel/TagOrder"
{
    SubShader
    {
        LOD 300
        Tags { "OnlyFirst"="first0" "Shared"="from0" "Queue"="Geometry+1" }
        Pass
        {
            Name "FirstPass"
            Tags { "LightMode"="Always" "PassRole"="first" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        LOD 200
        Tags { "RenderPipeline"="AlphaRP" "LaterTag"="fromSub1Alpha" "Shared"="from1" "Queue"="Geometry+2" }
        Pass
        {
            Name "AlphaPass"
            Tags { "LightMode"="AlphaMode" "PassRole"="roleAlpha" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        LOD 100
        Tags { "LaterTag"="fromSub2Untagged" "Sub2Only"="only2" "Shared"="from2" "Queue"="Geometry+3" }
        Pass
        {
            Name "LowPass"
            Tags { "LightMode"="Always" "PassRole"="low" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/FallbackBase"
}
