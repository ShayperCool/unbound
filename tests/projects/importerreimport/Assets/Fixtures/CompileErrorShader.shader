Shader "Probe/CompileErrorShader"
{
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag

            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };

            v2f vert(appdata v)
            {
                v2f o;
                o.pos = v.vertex;
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                return undeclared_probe_symbol;
            }
            ENDCG
        }
    }
}
