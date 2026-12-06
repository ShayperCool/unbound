Shader "Probe/SubSel/UsePassChainLeaf"
{
    SubShader
    {
        Tags { "SubId"="chain_leaf0" "Queue"="Geometry+73" }
        Pass
        {
            Name "ChainTarget"
            Tags { "LightMode"="CustomChainLeaf" "PassRole"="chain_leaf" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(96/255.0, 96/255.0, 128/255.0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
