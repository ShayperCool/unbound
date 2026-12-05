using UnityEngine;

public class LazyHolderData : ScriptableObject
{
    public LazyLoadReference<Material> brokenExternal;
    public LazyLoadReference<Material> validRef;
    public LazyLoadReference<Material> nullRef;
    public LazyLoadReference<Material> arbitraryNonzero;
    public LazyLoadReference<Material> destroyedRuntime;
    public LazyLoadReference<Material> liveRuntime;
    public int tagValue;
}
