using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Compiler;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Build;
using UnityEditor.Build.Reporting;
using UnityEngine;

namespace Unbound.Host;

internal sealed class BuildCallbacksSetup
{
    public CompileRequest Compilation { get; set; } = new();
    public string Release { get; set; } = "";
    public string FacadeDir { get; set; } = "";
}

internal sealed class BuildCallbacksPrepareResponse
{
    public int Failed { get; set; }
    public List<string> Errors { get; set; } = new();
    public int PreprocessCount { get; set; }
    public int PostGenerateGradleCount { get; set; }
    public int PostprocessCount { get; set; }
}

internal sealed class RunBuildCallbacksRequest
{
    public string Phase { get; set; } = "";
    public string Platform { get; set; } = "Android";
    public string OutputPath { get; set; } = "";
    public string? GradlePath { get; set; }
    public bool Release { get; set; } = true;
    public bool Aab { get; set; }
    public ulong TotalSize { get; set; }
    public double ElapsedMs { get; set; }
    public bool Succeeded { get; set; } = true;
}

internal sealed class RunBuildCallbacksResponse
{
    public List<string> Invoked { get; set; } = new();
}

internal static class BuildCallbacksHost
{
    internal static BuildCallbacksPrepareResponse Prepare(BuildCallbacksSetup setup)
    {
        var compiled = Entry.Compiler.Compile(setup.Compilation);
        if (compiled.Failed > 0)
        {
            var errors = new List<string>();
            foreach (var asm in compiled.Assemblies)
            {
                if (asm.Status == "failed")
                {
                    foreach (var err in asm.Errors)
                        errors.Add($"[{asm.Name}] {err}");
                }
            }
            return new BuildCallbacksPrepareResponse { Failed = compiled.Failed, Errors = errors };
        }

        ProjectInfo.ProjectPath = setup.Compilation.ProjectPath;
        ProjectInfo.UnityVersion = setup.Release;
        GameDomain.FrameworkDir = setup.Compilation.BclReferences.Select(Path.GetDirectoryName).FirstOrDefault();

        var assemblies = new List<GameAssembly>();
        var added = new HashSet<string>(StringComparer.Ordinal);
        foreach (var result in compiled.Assemblies)
        {
            if (result.Dll == null) continue;
            var spec = setup.Compilation.Assemblies.First(a => a.Name == result.Name);
            var assembly = new GameAssembly { Name = result.Name, Dll = result.Dll, Pdb = result.Pdb };
            assemblies.Add(assembly);
            added.Add(assembly.Name);
            foreach (var plugin in spec.Plugins)
            {
                string name = Path.GetFileNameWithoutExtension(plugin);
                if (added.Add(name)) assemblies.Add(new GameAssembly { Name = name, Dll = plugin });
            }
        }
        GameDomain.Load(assemblies, setup.FacadeDir);

        var discovered = BuildCallbackPipeline.Discover(GameDomain.Assemblies());
        return new BuildCallbacksPrepareResponse
        {
            Failed = 0,
            PreprocessCount = discovered.PreprocessCount,
            PostGenerateGradleCount = discovered.PostGenerateGradleCount,
            PostprocessCount = discovered.PostprocessCount,
        };
    }

    internal static RunBuildCallbacksResponse Run(RunBuildCallbacksRequest request)
    {
        var options = request.Release ? BuildOptions.None : BuildOptions.Development;
        var result = request.Phase == "postprocess"
            ? (request.Succeeded ? BuildResult.Succeeded : BuildResult.Failed)
            : BuildResult.Unknown;
        var elapsed = TimeSpan.FromMilliseconds(Math.Max(0, request.ElapsedMs));
        var startedAt = DateTime.UtcNow - elapsed;

        var (platform, platformGroup, fileRole) = request.Platform.ToLowerInvariant() switch
        {
            "ios" or "iphone" => (BuildTarget.iOS, BuildTargetGroup.iOS, "XcodeProject"),
            _ => (
                BuildTarget.Android,
                BuildTargetGroup.Android,
                request.Aab ? "AndroidAppBundle" : "AndroidApk"
            ),
        };

        var summary = BuildSummary.Create(
            platform: platform,
            platformGroup: platformGroup,
            outputPath: request.OutputPath,
            options: options,
            result: result,
            totalSize: request.TotalSize,
            totalTime: elapsed,
            startedAt: startedAt);

        BuildFile[] files = Array.Empty<BuildFile>();
        if (request.Phase == "postprocess" && !string.IsNullOrEmpty(request.OutputPath))
        {
            files = new[] { new BuildFile(1, request.OutputPath, fileRole, request.TotalSize) };
        }

        var report = BuildReport.Create(summary, files);
        var loaded = GameDomain.Assemblies();

        List<string> invoked = request.Phase switch
        {
            "preprocess" => BuildCallbackPipeline.RunPreprocessBuild(loaded, report),
            "post_generate_gradle" => BuildCallbackPipeline.RunPostGenerateGradleAndroidProject(loaded, request.GradlePath ?? string.Empty),
            "postprocess" => BuildCallbackPipeline.RunPostprocessBuild(loaded, report),
            _ => throw new ArgumentException($"unknown build callback phase `{request.Phase}`"),
        };

        return new RunBuildCallbacksResponse { Invoked = invoked };
    }
}
