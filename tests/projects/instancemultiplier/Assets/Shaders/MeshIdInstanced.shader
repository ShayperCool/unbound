Shader "Probe/InstanceMultiplier/MeshIdInstanced"
{
    Properties
    {
        _Color ("Color", Vector) = (1, 1, 1, 1)
        _Mode ("Mode", Float) = 1
    }
    SubShader
    {
        Pass
        {
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            #pragma target 4.5
            #include "UnityCG.cginc"

            float _Mode;

            struct appdata
            {
                float4 vertex : POSITION;
                uint instanceID : SV_InstanceID;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            UNITY_INSTANCING_BUFFER_START(Props)
                UNITY_DEFINE_INSTANCED_PROP(float4, _Color)
            UNITY_INSTANCING_BUFFER_END(Props)

            v2f vert(appdata v)
            {
                UNITY_SETUP_INSTANCE_ID(v);
                uint raw = v.instanceID;
            #ifdef UNITY_INSTANCING_ENABLED
                uint logical = unity_InstanceID;
            #else
                uint logical = 15u;
            #endif
                v2f o;
                o.pos = float4(-1.0 + 0.125 * (float)raw + 0.125 * v.vertex.x, -1.0 + 2.0 * v.vertex.y, 0.5, 1.0);
                float4 ids = float4(((float)raw + 1.0) / 16.0, ((float)logical + 1.0) / 16.0, 1.0 / 16.0, 1.0);
                o.color = _Mode > 0.5 ? ids : UNITY_ACCESS_INSTANCED_PROP(Props, _Color);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }

        Pass
        {
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            #pragma target 4.5
            #include "UnityCG.cginc"

            float _Mode;

            struct appdata
            {
                float4 vertex : POSITION;
                uint instanceID : SV_InstanceID;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            UNITY_INSTANCING_BUFFER_START(Props)
                UNITY_DEFINE_INSTANCED_PROP(float4, _Color)
            UNITY_INSTANCING_BUFFER_END(Props)

            v2f vert(appdata v)
            {
                UNITY_SETUP_INSTANCE_ID(v);
                uint raw = v.instanceID;
            #ifdef UNITY_INSTANCING_ENABLED
                uint logical = unity_InstanceID;
            #else
                uint logical = 15u;
            #endif
                float col = 8.0 + (float)raw;
                v2f o;
                o.pos = float4(-1.0 + 0.125 * col + 0.125 * v.vertex.x, -1.0 + 2.0 * v.vertex.y, 0.5, 1.0);
                float4 ids = float4(((float)raw + 1.0) / 16.0, ((float)logical + 1.0) / 16.0, 2.0 / 16.0, 1.0);
                o.color = _Mode > 0.5 ? ids : UNITY_ACCESS_INSTANCED_PROP(Props, _Color);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}
