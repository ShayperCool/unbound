using System;
using UnityEngine;

public class PresetScriptable : ScriptableObject
{
    public int value = 4;
    public string tag = "initial";

    [NonSerialized] public int awakeValue = -1;
    [NonSerialized] public int enableValue = -1;

    void Awake() => awakeValue = value;
    void OnEnable() => enableValue = value;

    public string Summary() => $"{value}|{tag}";
    public string LifecycleSummary() => $"{value}|{awakeValue}|{enableValue}";
}
