using System.Collections;
using System.IO;
using UnityEngine;
using UnityEngine.SceneManagement;
#if UNITY_EDITOR
using UnityEditor;
#endif

public class AsyncProbe : MonoBehaviour
{
    static string Output => System.Environment.GetEnvironmentVariable("ASYNC_OUTPUT");
    static void Write(string line) => File.AppendAllText(Output, line + "\n");
    static string State(AsyncOperation op) => $"{op.isDone}/{op.progress:R}";
    static AssetBundle Open() => AssetBundle.LoadFromFile(System.Environment.GetEnvironmentVariable("ASYNC_BUNDLE"));

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject().AddComponent<AsyncProbe>();

    IEnumerator Start()
    {
        foreach (var name in new[] { "sample", "missing" })
        {
            var r = Resources.LoadAsync<TextAsset>(name);
            Write($"resources {name} before done={r.isDone}");
            r.completed += op => Write($"resources {name} callback {State(op)}");
            Write($"resources {name} read {r.asset != null} {State(r)}");
            while (!r.isDone) yield return null;
            r.completed += op => Write($"resources {name} late {State(op)}");
            Write($"resources {name} after late");
        }
        foreach (var mode in new[] { "single", "all", "sub", "missing", "keep", "destroy" })
        {
            var b = Open();
            var r = mode == "all" ? b.LoadAllAssetsAsync<TextAsset>() :
                mode == "sub" ? b.LoadAssetWithSubAssetsAsync<TextAsset>("notes") :
                b.LoadAssetAsync<TextAsset>(mode == "missing" ? "missing" : "notes");
            Write($"{mode} before done={r.isDone}");
            r.completed += op => Write($"{mode} callback {State(op)} live={r.asset != null}");
            if (mode == "keep" || mode == "destroy") b.Unload(mode == "destroy");
            else if (mode == "all" || mode == "sub") _ = r.allAssets;
            else _ = r.asset;
            Write($"{mode} read {State(r)} live={r.asset != null} count={r.allAssets.Length}");
            r.completed += op => Write($"{mode} late {State(op)}");
            Write($"{mode} after late");
            while (!r.isDone) yield return null;
            if (b != null) b.Unload(true);
        }
        var a = Resources.LoadAsync<TextAsset>("sample");
        var d = Resources.LoadAsync<TextAsset>("sample");
        yield return a;
        yield return d;
        Write($"duplicate {a != d} {a.asset == d.asset}");
        var scene = SceneManager.LoadSceneAsync("Main", LoadSceneMode.Additive);
        scene.allowSceneActivation = false;
        while (scene.progress < .9f) yield return null;
        scene.completed += _ => Write("scene");
        var low = Resources.LoadAsync("sample");
        low.priority = -10;
        low.completed += _ => Write("low");
        var high = Resources.LoadAsync("sample");
        high.priority = 10;
        high.completed += _ => Write("high");
        yield return null;
        yield return null;
        Write($"held {low.isDone} {high.isDone}");
        scene.allowSceneActivation = true;
        while (!scene.isDone || !low.isDone || !high.isDone) yield return null;
        yield return null;
        var gate = Resources.UnloadUnusedAssets();
        gate.completed += _ => Write("unused");
        low = Resources.LoadAsync("sample");
        low.priority = -10;
        low.completed += _ => Write("queued low");
        high = Resources.LoadAsync("sample");
        high.priority = 10;
        high.completed += _ => Write("queued high");
        while (!low.isDone || !high.isDone) yield return null;
        yield return null;
#if UNITY_EDITOR
        var pending = Resources.LoadAsync("sample");
        pending.completed += _ => Write("exit callback");
        Write("exit requested");
        EditorApplication.playModeStateChanged += state =>
        {
            Write(state.ToString());
            if (state == PlayModeStateChange.EnteredEditMode) EditorApplication.Exit(0);
        };
        EditorApplication.ExitPlaymode();
#else
        Application.Quit();
#endif
    }
}
