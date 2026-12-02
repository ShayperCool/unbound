Shader "Probe/ShadowSampling/FillDepth"
{
    Properties { _MainTex ("Main", 2D) = "white" {} }
    SubShader
    {
        Cull Off ZWrite On ZTest Always
        Pass
        {
            CGPROGRAM
            #pragma vertex vert_img
            #pragma fragment frag
            #pragma target 3.5
            #include "UnityCG.cginc"
            float4 frag(v2f_img i, out float depth : SV_Depth) : SV_Target
            {
                depth = i.uv.x < 0.5 ? 0.25 : 0.75;
                return float4(0.125, 0.25, 0.5, 1);
            }
            ENDCG
        }
    }
}
