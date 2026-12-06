Shader "Probe/SubSel/NegLod"
{
    SubShader
    {
        LOD 200
        Tags { "SubId"="lod200" "Queue"="Geometry+20" }
        Pass
        {
            Name "Lod200_A"
            Tags { "LightMode"="Lm200A" "PassRole"="l200a" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "Lod200_B"
            Tags { "LightMode"="Lm200B" "PassRole"="l200b" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 160/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="lod0" "Queue"="Geometry+21" }
        Pass
        {
            Name "Lod0_A"
            Tags { "LightMode"="Lm0A" "PassRole"="l0a" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 128/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
