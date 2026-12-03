Shader "Hidden/RenderParamsProcedural"
{
    Properties
    {
        _Color ("Color", Color) = (0, 1, 0, 1)
        _ShowLayer ("Show Layer", Float) = 0
        _QuadCenter ("Quad Center", Vector) = (0, 0, 5, 0)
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
            #include "UnityCG.cginc"

            float4 _Color;
            float _ShowLayer;
            float4 _QuadCenter;

            struct v2f
            {
                float4 pos : SV_POSITION;
            };

            static const float2 kCorners[6] = {
                float2(-1.0, -1.0), float2(-1.0, 1.0), float2(1.0, 1.0),
                float2(-1.0, -1.0), float2(1.0, 1.0), float2(1.0, -1.0)
            };

            v2f vert(uint vid : SV_VertexID)
            {
                v2f o;
                float2 c = kCorners[vid % 6u];
                float3 wp = float3(_QuadCenter.x + c.x, _QuadCenter.y + c.y, _QuadCenter.z);
                o.pos = mul(UNITY_MATRIX_VP, float4(wp, 1.0));
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                if (_ShowLayer > 0.5)
                {
                    uint mask = asuint(unity_RenderingLayer.x);
                    return float4(
                        (float)(mask & 0xFFu),
                        (float)((mask >> 8u) & 0xFFu),
                        (float)((mask >> 16u) & 0xFFu),
                        1.0);
                }
                return _Color;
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
            float4 _QuadCenter;
            float4x4 unity_MatrixPreviousM;
            float4 unity_MotionVectorsParams;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float prevX : TEXCOORD0;
            };

            static const float2 kCorners[6] = {
                float2(-1.0, -1.0), float2(-1.0, 1.0), float2(1.0, 1.0),
                float2(-1.0, -1.0), float2(1.0, 1.0), float2(1.0, -1.0)
            };

            v2f vert(uint vid : SV_VertexID)
            {
                v2f o;
                float2 c = kCorners[vid % 6u];
                float3 wp = float3(_QuadCenter.x + c.x, _QuadCenter.y + c.y, _QuadCenter.z);
                o.pos = mul(unity_MatrixVP, float4(wp, 1.0));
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
