Shader "Hidden/RenderParamsColor"
{
    Properties
    {
        _Color ("Color", Color) = (1, 0, 0, 1)
        _ShowLayer ("Show Layer", Float) = 0
    }
    SubShader
    {
        Tags { "RenderType" = "Opaque" "Queue" = "Geometry" }

        Pass
        {
            ZTest Always
            ZWrite Off
            Cull Off
            CGPROGRAM
            #pragma target 3.5
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            #include "UnityCG.cginc"

            UNITY_INSTANCING_BUFFER_START(Props)
                UNITY_DEFINE_INSTANCED_PROP(float4, _Color)
                UNITY_DEFINE_INSTANCED_PROP(float, _ShowLayer)
            UNITY_INSTANCING_BUFFER_END(Props)

            struct appdata
            {
                float4 vertex : POSITION;
                UNITY_VERTEX_INPUT_INSTANCE_ID
            };
            struct v2f
            {
                float4 pos : SV_POSITION;
                UNITY_VERTEX_INPUT_INSTANCE_ID
            };

            v2f vert(appdata v)
            {
                v2f o;
                UNITY_SETUP_INSTANCE_ID(v);
                UNITY_TRANSFER_INSTANCE_ID(v, o);
                o.pos = UnityObjectToClipPos(v.vertex);
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                UNITY_SETUP_INSTANCE_ID(i);
                if (UNITY_ACCESS_INSTANCED_PROP(Props, _ShowLayer) > 0.5)
                {
                    uint mask = asuint(unity_RenderingLayer.x);
                    return float4(
                        (float)(mask & 0xFFu),
                        (float)((mask >> 8u) & 0xFFu),
                        (float)((mask >> 16u) & 0xFFu),
                        1.0);
                }
                return UNITY_ACCESS_INSTANCED_PROP(Props, _Color);
            }
            ENDCG
        }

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
