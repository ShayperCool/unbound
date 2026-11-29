using UnityEditor.SceneTemplate;
using UnityEngine.SceneManagement;

public class ProbeTemplatePipeline : ISceneTemplatePipeline
{
    public bool IsValidTemplateForInstantiation(SceneTemplateAsset sceneTemplateAsset) => true;
    public void BeforeTemplateInstantiation(SceneTemplateAsset sceneTemplateAsset, bool isAdditive, string sceneName) { }
    public void AfterTemplateInstantiation(SceneTemplateAsset sceneTemplateAsset, Scene scene, bool isAdditive, string sceneName) { }
}
