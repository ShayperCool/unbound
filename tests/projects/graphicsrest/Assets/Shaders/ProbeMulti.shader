Shader "Probe/GraphicsRestMulti"
{
    Properties
    {
        _MainTex ("Texture", 2D) = "white" {}
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "Queue"="Geometry+10" "CustomTag"="Sub0Val" }
        LOD 300
        Pass
        {
            Name "MAIN_PASS"
            Tags { "LightMode"="ForwardBase" "PassTag"="P0" }
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_A KW_B
            #pragma shader_feature_local KW_LOCAL
            #pragma multi_compile_fragment _ KW_FRAG_ONLY
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,0,0,1); }
            ENDCG
        }
        GrabPass { "_MyGrab" }
        Pass
        {
            Name "GEOM_PASS"
            Tags { "LightMode"="Always" }
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma geometry geom
            #pragma target 4.0
            struct v2g { float4 pos : SV_POSITION; };
            v2g vert(float4 v : POSITION) { v2g o; o.pos = v; return o; }
            [maxvertexcount(3)]
            void geom(triangle v2g input[3], inout TriangleStream<v2g> stream)
            {
                stream.Append(input[0]);
                stream.Append(input[1]);
                stream.Append(input[2]);
            }
            fixed4 frag(v2g i) : SV_Target { return fixed4(0,1,0,1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "RenderType"="Transparent" "Queue"="Transparent" }
        LOD 100
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,0,1,1); }
            ENDCG
        }
    }
    Fallback "Probe/GraphicsRestFallback"
}
