using System;
using System.Diagnostics;
using System.IO;
using System.Threading.Tasks;
using Xunit;

namespace Unbound.Tests
{
    public class ReleaseSparseCheckoutTests
    {
        static string RepoRoot()
        {
            var dir = Directory.GetCurrentDirectory();
            while (dir != null && !File.Exists(Path.Combine(dir, ".github", "workflows", "release.yml")))
                dir = Path.GetDirectoryName(dir);
            return dir ?? throw new InvalidOperationException("could not locate repository root");
        }

        [Fact]
        public async Task ReleaseWorkflowSparseCheckoutCoversEmbeddedTestResources()
        {
            var root = RepoRoot();
            var startInfo = new ProcessStartInfo("python3")
            {
                WorkingDirectory = root,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                UseShellExecute = false,
            };
            startInfo.ArgumentList.Add("-B");
            startInfo.ArgumentList.Add(Path.Combine("tools", "release", "check_sparse_checkout.py"));
            using var process = Process.Start(startInfo)
                ?? throw new InvalidOperationException("failed to start python3");
            var stdoutTask = process.StandardOutput.ReadToEndAsync();
            var stderrTask = process.StandardError.ReadToEndAsync();
            await process.WaitForExitAsync();
            string stdout = await stdoutTask;
            string stderr = await stderrTask;
            Assert.True(
                process.ExitCode == 0,
                $"tools/release/check_sparse_checkout.py exited with {process.ExitCode}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        }
    }
}
