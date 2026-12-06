Shader "Probe/SubSel/MixedGrabLone"
{
    SubShader
    {
        Tags { "SubId"="mix_grab0" "Queue"="Geometry+43" }
        GrabPass {}
        Pass
        {
            Name "GrabDrop"
            Tags { "LightMode"="CustomGrab" "PassRole"="gr0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(144/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="mix_grab1" "Queue"="Geometry+44" }
        Pass
        {
            Name "GrabSub1Keep"
            Tags { "LightMode"="MixG1" "PassRole"="grs1" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(160/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback Off
}
