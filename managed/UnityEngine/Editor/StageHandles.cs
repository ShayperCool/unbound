using System;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace UnityEditor.SceneManagement
{
    /// <summary>A stage handle identifying either the main stage or a custom preview-scene stage.</summary>
    public partial struct StageHandle : IEquatable<StageHandle>
    {
        bool m_IsMainStage;
        Scene m_CustomScene;

        internal bool isMainStage => m_IsMainStage;

        internal Scene customScene => m_CustomScene;

        internal static StageHandle Main => new StageHandle { m_IsMainStage = true };

        internal static StageHandle Custom(Scene scene) => new StageHandle { m_CustomScene = scene };

        internal static StageHandle GetMainStageHandle() => Main;

        internal static StageHandle GetCurrentStageHandle() => StageNavigationManager.instance.currentStage.stageHandle;

        internal static StageHandle GetStageHandle(Scene scene)
        {
            if (!scene.IsValid()) return default;
            if (scene.Data?.IsPreview == true) return Custom(scene);
            return Main;
        }

        public bool IsValid() => m_IsMainStage || m_CustomScene.IsValid();

        public bool Contains(GameObject gameObject)
        {
            if (gameObject == null) throw new ArgumentNullException(nameof(gameObject));
            if (m_IsMainStage) return gameObject.scene.IsValid() && gameObject.scene.Data?.IsPreview != true;
            return gameObject.scene == m_CustomScene;
        }

        public T FindComponentOfType<T>() where T : Component
        {
            var all = FindComponentsOfType<T>();
            return all.Length > 0 ? all[0] : null;
        }

        public T[] FindComponentsOfType<T>() where T : Component
        {
            if (!IsValid())
                throw new InvalidOperationException("StageHandle is not valid.");
            var found = new System.Collections.Generic.List<T>();
            if (m_IsMainStage)
            {
                for (int i = 0; i < SceneManager.sceneCount; i++)
                {
                    var s = SceneManager.GetSceneAt(i);
                    if (!s.IsValid() || !s.isLoaded || s.Data?.IsPreview == true) continue;
                    foreach (var root in s.GetRootGameObjects())
                        found.AddRange(root.GetComponentsInChildren<T>(true));
                }
            }
            else if (m_CustomScene.IsValid() && m_CustomScene.isLoaded)
            {
                foreach (var root in m_CustomScene.GetRootGameObjects())
                    found.AddRange(root.GetComponentsInChildren<T>(true));
            }
            return found.ToArray();
        }

        public static bool operator ==(StageHandle s1, StageHandle s2) => s1.Equals(s2);

        public static bool operator !=(StageHandle s1, StageHandle s2) => !s1.Equals(s2);

        public override bool Equals(object other) => other is StageHandle h && Equals(h);

        public bool Equals(StageHandle other) => m_IsMainStage == other.m_IsMainStage && m_CustomScene == other.m_CustomScene;

        public override int GetHashCode() => m_IsMainStage ? 1 : m_CustomScene.GetHashCode();
    }

    public static partial class StageUtility
    {
        public static StageHandle GetMainStageHandle() => StageHandle.GetMainStageHandle();

        public static StageHandle GetCurrentStageHandle() => StageHandle.GetCurrentStageHandle();

        public static StageHandle GetStageHandle(GameObject gameObject) =>
            gameObject != null ? StageHandle.GetStageHandle(gameObject.scene) : default;

        public static StageHandle GetStageHandle(Scene scene) => StageHandle.GetStageHandle(scene);
    }
}
