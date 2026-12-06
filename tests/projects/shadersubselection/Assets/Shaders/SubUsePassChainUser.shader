Shader "Probe/SubSel/UsePassChainUser"
{
    SubShader
    {
        Tags { "SubId"="chain_user0" "Queue"="Geometry+75" }
        UsePass "Probe/SubSel/UsePassChainDonor/CHAINTARGET"
    }
    Fallback Off
}
