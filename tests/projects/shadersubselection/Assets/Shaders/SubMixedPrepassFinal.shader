Shader "Probe/SubSel/MixedPrepassFinal"
{
    SubShader
    {
        Tags { "SubId"="mix_pref0" "Queue"="Geometry+56" }
        Pass
        {
            Name "PreFinalDrop"
            Tags { "LightMode"="PrepassFinal" "PassRole"="pref0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(16/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreFinalSame"
            Tags { "LightMode"="PrepassFinal" "PassRole"="pref0b" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(24/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreBaseSib"
            Tags { "LightMode"="PrepassBase" "PassRole"="pref1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreFCustomKeep"
            Tags { "LightMode"="CustomPreF" "PassRole"="pref2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(48/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_pref1" "Queue"="Geometry+57" }
        Pass
        {
            Name "PreFSub1Keep"
            Tags { "LightMode"="MixPreF1" "PassRole"="prefs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
