using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Both SpeedTree 7 (.spm) and 8 (.st) imports run
    /// AssetPostprocessor.OnPreprocessSpeedTree and OnPostprocessSpeedTree, so neither callback is
    /// reported as unsupported.</summary>
    public class SpeedTreeCallbackNoticeTests
    {
        class TreeCallbacks : AssetPostprocessor
        {
            void OnPostprocessSpeedTree(GameObject tree) { }
            void OnPreprocessSpeedTree() { }
            void OnPostprocessAssetbundleNameChanged(string assetPath, string previousAssetBundleName, string newAssetBundleName) { }
        }

        static int Hits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        static string Key<T>(string message) => typeof(T).FullName + "." + message;

        [Fact]
        public void SpeedTreeCallbacksAreSupportedAndNotReportedAsUnsupported()
        {
            string[] keys =
            {
                Key<TreeCallbacks>("OnPostprocessSpeedTree"),
                Key<TreeCallbacks>("OnPreprocessSpeedTree"),
                Key<TreeCallbacks>("OnPostprocessAssetbundleNameChanged"),
            };
            var before = keys.ToDictionary(k => k, Hits);
            int Added(string key) => Hits(key) - before[key];
            AssetPostprocessing.ReportUnsupported(new[] { typeof(TreeCallbacks) });
            Assert.Equal(0, Added(Key<TreeCallbacks>("OnPostprocessSpeedTree")));
            Assert.Equal(0, Added(Key<TreeCallbacks>("OnPreprocessSpeedTree")));
            Assert.Equal(1, Added(Key<TreeCallbacks>("OnPostprocessAssetbundleNameChanged")));
        }
    }
}
