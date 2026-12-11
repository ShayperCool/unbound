package com.unbound.android;

import android.app.Activity;
import com.unity3d.player.UnityPlayer;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

/**
 * Dynamic java.lang.reflect.InvocationHandler backing C# UnityEngine.AndroidJavaProxy.
 *
 * Creates real Java proxy objects for third-party SDK callback interfaces (AppsFlyer
 * IAppsFlyerConversionData, AppLovin listeners, Google Play Billing, IPermissionRequestCallbacks)
 * and trampolines method invocations through JNI into C# AndroidJavaProxy.Invoke(methodName, args).
 */
public final class UnboundProxyHandler implements InvocationHandler {
    private static final Object[] EMPTY_ARGS = new Object[0];
    private final long delegateHandle;

    public UnboundProxyHandler(long delegateHandle) {
        this.delegateHandle = delegateHandle;
    }

    public static Object newProxyInstance(long delegateHandle, Class<?> iface) {
        if (iface == null) {
            throw new IllegalArgumentException("UnboundProxyHandler: interface class is null");
        }
        return newProxyInstance(delegateHandle, new Class<?>[] { iface });
    }

    public static Object newProxyInstance(long delegateHandle, Class<?>[] interfaces) {
        if (interfaces == null || interfaces.length == 0) {
            throw new IllegalArgumentException("UnboundProxyHandler: interfaces array is empty");
        }
        ClassLoader loader = interfaces[0].getClassLoader();
        if (loader == null) {
            Activity act = UnityPlayer.currentActivity;
            loader = act != null ? act.getClassLoader() : UnboundProxyHandler.class.getClassLoader();
        }
        return Proxy.newProxyInstance(loader, interfaces, new UnboundProxyHandler(delegateHandle));
    }

    @Override
    public Object invoke(Object proxy, Method method, Object[] args) throws Throwable {
        String name = method.getName();
        Object[] safeArgs = args != null ? args : EMPTY_ARGS;
        Object result = nativeInvoke(delegateHandle, name, safeArgs);
        if (result != null) {
            return result;
        }
        // Safe defaults for java.lang.Object methods when C# proxy does not override them.
        if ("toString".equals(name) && safeArgs.length == 0) {
            return "UnboundProxyHandler@" + Long.toHexString(delegateHandle);
        }
        if ("hashCode".equals(name) && safeArgs.length == 0) {
            return Long.hashCode(delegateHandle);
        }
        if ("equals".equals(name) && safeArgs.length == 1) {
            return proxy == safeArgs[0];
        }
        return defaultReturnValue(method.getReturnType());
    }

    private static Object defaultReturnValue(Class<?> returnType) {
        if (returnType == boolean.class) return Boolean.FALSE;
        if (returnType == byte.class) return Byte.valueOf((byte) 0);
        if (returnType == short.class) return Short.valueOf((short) 0);
        if (returnType == int.class) return Integer.valueOf(0);
        if (returnType == long.class) return Long.valueOf(0L);
        if (returnType == float.class) return Float.valueOf(0f);
        if (returnType == double.class) return Double.valueOf(0d);
        if (returnType == char.class) return Character.valueOf('\0');
        return null;
    }

    @Override
    protected void finalize() throws Throwable {
        try {
            nativeRelease(delegateHandle);
        } finally {
            super.finalize();
        }
    }

    private static native Object nativeInvoke(long delegateHandle, String methodName, Object[] args);
    private static native void nativeRelease(long delegateHandle);
}
