Shader "ProbeFields/CustomGui"
{
    Properties
    {
        _Val ("Float Val", Float) = 1.5
        _Color ("Color", Color) = (1,1,1,1)
    }
    SubShader { Pass { } }
    CustomEditor "ProbeFieldsShaderGUI"
}
