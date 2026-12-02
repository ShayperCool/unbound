Shader "Probe/ShadowSampling/BlitCmp"
{
    Properties { _MainTex ("Main", 2D) = "white" {} }
    SubShader
    {
        Cull Off ZWrite Off ZTest Always
        Pass
        {
            CGPROGRAM
            #pragma vertex vert_img
            #pragma fragment frag
            #pragma target 3.5
            #include "UnityCG.cginc"
            Texture2D _MainTex;
            SamplerComparisonState sampler_MainTex;
            float4 frag(v2f_img i) : SV_Target
            {
                // Extreme compare ref: passes (returns 1) across the whole shadow map while in
                // CompareDepths mode, but reads raw stored depth (caster vs background contrast)
                // once SetShadowSamplingMode(CurrentActive, RawDepth) disables comparison.
                #ifdef UNITY_REVERSED_Z
                const float refZ = 0.9999;
                #else
                const float refZ = 0.0001;
                #endif
                float v = _MainTex.SampleCmpLevelZero(sampler_MainTex, i.uv, refZ);
                return float4(v, v, v, 1);
            }
            ENDCG
        }
    }
}
