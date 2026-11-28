using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>Opens the empty probe scene with a fixed 320x180 Game view and enters Play mode, where
/// the probe script records its values and exits the Editor.</summary>
public static class OnGuiImmediateRunner
{
    public static void Record()
    {
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        var flags = System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
            | System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Static;
        var assembly = typeof(Editor).Assembly;
        var gameViewType = assembly.GetType("UnityEditor.GameView");
        var gameView = EditorWindow.GetWindow(gameViewType);
        var sizesType = assembly.GetType("UnityEditor.GameViewSizes");
        var sizes = typeof(ScriptableSingleton<>).MakeGenericType(sizesType).GetProperty("instance", flags).GetValue(null);
        var groupType = gameViewType.GetProperty("currentSizeGroupType", flags).GetValue(gameView);
        var group = sizesType.GetMethod("GetGroup", flags).Invoke(sizes, new[] { groupType });
        var sizeType = assembly.GetType("UnityEditor.GameViewSize");
        var kindType = assembly.GetType("UnityEditor.GameViewSizeType");
        var size = System.Activator.CreateInstance(sizeType, flags, null,
            new object[] { System.Enum.ToObject(kindType, 1), 320, 180, "OnGUI immediate oracle" }, null);
        int index = (int)group.GetType().GetMethod("GetTotalCount", flags).Invoke(group, null);
        group.GetType().GetMethod("AddCustomSize", flags).Invoke(group, new[] { size });
        var selected = gameViewType.GetProperty("selectedSizeIndex", flags);
        int old = (int)selected.GetValue(gameView);
        selected.SetValue(gameView, index);
        EditorApplication.quitting += () =>
        {
            selected.SetValue(gameView, old);
            group.GetType().GetMethod("RemoveCustomSize", flags).Invoke(group, new object[] { index });
        };
        EditorApplication.EnterPlaymode();
    }
}
