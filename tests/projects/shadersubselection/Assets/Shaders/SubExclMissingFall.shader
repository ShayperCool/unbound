Shader "Probe/SubSel/ExclMissingFall"
{
    SubShader
    {
        Tags { "SubId"="excl_missing" "Queue"="Geometry+46" }
        Pass
        {
            Name "OwnMissing"
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(208/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/DoesNotExist"
}
