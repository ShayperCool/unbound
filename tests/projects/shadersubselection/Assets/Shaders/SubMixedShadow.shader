Shader "Probe/SubSel/MixedShadow"
{
    SubShader
    {
        Tags { "SubId"="mix_sh0" "Queue"="Geometry+37" }
        Pass
        {
            Name "ShFwdKeep"
            Tags { "LightMode"="ForwardBase" "PassRole"="shfwd" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 192/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "ShCasterDrop"
            Tags { "LightMode"="ShadowCaster" "PassRole"="shdrop" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_sh1" "Queue"="Geometry+38" }
        Pass
        {
            Name "ShSub1"
            Tags { "LightMode"="MixSh1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 192/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
