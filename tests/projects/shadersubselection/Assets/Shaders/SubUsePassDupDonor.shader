Shader "Probe/SubSel/UsePassDupDonor"
{
    SubShader
    {
        Tags { "SubId"="dup_donor0" "Queue"="Geometry+71" }
        Pass
        {
            Name "DupTarget"
            Tags { "LightMode"="CustomDupFirst" "PassRole"="dup_first" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(32/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
        Pass
        {
            Name "DupTarget"
            Tags { "LightMode"="CustomDupLast" "PassRole"="dup_last" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(64/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
