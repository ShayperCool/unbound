#nullable enable
using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;

namespace Unbound.StandaloneHost;

/// <summary>
/// Bounds-checked little-endian binary reader shared by desktop (<c>Unbound.PlayerHost</c>)
/// and Android (<c>Unbound.AndroidHost</c>) standalone hosts when decoding <c>UBC1</c>/<c>UBS1</c>
/// boot configuration payloads.
/// </summary>
internal ref struct BootBinReader
{
    readonly ReadOnlySpan<byte> _data;
    readonly string _label;
    int _pos;

    public BootBinReader(ReadOnlySpan<byte> data, string label = "UBC1")
    {
        _data = data;
        _label = label;
        _pos = 0;
    }

    public static BootBinReader OpenWithMagic(
        ReadOnlySpan<byte> data,
        byte m0,
        byte m1,
        byte m2,
        byte m3,
        string label,
        out uint version)
    {
        if (data.Length < 8 || data[0] != m0 || data[1] != m1 || data[2] != m2 || data[3] != m3)
            throw new InvalidDataException($"Invalid {label} magic");
        var reader = new BootBinReader(data.Slice(4), label);
        version = reader.ReadU32();
        return reader;
    }

    void Need(int n)
    {
        if (n < 0 || n > _data.Length - _pos)
            throw new InvalidDataException($"Truncated {_label} boot config at offset {_pos} (need {n}, len {_data.Length})");
    }

    public byte ReadU8()
    {
        Need(1);
        return _data[_pos++];
    }

    public bool ReadBool() => ReadU8() != 0;

    public int ReadI32()
    {
        Need(4);
        int v = BinaryPrimitives.ReadInt32LittleEndian(_data.Slice(_pos, 4));
        _pos += 4;
        return v;
    }

    public uint ReadU32()
    {
        Need(4);
        uint v = BinaryPrimitives.ReadUInt32LittleEndian(_data.Slice(_pos, 4));
        _pos += 4;
        return v;
    }

    public long ReadI64()
    {
        Need(8);
        long v = BinaryPrimitives.ReadInt64LittleEndian(_data.Slice(_pos, 8));
        _pos += 8;
        return v;
    }

    public float ReadF32()
    {
        Need(4);
        float v = BinaryPrimitives.ReadSingleLittleEndian(_data.Slice(_pos, 4));
        _pos += 4;
        return v;
    }

    public double ReadF64()
    {
        Need(8);
        double v = BinaryPrimitives.ReadDoubleLittleEndian(_data.Slice(_pos, 8));
        _pos += 8;
        return v;
    }

    public int ReadLen()
    {
        uint len = ReadU32();
        if (len > int.MaxValue)
            throw new InvalidDataException($"Invalid {_label} length {len}");
        return (int)len;
    }

    public string ReadStr()
    {
        int len = ReadLen();
        if (len == 0) return "";
        Need(len);
        string s = Encoding.UTF8.GetString(_data.Slice(_pos, len));
        _pos += len;
        return s;
    }

    public string? ReadOptStr() => ReadBool() ? ReadStr() : null;

    public List<string> ReadStrList()
    {
        int n = ReadLen();
        var list = new List<string>(n);
        for (int i = 0; i < n; i++)
            list.Add(ReadStr());
        return list;
    }

    public Input.InputAxis ReadInputAxis()
    {
        return new Input.InputAxis
        {
            Name = ReadStr(),
            Negative = ReadStr(),
            Positive = ReadStr(),
            AltNegative = ReadStr(),
            AltPositive = ReadStr(),
            Gravity = ReadF32(),
            Dead = ReadF32(),
            Sensitivity = ReadF32(),
            Snap = ReadBool(),
            Invert = ReadBool(),
            Type = ReadI32(),
            Axis = ReadI32(),
            JoyNum = ReadI32(),
        };
    }

    public List<Input.InputAxis> ReadInputAxes()
    {
        int n = ReadLen();
        var list = new List<Input.InputAxis>(n);
        for (int i = 0; i < n; i++)
            list.Add(ReadInputAxis());
        return list;
    }

    public List<(long FileId, string TypeFullName, bool IsScriptClass, bool IsPluginAsset, bool IsNested)> ReadPluginScripts()
    {
        int n = ReadLen();
        var list = new List<(long, string, bool, bool, bool)>(n);
        for (int i = 0; i < n; i++)
        {
            long fid = ReadI64();
            string fullName = ReadStr();
            byte flags = ReadU8();
            list.Add((fid, fullName, (flags & 1) != 0, (flags & 2) != 0, (flags & 4) != 0));
        }
        return list;
    }

    public List<(string AssemblyName, string TypeFullName, string MethodName)> ReadRuntimeInitializers()
    {
        int n = ReadLen();
        var list = new List<(string, string, string)>(n);
        for (int i = 0; i < n; i++)
            list.Add((ReadStr(), ReadStr(), ReadStr()));
        return list;
    }

    public void ReadNonEmptyStringMapInto(Dictionary<string, string> target)
    {
        int n = ReadLen();
        for (int i = 0; i < n; i++)
        {
            string key = ReadStr();
            string val = ReadStr();
            if (!string.IsNullOrEmpty(key) && !string.IsNullOrEmpty(val))
                target[key] = val;
        }
    }

    public List<StandaloneAssemblyEntry> ReadStandaloneAssemblyEntries()
    {
        int asmCount = ReadLen();
        var list = new List<StandaloneAssemblyEntry>(asmCount);
        for (int i = 0; i < asmCount; i++)
        {
            var entry = new StandaloneAssemblyEntry
            {
                Name = ReadStr(),
                DllPathOrName = ReadStr(),
                PluginGuid = ReadOptStr(),
                HasPrebakedIdentity = ReadBool(),
                IdentityName = ReadStr(),
                IdentityVersion = ReadStr(),
                IsReferenceAssembly = ReadBool(),
            };
            int scCount = ReadLen();
            if (scCount > 0)
            {
                entry.Scripts.Capacity = scCount;
                for (int s = 0; s < scCount; s++)
                    entry.Scripts.Add((ReadStr(), ReadOptStr(), ReadStr(), ReadOptStr(), ReadI32()));
            }
            entry.HasPrebakedPluginScripts = ReadBool();
            entry.PluginScripts = ReadPluginScripts();
            list.Add(entry);
        }
        return list;
    }

    public void ReadBuiltinTablesInto(Dictionary<string, Dictionary<long, (int Class, string Name, string Path)>> target)
    {
        int tableCount = ReadLen();
        for (int t = 0; t < tableCount; t++)
        {
            string kind = ReadStr();
            int entryCount = ReadLen();
            var table = new Dictionary<long, (int, string, string)>(entryCount);
            for (int e = 0; e < entryCount; e++)
            {
                long fid = ReadI64();
                table[fid] = (ReadI32(), ReadStr(), ReadStr());
            }
            target[kind] = table;
        }
    }

    public List<StandaloneAssetEntry> ReadStandaloneAssetIndex()
    {
        int count = ReadLen();
        var list = new List<StandaloneAssetEntry>(Math.Min(count, 16384));
        for (int i = 0; i < count; i++)
        {
            list.Add(new StandaloneAssetEntry
            {
                Guid = ReadStr(),
                UnityPath = ReadStr(),
                PackPath = ReadStr(),
                Kind = ReadStr(),
                MainFileId = ReadI64(),
                MainName = ReadOptStr(),
            });
        }
        return list;
    }
}
