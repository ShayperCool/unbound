using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Emit;
using UnityEditor;
using UnityEditor.Android;
using UnityEditor.Build;
using UnityEditor.Build.Reporting;
using UnityEditor.Callbacks;
using Xunit;

namespace Unbound.Tests
{
    public class AndroidBuildCallbacksTests
    {
        static readonly List<string> s_Events = new();
        static string s_LastGradlePath;
        static BuildReport s_LastPreprocessReport;
        static BuildReport s_LastPostprocessReport;

        sealed class LatePreprocess : IPreprocessBuildWithReport
        {
            public int callbackOrder => 20;
            public void OnPreprocessBuild(BuildReport report)
            {
                s_Events.Add("pre:20");
                s_LastPreprocessReport = report;
            }
        }

        sealed class EarlyPreprocess : IPreprocessBuildWithReport
        {
            public int callbackOrder => -5;
            public void OnPreprocessBuild(BuildReport report)
            {
                s_Events.Add("pre:-5");
            }
        }

        sealed class GradleManifestPatcher : IPostGenerateGradleAndroidProject
        {
            public int callbackOrder => 10;
            public void OnPostGenerateGradleAndroidProject(string path)
            {
                s_Events.Add("gradle:10");
                s_LastGradlePath = path;
                string manifest = Path.Combine(path, "src", "main", "AndroidManifest.xml");
                if (File.Exists(manifest))
                {
                    string xml = File.ReadAllText(manifest);
                    xml = xml.Replace("</application>", "    <meta-data android:name=\"com.example.INJECTED\" android:value=\"true\" />\n  </application>");
                    File.WriteAllText(manifest, xml);
                }
            }
        }

        sealed class EarlyGradlePatcher : IPostGenerateGradleAndroidProject
        {
            public int callbackOrder => 0;
            public void OnPostGenerateGradleAndroidProject(string path)
            {
                s_Events.Add("gradle:0");
            }
        }

        sealed class PostprocessHandler : IPostprocessBuildWithReport
        {
            public int callbackOrder => 5;
            public void OnPostprocessBuild(BuildReport report)
            {
                s_Events.Add("post:5");
                s_LastPostprocessReport = report;
            }
        }

        static class AttributePostprocess
        {
            [PostProcessBuild(1)]
            public static void OnPostBuild(BuildTarget target, string path)
            {
                s_Events.Add($"attr:1:{target}");
            }
        }

        [Fact]
        public void BuildCallbackPipeline_OrdersAndInvokesAllAndroidHooksAndPopulatesReport()
        {
            s_Events.Clear();
            s_LastGradlePath = null;
            s_LastPreprocessReport = null;
            s_LastPostprocessReport = null;

            var asm = new[] { typeof(AndroidBuildCallbacksTests).Assembly };
            var discovered = BuildCallbackPipeline.Discover(asm);
            Assert.True(discovered.PreprocessCount >= 2);
            Assert.True(discovered.PostGenerateGradleCount >= 2);
            Assert.True(discovered.PostprocessCount >= 2);

            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound-gradle-cb-" + Guid.NewGuid().ToString("N"));
            string manifestDir = Path.Combine(tempRoot, "src", "main");
            Directory.CreateDirectory(manifestDir);
            string manifestPath = Path.Combine(manifestDir, "AndroidManifest.xml");
            File.WriteAllText(manifestPath, "<manifest><application></application></manifest>");

            try
            {
                var preSummary = BuildSummary.Create(
                    BuildTarget.Android,
                    BuildTargetGroup.Android,
                    "/tmp/app.apk",
                    BuildOptions.None,
                    BuildResult.Unknown,
                    0,
                    TimeSpan.Zero,
                    DateTime.UtcNow);
                var preReport = BuildReport.Create(preSummary);

                var preInvoked = BuildCallbackPipeline.RunPreprocessBuild(asm, preReport);
                Assert.Contains(typeof(EarlyPreprocess).FullName, preInvoked);
                Assert.Contains(typeof(LatePreprocess).FullName, preInvoked);
                Assert.True(s_Events.IndexOf("pre:-5") < s_Events.IndexOf("pre:20"));
                Assert.NotNull(s_LastPreprocessReport);
                Assert.Equal(BuildTarget.Android, s_LastPreprocessReport.summary.platform);
                Assert.Equal(BuildTargetGroup.Android, s_LastPreprocessReport.summary.platformGroup);
                Assert.Equal("/tmp/app.apk", s_LastPreprocessReport.summary.outputPath);

                var gradleInvoked = BuildCallbackPipeline.RunPostGenerateGradleAndroidProject(asm, tempRoot);
                Assert.Contains(typeof(EarlyGradlePatcher).FullName, gradleInvoked);
                Assert.Contains(typeof(GradleManifestPatcher).FullName, gradleInvoked);
                Assert.True(s_Events.IndexOf("gradle:0") < s_Events.IndexOf("gradle:10"));
                Assert.Equal(tempRoot, s_LastGradlePath);
                Assert.Contains("com.example.INJECTED", File.ReadAllText(manifestPath));

                var postSummary = BuildSummary.Create(
                    BuildTarget.Android,
                    BuildTargetGroup.Android,
                    "/tmp/app.apk",
                    BuildOptions.None,
                    BuildResult.Succeeded,
                    4096,
                    TimeSpan.FromSeconds(12),
                    DateTime.UtcNow - TimeSpan.FromSeconds(12));
                var postReport = BuildReport.Create(postSummary, new[] { new BuildFile(1, "/tmp/app.apk", "AndroidApk", 4096) });

                var postInvoked = BuildCallbackPipeline.RunPostprocessBuild(asm, postReport);
                Assert.Contains(typeof(PostprocessHandler).FullName, postInvoked);
                Assert.True(s_Events.IndexOf("attr:1:Android") < s_Events.IndexOf("post:5"));
                Assert.NotNull(s_LastPostprocessReport);
                Assert.Equal(BuildResult.Succeeded, s_LastPostprocessReport.summary.result);
                Assert.Equal(4096UL, s_LastPostprocessReport.summary.totalSize);
                Assert.Single(s_LastPostprocessReport.GetFiles());
                Assert.Same(postReport, BuildReport.GetLatestReport());
            }
            finally
            {
                if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, recursive: true);
            }
        }
    }
}
