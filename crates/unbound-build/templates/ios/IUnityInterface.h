#pragma once
#include <stdint.h>
#include <stddef.h>

#define UNITY_INTERFACE_API
#define UNITY_INTERFACE_EXPORT __attribute__((visibility("default")))

typedef struct UnityInterfaceGUID {
#ifdef __cplusplus
    UnityInterfaceGUID(unsigned long long high, unsigned long long low)
        : m_GUIDHigh(high), m_GUIDLow(low) {}
    UnityInterfaceGUID(const UnityInterfaceGUID& other)
        : m_GUIDHigh(other.m_GUIDHigh), m_GUIDLow(other.m_GUIDLow) {}
    UnityInterfaceGUID& operator=(const UnityInterfaceGUID& other) {
        m_GUIDHigh = other.m_GUIDHigh;
        m_GUIDLow = other.m_GUIDLow;
        return *this;
    }
#endif
    unsigned long long m_GUIDHigh;
    unsigned long long m_GUIDLow;
} UnityInterfaceGUID;

typedef struct IUnityInterface {
#ifdef __cplusplus
    // Empty base for C++ Unity plugin interfaces.
#else
    char _unused;
#endif
} IUnityInterface;

typedef struct IUnityInterfaces {
    IUnityInterface* (UNITY_INTERFACE_API * GetInterface)(UnityInterfaceGUID guid);
    void (UNITY_INTERFACE_API * RegisterInterface)(UnityInterfaceGUID guid, IUnityInterface* ptr);
    IUnityInterface* (UNITY_INTERFACE_API * GetInterfaceSplit)(unsigned long long guidHigh, unsigned long long guidLow);
    void (UNITY_INTERFACE_API * RegisterInterfaceSplit)(unsigned long long guidHigh, unsigned long long guidLow, IUnityInterface* ptr);
#ifdef __cplusplus
    template <typename INTERFACE>
    INTERFACE* Get() {
        return reinterpret_cast<INTERFACE*>(GetInterfaceSplit(INTERFACE::GUIDHigh, INTERFACE::GUIDLow));
    }
#endif
} IUnityInterfaces;

typedef void (UNITY_INTERFACE_API * UnityPluginLoadFunc)(IUnityInterfaces* unityInterfaces);
typedef void (UNITY_INTERFACE_API * UnityPluginUnloadFunc)(void);

#ifdef __cplusplus
extern "C" {
#endif
UNITY_INTERFACE_EXPORT void UnityRegisterRenderingPlugin(UnityPluginLoadFunc loadPlugin, UnityPluginUnloadFunc unloadPlugin);
UNITY_INTERFACE_EXPORT void UnityRegisterRenderingPluginV5(UnityPluginLoadFunc loadPlugin, UnityPluginUnloadFunc unloadPlugin);
#ifdef __cplusplus
}
#endif
