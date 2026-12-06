Shader "Probe/SubSel/UsePassDonor"
{
    SubShader
    {
        Tags { "SubId"="donor_other" "Queue"="Geometry+67" }
        Pass
        {
            Name "DonorUnrelated"
            Tags { "LightMode"="CustomDonorOther" "PassRole"="donor_other" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(152/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="donor0" "Queue"="Geometry+68" }
        Pass
        {
            Name "DonorPreBase"
            Tags { "LightMode"="PrepassBase" "PassRole"="donor_pb" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 128/255.0, 96/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
