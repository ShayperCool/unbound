Shader "Probe/SubSel/ExclNoFall"
{
    SubShader
    {
        Tags { "SubId"="d3d_only" "Queue"="Geometry+30" }
        Pass
        {
            Name "D3DOnly"
            Tags { "LightMode"="D3DMode" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(200/255.0, 0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
