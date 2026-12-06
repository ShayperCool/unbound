Shader "Probe/RenderIndirectWrapW/WrapW3D"
{
    SubShader
    {
        Pass
        {
            ZTest Always Cull Off ZWrite Off
            HLSLPROGRAM
            #pragma target 4.5
            #pragma vertex vert_img
            #pragma fragment frag
            #include "UnityCG.cginc"

            Texture3D _Vol;
            SamplerState sampler_Vol;
            SamplerState sampler_PointClampU_ClampV_RepeatW;
            SamplerState sampler_PointClampU_ClampV_MirrorW;
            SamplerState sampler_PointClampU_ClampV_MirrorOnceW;

            float4 _Ws;
            float2 _UV;
            float _SamplerMode;

            float sampleAt(float w)
            {
                float3 uvw = float3(_UV.x, _UV.y, w);
                if (_SamplerMode > 2.5) return _Vol.Sample(sampler_PointClampU_ClampV_MirrorOnceW, uvw).r;
                if (_SamplerMode > 1.5) return _Vol.Sample(sampler_PointClampU_ClampV_MirrorW, uvw).r;
                if (_SamplerMode > 0.5) return _Vol.Sample(sampler_PointClampU_ClampV_RepeatW, uvw).r;
                return _Vol.Sample(sampler_Vol, uvw).r;
            }

            float4 frag(v2f_img i) : SV_Target
            {
                return float4(sampleAt(_Ws.x), sampleAt(_Ws.y), sampleAt(_Ws.z), sampleAt(_Ws.w));
            }
            ENDHLSL
        }
    }
}
