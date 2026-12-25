using System;
using System.IO;
using System.Linq;
using System.Runtime.Loader;
using Unbound.Compiler;
using Xunit;

namespace Unbound.ApiTools.Tests;

/// <summary>A package in the Editor's package cache that names types by where they moved from
/// compiles against them where they are now, as the Editor's script updater rewrites it
/// (Unity 6000.0.71f1, tests/projects/compilesetup <c>call.converter</c>); other assemblies, types
/// that do not update automatically and assemblies outside "Unity*" are left failing.</summary>
public class MovedTypesTests
{
    const string Attribute = @"
namespace UnityEngine.Scripting.APIUpdating
{
    [System.AttributeUsage(System.AttributeTargets.Class)]
    public class MovedFromAttribute : System.Attribute
    {
        public MovedFromAttribute(bool autoUpdateAPI, string sourceNamespace = null, string sourceAssembly = null, string sourceClassName = null) { }
        public MovedFromAttribute(string sourceNamespace) { }
    }
}
";
    const string Target = @"
using UnityEngine.Scripting.APIUpdating;
namespace New.Space
{
    [MovedFrom(true, ""Old.Space"")] public class Moved { public static string Where() => typeof(Moved).FullName; }
    [MovedFrom(true, ""Old.Space"", null, ""OldName"")] public class Renamed { }
    [MovedFrom(true, ""Old.Space"")] public class Box<T> { }
    [MovedFrom(false, ""Old.Space"")] public class Manual { }
    [MovedFrom(""Old.Space"")] public class Legacy { }
    // From a namespace that no longer has any type.
    [MovedFrom(true, ""Gone.Space"")] public class Vanished { public static string Where() => typeof(Vanished).FullName; }
    [MovedFrom(true, ""Old.Deeper.Space"")] public class DeepMoved { }
}
namespace Old.Space { public class Stays { } }
namespace Old.Deeper.Space { public class Stays { } }
";
    const string Consumer = @"
using O = Old.Space;
using Old.Space;
public static class Consumer
{
    public static string Aliased() => typeof(O.Moved).FullName;
    public static string Called() => Old.Space.Moved.Where();
    public static string Renamed() => typeof(OldName).FullName;
    public static string Generic() => typeof(Box<int>).Name;
    public static string Legacy() => typeof(O.Legacy).FullName;
    public static string Vanished() => typeof(Gone.Space.Vanished).FullName;
    public static string Rooted() => typeof(global::Old.Space.Moved).FullName;
    public static string VanishedCall() => Gone.Space.Vanished.Where();
}
namespace Old.Inner
{
    // `Space` relative to the enclosing namespace's parent.
    public static class Relative { public static string Name() => typeof(Space.Moved).FullName; }
}
namespace Old
{
    namespace Deeper
    {
        // `Space` is Old.Deeper.Space here: the nested declarations' names joined.
        public static class Nested { public static string Name() => typeof(Space.DeepMoved).FullName; }
    }
}
";

