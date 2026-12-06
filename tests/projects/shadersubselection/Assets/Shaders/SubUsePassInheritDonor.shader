Shader "Probe/SubSel/UsePassInheritDonor"
{
    SubShader
    {
        Tags { "LightMode"="PrepassBase" "SubId"="inh_donor0" "Queue"="Geometry+76" }
        Pass
        {
            Name "InhPreBase"
            Tags { "PassRole"="inh_pb" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
