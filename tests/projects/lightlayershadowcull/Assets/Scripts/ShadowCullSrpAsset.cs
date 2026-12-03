using System;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Minimal scriptable render pipeline for measuring <c>CullingResults.GetShadowCasterBounds</c>
/// and <c>ScriptableRenderContext.DrawShadows</c> under <c>Light.layerShadowCullDistances</c>.</summary>
public sealed class ShadowCullSrpAsset : RenderPipelineAsset
{
    public delegate void ParamsCallback(ref ScriptableCullingParameters parameters);
    public static ParamsCallback OnParams;
    public static Action<ScriptableRenderContext, Camera, CullingResults> OnCull;
    public static float ShadowDistance = 50f;

    protected override RenderPipeline CreatePipeline() => new Pipeline();

    sealed class Pipeline : RenderPipeline
    {
        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            foreach (var camera in cameras)
            {
                var callback = OnCull;
                if (callback == null || !camera.TryGetCullingParameters(out var parameters)) continue;
                parameters.shadowDistance = ShadowDistance;
                OnParams?.Invoke(ref parameters);
                var results = context.Cull(ref parameters);
                callback(context, camera, results);
            }
            context.Submit();
        }
    }
}
