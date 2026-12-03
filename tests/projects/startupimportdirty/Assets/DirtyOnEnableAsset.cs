using UnityEngine;
#if UNITY_EDITOR
using UnityEditor;
#endif

public sealed class DirtyOnEnableAsset : ScriptableObject
{
    public int Version;

    void OnEnable()
    {
        if (Version < 1)
        {
            Version = 1;
#if UNITY_EDITOR
            EditorUtility.SetDirty(this);
#endif
        }
    }
}
