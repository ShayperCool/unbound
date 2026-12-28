package com.unity3d.player;

import android.content.Context;
import android.graphics.Insets;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.ViewTreeObserver;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.webkit.WebView;
import android.widget.FrameLayout;
import java.util.ArrayList;

/**
 * Composites Java overlay {@link View}s (ad banners such as AppLovin MAX {@code MaxAdView},
 * Google Mobile Ads {@code AdView}, mediation containers, WebViews, native widgets) on top of
 * {@link android.app.NativeActivity}'s native surface via a {@code TYPE_APPLICATION_PANEL}
 * sub-window attached to the Activity's window token.
 *
 * <p>{@code NativeActivity.onCreate} invokes {@code getWindow().takeSurface(this)} and
 * {@code getWindow().takeInputQueue(this)}, which causes Android's {@code PhoneWindow} /
 * {@code ViewRootImpl} to bypass normal {@code DecorView} drawing and route window touches
 * straight to {@code AInputQueue}. Hosting overlay views inside a tightly-bounded
 * {@code TYPE_APPLICATION_PANEL} sub-window keeps {@code NativeActivity}'s {@code ANativeWindow}
 * and input queue untouched while compositing hardware-accelerated Java Views cleanly above the
 * game surface.
 *
 * <p>To support commercial SDKs that wrap a small banner (e.g. {@code 320x50}) inside a
 * full-screen {@code MATCH_PARENT x MATCH_PARENT} transparent {@code RelativeLayout} /
 * {@code FrameLayout} without blocking gameplay touches, the internal content container is always
 * measured and laid out at the full Activity viewport size while the sub-window itself is sized
 * and positioned tightly around the union of visible/interactive content views. Any touch landing
 * outside that tight window goes natively to {@code NativeActivity}; any unhandled touch landing
 * in transparent space inside the union rect (e.g. between two disjoint banners) is forwarded
 * back to Unity's touch queue.
 */
final class OverlayWindowHost {
    static final int MAX_ATTACH_RETRIES = 8;
    static final long ATTACH_RETRY_BASE_DELAY_MS = 16L;
    static final long ATTACH_RETRY_MAX_DELAY_MS = 256L;

    interface TouchSink {
        void emitTouch(
                int pointerId, int phase, float x, float y, int viewWidth, int viewHeight);
    }

    static final class AttachRetryState {
        private int mRetryCount = 0;

        long nextDelayMs() {
            long delay = computeAttachRetryDelayMs(mRetryCount);
            if (delay >= 0L) {
                mRetryCount++;
            }
            return delay;
        }

        int getRetryCount() {
            return mRetryCount;
        }

        void reset() {
            mRetryCount = 0;
        }
    }

    static final class PassthroughTouchTracker {
        static final int MAX_POINTERS = 16;
        static final int PHASE_BEGAN = 0;
        static final int PHASE_MOVED = 1;
        static final int PHASE_ENDED = 3;
        static final int PHASE_CANCELED = 4;

        private final int[] mPointerIds = new int[MAX_POINTERS];
        private final float[] mLastX = new float[MAX_POINTERS];
        private final float[] mLastY = new float[MAX_POINTERS];
        private int mCount = 0;
        private int mLastViewWidth = 1;
        private int mLastViewHeight = 1;

        int getActiveCount() {
            return mCount;
        }

        void onPointerDown(int pointerId, float x, float y, int viewWidth, int viewHeight) {
            mLastViewWidth = viewWidth;
            mLastViewHeight = viewHeight;
            int idx = indexOf(pointerId);
            if (idx >= 0) {
                mLastX[idx] = x;
                mLastY[idx] = y;
                return;
            }
            if (mCount < MAX_POINTERS) {
                mPointerIds[mCount] = pointerId;
                mLastX[mCount] = x;
                mLastY[mCount] = y;
                mCount++;
            }
        }

        void onPointerMove(int pointerId, float x, float y, int viewWidth, int viewHeight) {
            mLastViewWidth = viewWidth;
            mLastViewHeight = viewHeight;
            int idx = indexOf(pointerId);
            if (idx >= 0) {
                mLastX[idx] = x;
                mLastY[idx] = y;
            } else if (mCount < MAX_POINTERS) {
                mPointerIds[mCount] = pointerId;
                mLastX[mCount] = x;
                mLastY[mCount] = y;
                mCount++;
            }
        }

        void onPointerUp(int pointerId) {
            int idx = indexOf(pointerId);
            if (idx >= 0) {
                int last = mCount - 1;
                for (int i = idx; i < last; i++) {
                    mPointerIds[i] = mPointerIds[i + 1];
                    mLastX[i] = mLastX[i + 1];
                    mLastY[i] = mLastY[i + 1];
                }
                mCount = last;
            }
        }

        void clear() {
            mCount = 0;
        }

        void cancelAll(TouchSink sink, int viewWidth, int viewHeight) {
            int vw = viewWidth > 0 ? viewWidth : mLastViewWidth;
            int vh = viewHeight > 0 ? viewHeight : mLastViewHeight;
            int count = mCount;
            // Clear before emitting so re-entrant pause/detach callbacks cannot double-cancel.
            mCount = 0;
            for (int i = 0; i < count; i++) {
                sink.emitTouch(
                        mPointerIds[i],
                        PHASE_CANCELED,
                        mLastX[i],
                        mLastY[i],
                        vw,
                        vh);
            }
        }

        private int indexOf(int pointerId) {
            for (int i = 0; i < mCount; i++) {
                if (mPointerIds[i] == pointerId) {
                    return i;
                }
            }
            return -1;
        }
    }

