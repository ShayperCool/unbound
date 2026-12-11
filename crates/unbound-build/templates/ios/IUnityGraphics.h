#pragma once
#include "IUnityInterface.h"

typedef enum UnityGfxRenderer {
    kUnityGfxRendererOpenGLES30 = 11,
    kUnityGfxRendererMetal = 16,
    kUnityGfxRendererOpenGLCore = 17,
    kUnityGfxRendererVulkan = 21,
} UnityGfxRenderer;

typedef enum UnityGfxDeviceEventType {
    kUnityGfxDeviceEventInitialize = 0,
    kUnityGfxDeviceEventShutdown = 1,
    kUnityGfxDeviceEventBeforeReset = 2,
    kUnityGfxDeviceEventAfterReset = 3,
} UnityGfxDeviceEventType;

typedef void (UNITY_INTERFACE_API * IUnityGraphicsDeviceEventCallback)(UnityGfxDeviceEventType eventType);
typedef void (UNITY_INTERFACE_API * UnityRenderingEvent)(int eventId);
typedef void (UNITY_INTERFACE_API * UnityRenderingEventAndData)(int eventId, void* data);

typedef struct IUnityGraphics {
#ifdef __cplusplus
    static const unsigned long long GUIDHigh = 0x7CBA0A9CA4DDB544ULL;
    static const unsigned long long GUIDLow  = 0x8C5AD4926EB17B11ULL;
#endif
    UnityGfxRenderer (UNITY_INTERFACE_API * GetRenderer)(void);
    void (UNITY_INTERFACE_API * RegisterDeviceEventCallback)(IUnityGraphicsDeviceEventCallback callback);
    void (UNITY_INTERFACE_API * UnregisterDeviceEventCallback)(IUnityGraphicsDeviceEventCallback callback);
    int (UNITY_INTERFACE_API * ReserveEventIDRange)(int count);
} IUnityGraphics;
