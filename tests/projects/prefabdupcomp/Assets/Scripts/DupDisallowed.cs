using UnityEngine;

[DisallowMultipleComponent]
public class DupDisallowed : MonoBehaviour
{
    public string label = "default";

    string FullPath() => transform.parent != null ? transform.parent.name + "/" + gameObject.name : gameObject.name;

    void Awake() => DupCompProbe.RecordEvent("Awake", FullPath(), label);
    void OnEnable() => DupCompProbe.RecordEvent("OnEnable", FullPath(), label);
}
