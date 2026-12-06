Shader "Probe/SubSel/MixedDeferred"
{
    SubShader
    {
        Tags { "SubId"="mix_def0" "Queue"="Geometry+58" }
        Pass
        {
            Name "DefDrop"
            Tags { "LightMode"="Deferred" "PassRole"="def0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(80/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "DefSib"
            Tags { "LightMode"="Deferred" "PassRole"="def1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "DefCustomKeep"
            Tags { "LightMode"="CustomDef" "PassRole"="def2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(112/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_def1" "Queue"="Geometry+59" }
        Pass
        {
            Name "DefSub1Keep"
            Tags { "LightMode"="MixDef1" "PassRole"="defs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
