using System;
using UnityEngine;

/// <summary>Base lifecycle recorder for tests/projects/batchgoops (default execution order 0).</summary>
public class BatchRecorder : MonoBehaviour
{
    public string Label;
    public GameObject Peer;
    [NonSerialized] public Action<BatchRecorder, string> Hook;

    protected void Record(string callback)
    {
        BatchGoOpsProbe.OnCallback(this, callback);
        Hook?.Invoke(this, callback);
        BatchGoOpsProbe.StaticHook?.Invoke(this, callback);
    }

    void Awake() => Record("A");
    void OnEnable() => Record("E");
    void OnDisable() => Record("D");
}
