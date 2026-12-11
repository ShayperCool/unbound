package com.unity3d.player;

/**
 * Callback interface mirrored from Unity's Android permission bridge, implemented in C# via
 * UnityEngine.Android.PermissionCallbacks (AndroidJavaProxy).
 */
public interface IPermissionRequestCallbacks {
    void onPermissionGranted(String permissionName);
    void onPermissionDenied(String permissionName);
    void onPermissionDeniedAndDontAskAgain(String permissionName);
    void onPermissionRequestDismissed(String permissionName);
}
