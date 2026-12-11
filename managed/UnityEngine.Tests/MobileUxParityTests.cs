using System;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class MobileUxParityTests
    {
        [Fact]
        public void MobileTouchTracker_LifecycleTransitionsAndFastSingleFrameTap()
        {
            var tracker = new MobileTouchTracker();
            Span<Touch> buf = stackalloc Touch[MobileTouchTracker.MaxTouches];

            // Frame 1: Began
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(100f, 200f), multiTouchEnabled: true);
            int n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(TouchPhase.Began, buf[0].phase);
            Assert.Equal(new Vector2(100f, 200f), buf[0].position);
            Assert.Equal(new Vector2(100f, 200f), buf[0].rawPosition);
            Assert.Equal(Vector2.zero, buf[0].deltaPosition);
            Assert.Equal(1, buf[0].tapCount);

            // Frame 2: No new event -> transitions cleanly to Stationary with zero delta
            tracker.BeginFrame(1f / 60f);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(TouchPhase.Stationary, buf[0].phase);
            Assert.Equal(Vector2.zero, buf[0].deltaPosition);
            Assert.Equal(new Vector2(100f, 200f), buf[0].rawPosition);

            // Frame 3: Two coalesced Moved events in one frame -> exact summed deltaPosition, rawPosition unchanged
            tracker.BeginFrame(0.02f);
            tracker.PushEvent(0, TouchPhase.Moved, new Vector2(110f, 205f), multiTouchEnabled: true);
            tracker.PushEvent(0, TouchPhase.Moved, new Vector2(125f, 220f), multiTouchEnabled: true);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(TouchPhase.Moved, buf[0].phase);
            Assert.Equal(new Vector2(125f, 220f), buf[0].position);
            Assert.Equal(new Vector2(100f, 200f), buf[0].rawPosition);
            Assert.Equal(new Vector2(25f, 20f), buf[0].deltaPosition);
            Assert.Equal(0.02f, buf[0].deltaTime, 4);

            // Frame 4: Ended
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Ended, new Vector2(130f, 225f), multiTouchEnabled: true);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(TouchPhase.Ended, buf[0].phase);
            Assert.Equal(new Vector2(5f, 5f), buf[0].deltaPosition);

            // Frame 5: Ended touch is removed
            tracker.BeginFrame(1f / 60f);
            Assert.Equal(0, tracker.CopyTo(buf, multiTouchEnabled: true));

            // Fast single-frame tap (Began + Ended in the same frame) -> Began on frame N, Ended on frame N+1
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(5, TouchPhase.Began, new Vector2(400f, 500f), multiTouchEnabled: true);
            tracker.PushEvent(5, TouchPhase.Ended, new Vector2(402f, 501f), multiTouchEnabled: true);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(5, buf[0].fingerId);
            Assert.Equal(TouchPhase.Began, buf[0].phase);

            tracker.BeginFrame(1f / 60f);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(1, n);
            Assert.Equal(5, buf[0].fingerId);
            Assert.Equal(TouchPhase.Ended, buf[0].phase);
            Assert.Equal(new Vector2(402f, 501f), buf[0].position);
            Assert.Equal(new Vector2(400f, 500f), buf[0].rawPosition);
            Assert.Equal(new Vector2(2f, 1f), buf[0].deltaPosition);

            tracker.BeginFrame(1f / 60f);
            Assert.Equal(0, tracker.CopyTo(buf, multiTouchEnabled: true));
        }

        [Fact]
        public void MobileTouchTracker_SimultaneousMultiTouchAndUnmovedFingerStaysStationary()
        {
            var tracker = new MobileTouchTracker();
            Span<Touch> buf = stackalloc Touch[MobileTouchTracker.MaxTouches];

            // Frame 1: Finger 0 and Finger 1 both down
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(100f, 100f), multiTouchEnabled: true);
            tracker.PushEvent(1, TouchPhase.Began, new Vector2(500f, 600f), multiTouchEnabled: true);
            int n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(2, n);
            Assert.Equal(0, buf[0].fingerId);
            Assert.Equal(1, buf[1].fingerId);

            // Frame 2: Android ACTION_MOVE delivers both fingers, but Finger 0 did not move -> Stationary!
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Moved, new Vector2(100f, 100f), multiTouchEnabled: true);
            tracker.PushEvent(1, TouchPhase.Moved, new Vector2(530f, 640f), multiTouchEnabled: true);
            n = tracker.CopyTo(buf, multiTouchEnabled: true);
            Assert.Equal(2, n);
            Assert.Equal(TouchPhase.Stationary, buf[0].phase);
            Assert.Equal(Vector2.zero, buf[0].deltaPosition);
            Assert.Equal(TouchPhase.Moved, buf[1].phase);
            Assert.Equal(new Vector2(30f, 40f), buf[1].deltaPosition);

            // Frame 3: Finger 0 ends while Finger 1 stays held -> Mouse0 must stay pressed under simulateMouseWithTouches
            bool prevSim = Input.simulateMouseWithTouches;
            bool prevMulti = Input.multiTouchEnabled;
            try
            {
                Input.simulateMouseWithTouches = true;
                Input.multiTouchEnabled = true;

                // Prime Mouse0 down from frame 2 touches
                Input.SetIosTouches(buf.Slice(0, n));
                Assert.True(Input.GetMouseButton(0));

                tracker.BeginFrame(1f / 60f);
                tracker.PushEvent(0, TouchPhase.Ended, new Vector2(100f, 100f), multiTouchEnabled: true);
                n = tracker.CopyTo(buf, multiTouchEnabled: true);
                Assert.Equal(2, n);
                Assert.Equal(TouchPhase.Ended, buf[0].phase);
                Assert.Equal(TouchPhase.Stationary, buf[1].phase);

                Input.SetIosTouches(buf.Slice(0, n));
                Assert.Equal(2, Input.touchCount);
                Assert.True(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonUp(0));

                // Frame 4: Finger 1 ends -> now Mouse0 lifts
                tracker.BeginFrame(1f / 60f);
                tracker.PushEvent(1, TouchPhase.Ended, new Vector2(530f, 640f), multiTouchEnabled: true);
                n = tracker.CopyTo(buf, multiTouchEnabled: true);
                Assert.Equal(1, n);
                Input.SetIosTouches(buf.Slice(0, n));
                Assert.False(Input.GetMouseButton(0));
                Assert.True(Input.GetMouseButtonUp(0));
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.simulateMouseWithTouches = prevSim;
                Input.multiTouchEnabled = prevMulti;
            }
        }

        [Fact]
        public void MobileTouchTracker_TapCountIncrementsAndResetsOnDelayOrDistanceControl()
        {
            var tracker = new MobileTouchTracker();
            Span<Touch> buf = stackalloc Touch[MobileTouchTracker.MaxTouches];

            // Tap 1
            tracker.BeginFrame(0.05f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(250f, 350f), multiTouchEnabled: true);
            tracker.CopyTo(buf, true);
            Assert.Equal(1, buf[0].tapCount);

            tracker.BeginFrame(0.05f);
            tracker.PushEvent(0, TouchPhase.Ended, new Vector2(250f, 350f), multiTouchEnabled: true);
            tracker.CopyTo(buf, true);
            Assert.Equal(1, buf[0].tapCount);

            // Quick Tap 2 nearby (dt=0.10s -> within multi-tap window) -> tapCount == 2
            tracker.BeginFrame(0.10f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(255f, 354f), multiTouchEnabled: true);
            tracker.CopyTo(buf, true);
            Assert.Equal(2, buf[0].tapCount);

            tracker.BeginFrame(0.05f);
            tracker.PushEvent(0, TouchPhase.Ended, new Vector2(255f, 354f), multiTouchEnabled: true);

            // Control 1: Tap after window expires (>0.35s) -> resets to 1
            tracker.BeginFrame(0.60f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(255f, 354f), multiTouchEnabled: true);
            tracker.CopyTo(buf, true);
            Assert.Equal(1, buf[0].tapCount);

            tracker.BeginFrame(0.05f);
            tracker.PushEvent(0, TouchPhase.Ended, new Vector2(255f, 354f), multiTouchEnabled: true);

            // Control 2: Quick tap far away -> resets to 1
            tracker.BeginFrame(0.05f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(900f, 900f), multiTouchEnabled: true);
            tracker.CopyTo(buf, true);
            Assert.Equal(1, buf[0].tapCount);
        }

        [Fact]
        public void MobileTouchTracker_MultiTouchDisabledControlIgnoresAdditionalFingers()
        {
            var tracker = new MobileTouchTracker();
            Span<Touch> buf = stackalloc Touch[MobileTouchTracker.MaxTouches];

            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(100f, 100f), multiTouchEnabled: false);
            tracker.PushEvent(1, TouchPhase.Began, new Vector2(300f, 300f), multiTouchEnabled: false);
            int n = tracker.CopyTo(buf, multiTouchEnabled: false);
            Assert.Equal(1, n);
            Assert.Equal(0, buf[0].fingerId);

            // Input.SetIosTouches also enforces Input.multiTouchEnabled == false
            bool prevMulti = Input.multiTouchEnabled;
            try
            {
                Input.multiTouchEnabled = false;
                var two = new[]
                {
                    new Touch { fingerId = 0, position = new Vector2(10f, 20f), phase = TouchPhase.Began },
                    new Touch { fingerId = 1, position = new Vector2(30f, 40f), phase = TouchPhase.Began },
                };
                Input.SetIosTouches(two);
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(0, Input.GetTouch(0).fingerId);

                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Assert.Same(Array.Empty<Touch>(), Input.touches);
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.multiTouchEnabled = prevMulti;
            }
        }

        [Fact]
        public void Screen_MobileDisplayMetricsExposeSafeAreaCutoutsDpiOrientationWithZeroAllocCaching()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            int prevW = Screen.width;
            int prevH = Screen.height;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                var cutout = new Rect(490f, 2282f, 100f, 118f);
                var safe = new Rect(0f, 63f, 1080f, 2219f);
                Span<Rect> cutouts = stackalloc Rect[1] { cutout };

                Screen.SetMobileDisplayMetrics(1080, 2400, 420f, safe, cutouts, ScreenOrientation.Portrait);
                Assert.Equal(1080, Screen.width);
                Assert.Equal(2400, Screen.height);
                Assert.Equal(420f, Screen.dpi);
                Assert.Equal(safe, Screen.safeArea);
                Assert.Equal(safe, UnityEngine.Device.Screen.safeArea);
                Assert.Equal(ScreenOrientation.Portrait, Screen.orientation);
                var firstCutouts = Screen.cutouts;
                Assert.Single(firstCutouts);
                Assert.Equal(cutout, firstCutouts[0]);
                Assert.Same(firstCutouts, Screen.cutouts);
                Assert.Same(firstCutouts, UnityEngine.Device.Screen.cutouts);

                // Calling again with identical cutouts reuses the exact cached array (zero allocation).
                Screen.SetMobileDisplayMetrics(1080, 2400, 420f, safe, cutouts, ScreenOrientation.Portrait);
                Assert.Same(firstCutouts, Screen.cutouts);

                // Android runtime allows Screen.orientation setter.
                Screen.orientation = ScreenOrientation.LandscapeLeft;
                Assert.Equal(ScreenOrientation.LandscapeLeft, Screen.orientation);

                // Control: empty cutouts returns Array.Empty<Rect>() with zero allocation.
                Screen.SetMobileDisplayMetrics(1920, 1080, 326f, new Rect(0f, 0f, 1920f, 1080f), ReadOnlySpan<Rect>.Empty, ScreenOrientation.LandscapeLeft);
                Assert.Same(Array.Empty<Rect>(), Screen.cutouts);
            }
            finally
            {
                Screen.ResetMobileDisplayMetricsForTests();
                Screen.SetInitialSize(prevW, prevH);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void HandheldVibrate_InvokesMobileOverrideAndPreservesEditorControl()
        {
            var prev = Handheld.VibrateOverride;
            try
            {
                int calls = 0;
                Handheld.VibrateOverride = () => calls++;
                Handheld.Vibrate();
                Assert.Equal(1, calls);

                // Control: clearing override falls back to desktop Editor behavior without invoking mobile callback.
                Handheld.VibrateOverride = null;
                Handheld.Vibrate();
                Assert.Equal(1, calls);
            }
            finally
            {
                Handheld.VibrateOverride = prev;
            }
        }

        [Fact]
        public void Input_SetIosTouchesResetsAnyKeyDownAfterBeganFrame()
        {
            bool prevSim = Input.simulateMouseWithTouches;
            bool prevMulti = Input.multiTouchEnabled;
            try
            {
                Input.simulateMouseWithTouches = true;
                Input.multiTouchEnabled = true;
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Assert.False(Input.anyKeyDown);

                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 0, position = new Vector2(120f, 240f), phase = TouchPhase.Began },
                });
                Assert.True(Input.anyKeyDown);
                Assert.True(Input.GetMouseButtonDown(0));

                // Subsequent Stationary, Ended, and empty frames must clear Input.anyKeyDown.
                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 0, position = new Vector2(120f, 240f), phase = TouchPhase.Stationary },
                });
                Assert.False(Input.anyKeyDown);
                Assert.True(Input.GetMouseButton(0));

                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 0, position = new Vector2(120f, 240f), phase = TouchPhase.Ended },
                });
                Assert.False(Input.anyKeyDown);
                Assert.True(Input.GetMouseButtonUp(0));

                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Assert.False(Input.anyKeyDown);
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.simulateMouseWithTouches = prevSim;
                Input.multiTouchEnabled = prevMulti;
            }
        }

        [Fact]
        public void Input_SetIosTouchesMultiTouchDisabledLocksPrimaryFingerAcrossReorderedSnapshots()
        {
            bool prevMulti = Input.multiTouchEnabled;
            try
            {
                Input.multiTouchEnabled = false;
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);

                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 0, position = new Vector2(100f, 100f), phase = TouchPhase.Began },
                });
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(0, Input.GetTouch(0).fingerId);

                // Even if Finger 1 arrives ahead of Finger 0, primary Finger 0 must remain locked.
                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(500f, 500f), phase = TouchPhase.Began },
                    new Touch { fingerId = 0, position = new Vector2(115f, 110f), phase = TouchPhase.Moved },
                });
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(0, Input.GetTouch(0).fingerId);
                Assert.Equal(TouchPhase.Moved, Input.GetTouch(0).phase);

                // Finger 0 ends while Finger 1 stays down: deliver Finger 0 Ended only.
                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(500f, 500f), phase = TouchPhase.Stationary },
                    new Touch { fingerId = 0, position = new Vector2(115f, 110f), phase = TouchPhase.Ended },
                });
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(0, Input.GetTouch(0).fingerId);
                Assert.Equal(TouchPhase.Ended, Input.GetTouch(0).phase);

                // Next frame: ignored Finger 1 (without Began) must not materialize as Stationary.
                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(500f, 500f), phase = TouchPhase.Stationary },
                });
                Assert.Equal(0, Input.touchCount);

                // A fresh touch with Began is accepted cleanly.
                Input.SetIosTouches(new[]
                {
                    new Touch { fingerId = 2, position = new Vector2(200f, 200f), phase = TouchPhase.Began },
                });
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(2, Input.GetTouch(0).fingerId);
                Assert.Equal(TouchPhase.Began, Input.GetTouch(0).phase);
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.multiTouchEnabled = prevMulti;
            }
        }

        [Fact]
        public void MobileTouchTracker_MultiTouchDisabledSameFrameEndAndSecondFingerBeganDoesNotLeakStationary()
        {
            var tracker = new MobileTouchTracker();
            Span<Touch> buf = stackalloc Touch[MobileTouchTracker.MaxTouches];

            // Frame 1: Finger 0 begins.
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Began, new Vector2(100f, 100f), multiTouchEnabled: false);
            Assert.Equal(1, tracker.CopyTo(buf, multiTouchEnabled: false));
            Assert.Equal(TouchPhase.Began, buf[0].phase);

            // Frame 2: Finger 0 ends AND Finger 1 begins on the same frame.
            tracker.BeginFrame(1f / 60f);
            tracker.PushEvent(0, TouchPhase.Ended, new Vector2(100f, 100f), multiTouchEnabled: false);
            tracker.PushEvent(1, TouchPhase.Began, new Vector2(400f, 400f), multiTouchEnabled: false);
            int n2 = tracker.CopyTo(buf, multiTouchEnabled: false);
            Assert.Equal(1, n2);
            Assert.Equal(0, buf[0].fingerId);
            Assert.Equal(TouchPhase.Ended, buf[0].phase);

            // Frame 3: Finger 0 is cleared and Finger 1 must NOT appear as an orphaned Stationary touch.
            tracker.BeginFrame(1f / 60f);
            Assert.Equal(0, tracker.CopyTo(buf, multiTouchEnabled: false));
        }

        [Fact]
        public void Screen_CutoutsCacheFiltersNonFiniteRectsWithoutPerFrameAllocation()
        {
            int prevW = Screen.width;
            int prevH = Screen.height;
            try
            {
                var valid = new Rect(0f, 2379f, 1179f, 177f);
                var nanRect = new Rect(float.NaN, 0f, 100f, 100f);
                var emptyRect = new Rect(0f, 0f, 0f, 100f);
                Span<Rect> mixed = stackalloc Rect[3] { nanRect, valid, emptyRect };

                Screen.SetMobileDisplayMetrics(1179, 2556, 460f, new Rect(0f, 102f, 1179f, 2277f), mixed, ScreenOrientation.Portrait);
                var first = Screen.cutouts;
                Assert.Single(first);
                Assert.Equal(valid, first[0]);

                // Repeating with the same mixed span (including NaN) must reuse the exact array.
                Screen.SetMobileDisplayMetrics(1179, 2556, 460f, new Rect(0f, 102f, 1179f, 2277f), mixed, ScreenOrientation.Portrait);
                Assert.Same(first, Screen.cutouts);
            }
            finally
            {
                Screen.ResetMobileDisplayMetricsForTests();
                Screen.SetInitialSize(prevW, prevH);
            }
        }
    }
}
