using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;

public interface IArrayPoly { }

[Serializable]
public class CirclePoly : IArrayPoly
{
    public float radius;
}

[Serializable]
public class GroupPoly : IArrayPoly
{
    public string label;
    public int[] values;
}

[Serializable]
public struct LeafStruct
{
    public int a;
    public string tag;
}

[Serializable]
public class OuterItem
{
    public string label;
    public int[] nums;
    public List<string> tags;
}

[Serializable]
public struct NestedHolder
{
    public int[] innerInts;
    public OuterItem[] innerOuters;
}

public class ArraySample : ScriptableObject
{
    public int[] ints = { 10, 20 };
    public float[] floats = { 1.5f };
    public byte[] bytes = { 0, 128, 255 };
    public sbyte[] sbytes = { -1, 2 };
    public short[] shorts = { -3 };
    public ushort[] ushorts = { 4 };
    public uint[] uints = { 5u };
    public long[] longs = { 6L };
    public ulong[] ulongs = { 7UL };
    public bool[] bools = { true, false };
    public char[] chars = { 'A' };
    public List<int> intList = new List<int> { 7, 8, 9 };
    public List<string> strList = new List<string> { "hi", "" };

    public string ascii = "Ab";
    public string utf8 = "a\u00e9";
    public string emptyStr = "";
    [HideInInspector] public string hiddenStr = "x";

    public GameObject[] gameObjects;
    public Material[] materials;

    public Vector3[] vectors = { new Vector3(1f, 2f, 3f) };
    public RenderingLayerMask[] masks = { 5u, 0xFFFFFFFFu };
    public List<SphericalHarmonicsL2> shs = new List<SphericalHarmonicsL2> { new SphericalHarmonicsL2() };
    public AnimationCurve[] curves;
    public Gradient[] gradients;

    public LeafStruct[] structs = { new LeafStruct { a = 3, tag = "k" } };
    public OuterItem[] outers =
    {
        new OuterItem
        {
            label = "o0",
            nums = new[] { 1, 2 },
            tags = new List<string> { "t0" },
        },
    };
    public NestedHolder nested = new NestedHolder
    {
        innerInts = new[] { 4 },
        innerOuters = new[]
        {
            new OuterItem
            {
                label = "n0",
                nums = new[] { 9 },
                tags = new List<string> { "nt" },
            },
        },
    };

    public int[] emptyInts = Array.Empty<int>();
    public List<OuterItem> emptyList = new List<OuterItem>();
    [HideInInspector] public int[] hiddenInts = { 42 };

    [SerializeReference] public IArrayPoly[] refArray;
    [SerializeReference] public List<IArrayPoly> refList = new List<IArrayPoly>();

    public int tail = 99;
}

public class ArrayBehaviour : MonoBehaviour
{
    public int[] items = { 3, 4 };
    public string label = "m";
    public int after = 1;
}
