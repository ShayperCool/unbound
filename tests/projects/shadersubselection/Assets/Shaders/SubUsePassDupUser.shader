Shader "Probe/SubSel/UsePassDupUser"
{
    SubShader
    {
        Tags { "SubId"="dup_user0" "Queue"="Geometry+72" }
        UsePass "Probe/SubSel/UsePassDupDonor/DUPTARGET"
    }
    Fallback Off
}
