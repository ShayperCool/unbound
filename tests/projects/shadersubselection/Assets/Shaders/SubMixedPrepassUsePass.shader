Shader "Probe/SubSel/MixedPrepassUsePass"
{
    SubShader
    {
        Tags { "SubId"="mix_preup0" "Queue"="Geometry+69" }
        Pass
        {
            Name "PreUpDrop"
            Tags { "LightMode"="PrepassBase" "PassRole"="preup0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(176/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
        UsePass "Probe/SubSel/UsePassDonor/DONORPREBASE"
        Pass
        {
            Name "PreUpFinalKeep"
            Tags { "LightMode"="PrepassFinal" "PassRole"="preup1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "PreUpCustomKeep"
            Tags { "LightMode"="CustomPreUp" "PassRole"="preup2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(208/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_preup1" "Queue"="Geometry+70" }
        Pass
        {
            Name "PreUpSub1Keep"
            Tags { "LightMode"="MixPreUp1" "PassRole"="preups1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
