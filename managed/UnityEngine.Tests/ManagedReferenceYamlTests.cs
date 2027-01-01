using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>[SerializeReference] fields read from both of Unity's reference table layouts.</summary>
    public class ManagedReferenceYamlTests
    {
        static SerializedSample Read(string yaml)
        {
            var sample = ScriptableObject.CreateInstance<SerializedSample>();
            new YamlReader(null).ReadScriptObject(sample, TestYaml.DocumentBody(yaml));
            return sample;
        }

        [Fact]
        public void Version2TablesListReferencesByRid()
        {
            var sample = Read(@"
MonoBehaviour:
  shape:
    rid: 7
  references:
    version: 2
    RefIds:
    - rid: 7
      type: {class: CircleData, ns: UnityEngine.Tests, asm: UnityEngine.Tests}
      data:
        radius: 1.5
");
            var circle = Assert.IsType<CircleData>(sample.shape);
            Assert.Equal(1.5f, circle.radius);
        }

        [Fact]
        public void Version1TablesKeyReferencesByEightHexDigitIds()
        {
            var sample = Read(@"
MonoBehaviour:
  shape:
    id: 12
  references:
    version: 1
    0000000C:
      type: {class: CircleData, ns: UnityEngine.Tests, asm: UnityEngine.Tests}
      data:
        radius: 2.5
");
            var circle = Assert.IsType<CircleData>(sample.shape);
            Assert.Equal(2.5f, circle.radius);
        }
    }

    [Serializable]
    public struct TableRefCallbackStruct : ISerializationCallbackReceiver
    {
        [SerializeField] private string m_TableCollectionName;
        [NonSerialized] public string ResolvedName;
        [NonSerialized] public int DeserializeCount;

        public string TableCollectionName => m_TableCollectionName;

        public void OnBeforeSerialize() { }

        public void OnAfterDeserialize()
        {
            DeserializeCount++;
            ResolvedName = string.IsNullOrEmpty(m_TableCollectionName)
                ? ""
                : "resolved:" + m_TableCollectionName;
        }
    }

    [Serializable]
    public class V1NestedRefNode
    {
        [SerializeField] private string m_Code;
        public string Code => m_Code;
    }

    [Serializable]
    public class V1DatabaseRef
    {
        [SerializeField] private TableRefCallbackStruct m_DefaultTableReference;
        [SerializeField] private bool m_UseFallback;
        [SerializeReference] private V1NestedRefNode m_Nested;

        public TableRefCallbackStruct DefaultTableReference => m_DefaultTableReference;
        public bool UseFallback => m_UseFallback;
        public V1NestedRefNode Nested => m_Nested;
    }

    public class V1SettingsScriptableObject : ScriptableObject
    {
        [SerializeReference] private V1DatabaseRef m_StringDatabase;
        public V1DatabaseRef StringDatabase => m_StringDatabase;
    }

    [Collection("Frames")]
    public class ManagedReferenceUyb3RoundTripTests
    {
        static void WriteUVarint(BinaryWriter bw, ulong v)
        {
            while (v >= 0x80UL)
            {
                bw.Write((byte)((v & 0x7FUL) | 0x80UL));
                v >>= 7;
            }
            bw.Write((byte)v);
        }

        static void WriteSVarint(BinaryWriter bw, long v)
        {
            ulong zz = unchecked((ulong)((v << 1) ^ (v >> 63)));
            WriteUVarint(bw, zz);
        }

        static void WriteVarStr(BinaryWriter bw, string s)
        {
            var b = Encoding.UTF8.GetBytes(s);
            WriteUVarint(bw, (ulong)b.Length);
            bw.Write(b);
        }

        static byte[] BuildV1ManagedRefUyb3(string scriptGuid)
        {
            using var ms = new MemoryStream();
            using (var bw = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true))
            {
                // Magic "UYB3"
                bw.Write(0x33425955u);

                // String table: keys + type name
                string[] table =
                {
                    "MonoBehaviour",           // 0
                    "m_Script",                // 1
                    "fileID",                  // 2
                    "guid",                    // 3
                    "type",                    // 4
                    "m_Name",                  // 5
                    "m_StringDatabase",        // 6
                    "id",                      // 7
                    "references",              // 8
                    "version",                 // 9
                    "00000005",                // 10
                    "0000000A",                // 11
                    "class",                   // 12
                    "ns",                      // 13
                    "asm",                     // 14
                    "data",                    // 15
                    "m_DefaultTableReference", // 16
                    "m_TableCollectionName",   // 17
                    "m_UseFallback",           // 18
                    "m_Nested",                // 19
                    "m_Code",                  // 20
                };
                WriteUVarint(bw, (ulong)table.Length);
                foreach (var s in table) WriteVarStr(bw, s);

                // Shape table:
                // shape 0: ["id"]
                // shape 1: ["class", "ns", "asm"]
                // shape 2: ["type", "data"]
                WriteUVarint(bw, 3UL);
                WriteUVarint(bw, 1UL); WriteUVarint(bw, 7UL);
                WriteUVarint(bw, 3UL); WriteUVarint(bw, 12UL); WriteUVarint(bw, 13UL); WriteUVarint(bw, 14UL);
                WriteUVarint(bw, 2UL); WriteUVarint(bw, 4UL); WriteUVarint(bw, 15UL);

                // 1 document: classId=114, stripped=false, fileId=11400000, typeName="MonoBehaviour"
                WriteUVarint(bw, 1UL);
                ulong h0 = (((ulong)unchecked((uint)((114 << 1) ^ (114 >> 31)))) << 1) | 0UL;
                WriteUVarint(bw, h0);
                WriteSVarint(bw, 11400000L);
                WriteUVarint(bw, 0UL);

                void WriteShortStr(string s)
                {
                    var bytes = Encoding.UTF8.GetBytes(s);
                    if (bytes.Length <= 31)
                    {
                        bw.Write((byte)(0x20 + bytes.Length));
                        bw.Write(bytes);
                    }
                    else
                    {
                        bw.Write((byte)0x04);
                        WriteUVarint(bw, (ulong)bytes.Length);
                        bw.Write(bytes);
                    }
                }

                // Body map (4 entries: m_Script, m_Name, m_StringDatabase, references)
                bw.Write((byte)0x03);
                WriteUVarint(bw, 4UL);

                // m_Script: {fileID: 11500000, guid: <scriptGuid>, type: 3}
                WriteUVarint(bw, 1UL);
                bw.Write((byte)0x03);
                WriteUVarint(bw, 3UL);
                WriteUVarint(bw, 2UL); bw.Write((byte)0x07); WriteSVarint(bw, 11500000L);
                WriteUVarint(bw, 3UL); WriteShortStr(scriptGuid);
                WriteUVarint(bw, 4UL); bw.Write((byte)0x07); WriteSVarint(bw, 3L);

                // m_Name: "TestV1Settings"
                WriteUVarint(bw, 5UL);
                WriteShortStr("TestV1Settings");

                // m_StringDatabase: {id: 5} using shape 0 (0x80) and TAG_INT64 (0x07)
                WriteUVarint(bw, 6UL);
                bw.Write((byte)0x80);
                bw.Write((byte)0x07); WriteSVarint(bw, 5L);

                // references: {version: 1, 00000005: ..., 0000000A: ...}
                WriteUVarint(bw, 8UL);
                bw.Write((byte)0x03);
                WriteUVarint(bw, 3UL);

                // version: 1
                WriteUVarint(bw, 9UL);
                bw.Write((byte)0x07); WriteSVarint(bw, 1L);

                // 00000005: shape 2 (0x82: type, data)
                WriteUVarint(bw, 10UL);
                bw.Write((byte)0x82);
                // type: shape 1 (0x81: class, ns, asm)
                bw.Write((byte)0x81);
                WriteShortStr(nameof(V1DatabaseRef));
                WriteShortStr("UnityEngine.Tests");
                WriteShortStr(typeof(V1DatabaseRef).Assembly.GetName().Name);
                // data: {m_DefaultTableReference: {m_TableCollectionName: "UI"}, m_UseFallback: 1, m_Nested: {id: 10}}
                bw.Write((byte)0x03);
                WriteUVarint(bw, 3UL);
                WriteUVarint(bw, 16UL);
                bw.Write((byte)0x03);
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 17UL);
                WriteShortStr("UI");
                WriteUVarint(bw, 18UL);
                bw.Write((byte)0x07); WriteSVarint(bw, 1L);
                WriteUVarint(bw, 19UL);
                bw.Write((byte)0x80);
                bw.Write((byte)0x07); WriteSVarint(bw, 10L);

                // 0000000A: shape 2 (0x82: type, data)
                WriteUVarint(bw, 11UL);
                bw.Write((byte)0x82);
                bw.Write((byte)0x81);
                WriteShortStr(nameof(V1NestedRefNode));
                WriteShortStr("UnityEngine.Tests");
                WriteShortStr(typeof(V1NestedRefNode).Assembly.GetName().Name);
                bw.Write((byte)0x03);
                WriteUVarint(bw, 1UL);
                WriteUVarint(bw, 20UL);
                WriteShortStr("en");
            }
            return ms.ToArray();
        }

        [Fact]
        public unsafe void Version1ManagedReferenceWithCallbackStructSurvivesUyb3AndAssetDatabaseLoad()
        {
            const string scriptGuid = "abcdef0123456789abcdef0123456701";
            const string assetGuid = "abcdef0123456789abcdef0123456702";
            byte[] uyb3 = BuildV1ManagedRefUyb3(scriptGuid);

            var prevInfo = AssetDatabaseRuntime.InfoOverride;
            var prevDocLoader = Native.DocumentLoaderOverride;
            var scriptsField = typeof(GameDomain).GetField("s_ScriptsByGuid", BindingFlags.Static | BindingFlags.NonPublic);
            var scripts = (Dictionary<string, Type>)scriptsField.GetValue(null);
            bool hadPrevScript = scripts.TryGetValue(scriptGuid, out var prevScript);
            UnityEngine.Object loaded = null;
            try
            {
                scripts[scriptGuid] = typeof(V1SettingsScriptableObject);
                AssetDatabaseRuntime.InfoOverride = g => string.Equals(g, assetGuid, StringComparison.OrdinalIgnoreCase)
                    ? new AssetDatabaseRuntime.AssetInfo
                    {
                        Guid = assetGuid,
                        Path = "Assets/Settings/TestV1Settings.asset",
                        Kind = "yaml",
                        MainFileId = 11400000,
                    }
                    : prevInfo?.Invoke(g);
                Native.DocumentLoaderOverride = key =>
                {
                    if (!string.Equals(key, assetGuid, StringComparison.OrdinalIgnoreCase))
                        return prevDocLoader?.Invoke(key);
                    fixed (byte* ptr = uyb3)
                        return YBinary.DecodeDocuments(ptr, uyb3.Length);
                };

                loaded = AssetDatabaseRuntime.Load(assetGuid, 11400000, typeof(Object));
                var settings = Assert.IsType<V1SettingsScriptableObject>(loaded);
                Assert.NotNull(settings.StringDatabase);
                Assert.Equal("UI", settings.StringDatabase.DefaultTableReference.TableCollectionName);
                Assert.Equal("resolved:UI", settings.StringDatabase.DefaultTableReference.ResolvedName);
                Assert.Equal(1, settings.StringDatabase.DefaultTableReference.DeserializeCount);
                Assert.True(settings.StringDatabase.UseFallback);
                Assert.NotNull(settings.StringDatabase.Nested);
                Assert.Equal("en", settings.StringDatabase.Nested.Code);
            }
            finally
            {
                if (loaded != null) UnityEngine.Object.DestroyImmediate(loaded);
                AssetDatabaseRuntime.EvictForDomainReload(assetGuid);
                AssetDatabaseRuntime.InfoOverride = prevInfo;
                Native.DocumentLoaderOverride = prevDocLoader;
                if (hadPrevScript) scripts[scriptGuid] = prevScript;
                else scripts.Remove(scriptGuid);
            }
        }
    }
}

namespace UnityEngine.Tests
{
    [System.Serializable]
    public struct CallbackStruct : ISerializationCallbackReceiver
    {
        public string name;
        public int length;

        public void OnBeforeSerialize() { }

        public void OnAfterDeserialize() => length = name?.Length ?? 0;
    }

    public class CallbackHolder : ScriptableObject
    {
        public CallbackStruct value;
    }

    public class StructCallbackTests
    {
        [Fact]
        public void StructCallbacksKeepWhatTheySet()
        {
            var holder = ScriptableObject.CreateInstance<CallbackHolder>();
            new Unbound.Runtime.YamlReader(null).ReadScriptObject(holder, TestYaml.DocumentBody(@"
MonoBehaviour:
  value:
    name: hello
"));
            Assert.Equal("hello", holder.value.name);
            Assert.Equal(5, holder.value.length);
        }
    }
}
