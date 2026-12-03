Shader "Hidden/RenderParamsMv"
{
    SubShader
    {
        Tags { "RenderType" = "Opaque" "Queue" = "Geometry" }
        Pass
        {
            Tags { "LightMode" = "MotionVectors" }
            ZTest Always
            ZWrite Off
            Cull Off
            HLSLPROGRAM
            #pragma target 3.5
            #pragma vertex vert
            #pragma fragment frag

            float4x4 unity_MatrixVP;
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixPreviousM;
            float4 unity_MotionVectorsParams;

            struct appdata
            {
                float4 vertex : POSITION;
            };
            struct v2f
            {
                float4 pos : SV_POSITION;
                float prevX : TEXCOORD0;
            };

            v2f vert(appdata v)
            {
                v2f o;
                float4 wp = mul(unity_ObjectToWorld, v.vertex);
                o.pos = mul(unity_MatrixVP, wp);
                o.prevX = mul(unity_MatrixPreviousM, float4(0, 0, 0, 1)).x;
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                return float4(i.prevX, unity_MotionVectorsParams.y, unity_MotionVectorsParams.z, 1.0);
            }
            ENDHLSL
        }
    }
}
