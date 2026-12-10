using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.LowLevel;
using Xunit;
using PL = UnityEngine.PlayerLoop;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class IosRuntimeParityTests
    {
        struct CustomEarlySystem { }
        struct CustomUpdateSystem { }
        struct CustomPostLateSystem { }

        [Fact]
        public void StandalonePlayerLoopInitializesMeasuredProfileAndRunsCustomDelegates()
        {
            var prevLoop = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
            var prevPlaying = EditorSession.IsPlaying;
            try
            {
                EditorSession.IsPlaying = true;
                Time.ResetForPlayMode();
                PlayerLoopDriver.EnsureInitializedForStandalone();

                var defaultLoop = LowLevel.PlayerLoop.GetDefaultPlayerLoop();
                Assert.NotNull(defaultLoop.subSystemList);
                Assert.True(defaultLoop.subSystemList.Length >= 8);

                var current = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
                var log = new List<string>();
                for (int i = 0; i < current.subSystemList.Length; i++)
                {
                    var phase = current.subSystemList[i];
                    if (phase.type == typeof(PL.EarlyUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomEarlySystem), updateDelegate = () => log.Add("early") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.Update))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomUpdateSystem), updateDelegate = () => log.Add("update") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.PostLateUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomPostLateSystem), updateDelegate = () => log.Add("postlate") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                }
                LowLevel.PlayerLoop.SetPlayerLoop(current);

                PlayerLoopDriver.StepStandaloneFrame(1.0 / 60.0);

                Assert.Equal(new[] { "early", "update", "postlate" }, log);
            }
            finally
            {
                LowLevel.PlayerLoop.SetPlayerLoop(prevLoop);
                EditorSession.IsPlaying = prevPlaying;
            }
        }
    }
}
