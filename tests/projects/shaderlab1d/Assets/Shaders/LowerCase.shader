// leading comment before lowercase shader keyword
shader "Probe/LowerCase"
{
    properties
    {
        _Tint ("Tint", color) = (0.25, 0.5, 0.75, 1)
        _Scale ("Scale", float) = 0.5
        _Factor ("Factor", range(0, 1)) = 0.25
        _Count ("Count", integer) = 3
        _Offset ("Offset", vector) = (1, 2, 3, 4)
        _MainTex ("Main", 2d) = "white" {}
    }
    category
    {
        tags { "Queue" = "Transparent" }
        subshader
        {
            pass
            {
                name "MAIN"
                CGPROGRAM
                #pragma vertex vert
                #pragma fragment frag
                #include "UnityCG.cginc"

                float4 _Tint;
                float _Scale;

                struct v2f { float4 pos : SV_POSITION; };

                v2f vert(appdata_base v)
                {
                    v2f o;
                    o.pos = UnityObjectToClipPos(v.vertex);
                    return o;
                }

                float4 frag(v2f i) : SV_Target
                {
                    return float4(_Tint.rgb * _Scale, 1.0);
                }
                ENDCG
            }
        }
    }
    fallback "Probe/FallbackTarget"
    customeditor "ProbeCustomEditor"
}