    private final UnityPlayerActivity mActivity;
    private final UnityPlayer mUnityPlayer;
    private final Handler mMainHandler;
    private final OverlayRootLayout mOverlayRoot;
    private final OverlayContentContainer mContentContainer;
    private final WindowManager.LayoutParams mWindowParams;
    private final ArrayList<View> mInitialContentChildren = new ArrayList<View>();
    private final AttachRetryState mAttachRetry = new AttachRetryState();

    private final Rect mTmpBounds = new Rect();
    private final Rect mAppliedBounds = new Rect();
    private final boolean[] mTmpNeedsFocus = new boolean[1];
    private final int[] mTmpLocation = new int[2];

    private View mDecorView;
    private ViewGroup mActivityContentView;
    private int mDecorWidth;
    private int mDecorHeight;
    private int mViewportWidth = 1;
    private int mViewportHeight = 1;
    private int mContentOriginX = 0;
    private int mContentOriginY = 0;
    private int mWindowOffsetX = 0;
    private int mWindowOffsetY = 0;

    private int mAppliedX = Integer.MIN_VALUE;
    private int mAppliedY = Integer.MIN_VALUE;
    private int mAppliedWidth = -1;
    private int mAppliedHeight = -1;
    private int mAppliedFlags = 0;
    private int mAppliedCutoutMode = -1;

    private boolean mActivityAttached = false;
    private boolean mWindowAttached = false;
    private boolean mCurrentBoundsEmpty = true;
    private boolean mPaused = false;
    private boolean mDestroyed = false;
    private boolean mSyncScheduled = false;
    private boolean mAttachRetryPending = false;
    private boolean mDecorAttachFallbackPosted = false;
    private boolean mNativeOverlayTouchAvailable = true;

    private final Runnable mSyncWindowRunnable =
            new Runnable() {
                @Override
                public void run() {
                    mSyncScheduled = false;
                    mAttachRetryPending = false;
                    mDecorAttachFallbackPosted = false;
                    syncWindowLayout();
                }
            };

    private final Runnable mUnityPlayerHierarchyObserver =
            new Runnable() {
                @Override
                public void run() {
                    onHierarchyMutated();
                }
            };

    private final View.OnLayoutChangeListener mActivityLayoutChangeListener =
            new View.OnLayoutChangeListener() {
                @Override
                public void onLayoutChange(
                        View v,
                        int left,
                        int top,
                        int right,
                        int bottom,
                        int oldLeft,
                        int oldTop,
                        int oldRight,
                        int oldBottom) {
                    if (refreshViewportMetrics()) {
                        mOverlayRoot.requestLayout();
                        scheduleSync();
                    }
                }
            };

    private final ViewGroup.OnHierarchyChangeListener mActivityContentHierarchyListener =
            new ViewGroup.OnHierarchyChangeListener() {
                @Override
                public void onChildViewAdded(View parent, final View child) {
                    if (mDestroyed
                            || child == null
                            || !(parent instanceof ViewGroup)
                            || isInitialContentChild(child)
                            || child == mOverlayRoot
                            || child == mContentContainer
                            || child == mUnityPlayer) {
                        return;
                    }
                    final ViewGroup contentView = (ViewGroup) parent;
                    // Defer reparenting to the next Looper turn so ViewGroup.addViewInner finishes
                    // cleanly without mutating mChildren mid-traversal.
                    mMainHandler.post(
                            new Runnable() {
                                @Override
                                public void run() {
                                    migrateFromActivityContent(contentView, child);
                                }
                            });
                }

                @Override
                public void onChildViewRemoved(View parent, View child) {}
            };

    private final ViewTreeObserver.OnGlobalLayoutListener mGlobalLayoutListener =
            new ViewTreeObserver.OnGlobalLayoutListener() {
                @Override
                public void onGlobalLayout() {
                    if (!mDestroyed && !mPaused) {
                        scheduleSync();
                    }
                }
            };

    private final ViewTreeObserver.OnPreDrawListener mPreDrawListener =
            new ViewTreeObserver.OnPreDrawListener() {
                @Override
                public boolean onPreDraw() {
                    if (mWindowAttached && !mDestroyed && !mPaused) {
                        computeTargetBounds(mTmpBounds, mTmpNeedsFocus);
                        boolean empty = mTmpBounds.isEmpty();
                        boolean needsFocus = !empty && mTmpNeedsFocus[0];
                        int desiredFlags = computeWindowFlags(empty, needsFocus);
                        if (!mTmpBounds.equals(mAppliedBounds) || desiredFlags != mAppliedFlags) {
                            scheduleSync();
                        }
                    }
                    return true;
                }
            };

    OverlayWindowHost(UnityPlayerActivity activity, UnityPlayer unityPlayer) {
        mActivity = activity;
        mUnityPlayer = unityPlayer;
        mMainHandler = new Handler(Looper.getMainLooper());
        mOverlayRoot = new OverlayRootLayout(activity);
        mContentContainer = new OverlayContentContainer(activity);
        mOverlayRoot.addView(
                mContentContainer,
                new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT));

