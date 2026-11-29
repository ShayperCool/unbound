using UnityEngine;
using UnityEngine.Rendering;

public class ProbeRpA : RenderPipelineAsset<ProbeRpInstance>
{
    protected override RenderPipeline CreatePipeline() => new ProbeRpInstance();
}

public class ProbeRpInstance : RenderPipeline
{
    protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
}
