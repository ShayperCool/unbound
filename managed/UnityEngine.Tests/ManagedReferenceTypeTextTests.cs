using System;
using System.Collections.Generic;
using System.IO;
using System.Text.RegularExpressions;
using Unbound;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Serializable] public class TypeTextBox<T> { public T value; }
    [Serializable] public class TypeTextPair<A, B> { public A first; public B second; }

    [Serializable]
    public class TypeTextOuter
    {
        [Serializable] public class PlainInner { public int n; }
        [Serializable] public class InnerGeneric<T> { public T item; }
    }

    [Serializable]
    public class TypeTextOuterGeneric<T>
    {
        [Serializable] public class InnerPlain { public T value; }
        [Serializable] public class InnerGeneric<U> { public T first; public U second; }
    }

    [Serializable]
    public class TypeTextDeepOuter
    {
        [Serializable]
        public class MidGeneric<T>
        {
            [Serializable] public class LeafGeneric<U> { public T mid; public U leaf; }
        }
    }

    /// <summary>The type entry of a [SerializeReference] object of a generic class, as the Editor
    /// writes it (tests/projects/scenesave generic-refs and generic-refs-ext), read back to the
    /// same type.</summary>
    [Collection("Serial")]
    public class ManagedReferenceTypeTextTests : IDisposable
    {
        static readonly string Assembly = typeof(ManagedReferenceTypeTextTests).Assembly.GetName().Name;
        static readonly string FullAssembly = typeof(ManagedReferenceTypeTextTests).Assembly.FullName;
        const string MonoIdentity = ", Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089";

        readonly string m_FrameworkDir = GameDomain.FrameworkDir;
        readonly string m_FacadeDir = MonoTypeNames.FacadeDir;

        public ManagedReferenceTypeTextTests()
        {
            GameDomain.FrameworkDir = null;
            MonoTypeNames.FacadeDir = null;
            MonoTypeNames.Reset();
        }

        public void Dispose()
        {
            GameDomain.FrameworkDir = m_FrameworkDir;
            MonoTypeNames.FacadeDir = m_FacadeDir;
            MonoTypeNames.Reset();
        }

        static bool ConfigureMonoFramework()
        {
            var candidates = new List<string>();
            var envUnity = Environment.GetEnvironmentVariable("UNBOUND_UNITY");
            if (!string.IsNullOrEmpty(envUnity))
            {
                candidates.Add(Path.Combine(envUnity, "Data/MonoBleedingEdge/lib/mono/4.5"));
                candidates.Add(Path.Combine(envUnity, "Contents/MonoBleedingEdge/lib/mono/4.5"));
            }
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            candidates.Add(Path.Combine(home, "Unity/Hub/Editor/6000.0.71f1/Editor/Data/MonoBleedingEdge/lib/mono/4.5"));
            candidates.Add("/Applications/Unity/Hub/Editor/6000.0.71f1/Unity.app/Contents/MonoBleedingEdge/lib/mono/4.5");
            static void AddEditorRoot(List<string> candidates, string root)
            {
                candidates.Add(Path.Combine(root, "Editor/Data/MonoBleedingEdge/lib/mono/4.5"));
                candidates.Add(Path.Combine(root, "Unity.app/Contents/MonoBleedingEdge/lib/mono/4.5"));
                candidates.Add(Path.Combine(root, "Data/MonoBleedingEdge/lib/mono/4.5"));
                candidates.Add(Path.Combine(root, "Contents/MonoBleedingEdge/lib/mono/4.5"));
            }

            var xdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
            var editorsDir = Path.Combine(string.IsNullOrEmpty(xdg) ? Path.Combine(home, ".cache") : xdg, "unbound", "editors");
            if (Directory.Exists(editorsDir))
            {
                foreach (var entry in Directory.GetDirectories(editorsDir))
                {
                    AddEditorRoot(candidates, entry);
                    foreach (var sub in Directory.GetDirectories(entry))
                        AddEditorRoot(candidates, sub);
                }
            }
            foreach (var dir in candidates)
            {
                if (File.Exists(Path.Combine(dir, "mscorlib.dll")))
                {
                    GameDomain.FrameworkDir = dir;
                    MonoTypeNames.Reset();
                    return true;
                }
            }
            return false;
        }

        [Fact]
        public void AGenericClassIsWrittenWithItsArgumentsAndReadBack()
        {
            Assert.Equal("{class: 'TypeTextBox`1[[System.Int32, mscorlib]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<int>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Collections.Generic.List`1[[System.String, mscorlib]], mscorlib]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<List<string>>)));
            Assert.Equal("{class: 'TypeTextBox`1[[UnityEngine.Vector3, UnityEngine.CoreModule]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Vector3>)));
            Assert.Equal(typeof(TypeTextBox<int>), TypeResolver.Find("TypeTextBox`1[[System.Int32, mscorlib]]", "UnityEngine.Tests", Assembly));
            Assert.Equal(typeof(TypeTextBox<List<string>>),
                TypeResolver.Find("TypeTextBox`1[[System.Collections.Generic.List`1[[System.String, mscorlib]], mscorlib]]", "UnityEngine.Tests", Assembly));
            Assert.Equal(typeof(TypeTextBox<Vector3>),
                TypeResolver.Find("TypeTextBox`1[[UnityEngine.Vector3, UnityEngine.CoreModule]]", "UnityEngine.Tests", Assembly));
        }

        [Fact]
        public void NestedClosedGenericsAndNestedTypeArgumentsUseSlashesAndReadBack()
        {
            var innerGen = "TypeTextOuter/InnerGeneric`1[[System.Int32, mscorlib]]";
            Assert.Equal("{class: '" + innerGen + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextOuter.InnerGeneric<int>)));
            Assert.Equal(typeof(TypeTextOuter.InnerGeneric<int>), TypeResolver.Find(innerGen, "UnityEngine.Tests", Assembly));

            var outerGenPlain = "TypeTextOuterGeneric`1/InnerPlain[[System.Int32, mscorlib]]";
            Assert.Equal("{class: '" + outerGenPlain + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextOuterGeneric<int>.InnerPlain)));
            Assert.Equal(typeof(TypeTextOuterGeneric<int>.InnerPlain), TypeResolver.Find(outerGenPlain, "UnityEngine.Tests", Assembly));

            var outerGenInner = "TypeTextOuterGeneric`1/InnerGeneric`1[[System.Int32, mscorlib],[System.String, mscorlib]]";
            Assert.Equal("{class: '" + outerGenInner + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextOuterGeneric<int>.InnerGeneric<string>)));
            Assert.Equal(typeof(TypeTextOuterGeneric<int>.InnerGeneric<string>), TypeResolver.Find(outerGenInner, "UnityEngine.Tests", Assembly));

            var deep = "TypeTextDeepOuter/MidGeneric`1/LeafGeneric`1[[System.Int32, mscorlib],[UnityEngine.Vector3, UnityEngine.CoreModule]]";
            Assert.Equal("{class: '" + deep + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextDeepOuter.MidGeneric<int>.LeafGeneric<Vector3>)));
            Assert.Equal(typeof(TypeTextDeepOuter.MidGeneric<int>.LeafGeneric<Vector3>), TypeResolver.Find(deep, "UnityEngine.Tests", Assembly));

            var nestedArg = "TypeTextBox`1[[UnityEngine.Tests.TypeTextOuter/PlainInner, " + Assembly + "]]";
            Assert.Equal("{class: '" + nestedArg + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<TypeTextOuter.PlainInner>)));
            Assert.Equal(typeof(TypeTextBox<TypeTextOuter.PlainInner>), TypeResolver.Find(nestedArg, "UnityEngine.Tests", Assembly));

            var nestedGenArg = "TypeTextBox`1[[UnityEngine.Tests.TypeTextOuter/InnerGeneric`1[[System.Int32, mscorlib]], " + Assembly + "]]";
            Assert.Equal("{class: '" + nestedGenArg + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<TypeTextOuter.InnerGeneric<int>>)));
            Assert.Equal(typeof(TypeTextBox<TypeTextOuter.InnerGeneric<int>>), TypeResolver.Find(nestedGenArg, "UnityEngine.Tests", Assembly));

            Assert.Equal(Assembly + " UnityEngine.Tests." + outerGenInner,
                SerializedTree.ManagedTypeName(typeof(TypeTextOuterGeneric<int>.InnerGeneric<string>)));
        }

        [Fact]
        public void ArrayTypeArgumentsFormatAndReadBack()
        {
            var intArr = "TypeTextBox`1[[System.Int32[], mscorlib]]";
            Assert.Equal("{class: '" + intArr + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<int[]>)));
            Assert.Equal(typeof(TypeTextBox<int[]>), TypeResolver.Find(intArr, "UnityEngine.Tests", Assembly));

            var vecArr = "TypeTextBox`1[[UnityEngine.Vector3[], UnityEngine.CoreModule]]";
            Assert.Equal("{class: '" + vecArr + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Vector3[]>)));
            Assert.Equal(typeof(TypeTextBox<Vector3[]>), TypeResolver.Find(vecArr, "UnityEngine.Tests", Assembly));

            var multiDim = "TypeTextBox`1[[System.Int32[,], mscorlib]]";
            Assert.Equal("{class: '" + multiDim + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<int[,]>)));
            Assert.Equal(typeof(TypeTextBox<int[,]>), TypeResolver.Find(multiDim, "UnityEngine.Tests", Assembly));

            var jagged = "TypeTextBox`1[[System.Int32[][], mscorlib]]";
            Assert.Equal("{class: '" + jagged + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<int[][]>)));
            Assert.Equal(typeof(TypeTextBox<int[][]>), TypeResolver.Find(jagged, "UnityEngine.Tests", Assembly));

            // Array of a generic type uses full assembly identities inside the element's generic args.
            var listArr = "TypeTextBox`1[[System.Collections.Generic.List`1[[System.Int32, mscorlib" + MonoIdentity + "]][], mscorlib]]";
            Assert.Equal("{class: '" + listArr + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<List<int>[]>)));
            Assert.Equal(typeof(TypeTextBox<List<int>[]>), TypeResolver.Find(listArr, "UnityEngine.Tests", Assembly));

            var boxArr = "TypeTextBox`1[[UnityEngine.Tests.TypeTextBox`1[[System.Single, mscorlib" + MonoIdentity + "]][], " + Assembly + "]]";
            Assert.Equal("{class: '" + boxArr + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<TypeTextBox<float>[]>)));
            Assert.Equal(typeof(TypeTextBox<TypeTextBox<float>[]>), TypeResolver.Find(boxArr, "UnityEngine.Tests", Assembly));

            var nestedArr = "TypeTextBox`1[[UnityEngine.Tests.TypeTextOuter/InnerGeneric`1[[System.Int32, mscorlib" + MonoIdentity + "]][], " + Assembly + "]]";
            Assert.Equal("{class: '" + nestedArr + "', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<TypeTextOuter.InnerGeneric<int>[]>)));
            Assert.Equal(typeof(TypeTextBox<TypeTextOuter.InnerGeneric<int>[]>), TypeResolver.Find(nestedArr, "UnityEngine.Tests", Assembly));

            // Engine module assembly names in YAML round-trip through TypeResolver.Find even without facades.
            var physicsClass = "TypeTextBox`1[[UnityEngine.Rigidbody, UnityEngine.PhysicsModule]]";
            Assert.Equal(typeof(TypeTextBox<Rigidbody>), TypeResolver.Find(physicsClass, "UnityEngine.Tests", Assembly));
            var physicsArrClass = "TypeTextBox`1[[UnityEngine.Rigidbody[], UnityEngine.PhysicsModule]]";
            Assert.Equal(typeof(TypeTextBox<Rigidbody[]>), TypeResolver.Find(physicsArrClass, "UnityEngine.Tests", Assembly));
            var hashSetClass = "TypeTextBox`1[[System.Collections.Generic.HashSet`1[[System.Int32, mscorlib]], System.Core]]";
            Assert.Equal(typeof(TypeTextBox<HashSet<int>>), TypeResolver.Find(hashSetClass, "UnityEngine.Tests", Assembly));
        }

        [Fact]
        public void MonoClassLibraryTypesResolveWhenFrameworkDirectoryIsConfigured()
        {
            if (!ConfigureMonoFramework()) return;

            Assert.Equal("{class: 'TypeTextBox`1[[System.Guid, mscorlib]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Guid>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Collections.Generic.HashSet`1[[System.Int32, mscorlib]], System.Core]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<HashSet<int>>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Collections.Generic.Queue`1[[System.Int32, mscorlib]], mscorlib]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Queue<int>>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Uri, System]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Uri>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Text.RegularExpressions.Regex, System]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<Regex>)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Collections.Generic.HashSet`1[[System.Int32, mscorlib" + MonoIdentity + "]][], System.Core]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<HashSet<int>[]>)));
            Assert.Equal(typeof(TypeTextBox<HashSet<int>[]>), TypeResolver.Find(
                "TypeTextBox`1[[System.Collections.Generic.HashSet`1[[System.Int32, mscorlib" + MonoIdentity + "]][], System.Core]]",
                "UnityEngine.Tests", Assembly));
        }

        [Fact]
        public void UnknownClassLibraryEngineModulesAndOpenOrElementTopLevelTypesAreRefusedLoudly()
        {
            var e = Assert.Throws<NotSupportedException>(() => ManagedReferenceIds.TypeText(typeof(TypeTextBox<HashSet<int>>)));
            Assert.Contains("class library", e.Message);
            Assert.Throws<NotSupportedException>(() => ManagedReferenceIds.TypeText(typeof(TypeTextBox<Guid>)));
            // Engine type of another Unity module without facade metadata configured.
            Assert.Contains("module", Assert.Throws<NotSupportedException>(() => ManagedReferenceIds.TypeText(typeof(TypeTextBox<AudioClip>))).Message);
            // Open generic and element top-level types are refused loudly.
            Assert.Throws<NotSupportedException>(() => ManagedReferenceIds.TypeText(typeof(TypeTextBox<>)));
            Assert.Throws<NotSupportedException>(() => ManagedReferenceIds.TypeText(typeof(int[])));
            // System.Object resolves to mscorlib even without FrameworkDir configured.
            Assert.Equal("mscorlib System.Object", SerializedTree.ManagedTypeName(typeof(object)));
            Assert.Equal("{class: 'TypeTextBox`1[[System.Object, mscorlib]]', ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(TypeTextBox<object>)));

            // ManagedTypeName reports loudly via Stubs.Ignored when falling back on unmapped, element, or open generic types.
            Stubs.Forget("SerializedProperty.managedReferenceFullTypename");
            Stubs.Forget("SerializedProperty.managedReferenceFieldTypename");
            var prev = Debug.unityLogger.logHandler;
            var capture = new WarningCapture();
            try
            {
                Debug.unityLogger.logHandler = capture;
                var fallback = SerializedTree.ManagedTypeName(typeof(TypeTextBox<HashSet<int>>));
                Assert.Contains("TypeTextBox`1", fallback);
                Assert.Contains(capture.Warnings, w => w.Contains("SerializedProperty.managedReferenceFullTypename"));

                capture.Warnings.Clear();
                var fieldFallback = SerializedTree.ManagedTypeName(typeof(int[]), "SerializedProperty.managedReferenceFieldTypename");
                Assert.Contains("System.Int32[]", fieldFallback);
                Assert.Contains(capture.Warnings, w => w.Contains("SerializedProperty.managedReferenceFieldTypename"));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                Stubs.Forget("SerializedProperty.managedReferenceFullTypename");
                Stubs.Forget("SerializedProperty.managedReferenceFieldTypename");
            }

            // A plain class is written as before.
            Assert.Equal("{class: ManagedReferenceTypeTextTests, ns: UnityEngine.Tests, asm: " + Assembly + "}",
                ManagedReferenceIds.TypeText(typeof(ManagedReferenceTypeTextTests)));
        }

        sealed class WarningCapture : ILogHandler
        {
            public readonly List<string> Warnings = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning) Warnings.Add(string.Format(format, args));
            }
            public void LogException(Exception exception, Object context) { }
        }
    }
}
