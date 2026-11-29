using UnityEditor.SceneTemplate;
using UnityEngine.SceneManagement;

public abstract class AbstractProbePipeline : ISceneTemplatePipeline
{
    public bool IsValidTemplateForInstantiation(SceneTemplateAsset sceneTemplateAsset) => true;
    public void BeforeTemplateInstantiation(SceneTemplateAsset sceneTemplateAsset, bool isAdditive, string sceneName) { }
    public void AfterTemplateInstantiation(SceneTemplateAsset sceneTemplateAsset, Scene scene, bool isAdditive, string sceneName) { }
}
