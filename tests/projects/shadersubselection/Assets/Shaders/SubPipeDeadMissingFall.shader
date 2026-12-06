Shader "Probe/SubSel/PipeDeadMissingFall"
{
    SubShader
    {
        Tags { "RenderPipeline"="Alpha" "SubId"="pipe_dead_missing0" "Queue"="Geometry+47" }
        LOD 200
        Pass
        {
            Name "PipeDeadMissingP0"
            Tags { "LightMode"="PipeDeadMissingLm" "PassRole"="pdm0" }
            ZTest Always ZWrite Off Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(224/255.0, 224/255.0, 0, 1); }
            ENDCG
        }
    }
    Fallback "Probe/SubSel/ExclMissingFall"
}
