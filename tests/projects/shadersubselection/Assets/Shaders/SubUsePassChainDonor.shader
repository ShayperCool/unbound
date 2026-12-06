Shader "Probe/SubSel/UsePassChainDonor"
{
    SubShader
    {
        Tags { "SubId"="chain_donor0" "Queue"="Geometry+74" }
        UsePass "Probe/SubSel/UsePassChainLeaf/CHAINTARGET"
    }
    SubShader
    {
        Tags { "SubId"="chain_donor1" "Queue"="Geometry+74" }
        Pass
        {
            Name "ChainTarget"
            Tags { "LightMode"="CustomChainDirect" "PassRole"="chain_direct" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(128/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
