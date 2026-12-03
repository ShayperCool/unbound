using System;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Minimal SRP for measuring RenderParams filtering, priority sorting, and motion vectors.</summary>
public sealed class RenderParamsSrpAsset : RenderPipelineAsset
{
    public static Action<ScriptableRenderContext, Camera, CullingResults> OnRender;

    protected override RenderPipeline CreatePipeline() => new Pipeline();

    sealed class Pipeline : RenderPipeline
    {
        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            foreach (var camera in cameras)
            {
                var callback = OnRender;
                if (callback == null || !camera.TryGetCullingParameters(out var parameters)) continue;
                var results = context.Cull(ref parameters);
                callback(context, camera, results);
            }
            context.Submit();
        }
    }
}
