Shader "Probe/SubSel/MixedPrepassUsePassInherit"
{
    SubShader
    {
        Tags { "SubId"="mix_preinh0" "Queue"="Geometry+77" }
        Pass
        {
            Name "PreInhDrop"
            Tags { "LightMode"="PrepassBase" "PassRole"="preinh0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(176/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
        UsePass "Probe/SubSel/UsePassInheritDonor/INHPREBASE"
        Pass
        {
            Name "PreInhFinalKeep"
            Tags { "LightMode"="PrepassFinal" "PassRole"="preinh1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_preinh1" "Queue"="Geometry+78" }
        Pass
        {
            Name "PreInhSub1Keep"
            Tags { "LightMode"="MixPreInh1" "PassRole"="preinhs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
