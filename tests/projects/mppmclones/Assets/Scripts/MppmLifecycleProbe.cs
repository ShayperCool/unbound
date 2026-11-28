using UnityEngine;

[ExecuteAlways]
public sealed class MppmLifecycleProbe : MonoBehaviour
{
    public bool AwokeInPlay { get; private set; }
    public static string SceneLoadPipelineTag { get; private set; }

    void Awake() => AwokeInPlay = Application.isPlaying;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void BeforeSceneLoad() => SceneLoadPipelineTag = Shader.globalRenderPipeline;
}
