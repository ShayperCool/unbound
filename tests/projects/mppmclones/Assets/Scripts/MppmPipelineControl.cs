using UnityEngine;
using UnityEngine.Rendering;

public sealed class MppmPipelineControl : RenderPipelineAsset
{
    public static bool? PlayingOnFirstEnable { get; private set; }

    void OnEnable() => PlayingOnFirstEnable ??= Application.isPlaying;

    protected override RenderPipeline CreatePipeline() => null;
}