        mWindowParams = new WindowManager.LayoutParams();
        mWindowParams.type = WindowManager.LayoutParams.TYPE_APPLICATION_PANEL;
        mWindowParams.format = PixelFormat.TRANSLUCENT;
        mWindowParams.gravity = Gravity.TOP | Gravity.LEFT;
        mWindowParams.width = 1;
        mWindowParams.height = 1;
        mWindowParams.flags = computeWindowFlags(true, false);
        mWindowParams.setTitle("UnboundOverlay");
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            mWindowParams.setFitInsetsTypes(0);
            mWindowParams.setFitInsetsIgnoringVisibility(true);
        }

        if (mUnityPlayer != null) {
            mContentContainer.addView(
                    mUnityPlayer,
                    new FrameLayout.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.MATCH_PARENT));
            mUnityPlayer.setOverlayChangeObserver(mUnityPlayerHierarchyObserver);
        }

        installActivityHooks();
        refreshViewportMetrics();
    }

    private void installActivityHooks() {
        Window window = mActivity.getWindow();
        if (window == null) {
            return;
        }
        mDecorView = window.getDecorView();
        if (mDecorView != null) {
            mDecorView.addOnLayoutChangeListener(mActivityLayoutChangeListener);
            View content = mDecorView.findViewById(android.R.id.content);
            if (content instanceof ViewGroup) {
                mActivityContentView = (ViewGroup) content;
                int existingCount = mActivityContentView.getChildCount();
                for (int i = 0; i < existingCount; i++) {
                    mInitialContentChildren.add(mActivityContentView.getChildAt(i));
                }
                mActivityContentView.addOnLayoutChangeListener(mActivityLayoutChangeListener);
                mActivityContentView.setOnHierarchyChangeListener(
                        mActivityContentHierarchyListener);
            }
        }
    }

    private boolean isInitialContentChild(View child) {
        int count = mInitialContentChildren.size();
        for (int i = 0; i < count; i++) {
            if (mInitialContentChildren.get(i) == child) {
                return true;
            }
        }
        return false;
    }

    private void migrateFromActivityContent(ViewGroup contentView, View child) {
        if (mDestroyed || child == null || child.getParent() != contentView) {
            return;
        }
        boolean hadFocus = child.hasFocus();
        View focusedDescendant = hadFocus ? child.findFocus() : null;
        ViewGroup.LayoutParams lp = child.getLayoutParams();
        contentView.removeView(child);
        addOverlayView(child, lp);
        if (hadFocus) {
            if (focusedDescendant == null || !focusedDescendant.requestFocus()) {
                child.requestFocus();
            }
        }
    }

    void addOverlayView(View view, ViewGroup.LayoutParams params) {
        if (mDestroyed
                || view == null
                || view == mUnityPlayer
                || view == mOverlayRoot
                || view == mContentContainer) {
            return;
        }
        mContentContainer.addView(view, toFrameLayoutParams(params));
        onHierarchyMutated();
    }

    <T extends View> T findViewById(int id) {
        return mContentContainer.findViewById(id);
    }

    void onActivityAttachedToWindow() {
        mActivityAttached = true;
        mAttachRetry.reset();
        cancelPendingAttachRetry();
        if (mDecorAttachFallbackPosted && mDecorView != null) {
            mDecorView.removeCallbacks(mSyncWindowRunnable);
            mDecorAttachFallbackPosted = false;
        }
        refreshViewportMetrics();
        scheduleSync();
    }

    void onActivityDetachedFromWindow() {
        mActivityAttached = false;
        detachWindow();
    }

    void onActivityResumed() {
        mPaused = false;
        mAttachRetry.reset();
        cancelPendingAttachRetry();
        refreshViewportMetrics();
        if (mWindowAttached) {
            mOverlayRoot.setVisibility(View.VISIBLE);
        }
        scheduleSync();
    }

    void onActivityPaused() {
        mPaused = true;
        cancelPendingAttachRetry();
        mOverlayRoot.resetPassthroughGesture();
        if (mWindowAttached) {
            mOverlayRoot.setVisibility(View.GONE);
            applyWindowLayout(
                    mContentOriginX,
                    mContentOriginY,
                    1,
                    1,
                    computeWindowFlags(true, false),
                    true);
        }
    }

    void onActivityConfigurationChanged() {
        refreshViewportMetrics();
        mOverlayRoot.requestLayout();
        scheduleSync();
    }

    void onActivityWindowFocusChanged(boolean hasFocus) {
        if (hasFocus && !mPaused) {
            refreshViewportMetrics();
            scheduleSync();
        }
    }

    void onActivityWindowAttributesChanged() {
        if (mWindowAttached && !mDestroyed) {
            scheduleSync();
        }
    }

    void onActivityInsetsChanged() {
        if (mDestroyed) {
            return;
        }
        if (refreshViewportMetrics()) {
            mOverlayRoot.requestLayout();
        }
        if (mWindowAttached && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            mOverlayRoot.requestApplyInsets();
        }
        scheduleSync();
    }

    void onActivityDestroyed() {
        mDestroyed = true;
        mActivityAttached = false;
        mSyncScheduled = false;
        mAttachRetryPending = false;
        mDecorAttachFallbackPosted = false;
        mAttachRetry.reset();
        mMainHandler.removeCallbacks(mSyncWindowRunnable);
        mMainHandler.removeCallbacksAndMessages(null);
        if (mUnityPlayer != null) {
            mUnityPlayer.setOverlayChangeObserver(null);
        }
        if (mActivityContentView != null) {
            mActivityContentView.setOnHierarchyChangeListener(null);
            mActivityContentView.removeOnLayoutChangeListener(mActivityLayoutChangeListener);
        }
        if (mDecorView != null) {
            mDecorView.removeCallbacks(mSyncWindowRunnable);
            mDecorView.removeOnLayoutChangeListener(mActivityLayoutChangeListener);
        } else {
            Window window = mActivity.getWindow();
            View decor = window != null ? window.getDecorView() : null;
            if (decor != null) {
                decor.removeCallbacks(mSyncWindowRunnable);
            }
        }
        detachWindow();
        mInitialContentChildren.clear();
    }

    private void onHierarchyMutated() {
        if (mDestroyed) {
            return;
        }
        if (!hasAnyOverlayViews()) {
            detachWindow();
            return;
        }
        mOverlayRoot.requestLayout();
        scheduleSync();
    }

    private void scheduleSync() {
        if (mDestroyed || mSyncScheduled) {
            return;
        }
        mSyncScheduled = true;
        mMainHandler.post(mSyncWindowRunnable);
    }

    private boolean hasAnyOverlayViews() {
        int count = mContentContainer.getChildCount();
        for (int i = 0; i < count; i++) {
            View child = mContentContainer.getChildAt(i);
            if (child == mUnityPlayer) {
                if (mUnityPlayer.getChildCount() > 0) {
                    return true;
                }
            } else if (child != null) {
                return true;
            }
        }
        return false;
    }

    private boolean refreshViewportMetrics() {
        int newDecorW = mDecorWidth;
        int newDecorH = mDecorHeight;
        int newViewportW = mViewportWidth;
        int newViewportH = mViewportHeight;
        int newOriginX = mContentOriginX;
        int newOriginY = mContentOriginY;

        if (mDecorView != null && mDecorView.getWidth() > 0 && mDecorView.getHeight() > 0) {
            newDecorW = mDecorView.getWidth();
            newDecorH = mDecorView.getHeight();
        }
        if (mActivityContentView != null
                && mActivityContentView.getWidth() > 0
                && mActivityContentView.getHeight() > 0) {
            newViewportW = mActivityContentView.getWidth();
            newViewportH = mActivityContentView.getHeight();
            mActivityContentView.getLocationInWindow(mTmpLocation);
            newOriginX = mTmpLocation[0];
            newOriginY = mTmpLocation[1];
        } else if (newDecorW > 0 && newDecorH > 0) {
            newViewportW = newDecorW;
            newViewportH = newDecorH;
            newOriginX = 0;
            newOriginY = 0;
        } else {
            DisplayMetrics dm = mActivity.getResources().getDisplayMetrics();
            if (dm != null && dm.widthPixels > 0 && dm.heightPixels > 0) {
                newViewportW = dm.widthPixels;
                newViewportH = dm.heightPixels;
                newDecorW = dm.widthPixels;
                newDecorH = dm.heightPixels;
            }
        }

        boolean changed =
                newDecorW != mDecorWidth
                        || newDecorH != mDecorHeight
                        || newViewportW != mViewportWidth
                        || newViewportH != mViewportHeight
                        || newOriginX != mContentOriginX
                        || newOriginY != mContentOriginY;
        mDecorWidth = newDecorW;
        mDecorHeight = newDecorH;
        mViewportWidth = Math.max(1, newViewportW);
        mViewportHeight = Math.max(1, newViewportH);
        mContentOriginX = newOriginX;
        mContentOriginY = newOriginY;
        return changed;
    }

    private void syncWindowLayout() {
        if (mDestroyed) {
            return;
        }
        if (!hasAnyOverlayViews()) {
            detachWindow();
            return;
        }
        if (mPaused) {
            if (mWindowAttached) {
                mOverlayRoot.setVisibility(View.GONE);
                applyWindowLayout(
                        mContentOriginX,
                        mContentOriginY,
                        1,
                        1,
                        computeWindowFlags(true, false),
                        true);
            }
            return;
        }
        if (!mWindowAttached) {
            attachWindowIfNeeded();
            return;
        }
        if (mOverlayRoot.getVisibility() != View.VISIBLE) {
            mOverlayRoot.setVisibility(View.VISIBLE);
        }

        boolean viewportChanged = refreshViewportMetrics();
        computeTargetBounds(mTmpBounds, mTmpNeedsFocus);
        boolean empty = mTmpBounds.isEmpty();
        boolean needsFocus = !empty && mTmpNeedsFocus[0];
        int flags = computeWindowFlags(empty, needsFocus);

        int newOffsetX = empty ? 0 : mTmpBounds.left;
        int newOffsetY = empty ? 0 : mTmpBounds.top;
        int targetX = mContentOriginX + newOffsetX;
        int targetY = mContentOriginY + newOffsetY;
        int targetW = empty ? 1 : mTmpBounds.width();
        int targetH = empty ? 1 : mTmpBounds.height();

        boolean offsetChanged = newOffsetX != mWindowOffsetX || newOffsetY != mWindowOffsetY;
        mWindowOffsetX = newOffsetX;
        mWindowOffsetY = newOffsetY;
        mCurrentBoundsEmpty = empty;
        mAppliedBounds.set(mTmpBounds);

        applyWindowLayout(targetX, targetY, targetW, targetH, flags, false);
        if (viewportChanged || offsetChanged) {
            mOverlayRoot.requestLayout();
        }
    }

    private void attachWindowIfNeeded() {
        if (mWindowAttached || mDestroyed || mPaused || !hasAnyOverlayViews()) {
            return;
        }
        if (mActivity.isFinishing() || mActivity.isDestroyed()) {
            return;
        }
        Window window = mActivity.getWindow();
        View decor = window != null ? window.getDecorView() : null;
        if (decor != null && mDecorView == null) {
            mDecorView = decor;
        }
        IBinder token = decor != null ? decor.getWindowToken() : null;
        boolean attached = mActivityAttached || (decor != null && decor.isAttachedToWindow());
        if (!attached) {
            if (decor != null && !mDecorAttachFallbackPosted) {
                mDecorAttachFallbackPosted = true;
                decor.post(mSyncWindowRunnable);
            }
            return;
        }
        if (token == null) {
            scheduleAttachRetry();
            return;
        }
        WindowManager wm = mActivity.getWindowManager();
        if (wm == null) {
            return;
        }
        refreshViewportMetrics();
        mWindowParams.token = token;
        syncCutoutModeFromActivity(window);
        mWindowOffsetX = 0;
        mWindowOffsetY = 0;
        mWindowParams.x = mContentOriginX;
        mWindowParams.y = mContentOriginY;
        mWindowParams.width = 1;
        mWindowParams.height = 1;
        mWindowParams.flags = computeWindowFlags(true, false);
        try {
            wm.addView(mOverlayRoot, mWindowParams);
            mAttachRetry.reset();
            mWindowAttached = true;
            mCurrentBoundsEmpty = true;
            mAppliedBounds.setEmpty();
            mAppliedX = mWindowParams.x;
            mAppliedY = mWindowParams.y;
            mAppliedWidth = mWindowParams.width;
            mAppliedHeight = mWindowParams.height;
            mAppliedFlags = mWindowParams.flags;
            mAppliedCutoutMode = currentCutoutMode(mWindowParams);
            mOverlayRoot.setVisibility(View.VISIBLE);
            mOverlayRoot.requestLayout();
            scheduleSync();
        } catch (WindowManager.BadTokenException ignored) {
            scheduleAttachRetry();
        } catch (Throwable ignored) {
        }
    }

    private void scheduleAttachRetry() {
        if (mDestroyed || mPaused || mAttachRetryPending) {
            return;
        }
        if (mActivity.isFinishing() || mActivity.isDestroyed()) {
            return;
        }
        long delayMs = mAttachRetry.nextDelayMs();
        if (delayMs < 0L) {
            return;
        }
        mAttachRetryPending = true;
        mSyncScheduled = true;
        mMainHandler.postDelayed(mSyncWindowRunnable, delayMs);
    }

    private void cancelPendingAttachRetry() {
        if (mAttachRetryPending) {
            mMainHandler.removeCallbacks(mSyncWindowRunnable);
            mAttachRetryPending = false;
            mSyncScheduled = false;
        }
    }

    /**
     * Returns the backoff delay in milliseconds for a transient window-attach failure
     * ({@code BadTokenException} or null window token while attached), or {@code -1L} once
     * {@link #MAX_ATTACH_RETRIES} retries have been exhausted.
     */
    static long computeAttachRetryDelayMs(int retryAttempt) {
        if (retryAttempt < 0 || retryAttempt >= MAX_ATTACH_RETRIES) {
            return -1L;
        }
        int shift = Math.min(retryAttempt, 4);
        long delay = ATTACH_RETRY_BASE_DELAY_MS << shift;
        return Math.min(delay, ATTACH_RETRY_MAX_DELAY_MS);
    }

    private void applyWindowLayout(
            int x, int y, int width, int height, int flags, boolean resetAppliedBounds) {
        if (!mWindowAttached || mDestroyed) {
            return;
        }
        Window window = mActivity.getWindow();
        syncCutoutModeFromActivity(window);
        int cutoutMode = currentCutoutMode(mWindowParams);
        if (resetAppliedBounds) {
            mAppliedBounds.setEmpty();
            mCurrentBoundsEmpty = true;
        }
        if (x == mAppliedX
                && y == mAppliedY
                && width == mAppliedWidth
                && height == mAppliedHeight
                && flags == mAppliedFlags
                && cutoutMode == mAppliedCutoutMode) {
            return;
        }
        WindowManager wm = mActivity.getWindowManager();
        if (wm == null) {
            return;
        }
        mWindowParams.x = x;
        mWindowParams.y = y;
        mWindowParams.width = width;
        mWindowParams.height = height;
        mWindowParams.flags = flags;
        try {
            wm.updateViewLayout(mOverlayRoot, mWindowParams);
            mAppliedX = x;
            mAppliedY = y;
            mAppliedWidth = width;
            mAppliedHeight = height;
            mAppliedFlags = flags;
            mAppliedCutoutMode = cutoutMode;
        } catch (IllegalArgumentException ignored) {
            // Window was detached concurrently by WindowManager.
            mWindowAttached = false;
        } catch (Throwable ignored) {
        }
    }

    private void detachWindow() {
        cancelPendingAttachRetry();
        mAttachRetry.reset();
        mOverlayRoot.resetPassthroughGesture();
        if (!mWindowAttached) {
            return;
        }
        mWindowAttached = false;
        mCurrentBoundsEmpty = true;
        mAppliedBounds.setEmpty();
        mAppliedX = Integer.MIN_VALUE;
        mAppliedY = Integer.MIN_VALUE;
        mAppliedWidth = -1;
        mAppliedHeight = -1;
        mAppliedFlags = 0;
        mAppliedCutoutMode = -1;
        mWindowOffsetX = 0;
        mWindowOffsetY = 0;
        WindowManager wm = mActivity.getWindowManager();
        if (wm != null) {
            try {
                wm.removeViewImmediate(mOverlayRoot);
            } catch (Throwable ignored) {
            }
        }
    }

    private int computeWindowFlags(boolean emptyBounds, boolean needsFocus) {
        return computeWindowFlags(emptyBounds, needsFocus, mPaused);
    }

    /**
     * Computes {@link WindowManager.LayoutParams#flags} for the {@code TYPE_APPLICATION_PANEL}
     * overlay sub-window.
     *
     * <p>Intentionally omits {@link WindowManager.LayoutParams#FLAG_LAYOUT_NO_LIMITS} and
     * {@link WindowManager.LayoutParams#FLAG_LAYOUT_IN_SCREEN}: in AOSP
     * {@code WindowLayout.computeFrames()}, {@code FLAG_LAYOUT_NO_LIMITS} replaces
     * {@code displayFrame} with {@code [-100000, -100000, 100000, 100000]}, causing
     * {@link View#getWindowVisibleDisplayFrame(Rect)} to report a 200,000px-wide display so
     * adaptive ad banners clamp to the 90dp tablet height ceiling instead of phone height.
     * Edge-to-edge and display-cutout alignment are preserved without {@code FLAG_LAYOUT_NO_LIMITS}
     * via {@code TYPE_APPLICATION_PANEL} parent-frame attachment, {@code setFitInsetsTypes(0)} on
     * API 30+, and mirroring the Activity's {@code layoutInDisplayCutoutMode} on API 28+.
     */
    static int computeWindowFlags(boolean emptyBounds, boolean needsFocus, boolean paused) {
        int flags =
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                        | WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED;
        if (!needsFocus || emptyBounds || paused) {
            flags |= WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        }
        if (emptyBounds || paused) {
            flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
        }
        return flags;
    }

    private void syncCutoutModeFromActivity(Window activityWindow) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && activityWindow != null) {
            WindowManager.LayoutParams attrs = activityWindow.getAttributes();
            if (attrs != null) {
                mWindowParams.layoutInDisplayCutoutMode = attrs.layoutInDisplayCutoutMode;
            }
        }
    }

    private static int currentCutoutMode(WindowManager.LayoutParams lp) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return lp.layoutInDisplayCutoutMode;
        }
        return 0;
    }

    private static FrameLayout.LayoutParams toFrameLayoutParams(ViewGroup.LayoutParams params) {
        if (params instanceof FrameLayout.LayoutParams) {
            return (FrameLayout.LayoutParams) params;
        }
        if (params instanceof ViewGroup.MarginLayoutParams) {
            return new FrameLayout.LayoutParams((ViewGroup.MarginLayoutParams) params);
        }
        if (params != null) {
            return new FrameLayout.LayoutParams(params.width, params.height);
        }
        return new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
    }

    private void computeTargetBounds(Rect outBounds, boolean[] outNeedsFocus) {
        outBounds.setEmpty();
        outNeedsFocus[0] = false;
        if (mViewportWidth <= 0 || mViewportHeight <= 0) {
            return;
        }
        int count = mContentContainer.getChildCount();
        for (int i = 0; i < count; i++) {
            collectVisibleContentBounds(
                    mContentContainer.getChildAt(i),
                    0,
                    0,
                    0,
                    0,
                    mViewportWidth,
                    mViewportHeight,
                    outBounds,
                    outNeedsFocus);
        }
        clampRectToViewport(outBounds, mViewportWidth, mViewportHeight);
    }

    private void collectVisibleContentBounds(
            View view,
            int offsetX,
            int offsetY,
            int clipLeft,
            int clipTop,
            int clipRight,
            int clipBottom,
            Rect outUnion,
            boolean[] outNeedsFocus) {
        if (view == null || view.getVisibility() != View.VISIBLE) {
            return;
        }
        int width = view.getWidth();
        int height = view.getHeight();
        if (width <= 0 || height <= 0) {
            return;
        }
        int left = offsetX + view.getLeft() + Math.round(view.getTranslationX());
        int top = offsetY + view.getTop() + Math.round(view.getTranslationY());
        int right = left + width;
        int bottom = top + height;

        int visLeft = Math.max(left, clipLeft);
        int visTop = Math.max(top, clipTop);
        int visRight = Math.min(right, clipRight);
        int visBottom = Math.min(bottom, clipBottom);
        boolean hasVisibleArea = visLeft < visRight && visTop < visBottom;

        if (hasVisibleArea
                && view != mContentContainer
                && view != mUnityPlayer
                && view.onCheckIsTextEditor()) {
            outNeedsFocus[0] = true;
        }

        if (hasVisibleArea && isOwnContentVisibleOrInteractive(view)) {
            outUnion.union(visLeft, visTop, visRight, visBottom);
        }

        if (view instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) view;
            int nextClipLeft = clipLeft;
            int nextClipTop = clipTop;
            int nextClipRight = clipRight;
            int nextClipBottom = clipBottom;
            if (vg.getClipChildren()) {
                nextClipLeft = visLeft;
                nextClipTop = visTop;
                nextClipRight = visRight;
                nextClipBottom = visBottom;
                if (nextClipLeft >= nextClipRight || nextClipTop >= nextClipBottom) {
                    return;
                }
            }
            int childOffsetX = left - vg.getScrollX();
            int childOffsetY = top - vg.getScrollY();
            int count = vg.getChildCount();
            for (int i = 0; i < count; i++) {
                collectVisibleContentBounds(
                        vg.getChildAt(i),
                        childOffsetX,
                        childOffsetY,
                        nextClipLeft,
                        nextClipTop,
                        nextClipRight,
                        nextClipBottom,
                        outUnion,
                        outNeedsFocus);
            }
        }
    }

    private boolean isOwnContentVisibleOrInteractive(View view) {
        if (view == mContentContainer) {
            return false;
        }
        boolean hasVisibleBg = hasVisibleDrawable(view.getBackground());
        boolean hasVisibleFg =
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                        && hasVisibleDrawable(view.getForeground());
        boolean interactive = view.isClickable() || view.isLongClickable();
        if (view == mUnityPlayer) {
            return hasVisibleBg || hasVisibleFg || interactive;
        }
        return shouldContributeBounds(
                view instanceof ViewGroup,
                view instanceof WebView,
                view.getClass() == View.class,
                view.willNotDraw(),
                hasVisibleBg,
                hasVisibleFg,
                interactive);
    }

    /**
     * Pure classification predicate deciding whether a view's own rect should expand the overlay
     * sub-window's tight bounds.
     *
     * <p>Transparent, non-clickable {@code ViewGroup} layout wrappers (such as a {@code MATCH_PARENT}
     * {@code RelativeLayout}/{@code FrameLayout} wrapping a {@code 320x50} bottom ad banner) return
     * {@code false} so only their visible/interactive descendants determine the overlay window rect.
     */
    static boolean shouldContributeBounds(
            boolean isViewGroup,
            boolean isWebView,
            boolean isExactPlainView,
            boolean willNotDraw,
            boolean hasVisibleBg,
            boolean hasVisibleFg,
            boolean interactive) {
        if (isWebView) {
            return true;
        }
        if (isViewGroup) {
            return hasVisibleBg || hasVisibleFg || interactive || !willNotDraw;
        }
        if (isExactPlainView) {
            return hasVisibleBg || hasVisibleFg || interactive;
        }
        return true;
    }

    static boolean hasVisibleDrawable(Drawable drawable) {
        if (drawable == null) {
            return false;
        }
        if (drawable instanceof ColorDrawable) {
            int color = ((ColorDrawable) drawable).getColor();
            return (color >>> 24) != 0 && drawable.getAlpha() != 0;
        }
        return drawable.getAlpha() != 0;
    }

    static void clampRectToViewport(Rect rect, int viewportWidth, int viewportHeight) {
        if (rect.isEmpty() || viewportWidth <= 0 || viewportHeight <= 0) {
            rect.setEmpty();
            return;
        }
        if (!rect.intersect(0, 0, viewportWidth, viewportHeight)) {
            rect.setEmpty();
        }
    }

    private final class OverlayContentContainer extends FrameLayout {
        OverlayContentContainer(Context context) {
            super(context);
            setFocusable(false);
            setFocusableInTouchMode(false);
        }

        @Override
        public void onViewAdded(View child) {
            super.onViewAdded(child);
            onHierarchyMutated();
        }

        @Override
        public void onViewRemoved(View child) {
            super.onViewRemoved(child);
            onHierarchyMutated();
        }
    }

    static boolean shouldStripSystemBarInsets(boolean launchFullscreen) {
        return !launchFullscreen;
    }

    @SuppressWarnings("deprecation")
    private static WindowInsets stripSystemBarInsets(WindowInsets insets) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            return new WindowInsets.Builder(insets)
                    .setInsets(WindowInsets.Type.systemBars(), Insets.NONE)
                    .setInsetsIgnoringVisibility(WindowInsets.Type.systemBars(), Insets.NONE)
                    .build();
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.KITKAT_WATCH) {
            return insets.consumeSystemWindowInsets();
        }
        return insets;
    }

    private final class OverlayRootLayout extends FrameLayout {
        private final PassthroughTouchTracker mTouchTracker = new PassthroughTouchTracker();
        private final TouchSink mTouchSink =
                new TouchSink() {
                    @Override
                    public void emitTouch(
                            int pointerId,
                            int phase,
                            float x,
                            float y,
                            int viewWidth,
                            int viewHeight) {
                        if (!mNativeOverlayTouchAvailable) {
                            return;
                        }
                        try {
                            mActivity.forwardOverlayPassthroughTouch(
                                    pointerId, phase, x, y, viewWidth, viewHeight);
                        } catch (UnsatisfiedLinkError ignored) {
                            mNativeOverlayTouchAvailable = false;
                        }
                    }
                };
        private boolean mForwardingGesture = false;

        OverlayRootLayout(Context context) {
            super(context);
            setClipChildren(false);
            setClipToPadding(false);
            setFocusable(false);
            setFocusableInTouchMode(false);
        }

        void resetPassthroughGesture() {
            mForwardingGesture = false;
            if (mTouchTracker.getActiveCount() > 0) {
                int viewW = mDecorWidth > 0 ? mDecorWidth : mViewportWidth;
                int viewH = mDecorHeight > 0 ? mDecorHeight : mViewportHeight;
                mTouchTracker.cancelAll(mTouchSink, viewW, viewH);
            }
        }

        @Override
        protected void onAttachedToWindow() {
            super.onAttachedToWindow();
            ViewTreeObserver vto = getViewTreeObserver();
            if (vto != null && vto.isAlive()) {
                vto.addOnGlobalLayoutListener(mGlobalLayoutListener);
                vto.addOnPreDrawListener(mPreDrawListener);
            }
        }

        @Override
        protected void onDetachedFromWindow() {
            ViewTreeObserver vto = getViewTreeObserver();
            if (vto != null && vto.isAlive()) {
                vto.removeOnGlobalLayoutListener(mGlobalLayoutListener);
                vto.removeOnPreDrawListener(mPreDrawListener);
            }
            resetPassthroughGesture();
            super.onDetachedFromWindow();
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int rootW = MeasureSpec.getSize(widthMeasureSpec);
            int rootH = MeasureSpec.getSize(heightMeasureSpec);
            setMeasuredDimension(Math.max(1, rootW), Math.max(1, rootH));
            int vw = Math.max(1, mViewportWidth);
            int vh = Math.max(1, mViewportHeight);
            int contentWSpec = MeasureSpec.makeMeasureSpec(vw, MeasureSpec.EXACTLY);
            int contentHSpec = MeasureSpec.makeMeasureSpec(vh, MeasureSpec.EXACTLY);
            mContentContainer.measure(contentWSpec, contentHSpec);
        }

        @Override
        protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
            int vw = Math.max(1, mViewportWidth);
            int vh = Math.max(1, mViewportHeight);
            int offsetX = mWindowOffsetX;
            int offsetY = mWindowOffsetY;
            mContentContainer.layout(-offsetX, -offsetY, vw - offsetX, vh - offsetY);
            scheduleSync();
        }

        @Override
        public WindowInsets dispatchApplyWindowInsets(WindowInsets insets) {
            WindowInsets effective = insets;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && mDecorView != null) {
                WindowInsets activityInsets = mDecorView.getRootWindowInsets();
                if (activityInsets != null) {
                    effective = activityInsets;
                }
            }
            if (effective != null
                    && shouldStripSystemBarInsets(mActivity.isLaunchFullscreen())) {
                effective = stripSystemBarInsets(effective);
            }
            return super.dispatchApplyWindowInsets(effective);
        }

        @Override
        public void onDescendantInvalidated(View child, View target) {
            super.onDescendantInvalidated(child, target);
            // When the sub-window is collapsed to 1x1 untouchable (e.g. a banner was INVISIBLE),
            // a descendant transitioning INVISIBLE -> VISIBLE invalidates without requesting
            // layout; re-check bounds so the sub-window expands immediately.
            if (mCurrentBoundsEmpty && mWindowAttached && !mPaused) {
                scheduleSync();
            }
        }

        @SuppressWarnings("deprecation")
        @Override
        public ViewParent invalidateChildInParent(int[] location, Rect dirty) {
            if (mCurrentBoundsEmpty && mWindowAttached && !mPaused) {
                scheduleSync();
            }
            return super.invalidateChildInParent(location, dirty);
        }

        @Override
        public boolean dispatchKeyEvent(KeyEvent event) {
            if (super.dispatchKeyEvent(event)) {
                return true;
            }
            if (event != null && event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
                return mActivity.dispatchKeyEvent(event);
            }
            return false;
        }

        @Override
        public boolean dispatchTouchEvent(MotionEvent ev) {
            if (ev == null) {
                return false;
            }
            int action = ev.getActionMasked();
            if (action == MotionEvent.ACTION_OUTSIDE) {
                return false;
            }
            if (mForwardingGesture) {
                forwardPassthroughTouch(ev);
                if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                    mForwardingGesture = false;
                }
                return true;
            }
            if (super.dispatchTouchEvent(ev)) {
                return true;
            }
            if (action == MotionEvent.ACTION_DOWN) {
                if (forwardPassthroughTouch(ev)) {
                    mForwardingGesture = true;
                    return true;
                }
            }
            return false;
        }

        private boolean forwardPassthroughTouch(MotionEvent ev) {
            if (!mNativeOverlayTouchAvailable) {
                return false;
            }
            int action = ev.getActionMasked();
            int viewW = mDecorWidth > 0 ? mDecorWidth : mViewportWidth;
            int viewH = mDecorHeight > 0 ? mDecorHeight : mViewportHeight;
            float originX = mAppliedX != Integer.MIN_VALUE ? mAppliedX : mWindowParams.x;
            float originY = mAppliedY != Integer.MIN_VALUE ? mAppliedY : mWindowParams.y;
            try {
                switch (action) {
                    case MotionEvent.ACTION_DOWN:
                    case MotionEvent.ACTION_POINTER_DOWN:
                        {
                            if (action == MotionEvent.ACTION_DOWN
                                    && mTouchTracker.getActiveCount() > 0) {
                                mTouchTracker.cancelAll(mTouchSink, viewW, viewH);
                            }
                            int idx = ev.getActionIndex();
                            int pointerId = ev.getPointerId(idx);
                            float x = ev.getX(idx) + originX;
                            float y = ev.getY(idx) + originY;
                            mActivity.forwardOverlayPassthroughTouch(
                                    pointerId,
                                    PassthroughTouchTracker.PHASE_BEGAN,
                                    x,
                                    y,
                                    viewW,
                                    viewH);
                            mTouchTracker.onPointerDown(pointerId, x, y, viewW, viewH);
                            return true;
                        }
                    case MotionEvent.ACTION_MOVE:
                        {
                            int count = ev.getPointerCount();
                            for (int i = 0; i < count; i++) {
                                int pointerId = ev.getPointerId(i);
                                float x = ev.getX(i) + originX;
                                float y = ev.getY(i) + originY;
                                mActivity.forwardOverlayPassthroughTouch(
                                        pointerId,
                                        PassthroughTouchTracker.PHASE_MOVED,
                                        x,
                                        y,
                                        viewW,
                                        viewH);
                                mTouchTracker.onPointerMove(pointerId, x, y, viewW, viewH);
                            }
                            return true;
                        }
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_POINTER_UP:
                        {
                            int idx = ev.getActionIndex();
                            int pointerId = ev.getPointerId(idx);
                            float x = ev.getX(idx) + originX;
                            float y = ev.getY(idx) + originY;
                            mTouchTracker.onPointerUp(pointerId);
                            mActivity.forwardOverlayPassthroughTouch(
                                    pointerId,
                                    PassthroughTouchTracker.PHASE_ENDED,
                                    x,
                                    y,
                                    viewW,
                                    viewH);
                            if (action == MotionEvent.ACTION_UP
                                    && mTouchTracker.getActiveCount() > 0) {
                                mTouchTracker.cancelAll(mTouchSink, viewW, viewH);
                            }
                            return true;
                        }
                    case MotionEvent.ACTION_CANCEL:
                        {
                            int count = ev.getPointerCount();
                            for (int i = 0; i < count; i++) {
                                int pointerId = ev.getPointerId(i);
                                float x = ev.getX(i) + originX;
                                float y = ev.getY(i) + originY;
                                mTouchTracker.onPointerUp(pointerId);
                                mActivity.forwardOverlayPassthroughTouch(
                                        pointerId,
                                        PassthroughTouchTracker.PHASE_CANCELED,
                                        x,
                                        y,
                                        viewW,
                                        viewH);
                            }
                            if (mTouchTracker.getActiveCount() > 0) {
                                mTouchTracker.cancelAll(mTouchSink, viewW, viewH);
                            }
                            return true;
                        }
                    default:
                        return false;
                }
            } catch (UnsatisfiedLinkError ignored) {
                mNativeOverlayTouchAvailable = false;
                mTouchTracker.clear();
                return false;
            }
        }
    }
}
