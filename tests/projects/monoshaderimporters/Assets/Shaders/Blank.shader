Shader "Probe/Blank"
{
    Properties
    {
        _MainTex ("Main", 2D) = "white" {}
        _SecondTex ("Second", 2D) = "black" {}
        _LockedTex ("Locked", 2D) = "gray" {}
    }
    SubShader
    {
        Pass { }
    }
}
