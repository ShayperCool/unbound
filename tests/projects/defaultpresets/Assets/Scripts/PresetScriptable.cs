using UnityEngine;

public class PresetScriptable : ScriptableObject
{
    public int value = 4;
    public string tag = "initial";

    public string Summary() => $"{value}|{tag}";
}
