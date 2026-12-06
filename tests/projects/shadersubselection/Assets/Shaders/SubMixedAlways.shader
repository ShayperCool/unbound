Shader "Probe/SubSel/MixedAlways"
{
    SubShader
    {
        Tags { "SubId"="mix_alw0" "Queue"="Geometry+52" }
        Pass
        {
            Name "AlwDrop"
            Tags { "LightMode"="Always" "PassRole"="alw0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(112/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "AlwSib"
            Tags { "LightMode"="Always" "PassRole"="alw1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "AlwCustomKeep"
            Tags { "LightMode"="CustomAlw" "PassRole"="alw2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(144/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_alw1" "Queue"="Geometry+53" }
        Pass
        {
            Name "AlwSub1Keep"
            Tags { "LightMode"="MixAlw1" "PassRole"="alws1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 192/255.0, 32/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
