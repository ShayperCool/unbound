Shader "Probe/SubSel/MixedShadowSibling"
{
    SubShader
    {
        Tags { "SubId"="mix_shsib0" "Queue"="Geometry+40" }
        Pass
        {
            Name "ShSibDrop"
            Tags { "LightMode"="ShadowCaster" "PassRole"="sib0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(16/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "ShSibSecond"
            Tags { "LightMode"="ShadowCaster" "PassRole"="sib1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "ShSibFwdKeep"
            Tags { "LightMode"="ForwardBase" "PassRole"="sibfwd" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(48/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
