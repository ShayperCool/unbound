using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>Verifies CoreCLR interface-visibility grants for Unity 2D packages whose components
    /// implement an intermediate bridge interface extending internal <see cref="IAnimationPreviewable"/>.</summary>
    [Collection(CollectibleContexts.Name)]
    public class InternalsVisibleToTests
    {
        [Fact]
        public void TwoDAnimationRuntimeCanImplementBridgeOverIAnimationPreviewable()
        {
            var tempDir = Path.Combine(Path.GetTempPath(), "unbound-ivt-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            var prevProject = ProjectInfo.ProjectPath;
            var prevUnbound = ProjectInfo.UnboundDirectoryPath;
            var prevFilter = GameDomain.ImageFilter;
            var prevHandler = Debug.unityLogger.logHandler;
            var logs = new List<string>();
            WeakReference unloaded = null;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.UnboundDirectoryPath = Path.Combine(tempDir, ProjectInfo.UnboundFolder);
                GameDomain.ImageFilter = null;
                Debug.unityLogger.logHandler = new WarningCapture(prevHandler, logs);

                unloaded = RunVisibilityProbe(tempDir, logs);
            }
            finally
            {
                unloaded ??= GameDomain.UnloadCurrent();
                if (unloaded != null) CollectibleContexts.WaitForCollection(unloaded);
                Debug.unityLogger.logHandler = prevHandler;
                GameDomain.ImageFilter = prevFilter;
                ProjectInfo.ProjectPath = prevProject;
                ProjectInfo.UnboundDirectoryPath = prevUnbound;
                try { Directory.Delete(tempDir, true); } catch { }
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference RunVisibilityProbe(string tempDir, List<string> logs)
        {
                // Bridge assembly (in Unity's InternalsVisibleTo list) exposes an internal interface
                // extending the engine's internal IAnimationPreviewable, matching com.unity.2d.common.
                var bridgePath = Path.Combine(tempDir, "Unity.InternalAPIEngineBridge.001.dll");
                CompileToFile("Unity.InternalAPIEngineBridge.001", @"
                    [assembly: System.Runtime.CompilerServices.InternalsVisibleTo(""Unity.2D.Animation.Runtime"")]
                    [assembly: System.Runtime.CompilerServices.InternalsVisibleTo(""Unbound.IvtNegativeControl.Runtime"")]
                    namespace ProbeBridge
                    {
                        internal interface IPreviewable : UnityEngine.Animations.IAnimationPreviewable { }
                    }", bridgePath, Array.Empty<string>());

            // Unity.2D.Animation.Runtime implements IPreviewable (SpriteSkin / SpriteLibrary / SpriteResolver).
            var anim2dPath = Path.Combine(tempDir, "Unity.2D.Animation.Runtime.dll");
            CompileToFile("Unity.2D.Animation.Runtime", @"
                namespace ProbeAnim2D
                {
                    public sealed class SpriteSkinProbe : UnityEngine.MonoBehaviour, ProbeBridge.IPreviewable
                    {
                        public void OnPreviewUpdate() { }
                    }
                }", anim2dPath, new[] { bridgePath });

            // Negative control: an unrelated assembly outside InternalsVisibleTo fails on CoreCLR.
            var controlPath = Path.Combine(tempDir, "Unbound.IvtNegativeControl.Runtime.dll");
            CompileToFile("Unbound.IvtNegativeControl.Runtime", @"
                namespace ProbeControl
                {
                    public sealed class DeniedProbe : UnityEngine.MonoBehaviour, ProbeBridge.IPreviewable
                    {
                        public void OnPreviewUpdate() { }
                    }
                }", controlPath, new[] { bridgePath });

            var bridgeAsm = new GameAssembly { Name = "Unity.InternalAPIEngineBridge.001", Dll = bridgePath };
            var anim2dAsm = new GameAssembly { Name = "Unity.2D.Animation.Runtime", Dll = anim2dPath };
            var controlAsm = new GameAssembly { Name = "Unbound.IvtNegativeControl.Runtime", Dll = controlPath };

            GameDomain.Load(new List<GameAssembly> { bridgeAsm, anim2dAsm, controlAsm }, facadeDir: null, collectible: true);

            var loadedAnim2d = GameDomain.Find("Unity.2D.Animation.Runtime");
            Assert.NotNull(loadedAnim2d);
            var anim2dTypes = GameDomain.SafeTypes(loadedAnim2d);
            Assert.Contains(anim2dTypes, t => t.FullName == "ProbeAnim2D.SpriteSkinProbe");
            Assert.DoesNotContain(logs, l => l.Contains("Unity.2D.Animation.Runtime"));

            var loadedControl = GameDomain.Find("Unbound.IvtNegativeControl.Runtime");
            Assert.NotNull(loadedControl);
            var controlTypes = GameDomain.SafeTypes(loadedControl);
            Assert.DoesNotContain(controlTypes, t => t.FullName == "ProbeControl.DeniedProbe");
            Assert.Contains(logs, l => l.Contains("Unbound.IvtNegativeControl.Runtime") && l.Contains("inaccessible interface"));
            return GameDomain.UnloadCurrent();
        }

        static void CompileToFile(string assemblyName, string source, string outputPath, string[] extraRefs)
        {
            var refs = new List<MetadataReference>();
            foreach (var a in AppDomain.CurrentDomain.GetAssemblies())
                if (!a.IsDynamic && !string.IsNullOrEmpty(a.Location) && File.Exists(a.Location))
                    refs.Add(MetadataReference.CreateFromFile(a.Location));
            foreach (var extra in extraRefs)
                refs.Add(MetadataReference.CreateFromFile(extra));
            var comp = CSharpCompilation.Create(
                assemblyName,
                new[] { CSharpSyntaxTree.ParseText(source) },
                refs,
                new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
            var emit = comp.Emit(outputPath);
            Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
        }

        sealed class WarningCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            readonly List<string> m_Logs;
            internal WarningCapture(ILogHandler inner, List<string> logs) { m_Inner = inner; m_Logs = logs; }
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning || logType == LogType.Error)
                    m_Logs.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
                m_Inner.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }
    }
}
