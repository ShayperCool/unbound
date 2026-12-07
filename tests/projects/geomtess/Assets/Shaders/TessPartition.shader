Shader "Probe/GeomTess/TessPartition"
{
    Properties
    {
        _TessFactor ("TessFactor", Float) = 2.5
        _Bulge ("Bulge", Float) = 12.0
    }
    SubShader
    {
        CGINCLUDE
        #include "UnityCG.cginc"
        float _TessFactor;
        float _Bulge;
        struct CP { float4 vertex : INTERNALTESSPOS; };
        struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
        struct d2f { float4 pos : SV_POSITION; };
        CP vert(float4 v : POSITION) { CP o; o.vertex = v; return o; }
        Factors patchConst(InputPatch<CP, 3> p)
        {
            Factors f;
            f.edge[0] = _TessFactor; f.edge[1] = _TessFactor; f.edge[2] = _TessFactor;
            f.inside = _TessFactor;
            return f;
        }
        [domain("tri")]
        d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
        {
            float4 pos = p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z;
            // Non-linear bump along edge b.z == 0 so different vertex placements produce distinct silhouettes
            float t = b.x;
            float bump = sin(t * 3.14159265) * sin(t * 3.14159265) * (1.0 - b.z);
            pos.y += bump * _Bulge;
            d2f o;
            o.pos = UnityObjectToClipPos(pos);
            return o;
        }
        fixed4 frag(d2f i) : SV_Target { return fixed4(1, 1, 1, 1); }
        ENDCG

        Pass
        {
            Name "Integer"
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.6
            #pragma vertex vert
            #pragma hull hull_int
            #pragma domain domain
            #pragma fragment frag
            [domain("tri")][partitioning("integer")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull_int(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
            ENDCG
        }
        Pass
        {
            Name "FractionalEven"
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.6
            #pragma vertex vert
            #pragma hull hull_even
            #pragma domain domain
            #pragma fragment frag
            [domain("tri")][partitioning("fractional_even")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull_even(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
            ENDCG
        }
        Pass
        {
            Name "FractionalOdd"
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.6
            #pragma vertex vert
            #pragma hull hull_odd
            #pragma domain domain
            #pragma fragment frag
            [domain("tri")][partitioning("fractional_odd")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull_odd(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
            ENDCG
        }
    }
}
