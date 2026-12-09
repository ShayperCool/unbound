using System.Collections.Generic;

namespace Unbound.ApiTools;

/// <summary>The <c>facades</c> host method: generate (or reuse) a release's module facades.</summary>
public sealed class FacadesRequest
{
    /// <summary>The release's <c>Editor/Data/Managed/UnityEngine</c>.</summary>
    public string UnityManagedEngineDir { get; set; } = "";
    /// <summary>Per release: <c>&lt;cache&gt;/facades/&lt;unity-version&gt;</c>.</summary>
    public string OutputDir { get; set; } = "";
    /// <summary>The install's platform modules (<c>PlaybackEngines/*/UnityEditor.*.dll</c>, ...).</summary>
    public List<string> PlatformModules { get; set; } = new();
}

/// <summary>The <c>api-gaps</c> host method.</summary>
public sealed class ApiGapsRequest
{
    /// <summary>Compiled script assemblies and the precompiled plugins they reference.</summary>
    public List<string> GameAssemblies { get; set; } = new();
    /// <summary>Unbound's <c>UnityEngine.CoreModule.dll</c>.</summary>
    public string ImplAssembly { get; set; } = "";
    public string UnityManagedEngineDir { get; set; } = "";
    public List<string> PlatformModules { get; set; } = new();
    public string? ReleaseFamily { get; set; }
}

/// <summary>The <c>gen-stubs</c> host method.</summary>
public sealed class StubsRequest
{
    public string ReleaseFamily { get; set; } = "";
    public string UnityManagedEngineDir { get; set; } = "";
    /// <summary>The implementation built without stubs (<c>-p:UnboundNoStubs=true</c>).</summary>
    public string ImplAssembly { get; set; } = "";
    /// <summary><c>target/managed-build/generated-stubs/&lt;family&gt;</c>.</summary>
    public string OutputDir { get; set; } = "";
    /// <summary><c>managed/UnityEngine</c>: hand-written sources, read for partial modifiers and
    /// constructors.</summary>
    public string? ImplSourceDir { get; set; }
    public List<string> PlatformModules { get; set; } = new();
}

/// <summary>The <c>api-check</c> host method.</summary>
public sealed class ApiCheckRequest
{
    public string? Release { get; set; }
    public string UnityManagedEngineDir { get; set; } = "";
    /// <summary>The implementation built without stubs (<c>-p:UnboundNoStubs=true</c>).</summary>
    public string ImplAssembly { get; set; } = "";
    /// <summary><c>managed/UnityEngine</c>: its hand-written sources are checked for members that
    /// silently do nothing.</summary>
    public string? ImplSourceDir { get; set; }
    public List<string> PlatformModules { get; set; } = new();
}
