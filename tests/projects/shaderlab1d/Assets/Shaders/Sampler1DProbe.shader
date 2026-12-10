Shader "Probe/Sampler1D"
{
    Properties
    {
        _Ramp ("Ramp", 2D) = "white" {}
        _BlackRamp ("Black Ramp", 2D) = "black" {}
        _U ("U", Float) = 0.5
        _Mode ("Mode", Int) = 0
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            sampler1D _Ramp;
            sampler1D _BlackRamp;
            float _U;
            int _Mode;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 vertSample : TEXCOORD0;
            };

            v2f vert(appdata_base v)
            {
                v2f o;
                o.pos = UnityObjectToClipPos(v.vertex);
                o.vertSample = tex1Dlod(_Ramp, float4(_U, 0.0, 0.0, 0.0));
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                if (_Mode == 0) return tex1D(_Ramp, _U);
                if (_Mode == 1) return tex1Dlod(_Ramp, float4(_U, 0.0, 0.0, 0.0));
                if (_Mode == 2) return tex1Dbias(_Ramp, float4(_U, 0.0, 0.0, 0.0));
                if (_Mode == 3) return tex1Dgrad(_Ramp, _U, 0.0, 0.0);
                if (_Mode == 4) return tex1D(_Ramp, _U, 0.0, 0.0);
                if (_Mode == 5) return tex1Dproj(_Ramp, float4(_U * 2.0, 0.0, 0.0, 2.0));
                if (_Mode == 6) return tex1D(_BlackRamp, _U);
                return i.vertSample;
            }
            ENDCG
        }
    }
}
