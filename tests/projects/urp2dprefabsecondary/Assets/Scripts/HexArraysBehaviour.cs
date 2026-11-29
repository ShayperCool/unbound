using System;
using System.Collections.Generic;
using UnityEngine;

public enum HexByteEnum : byte
{
    Zero = 0,
    One = 1,
    Two = 2,
    Three = 3,
}

public enum HexIntEnum
{
    Alpha = 10,
    Beta = 20,
    Gamma = 30,
}

public class HexArraysBehaviour : MonoBehaviour
{
    public int[] ints;
    public List<int> intList;
    public short[] shorts;
    public byte[] bytes;
    public bool[] bools;
    public float[] floats;
    public HexByteEnum[] byteEnums;
    public HexIntEnum[] intEnums;
}
