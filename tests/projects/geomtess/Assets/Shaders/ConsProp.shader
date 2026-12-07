Shader "Probe/GeomTess/ConsProp"
{
    Properties
    {
        _Cons ("Cons", Float) = 0
    }
    SubShader
    {
        Pass
        {
            Cull Off ZTest Always ZWrite Off
            Conservative [_Cons]
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(0, 1, 0, 1); }
            ENDCG
        }
    }
}
