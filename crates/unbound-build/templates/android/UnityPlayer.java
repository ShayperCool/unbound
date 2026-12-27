package com.unity3d.player;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.view.InputEvent;
import android.view.View;
import android.widget.FrameLayout;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Full com.unity3d.player.UnityPlayer compatibility view and static bridge for third-party Unity
 * Android SDKs (Firebase, AppLovin MAX, AppsFlyer, AdMob, Play Billing, WebViews, etc.).
 *
 * Extends FrameLayout so ad SDKs and WebView plugins can attach banner/overlay Views cleanly via
 * addView / addViewToPlayer or Activity.addContentView.
 */
public class UnityPlayer extends FrameLayout {
    public static volatile Activity currentActivity = null;

    private static volatile boolean sNativeLoaded = false;
    private static final ConcurrentLinkedQueue<PendingMessage> sPendingMessages =
            new ConcurrentLinkedQueue<PendingMessage>();

    private static final class PendingMessage {
        final String gameObject;
        final String methodName;
        final String message;

        PendingMessage(String gameObject, String methodName, String message) {
            this.gameObject = gameObject;
            this.methodName = methodName;
            this.message = message;
        }
    }

    private final IUnityPlayerLifecycleEvents mLifecycleEvents;
    private Runnable mOverlayChangeObserver;

    public UnityPlayer(Context context) {
        this(context, null);
    }

    public UnityPlayer(Context context, IUnityPlayerLifecycleEvents lifecycleEvents) {
        super(context);
        this.mLifecycleEvents = lifecycleEvents;
        setFocusable(false);
        setFocusableInTouchMode(false);
    }

    /**
     * Thread-safe message bridge callable from any Java/SDK thread. Queues messages into
     * libunbound.so for main-thread dispatch via GameObject.Find(gameObject).SendMessage(...).
     */
    public static void UnitySendMessage(String gameObject, String methodName, String message) {
        String go = gameObject != null ? gameObject : "";
        String method = methodName != null ? methodName : "";
        String msg = message != null ? message : "";
        if (!sNativeLoaded) {
            sPendingMessages.add(new PendingMessage(go, method, msg));
            return;
        }
        try {
            nativeSendMessage(go, method, msg);
        } catch (UnsatisfiedLinkError e) {
            sPendingMessages.add(new PendingMessage(go, method, msg));
        }
    }

    /**
     * Loads a packaged native library through the app's ClassLoader so ART invokes JNI_OnLoad
     * with the app ClassLoader active (allowing FindClass to resolve app and SDK classes).
     */
    public static boolean loadNativeLibrary(String libName) {
        if (libName == null || libName.isEmpty()) {
            return false;
        }
        try {
            System.loadLibrary(libName);
            return true;
        } catch (Throwable t) {
            android.util.Log.e("Unbound", "System.loadLibrary(" + libName + ") failed: " + t);
            return false;
        }
    }

    static void markNativeLoaded() {
        sNativeLoaded = true;
        PendingMessage pending;
        while ((pending = sPendingMessages.poll()) != null) {
            try {
                nativeSendMessage(pending.gameObject, pending.methodName, pending.message);
            } catch (UnsatisfiedLinkError ignored) {
                sPendingMessages.add(pending);
                break;
            }
        }
    }

    public View getView() {
        return this;
    }

    public FrameLayout getFrameLayout() {
        return this;
    }

    void setOverlayChangeObserver(Runnable observer) {
        mOverlayChangeObserver = observer;
    }

    @Override
    public void onViewAdded(View child) {
        super.onViewAdded(child);
        Runnable observer = mOverlayChangeObserver;
        if (observer != null) {
            observer.run();
        }
    }

    @Override
    public void onViewRemoved(View child) {
        super.onViewRemoved(child);
        Runnable observer = mOverlayChangeObserver;
        if (observer != null) {
            observer.run();
        }
    }

    public boolean addViewToPlayer(View child, boolean bringToFront) {
        if (child == null) {
            return false;
        }
        if (child.getParent() == null) {
            addView(child);
        }
        if (bringToFront) {
            child.bringToFront();
        }
        return true;
    }

    public void removeViewFromPlayer(View child) {
        if (child != null) {
            removeView(child);
        }
    }

    public void resume() {}

    public void pause() {}

    public void newIntent(Intent intent) {}

    public void windowFocusChanged(boolean hasFocus) {}

    public void configurationChanged(Configuration newConfig) {}

    public void lowMemory() {}

    public boolean injectEvent(InputEvent event) {
        return false;
    }

    public void destroy() {
        if (mLifecycleEvents != null) {
            mLifecycleEvents.onUnityPlayerQuitted();
        }
    }

    public void quit() {
        if (mLifecycleEvents != null) {
            mLifecycleEvents.onUnityPlayerQuitted();
        }
    }

    private static native void nativeSendMessage(
            String gameObject,
            String methodName,
            String message
    );
}
