Shader "Probe/SubSel/MixedSrpDefaultUnlit"
{
    SubShader
    {
        Tags { "SubId"="mix_srpdef0" "Queue"="Geometry+64" }
        Pass
        {
            Name "SrpDefDrop"
            Tags { "LightMode"="SRPDefaultUnlit" "PassRole"="srpdef0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(48/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SrpDefSib"
            Tags { "LightMode"="SRPDefaultUnlit" "PassRole"="srpdef1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "SrpDefCustomKeep"
            Tags { "LightMode"="CustomSrpDef" "PassRole"="srpdef2" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(80/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_srpdef1" "Queue"="Geometry+65" }
        Pass
        {
            Name "SrpDefSub1Keep"
            Tags { "LightMode"="MixSrpDef1" "PassRole"="srpdefs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
