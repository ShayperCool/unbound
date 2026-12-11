package com.unity3d.player;

/**
 * Unity player lifecycle interface for Android Activities hosting UnityPlayer.
 */
public interface IUnityPlayerLifecycleEvents {
    void onUnityPlayerUnloaded();
    void onUnityPlayerQuitted();
}
