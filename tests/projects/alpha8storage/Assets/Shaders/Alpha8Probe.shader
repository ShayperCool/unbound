Shader "Probe/Alpha8Storage/Sample"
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

            Texture2D _Tex2D;
            SamplerState sampler_Tex2D;
            Texture2DArray _Tex2DArray;
            SamplerState sampler_Tex2DArray;
            Texture3D _Tex3D;
            SamplerState sampler_Tex3D;
            TextureCube _TexCube;
            SamplerState sampler_TexCube;
            TextureCubeArray _TexCubeArray;
            SamplerState sampler_TexCubeArray;

            // Mode:
            //  0 = 2D Sample
            //  1 = 2D SampleLevel (lod = _Params.w)
            //  2 = 2D Load (int3(_Params.xyz))
            //  3 = 2D GatherRed
            //  4 = 2D GatherGreen
            //  5 = 2D GatherBlue
            //  6 = 2D GatherAlpha
            //  7 = 2DArray SampleLevel (uv=_Params.xy, slice=_Params.z, lod=_Params.w)
            //  8 = 2DArray Load (int4(_Params.xyzw))
            //  9 = 3D SampleLevel (uvw=_Params.xyz, lod=_Params.w)
            // 10 = 3D Load (int4(_Params.xyzw))
            // 11 = Cube SampleLevel (dir=_Params.xyz, lod=_Params.w)
            // 12 = CubeArray SampleLevel (dir=_Params.xyz, slice=_Params.w, lod=0)
            float _Mode;
            float4 _Params;

            float4 frag(v2f_img i) : SV_Target
            {
                int mode = (int)round(_Mode);
                if (mode == 0) return _Tex2D.Sample(sampler_Tex2D, _Params.xy);
                if (mode == 1) return _Tex2D.SampleLevel(sampler_Tex2D, _Params.xy, _Params.w);
                if (mode == 2) return _Tex2D.Load(int3((int)_Params.x, (int)_Params.y, (int)_Params.z));
                if (mode == 3) return _Tex2D.GatherRed(sampler_Tex2D, _Params.xy);
                if (mode == 4) return _Tex2D.GatherGreen(sampler_Tex2D, _Params.xy);
                if (mode == 5) return _Tex2D.GatherBlue(sampler_Tex2D, _Params.xy);
                if (mode == 6) return _Tex2D.GatherAlpha(sampler_Tex2D, _Params.xy);
                if (mode == 7) return _Tex2DArray.SampleLevel(sampler_Tex2DArray, _Params.xyz, _Params.w);
                if (mode == 8) return _Tex2DArray.Load(int4((int)_Params.x, (int)_Params.y, (int)_Params.z, (int)_Params.w));
                if (mode == 9) return _Tex3D.SampleLevel(sampler_Tex3D, _Params.xyz, _Params.w);
                if (mode == 10) return _Tex3D.Load(int4((int)_Params.x, (int)_Params.y, (int)_Params.z, (int)_Params.w));
                if (mode == 11) return _TexCube.SampleLevel(sampler_TexCube, _Params.xyz, _Params.w);
                if (mode == 12) return _TexCubeArray.SampleLevel(sampler_TexCubeArray, float4(_Params.xyz, _Params.w), 0.0);
                return float4(0, 0, 0, 0);
            }
            ENDHLSL
        }
    }
}
