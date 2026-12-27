using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// <c>CanvasRenderer.absoluteDepth</c> and <c>relativeDepth</c> (and so uGUI's
    /// <c>Graphic.depth</c>), as the Unity 6000.0.71f1 Editor numbers them in each frame's canvas
    /// update (tests/projects/uidepth). Scripting API 6000.0: absoluteDepth is the "Depth of the
    /// renderer relative to the root canvas", relativeDepth the depth "relative to the parent
    /// canvas".
    /// <list type="bullet">
    /// <item>Each canvas that sorts on its own (a root canvas, or a nested canvas with
    /// <c>overrideSorting</c>) numbers its renderers from 0: absoluteDepth counts the renderers of
    /// active objects in hierarchy order, its own object's first, through the nested canvases drawn
    /// with it, whatever their render mode, display, camera or culling. Disabled graphics, culled,
    /// transparent and empty renderers and renderers without a Graphic are numbered too.</item>
    /// <item>relativeDepth counts within the renderer's nearest canvas: its renderers, and one
    /// number for each nested canvas drawn with it that numbers at least one renderer (an
    /// overriding canvas inside it counts; an empty one, or one holding only empty, inactive or
    /// disabled content, takes none). A nested canvas's own renderer belongs to it.</item>
    /// <item>A disabled canvas numbers nothing below it (-1), except the enabled overriding
    /// canvases there, which number themselves.</item>
    /// <item>A renderer whose canvas changes (reparenting, a canvas enabled, disabled, added or
    /// removed above it, its object deactivated, <c>overrideSorting</c> changed) is -1 at once,
    /// and is numbered again in the next canvas update; a renderer that stays in its canvas
    /// (moved among its siblings, its own object deactivated) keeps its numbers until
    /// then.</item>
    /// </list>
    /// </summary>
    internal sealed partial class CanvasSystem
    {
        static readonly List<CanvasRenderer> s_PrevCanvasRenderers = new List<CanvasRenderer>();
        static readonly List<Canvas> s_DirtyParentCanvases = new List<Canvas>();
        static int s_DepthPass;
        static int s_LastDepthsCanvasHierarchyVer = -1;
        static bool s_HasAnyDepthNumbered;

        /// <summary>Clears cached canvas depth lists and scratch buffers across a domain reload so
        /// destroyed canvases/renderers cannot retain an unloading collectible AssemblyLoadContext.</summary>
        internal static void ClearDomainState()
        {
            for (int i = s_Canvases.Count - 1; i >= 0; i--)
            {
                var c = s_Canvases[i];
                if (c == null || c.m_Destroyed)
                    s_Canvases.RemoveAt(i);
                else
                    ClearCanvasDepths(c);
            }
            s_SortedCanvases.Clear();
            s_OverlayBuffer.Clear();
            s_DriveScratch.Clear();
            s_OverlayFallbackScratch.Clear();
            s_PrevCanvasRenderers.Clear();
            s_DirtyParentCanvases.Clear();
            s_LastDepthsCanvasHierarchyVer = -1;
            s_HasAnyDepthNumbered = false;
            s_Instance.m_Batches.Clear();
            ClearCameraCanvasCaches();
            CanvasRenderer.ClearDomainState();
            ResetCaches();
        }

        internal static void ClearCanvasDepths(Canvas canvas)
        {
            if (canvas == null) return;
            var list = canvas.m_DepthRenderers;
            if (list != null && list.Count > 0)
            {
                for (int i = 0; i < list.Count; i++)
                {
                    var cr = list[i];
                    if (cr != null && ReferenceEquals(cr.m_DepthRoot, canvas))
                        ClearDepth(cr);
                }
                list.Clear();
            }
            canvas.m_DepthValid = false;
            canvas.m_DepthHierarchyVer = 0;
            canvas.m_NumbersRenderers = false;
        }

        /// <summary>Numbers every dirty sorting canvas incrementally; untouched canvases and non-UI
        /// hierarchy changes incur zero DFS work.</summary>
        internal static void UpdateDepths()
        {
            int anyVer = s_AnyCanvasHierarchyVersion;
            if (s_LastDepthsCanvasHierarchyVer == anyVer)
                return;
            s_LastDepthsCanvasHierarchyVer = anyVer;

            int canvasCount = s_Canvases.Count;
            s_DirtyParentCanvases.Clear();

            for (int i = 0; i < canvasCount; i++)
            {
                var canvas = s_Canvases[i];
                if (canvas == null || canvas.m_Destroyed || !canvas.IsActiveAndEnabledNoThrow)
                {
                    if (canvas != null && canvas.m_DepthValid) ClearCanvasDepths(canvas);
                    continue;
                }
                bool isSorting = canvas.m_OverrideSorting || !HasCanvasAbove(canvas.transform);
                if (!isSorting)
                {
                    if (canvas.m_DepthValid) ClearCanvasDepths(canvas);
                    continue;
                }
                if (canvas.m_DepthValid && canvas.m_DepthHierarchyVer == canvas.m_HierarchyVersion)
                    continue;

                bool prevNumbers = canvas.m_NumbersRenderers;
                bool hasAbove = canvas.m_OverrideSorting && HasCanvasAbove(canvas.transform);
                RenumberSortingCanvas(canvas);
                if (hasAbove && canvas.m_NumbersRenderers != prevNumbers)
                {
                    var enclosing = FindSortingCanvasFor(canvas.transform.m_Parent);
                    if (enclosing != null && enclosing.m_DepthValid && !s_DirtyParentCanvases.Contains(enclosing))
                        s_DirtyParentCanvases.Add(enclosing);
                }
            }

            // If a nested overrideSorting canvas flipped between empty and non-empty, its enclosing
            // sorting canvas's relativeDepth for siblings after it can change by 1 (Unity 6000.0).
            for (int i = 0; i < s_DirtyParentCanvases.Count; i++)
            {
                var parent = s_DirtyParentCanvases[i];
                if (parent == null || parent.m_Destroyed || !parent.IsActiveAndEnabledNoThrow) continue;
                if (!parent.m_OverrideSorting && HasCanvasAbove(parent.transform)) continue;
                bool prevNumbers = parent.m_NumbersRenderers;
                RenumberSortingCanvas(parent);
                if (parent.m_OverrideSorting && HasCanvasAbove(parent.transform) && parent.m_NumbersRenderers != prevNumbers)
                {
                    var enclosing = FindSortingCanvasFor(parent.transform.m_Parent);
                    if (enclosing != null && enclosing.m_DepthValid && !s_DirtyParentCanvases.Contains(enclosing))
                        s_DirtyParentCanvases.Add(enclosing);
                }
            }
            s_DirtyParentCanvases.Clear();
        }

        /// <summary>Returns whether a nested overrideSorting canvas numbers any renderer, renumbering
        /// it first only if it is dirty.</summary>
        static bool NumberSortingCanvasIfDirty(Canvas canvas)
        {
            if (canvas.m_DepthValid && canvas.m_DepthHierarchyVer == canvas.m_HierarchyVersion)
                return canvas.m_NumbersRenderers;
            return RenumberSortingCanvas(canvas);
        }

        /// <summary>Numbers a single sorting canvas (recursion-safe via stack slicing on
        /// <see cref="s_PrevCanvasRenderers"/>); returns whether it numbered any renderer.</summary>
        static bool RenumberSortingCanvas(Canvas canvas)
        {
            s_DepthCanvasWalks++;
            int pass = ++s_DepthPass;
            int prevStart = s_PrevCanvasRenderers.Count;
            var list = canvas.m_DepthRenderers;
            if (list != null && list.Count > 0)
            {
                for (int i = 0; i < list.Count; i++)
                    s_PrevCanvasRenderers.Add(list[i]);
                list.Clear();
            }
            int prevCount = s_PrevCanvasRenderers.Count - prevStart;

            canvas.m_DepthPass = pass;
            int absolute = 0;
            bool any = NumberObject(canvas.transform, canvas, canvas, ref absolute, pass, ref list);
            canvas.m_DepthRenderers = list;
            canvas.m_NumbersRenderers = any;
            canvas.m_DepthHierarchyVer = canvas.m_HierarchyVersion;
            canvas.m_DepthValid = true;

            if (prevCount > 0)
            {
                for (int i = prevStart; i < prevStart + prevCount; i++)
                {
                    var cr = s_PrevCanvasRenderers[i];
                    if (cr.m_DepthPass != pass && ReferenceEquals(cr.m_DepthRoot, canvas))
                        ClearDepth(cr);
                }
                s_PrevCanvasRenderers.RemoveRange(prevStart, prevCount);
            }
            return any;
        }

        /// <summary>Numbers the renderers of an object that belongs to <paramref name="canvas"/>
        /// (its own object or one below it) and of everything below it that belongs to it.</summary>
        static bool NumberObject(Transform t, Canvas root, Canvas canvas, ref int absolute, int pass, ref List<CanvasRenderer> numbered)
        {
            int relative = 0;
            return NumberContent(t, root, canvas, ref absolute, ref relative, checkNestedCanvas: false, pass, ref numbered);
        }

        static bool NumberContent(Transform t, Canvas root, Canvas canvas, ref int absolute, ref int relative, bool checkNestedCanvas, int pass, ref List<CanvasRenderer> numbered)
        {
            var go = t.m_GameObject;
            var comps = go.m_Components;
            int compCount = comps.Count;
            Canvas nested = checkNestedCanvas ? go.m_Canvas : null;
            if (nested != null && !nested.m_Destroyed)
            {
                // A disabled canvas numbers nothing; overriding canvases below it number themselves.
                if (!nested.m_Enabled) return false;
                if (nested.m_OverrideSorting) return NumberSortingCanvasIfDirty(nested);
                // A nested canvas drawn with this one: one number here when it numbers anything.
                if (NumberObject(t, root, nested, ref absolute, pass, ref numbered)) { relative++; return true; }
                return false;
            }
            CanvasRenderer singleCr = null;
            bool multiCr = false;
            for (int i = 0; i < compCount; i++)
            {
                if (comps[i] is CanvasRenderer cr && !cr.m_Destroyed)
                {
                    if (singleCr == null) singleCr = cr;
                    else multiCr = true;
                }
            }
            bool any = false;
            if (singleCr != null)
            {
                numbered ??= new List<CanvasRenderer>(4);
                s_HasAnyDepthNumbered = true;
                if (!multiCr)
                {
                    if (singleCr.m_DepthPass != pass) numbered.Add(singleCr);
                    singleCr.m_DepthPass = pass;
                    singleCr.m_AbsoluteDepth = absolute++;
                    singleCr.m_RelativeDepth = relative++;
                    singleCr.m_DepthRoot = root;
                    singleCr.m_DepthCanvas = canvas;
                    any = true;
                }
                else
                {
                    for (int i = 0; i < compCount; i++)
                    {
                        if (!(comps[i] is CanvasRenderer cr) || cr.m_Destroyed) continue;
                        if (cr.m_DepthPass != pass) numbered.Add(cr);
                        cr.m_DepthPass = pass;
                        cr.m_AbsoluteDepth = absolute++;
                        cr.m_RelativeDepth = relative++;
                        cr.m_DepthRoot = root;
                        cr.m_DepthCanvas = canvas;
                        any = true;
                    }
                }
            }
            var children = t.m_Children;
            int childCount = children.Count;
            for (int i = 0; i < childCount; i++)
            {
                var child = children[i];
                if (!child.m_GameObject.m_IsActive) continue;
                any |= NumberContent(child, root, canvas, ref absolute, ref relative, checkNestedCanvas: true, pass, ref numbered);
            }
            return any;
        }

        /// <summary>Whether a canvas lies above an active canvas's object (its ancestors are active).</summary>
        static bool HasCanvasAbove(Transform t)
        {
            for (var p = t.m_Parent; p != null; p = p.m_Parent)
                if (CanvasOf(p) != null) return true;
            return false;
        }

        static Canvas CanvasOf(Transform t)
        {
            var c = t.m_GameObject.m_Canvas;
            return c != null && !c.m_Destroyed ? c : null;
        }

        static void ClearDepth(CanvasRenderer cr)
        {
            cr.m_AbsoluteDepth = cr.m_RelativeDepth = -1;
            cr.m_DepthRoot = cr.m_DepthCanvas = null;
        }

        /// <summary>After the canvases above <paramref name="t"/> may have changed (it was
        /// reparented, or its own canvas was enabled, disabled, deactivated, removed or
        /// changed overrideSorting): every renderer at or below it whose canvas or sorting canvas is no
        /// longer the one that numbered it, or is disabled or inactive, gets -1 at once.</summary>
        internal static void ReleaseDepths(Transform t)
        {
            if (!s_HasAnyDepthNumbered || t == null) return;
            Canvas nearest = null, root = null;
            bool dead = false;
            for (var p = t.m_Parent; p != null && (root == null || !root.m_OverrideSorting); p = p.m_Parent)
            {
                var c = CanvasOf(p);
                if (c == null) continue;
                if (nearest == null) nearest = c;
                if (!c.IsActiveAndEnabledNoThrow) dead = true;
                root = c;
            }
            Release(t, nearest, root, dead);
        }

        static void Release(Transform t, Canvas nearest, Canvas root, bool dead)
        {
            var go = t.m_GameObject;
            var comps = go.m_Components;
            int compCount = comps.Count;
            Canvas own = go.m_Canvas;
            if (own != null && own.m_Destroyed) own = null;
            CanvasRenderer singleCr = null;
            bool multiCr = false;
            for (int i = 0; i < compCount; i++)
            {
                if (comps[i] is CanvasRenderer cr && cr.m_AbsoluteDepth >= 0)
                {
                    if (singleCr == null) singleCr = cr;
                    else multiCr = true;
                }
            }
            if (own != null)
            {
                nearest = own;
                if (own.m_OverrideSorting || root == null) { root = own; dead = !own.IsActiveAndEnabledNoThrow; }
                else if (!own.IsActiveAndEnabledNoThrow) dead = true;
            }
            if (singleCr != null)
            {
                if (!multiCr)
                {
                    if (dead || singleCr.m_DepthCanvas != nearest || singleCr.m_DepthRoot != root)
                        ClearDepth(singleCr);
                }
                else
                {
                    for (int i = 0; i < compCount; i++)
                        if (comps[i] is CanvasRenderer cr && cr.m_AbsoluteDepth >= 0 &&
                            (dead || cr.m_DepthCanvas != nearest || cr.m_DepthRoot != root))
                            ClearDepth(cr);
                }
            }
            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++) Release(children[i], nearest, root, dead);
        }
    }
}
