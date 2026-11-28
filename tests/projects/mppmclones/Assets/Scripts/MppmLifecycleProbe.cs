using UnityEngine;

[ExecuteAlways]
public sealed class MppmLifecycleProbe : MonoBehaviour
{
    public bool AwokeInPlay { get; private set; }
    public static string SceneLoadPipelineTag { get; private set; }

    public int InitializersAtAwake { get; private set; }
    public static int Initializers { get; private set; }

    void Awake()
    {
        AwokeInPlay = Application.isPlaying;
        InitializersAtAwake = Initializers;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
    static void ResetInitializers() => Initializers = 0;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void BeforeSceneLoad()
    {
        Initializers++;
        SceneLoadPipelineTag = Shader.globalRenderPipeline;
    }
}