    static CompileRequest Setup(string root, string targetName, string consumer, bool updates)
    {
        File.WriteAllText(Path.Combine(root, "Attribute.cs"), Attribute);
        File.WriteAllText(Path.Combine(root, "Target.cs"), Target);
        File.WriteAllText(Path.Combine(root, "Consumer.cs"), consumer);
        var request = new CompileRequest { CacheDir = Path.Combine(root, "cache"), LanguageVersion = "latest" };
        request.BclReferences.AddRange(((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));
        request.Assemblies.Add(new AssemblySpec { Name = targetName, Sources = { Path.Combine(root, "Attribute.cs"), Path.Combine(root, "Target.cs") } });
        request.Assemblies.Add(new AssemblySpec
        {
            Name = "Package",
            Sources = { Path.Combine(root, "Consumer.cs") },
            References = { targetName },
            UpdatesMovedTypes = updates,
        });
        return request;
    }

    [Fact]
    public void APackageNamingMovedTypesByTheirOldPlaceCompilesAgainstTheirNewOne()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var results = new CompilerService().Compile(Setup(root, "Unity.Moved.Target", Consumer, updates: true)).Assemblies;
            var package = results.Single(a => a.Name == "Package");
            Assert.All(results, r => Assert.True(r.Status != "failed" || r.Name == "Package", r.Name + ": " + string.Join("\n", r.Errors.Select(e => e.Message))));
            Assert.True(package.Status == "compiled", string.Join("\n", package.Errors.Select(e => e.Line + ":" + e.Column + " " + e.Message)));
            var context = new AssemblyLoadContext("moved-types", isCollectible: true);
            try
            {
                context.LoadFromAssemblyPath(results.Single(a => a.Name == "Unity.Moved.Target").Dll!);
                var consumer = context.LoadFromAssemblyPath(package.Dll!).GetType("Consumer")!;
                string Call(string method) => (string)consumer.GetMethod(method)!.Invoke(null, null)!;
                Assert.Equal("New.Space.Moved", Call("Aliased"));
                Assert.Equal("New.Space.Moved", Call("Called"));
                Assert.Equal("New.Space.Renamed", Call("Renamed"));
                Assert.Equal("Box`1", Call("Generic"));
                // The release's MovedFrom(string sourceNamespace) declares autoUpdateAPI true.
                Assert.Equal("New.Space.Legacy", Call("Legacy"));
                Assert.Equal("New.Space.Vanished", Call("Vanished"));
                Assert.Equal("New.Space.Vanished", Call("VanishedCall"));
                Assert.Equal("New.Space.Moved", Call("Rooted"));
                var assembly = consumer.Assembly;
                string Named(string type) => (string)assembly.GetType(type)!.GetMethod("Name")!.Invoke(null, null)!;
                Assert.Equal("New.Space.Moved", Named("Old.Inner.Relative"));
                Assert.Equal("New.Space.DeepMoved", Named("Old.Deeper.Nested"));
            }
            finally { context.Unload(); }
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [Theory]
    // An assembly outside the package cache: the Editor asks before it changes such files.
    [InlineData("Unity.Moved.Target", false, "public static class C { static object M() => typeof(Old.Space.Moved); }")]
    // A type that does not update automatically.
    [InlineData("Unity.Moved.Target", true, "public static class C { static object M() => typeof(Old.Space.Manual); }")]
    // Moved types of assemblies whose name does not start with "Unity" are not considered.
    [InlineData("Moved.Target", true, "public static class C { static object M() => typeof(Old.Space.Moved); }")]
    public void OtherwiseTheNameStaysMissing(string targetName, bool updates, string consumer)
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var package = new CompilerService().Compile(Setup(root, targetName, consumer, updates)).Assemblies.Single(a => a.Name == "Package");
            Assert.Equal("failed", package.Status);
            Assert.Contains(package.Errors, e => e.Id == "CS0234");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    const string ObsoleteTarget = @"
using System;
using UnityEngine.Scripting.APIUpdating;
namespace Unity.Obsolete
{
    public enum AnimatorUpdateMode
    {
        Normal = 0,
        Fixed = 1,
        [Obsolete(""AnimatorUpdateMode.AnimatePhysics has been deprecated. Use AnimatorUpdateMode.Fixed instead (UnityUpgradable) -> Fixed"", true)]
        AnimatePhysics = 1,
        [Obsolete(""Removed without automatic replacement"", true)]
        Removed = 2,
        [Obsolete(""Complex parameter rewrite (UnityUpgradable) -> !1"", true)]
        UnsupportedDirective = 3,
        [Obsolete(""Broken target (UnityUpgradable) -> DoesNotExist"", true)]
        BrokenTarget = 4,
    }
    public enum TargetEnum
    {
        NewValue = 7,
    }
    public static class Outer
    {
        public enum Inner
        {
            NestedValue = 9,
        }
    }
    public static class Api
    {
        [Obsolete(""Use TargetEnum.NewValue (UnityUpgradable) -> TargetEnum.NewValue"", true)]
        public static readonly TargetEnum OldQualified = TargetEnum.NewValue;

        [Obsolete(""Use NestedValue (UnityUpgradable) -> Unity.Obsolete.Outer/Inner.NestedValue"", true)]
        public static readonly Outer.Inner OldNested = Outer.Inner.NestedValue;

        [Obsolete(""Use NewCall (UnityUpgradable) -> NewCall(*)"", true)]
        public static int OldCall(int x) => x;
        public static int NewCall(int x) => x + 10;

        [Obsolete(""Use NonGeneric (UnityUpgradable) -> NonGeneric(*)"", true)]
        public static int OldGeneric<T>(T x) => 0;
        public static int NonGeneric() => 1;

        [Obsolete(""Use FieldNotEvent (UnityUpgradable) -> FieldNotEvent"", true)]
        public static event Action OldEvent;
        public static int FieldNotEvent = 1;
    }
    public class InstanceApi
    {
        [Obsolete(""Use NewProp (UnityUpgradable) -> NewProp"", true)]
        public int OldProp => 0;
        public int NewProp => 19;

        [Obsolete(""Use ProtectedProp (UnityUpgradable) -> ProtectedProp"", true)]
        public static int OldToProtected => 0;
        protected static int ProtectedProp => 1;

        [Obsolete(""Use TargetEnum.NewValue (UnityUpgradable) -> TargetEnum.NewValue"", true)]
        public TargetEnum OldInstanceToStatic => TargetEnum.NewValue;
    }
    [MovedFrom(true, ""Old.Obsolete"")]
    public class MovedHolder { public int Value => 42; }
}
";

    const string ObsoleteConsumer = @"
using Unity.Obsolete;
using static Unity.Obsolete.AnimatorUpdateMode;
public static class ObsoleteConsumer
{
    public static int QualifiedEnum()
    {
        var m = AnimatorUpdateMode.AnimatePhysics;
        return m switch
        {
            AnimatorUpdateMode.AnimatePhysics => (int)m,
            _ => -1,
        };
    }
    public static int StaticImportedEnum() => (int)AnimatePhysics;
    public static int QualifiedTarget() => (int)Api.OldQualified;
    public static int NestedTarget() => (int)Api.OldNested;
    public static int MethodRename() => Api.OldCall(5);
    public static int ConditionalAccess(InstanceApi api) => api?.OldProp ?? -1;
    public static int TwoPassMovedAndObsolete(Old.Obsolete.MovedHolder h) =>
        h.Value + (int)AnimatorUpdateMode.AnimatePhysics;
}
";

    static CompileRequest SetupObsolete(string root, string targetName, string consumer, bool updates)
    {
        File.WriteAllText(Path.Combine(root, "Attribute.cs"), Attribute);
        File.WriteAllText(Path.Combine(root, "ObsoleteTarget.cs"), ObsoleteTarget);
        File.WriteAllText(Path.Combine(root, "Consumer.cs"), consumer);
        var request = new CompileRequest { CacheDir = Path.Combine(root, "cache"), LanguageVersion = "latest" };
        request.BclReferences.AddRange(((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(Path.PathSeparator));
        request.Assemblies.Add(new AssemblySpec
        {
            Name = targetName,
            Sources = { Path.Combine(root, "Attribute.cs"), Path.Combine(root, "ObsoleteTarget.cs") },
        });
        request.Assemblies.Add(new AssemblySpec
        {
            Name = "Package",
            Sources = { Path.Combine(root, "Consumer.cs") },
            References = { targetName },
            UpdatesMovedTypes = updates,
        });
        return request;
    }

    [Fact]
    public void APackageUsingUnityUpgradableObsoleteMembersCompilesAgainstTheirReplacements()
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var results = new CompilerService().Compile(SetupObsolete(root, "Unity.Obsolete.Target", ObsoleteConsumer, updates: true)).Assemblies;
            var package = results.Single(a => a.Name == "Package");
            Assert.True(package.Status == "compiled", string.Join("\n", package.Errors.Select(e => e.Line + ":" + e.Column + " " + e.Id + " " + e.Message)));
            var context = new AssemblyLoadContext("unity-upgradable-obsolete", isCollectible: true);
            try
            {
                var targetAsm = context.LoadFromAssemblyPath(results.Single(a => a.Name == "Unity.Obsolete.Target").Dll!);
                var consumer = context.LoadFromAssemblyPath(package.Dll!).GetType("ObsoleteConsumer")!;
                int Call(string method, params object[] args) => (int)consumer.GetMethod(method)!.Invoke(null, args)!;
                Assert.Equal(1, Call("QualifiedEnum"));
                Assert.Equal(1, Call("StaticImportedEnum"));
                Assert.Equal(7, Call("QualifiedTarget"));
                Assert.Equal(9, Call("NestedTarget"));
                Assert.Equal(15, Call("MethodRename"));
                var inst = Activator.CreateInstance(targetAsm.GetType("Unity.Obsolete.InstanceApi")!)!;
                Assert.Equal(19, Call("ConditionalAccess", inst));
                var holder = Activator.CreateInstance(targetAsm.GetType("Unity.Obsolete.MovedHolder")!)!;
                Assert.Equal(43, Call("TwoPassMovedAndObsolete", holder));
            }
            finally { context.Unload(); }
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [Theory]
    // Non-package-cache assembly (Assets/): must keep failing with CS0619.
    [InlineData("Unity.Obsolete.Target", false, "using Unity.Obsolete; public static class C { static int M() => (int)AnimatorUpdateMode.AnimatePhysics; }")]
    // Non-upgradable CS0619 error: must keep failing even in cached packages.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M() => (int)AnimatorUpdateMode.Removed; }")]
    // Non-identifier rewrite directive (`!1`): must keep failing instead of producing broken syntax.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M() => (int)AnimatorUpdateMode.UnsupportedDirective; }")]
    // Missing replacement member: must keep failing loudly.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M() => (int)AnimatorUpdateMode.BrokenTarget; }")]
    // Assemblies outside "Unity*" are not auto-upgraded.
    [InlineData("ThirdParty.Target", true, "using Unity.Obsolete; public static class C { static int M() => (int)AnimatorUpdateMode.AnimatePhysics; }")]
    // Inaccessible protected target: must stay CS0619 rather than turning into CS0122.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M() => InstanceApi.OldToProtected; }")]
    // Instance member targeting a static qualified member: must stay CS0619 rather than dropping receiver expression.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M(InstanceApi a) => (int)a.OldInstanceToStatic; }")]
    // Generic method arity mismatch: must stay CS0619 rather than turning into CS0308.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static int M() => Api.OldGeneric<int>(1); }")]
    // Event targeting a non-event field: must stay CS0619.
    [InlineData("Unity.Obsolete.Target", true, "using Unity.Obsolete; public static class C { static void M() { Api.OldEvent += () => { }; } }")]
    public void OtherwiseUnityUpgradableObsoleteErrorsFailCompilation(string targetName, bool updates, string consumer)
    {
        var root = TestAssemblies.TempDir();
        try
        {
            var package = new CompilerService().Compile(SetupObsolete(root, targetName, consumer, updates)).Assemblies.Single(a => a.Name == "Package");
            Assert.Equal("failed", package.Status);
            Assert.Contains(package.Errors, e => e.Id == "CS0619");
        }
        finally { Directory.Delete(root, recursive: true); }
    }
}
