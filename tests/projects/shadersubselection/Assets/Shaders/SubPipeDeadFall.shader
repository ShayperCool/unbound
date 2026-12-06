Shader "Probe/SubSel/PipeDeadFall"
{
    SubShader
    {
        Tags { "RenderPipeline"="Alpha" "SubId"="pipe_dead0" "Queue"="Geometry+45" }
        LOD 200
        Pass
        {
            Name "PipeDeadP0"
            Tags { "LightMode"="PipeDeadLm" "PassRole"="pd0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(192/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/ExclNoFall"
}
