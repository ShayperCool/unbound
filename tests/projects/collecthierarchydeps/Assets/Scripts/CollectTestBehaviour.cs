using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

[Serializable]
public struct CollectNestedRef
{
    public Object nestedObj;
}

[Serializable]
public class CollectManagedRefBox
{
    public Object boxedObj;
}

public class CollectTestBehaviour : MonoBehaviour
{
    public Material matRef;
    public Texture2D texRef;
    public ScriptableObject dataRef;
    public GameObject goRef;
    public Component compRef;
    public Object[] arrayRefs;
    public List<Object> listRefs;
    public CollectNestedRef nested;
    [SerializeReference] public CollectManagedRefBox managedBox;
    [NonSerialized] public Material nonSerializedMat;
}
