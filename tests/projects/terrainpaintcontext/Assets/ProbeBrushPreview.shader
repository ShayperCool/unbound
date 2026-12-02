Shader "Probe/BrushPreviewCapture"
{
    Properties
    {
        _Heightmap ("Heightmap", 2D) = "black" {}
        _BrushTex ("BrushTex", 2D) = "white" {}
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint vid : SV_VertexID) : SV_POSITION { return float4(0, 0, 0, 1); }
            float4 frag() : SV_Target { return float4(1, 1, 1, 1); }
            ENDCG
        }
    }
}
