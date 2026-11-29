using UnityEngine;
using UnityEngine.SceneManagement;

namespace UnityEditor.SceneManagement
{
    /// <summary>Stages: delegates to <see cref="StageNavigationManager"/> so main stage and opened
    /// <see cref="PrefabStage"/> stages stay consistent.</summary>
    public static partial class StageUtility
    {
        internal enum ContextRenderMode
        {
            Normal = 0,
            GreyedOut = 1,
            Hidden = 2,
        }

        public static bool IsGameObjectRenderedByCamera(GameObject gameObject, Camera camera) => gameObject != null;

        public static bool IsGameObjectRenderedByCameraAndPartOfEditableScene(GameObject gameObject, Camera camera) => gameObject != null;

        internal static bool IsGizmoCulledBySceneCullingMasksOrFocusedScene(GameObject gameObject, Camera camera) => false;

        public static Stage GetCurrentStage() => StageNavigationManager.instance.currentStage;

        public static MainStage GetMainStage() => StageNavigationManager.instance.mainStage;

        public static Stage GetStage(GameObject gameObject) => gameObject != null ? GetStage(gameObject.scene) : null;

        public static Stage GetStage(Scene scene) => StageNavigationManager.instance.GetStage(scene);

        public static void GoToMainStage() =>
            StageNavigationManager.instance.GoToMainStage(StageNavigationManager.Analytics.ChangeType.GoToMainViaUnknown);

        public static void GoBackToPreviousStage() =>
            StageNavigationManager.instance.NavigateBack(StageNavigationManager.Analytics.ChangeType.NavigateBackViaUnknown);

        public static void GoToStage(Stage stage, bool setAsFirstItemAfterMainStage) =>
            StageNavigationManager.instance.SwitchToStage(stage, setAsFirstItemAfterMainStage, StageNavigationManager.Analytics.ChangeType.Unknown);

        public static void PlaceGameObjectInCurrentStage(GameObject gameObject) =>
            StageNavigationManager.instance.PlaceGameObjectInCurrentStage(gameObject);
    }
}
