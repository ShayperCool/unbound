using UnityEngine.Rendering;

public class ProbeRpB : RenderPipelineAsset<ProbeRpInstance>
{
    protected override RenderPipeline CreatePipeline() => new ProbeRpInstance();
}
