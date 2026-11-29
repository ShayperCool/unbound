using UnityEngine;

public class PresetBehaviour : MonoBehaviour
{
    public int count = 3;
    public float speed = 1.5f;
    public string label = "initial";
    [SerializeField] int hidden = 7;

    public int Hidden { get => hidden; set => hidden = value; }
    public string AwakeSnapshot { get; private set; } = "not-awoken";

    void Awake()
    {
        AwakeSnapshot = $"{count}|{speed}|{label}|{hidden}";
    }

    public string Summary() => $"{count}|{speed}|{label}|{hidden}|awake={AwakeSnapshot}";
}

[RequireComponent(typeof(BoxCollider))]
public class NeedsBoxBehaviour : MonoBehaviour
{
    public string note = "needs";
}
