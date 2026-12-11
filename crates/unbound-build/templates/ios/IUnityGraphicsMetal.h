#pragma once
#include "IUnityInterface.h"

#ifdef __OBJC__
@class NSBundle;
@protocol MTLDevice;
@protocol MTLCommandQueue;
@protocol MTLCommandBuffer;
@protocol MTLCommandEncoder;
@protocol MTLTexture;
@class MTLRenderPassDescriptor;
#endif

typedef struct RenderSurfaceBase* UnityRenderBuffer;

typedef struct IUnityGraphicsMetalV1 {
#ifdef __cplusplus
    static const unsigned long long GUIDHigh = 0x29F8F3D03833465EULL;
    static const unsigned long long GUIDLow  = 0x92138551C15D823DULL;
#endif
    void* (UNITY_INTERFACE_API * MetalBundle)(void);
    void* (UNITY_INTERFACE_API * MetalDevice)(void);
    void* (UNITY_INTERFACE_API * CurrentCommandBuffer)(void);
    void* (UNITY_INTERFACE_API * CurrentCommandEncoder)(void);
    void (UNITY_INTERFACE_API * EndCurrentCommandEncoder)(void);
    void* (UNITY_INTERFACE_API * CurrentRenderPassDescriptor)(void);
    UnityRenderBuffer (UNITY_INTERFACE_API * RenderBufferFromHandle)(void* handle);
    void* (UNITY_INTERFACE_API * TextureFromRenderBuffer)(UnityRenderBuffer buffer);
    void* (UNITY_INTERFACE_API * AAResolvedTextureFromRenderBuffer)(UnityRenderBuffer buffer);
    void* (UNITY_INTERFACE_API * StencilTextureFromRenderBuffer)(UnityRenderBuffer buffer);
} IUnityGraphicsMetalV1;

typedef IUnityGraphicsMetalV1 IUnityGraphicsMetal;

typedef struct IUnityGraphicsMetalV2 {
#ifdef __cplusplus
    static const unsigned long long GUIDHigh = 0xF58857784FEF46ECULL;
    static const unsigned long long GUIDLow  = 0x9DB7A8803B87DA3DULL;
#endif
    void* (UNITY_INTERFACE_API * CommitCurrentCommandBuffer)(void);
    void* (UNITY_INTERFACE_API * CommandQueue)(void);
    void* (UNITY_INTERFACE_API * MetalBundle)(void);
    void* (UNITY_INTERFACE_API * MetalDevice)(void);
    void* (UNITY_INTERFACE_API * CurrentCommandBuffer)(void);
    void* (UNITY_INTERFACE_API * CurrentCommandEncoder)(void);
    void (UNITY_INTERFACE_API * EndCurrentCommandEncoder)(void);
    void* (UNITY_INTERFACE_API * CurrentRenderPassDescriptor)(void);
    UnityRenderBuffer (UNITY_INTERFACE_API * RenderBufferFromHandle)(void* handle);
    void* (UNITY_INTERFACE_API * TextureFromRenderBuffer)(UnityRenderBuffer buffer);
    void* (UNITY_INTERFACE_API * AAResolvedTextureFromRenderBuffer)(UnityRenderBuffer buffer);
    void* (UNITY_INTERFACE_API * StencilTextureFromRenderBuffer)(UnityRenderBuffer buffer);
} IUnityGraphicsMetalV2;
