Shader "Probe/SyntaxErrorShader"
{
    SubShader
    {
        InvalidDirectiveXYZ 123
        Pass
        {
            Color (1,0,0,1)
        }
    }
}
