using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Mono.Cecil;
using Unbound.Host;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class MobileIlPassesTests
    {
        [Fact]
        public void RewriteMobileAssemblies_RunsAllEightCecilPassesAndEmitsEngineMathWhenOptedIn()
        {
            string tempDir = Path.Combine(Path.GetTempPath(), $"unbound_mobile_il_passes_{Guid.NewGuid():N}");
            string facadeDir = Path.Combine(tempDir, "facades");
            string gameDir = Path.Combine(tempDir, "game");
            Directory.CreateDirectory(facadeDir);
            Directory.CreateDirectory(gameDir);

            bool prevMonoFloats = Compat.MonoFloats;
            try
            {
                // Seed checked-members.txt so LifetimeChecks instruments Transform.get_position.
                File.WriteAllText(
                    Path.Combine(facadeDir, "checked-members.txt"),
                    "UnityEngine.Transform::get_position()\n");

                // 1. Game assembly exercising FrameworkShims (Stopwatch.Frequency), NumberFormatShims (float.ToString),
                //    WideFloats (Vector3.Dot + float arithmetic), and LifetimeChecks (Transform.position).
                const string gameSource = @"
using System;
using System.Diagnostics;
using UnityEngine;

public static class MobileProbe
{
    public static long Freq() => Stopwatch.Frequency;
    public static string FormatFloat(float v) => v.ToString();
    public static float Dot(Vector3 a, Vector3 b) => Vector3.Dot(a, b);
    public static float SumWide(float a, float b, float c) => a * b + c;
    public static Vector3 ReadPos(Transform t) => t.position;
    public static string[] Args() => Environment.GetCommandLineArgs();
}
";
                var (gameBytes, _) = WideFloatsTests.Emit(
                    WideFloatsTests.Compilation(gameSource, OptimizationLevel.Release, "MobileProbeGame", engine: true));
                string gameDllPath = Path.Combine(gameDir, "MobileProbeGame.dll");
                File.WriteAllBytes(gameDllPath, gameBytes);

                // 2. Opt in to Mono float evaluation (UNBOUND_MONO_FLOATS=1) for 6000.0.71f1 to exercise
                //    all 8 passes including WideFloats + Unbound.EngineMath.dll emission.
                Compat.MonoFloats = true;
                var resp = BuildCallbacksHost.RewriteMobileAssemblies(new RewriteMobileAssembliesRequest
                {
                    Directory = gameDir,
                    FacadeDir = facadeDir,
                    UnityRelease = "6000.0.71f1",
                    Platform = "iOS",
                    SearchDirectories = new List<string> { Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location)! },
                    PluginDllNames = new List<string>(),
                });

                Assert.Equal(8, resp.PassesExecuted.Count);
                Assert.Equal(
                    new[]
                    {
                        "ModuleNestedTypes",
                        "AccessChecks",
                        "NativeCallbacks",
                        "FrameworkShims",
                        "NumberFormatShims",
                        "WideFloats",
                        "LifetimeChecks",
                        "MissingImplementations",
                    },
                    resp.PassesExecuted);
                Assert.True(resp.Rewritten >= 1, "expected MobileProbeGame.dll to be rewritten");
                Assert.Equal("Unbound.EngineMath.dll", resp.EngineMathDll);
                string engineMathPath = Path.Combine(gameDir, "Unbound.EngineMath.dll");
                Assert.True(File.Exists(engineMathPath), "expected Unbound.EngineMath.dll next to rewritten mobile DLLs");

                // Inspect rewritten IL to verify each pass left its expected transformation.
                byte[] rewritten = File.ReadAllBytes(gameDllPath);
                using (var module = ModuleDefinition.ReadModule(new MemoryStream(rewritten)))
                {
                    // LifetimeChecks added <Unbound>LifetimeCalls helper type.
                    Assert.NotNull(module.GetType(Unbound.Runtime.Lifetime.CallsType));

                    // NumberFormatShims.TryRedirectForPlayer must NOT emit the hot-reload-only holder type.
                    Assert.Null(module.GetType("<Unbound>NumberFormatShims"));

                    // WideFloats added assembly reference to Unbound.EngineMath.
                    Assert.Contains(module.AssemblyReferences, r => r.Name == "Unbound.EngineMath");

                    var probeType = module.GetType("MobileProbe");
                    Assert.NotNull(probeType);

                    // FrameworkShims.RedirectForPlayer redirected Stopwatch.Frequency to MonoStopwatch.Frequency.
                    var freq = probeType!.Methods.Single(m => m.Name == "Freq");
                    Assert.Contains(freq.Body.Instructions, i => i.Operand is FieldReference f && f.DeclaringType.FullName == "Unbound.MonoStopwatch");

                    // FrameworkShims.RedirectForPlayer did NOT redirect Editor-only Environment.GetCommandLineArgs.
                    var args = probeType.Methods.Single(m => m.Name == "Args");
                    Assert.Contains(args.Body.Instructions, i => i.Operand is MethodReference mr && mr.DeclaringType.FullName == "System.Environment" && mr.Name == "GetCommandLineArgs");

                    // NumberFormatShims redirected float.ToString to Unbound.MonoNumberFormat.
                    var fmt = probeType.Methods.Single(m => m.Name == "FormatFloat");
                    Assert.Contains(fmt.Body.Instructions, i => i.Operand is MethodReference mr && mr.DeclaringType.FullName == "Unbound.MonoNumberFormat");

                    // WideFloats widened SumWide with conv.r8 and redirected Vector3.Dot to Unbound.EngineMath.
                    var dot = probeType.Methods.Single(m => m.Name == "Dot");
                    Assert.Contains(dot.Body.Instructions, i => i.Operand is MethodReference mr && mr.DeclaringType.FullName == "Unbound.EngineMath");
                    var sumWide = probeType.Methods.Single(m => m.Name == "SumWide");
                    Assert.Contains(sumWide.Body.Instructions, i => i.OpCode == Mono.Cecil.Cil.OpCodes.Conv_R8);
                }

                // Execute rewritten assembly with Unbound.EngineMath.dll in an isolated ALC to confirm
                // the rewritten IL is valid and runs cleanly.
                var alc = new AssemblyLoadContext("MobileIlPassesProbe", isCollectible: true);
                try
                {
                    alc.Resolving += (ctx, name) =>
                        name.Name == "Unbound.EngineMath"
                            ? ctx.LoadFromStream(new MemoryStream(File.ReadAllBytes(engineMathPath)))
                            : null;
                    var asm = alc.LoadFromStream(new MemoryStream(rewritten));
                    var probe = asm.GetType("MobileProbe")!;
                    var dotRes = (float)probe.GetMethod("Dot")!.Invoke(null, new object[] { new Vector3(1f, 2f, 3f), new Vector3(4f, 5f, 6f) })!;
                    Assert.Equal(32f, dotRes);
                    var strRes = (string)probe.GetMethod("FormatFloat")!.Invoke(null, new object[] { 1.5f })!;
                    Assert.Equal("1.5", strRes);
                }
                finally
                {
                    alc.Unload();
                }

                // Control 1: default mobile mode (MonoFloats=false) does NOT emit Unbound.EngineMath.dll,
                // while still running FrameworkShims, NumberFormatShims, and LifetimeChecks.
                Compat.MonoFloats = false;
                string defaultDir = Path.Combine(tempDir, "default");
                Directory.CreateDirectory(defaultDir);
                File.WriteAllBytes(Path.Combine(defaultDir, "MobileProbeGame.dll"), gameBytes);
                var defaultResp = BuildCallbacksHost.RewriteMobileAssemblies(new RewriteMobileAssembliesRequest
                {
                    Directory = defaultDir,
                    FacadeDir = facadeDir,
                    UnityRelease = "6000.0.71f1",
                    Platform = "Android",
                    SearchDirectories = new List<string> { Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location)! },
                });
                Assert.Equal(8, defaultResp.PassesExecuted.Count);
                Assert.True(defaultResp.Rewritten >= 1);
                Assert.Null(defaultResp.EngineMathDll);
                Assert.False(File.Exists(Path.Combine(defaultDir, "Unbound.EngineMath.dll")));

                // Control 2: under an unmeasured Unity release family (6000.3.0f1), even with MonoFloats=true,
                // WideFloats must NOT emit Unbound.EngineMath.dll.
                Compat.MonoFloats = true;
                string controlDir = Path.Combine(tempDir, "control");
                Directory.CreateDirectory(controlDir);
                File.WriteAllBytes(Path.Combine(controlDir, "MobileProbeGame.dll"), gameBytes);
                var controlResp = BuildCallbacksHost.RewriteMobileAssemblies(new RewriteMobileAssembliesRequest
                {
                    Directory = controlDir,
                    FacadeDir = facadeDir,
                    UnityRelease = "6000.3.0f1",
                    Platform = "Android",
                    SearchDirectories = new List<string> { Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location)! },
                });
                Assert.Equal(8, controlResp.PassesExecuted.Count);
                Assert.Null(controlResp.EngineMathDll);
                Assert.False(File.Exists(Path.Combine(controlDir, "Unbound.EngineMath.dll")));
            }
            finally
            {
                Compat.MonoFloats = prevMonoFloats;
                try { Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }
    }
}
