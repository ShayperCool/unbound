Shader "Probe/SubSel/MixedMeta"
{
    SubShader
    {
        Tags { "SubId"="mix_meta0" "Queue"="Geometry+60" }
        Pass
        {
            Name "MetaDrop"
            Tags { "LightMode"="Meta" "PassRole"="meta0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(144/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "MetaSib"
            Tags { "LightMode"="Meta" "PassRole"="meta1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "MetaCustomKeep"
            Tags { "LightMode"="CustomMeta" "PassRole"="meta2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(176/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_meta1" "Queue"="Geometry+61" }
        Pass
        {
            Name "MetaSub1Keep"
            Tags { "LightMode"="MixMeta1" "PassRole"="metas1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 160/255.0, 64/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
