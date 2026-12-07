using System;
using System.Collections.Generic;
using UnityEngine;

[Serializable]
public struct SampleEntry
{
    public int id;
    public float weight;
    public string label;
}

[Serializable]
public struct NestedGroup
{
    public string title;
    public Vector3[] points;
}

[Serializable]
public class RefPayload
{
    public Vector3[] items;
    public int[] hexInts;
}

public class ArrayOverrideTarget : MonoBehaviour
{
    public Vector3[] shapePath;
    public Vector3[] emptyPath;
    public SampleEntry[] entries;
    public ushort[] triangles;
    public int[] hexInts;
    public int[] emptyHex;
    public List<int> hexList;
    public NestedGroup[] groups;
    [SerializeReference]
    public RefPayload managedRef;
}
