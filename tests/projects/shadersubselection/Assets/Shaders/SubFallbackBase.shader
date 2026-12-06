Shader "Probe/SubSel/FallbackBase"
{
    SubShader
    {
        LOD 50
        Tags { "LaterTag"="fromFallback" "FallOnly"="fbVal" "Shared"="fromFb" "SubId"="fb0" "Queue"="Geometry+4" }
        Pass
        {
            Name "FbPass0"
            Tags { "LightMode"="FbMode0" "PassRole"="fb0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 0, 0, 1); }
            ENDCG
        }
        Pass
        {
            Name "FbPass1"
            Tags { "LightMode"="FbMode1" "PassRole"="fb1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 32/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
