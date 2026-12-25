using System;
using System.Collections.Generic;
using System.IO;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class PlayModeCheckpoint
    {
        const int MaxUiTreeDepth = 64;
        const int MaxUiNodesPerDocument = 16_384;
        const int MaxUiClassesPerElement = 256;

        // Bitmask for per-VisualElement mutable state (compact: unchanged elements take 2 bytes).
        const ushort UiPropDisabledSelf = 1 << 0;
        const ushort UiPropPickingIgnore = 1 << 1;
        const ushort UiPropClasses = 1 << 2;
        const ushort UiPropInlineDisplay = 1 << 3;
        const ushort UiPropInlineVisibility = 1 << 4;
        const ushort UiPropInlineOpacity = 1 << 5;
        const ushort UiPropInlineColor = 1 << 6;
        const ushort UiPropInlineBgColor = 1 << 7;
        const ushort UiPropInlineWidth = 1 << 8;
        const ushort UiPropInlineHeight = 1 << 9;
        const ushort UiPropText = 1 << 10;
        const ushort UiPropControlValue = 1 << 11;
        const ushort UiPropUserData = 1 << 12;

        // Control value subtags (all restored via SetValueWithoutNotify to avoid firing gameplay callbacks).
        const byte UiCtrlBool = 1;
        const byte UiCtrlFloat = 2;
        const byte UiCtrlInt = 3;
        const byte UiCtrlString = 4;
        const byte UiCtrlProgressBar = 5;
        const byte UiCtrlScrollOffset = 6;

        // Simple safe userData subtags.
        const byte UiUserDataNull = 0;
        const byte UiUserDataString = 1;
        const byte UiUserDataInt = 2;
        const byte UiUserDataFloat = 3;
        const byte UiUserDataBool = 4;
        const byte UiUserDataUnityObject = 5;

        // ------------------------------------------------------------------ UIDocument Capture

        static void WriteUIDocumentPayload(CaptureContext ctx, uint uiDocCompId, UIDocument doc, BinWriter w)
        {
            ctx.WriteObjectRef(w, doc.RawPanelSettings);
            ctx.WriteObjectRef(w, doc.RawSourceAsset);
            w.WriteF32(doc.RawSortingOrder);

            var root = doc.rootVisualElement;
            bool hasRoot = root != null;
            w.WriteBool(hasRoot);
            if (!hasRoot) return;

            int nodeBudget = MaxUiNodesPerDocument;
            var pathBuf = new List<int>(16);
            WriteVisualElementSubtree(ctx, uiDocCompId, root, pathBuf, w, depth: 0, ref nodeBudget);
        }

        static void WriteVisualElementSubtree(
            CaptureContext ctx,
            uint uiDocCompId,
            VisualElement ve,
            List<int> pathBuf,
            BinWriter w,
            int depth,
            ref int nodeBudget)
        {
            nodeBudget--;
            ctx.VisualElementPaths[ve] = (uiDocCompId, pathBuf.Count == 0 ? Array.Empty<int>() : pathBuf.ToArray());

            w.WriteVarU32(ctx.Tables.InternString(ve.name ?? ""));

            var inline = ve.uaInlineStyle;
            var classes = ve.uaClassList;
            bool hasClasses = classes != null && classes.Count > 0;
            bool hasDisplay = inline != null && inline.display.keyword != StyleKeyword.Null;
            bool hasVisibility = inline != null && inline.visibility.keyword != StyleKeyword.Null;
            bool hasOpacity = inline != null && inline.opacity.keyword != StyleKeyword.Null;
            bool hasColor = inline != null && inline.color.keyword != StyleKeyword.Null;
            bool hasBgColor = inline != null && inline.backgroundColor.keyword != StyleKeyword.Null;
            bool hasWidth = inline != null && inline.width.keyword != StyleKeyword.Null;
            bool hasHeight = inline != null && inline.height.keyword != StyleKeyword.Null;

            byte ctrlKind = ClassifyUiControl(ve);
            bool hasText = ctrlKind == 0 && ve is TextElement;
            bool hasUserData = TryClassifySimpleUserData(ve.userData, out byte udKind);

            ushort mask = 0;
            if (!ve.enabledSelf) mask |= UiPropDisabledSelf;
            if (ve.pickingMode == PickingMode.Ignore) mask |= UiPropPickingIgnore;
            if (hasClasses) mask |= UiPropClasses;
            if (hasDisplay) mask |= UiPropInlineDisplay;
            if (hasVisibility) mask |= UiPropInlineVisibility;
            if (hasOpacity) mask |= UiPropInlineOpacity;
            if (hasColor) mask |= UiPropInlineColor;
            if (hasBgColor) mask |= UiPropInlineBgColor;
            if (hasWidth) mask |= UiPropInlineWidth;
            if (hasHeight) mask |= UiPropInlineHeight;
            if (hasText) mask |= UiPropText;
            if (ctrlKind != 0) mask |= UiPropControlValue;
            if (hasUserData) mask |= UiPropUserData;
            w.WriteU16(mask);

            if (hasClasses)
            {
                int cCount = Math.Min(classes.Count, MaxUiClassesPerElement);
                w.WriteVarU32((uint)cCount);
                for (int i = 0; i < cCount; i++)
                    w.WriteVarU32(ctx.Tables.InternString(classes[i] ?? ""));
            }
            if (hasDisplay)
            {
                var d = inline.display;
                w.WriteU8((byte)d.keyword);
                w.WriteU8((byte)d.value);
            }
            if (hasVisibility)
            {
                var v = inline.visibility;
                w.WriteU8((byte)v.keyword);
                w.WriteU8((byte)v.value);
            }
            if (hasOpacity)
            {
                var o = inline.opacity;
                w.WriteU8((byte)o.keyword);
                w.WriteF32(o.value);
            }
            if (hasColor)
            {
                var c = inline.color;
                w.WriteU8((byte)c.keyword);
                w.WriteColor(c.value);
            }
            if (hasBgColor)
            {
                var c = inline.backgroundColor;
                w.WriteU8((byte)c.keyword);
                w.WriteColor(c.value);
            }
            if (hasWidth)
                WriteStyleLength(inline.width, w);
            if (hasHeight)
                WriteStyleLength(inline.height, w);
            if (hasText)
                w.WriteVarU32(ctx.Tables.InternString(((TextElement)ve).text ?? ""));
            if (ctrlKind != 0)
                WriteUiControlValue(ctx, ve, ctrlKind, w);
            if (hasUserData)
                WriteSimpleUserData(ctx, ve.userData, udKind, w);

            int rawChildren = ve.hierarchy.childCount;
            if (depth >= MaxUiTreeDepth || nodeBudget <= 0 || rawChildren == 0)
            {
                w.WriteVarU32(0);
                return;
            }

            // Cap child count to remaining budget so giant dynamic lists never overflow.
            int toVisit = Math.Min(rawChildren, nodeBudget);
            w.WriteVarU32((uint)toVisit);
            for (int i = 0; i < toVisit; i++)
            {
                w.WriteVarU32((uint)i);
                pathBuf.Add(i);
                WriteVisualElementSubtree(ctx, uiDocCompId, ve.hierarchy[i], pathBuf, w, depth + 1, ref nodeBudget);
                pathBuf.RemoveAt(pathBuf.Count - 1);
            }
        }

        static byte ClassifyUiControl(VisualElement ve)
        {
            if (ve is BaseField<bool>) return UiCtrlBool;
            if (ve is AbstractProgressBar) return UiCtrlProgressBar;
            if (ve is BaseField<float>) return UiCtrlFloat;
            if (ve is BaseField<int>) return UiCtrlInt;
            if (ve is BaseField<string>) return UiCtrlString;
            if (ve is ScrollView) return UiCtrlScrollOffset;
            return 0;
        }

        static void WriteUiControlValue(CaptureContext ctx, VisualElement ve, byte kind, BinWriter w)
        {
            w.WriteU8(kind);
            switch (kind)
            {
                case UiCtrlBool:
                    w.WriteBool(((BaseField<bool>)ve).value);
                    break;
                case UiCtrlFloat:
                    w.WriteF32(((BaseField<float>)ve).value);
                    break;
                case UiCtrlInt:
                    w.WriteZigZag32(((BaseField<int>)ve).value);
                    break;
                case UiCtrlString:
                    w.WriteVarU32(ctx.Tables.InternString(((BaseField<string>)ve).value ?? ""));
                    break;
                case UiCtrlProgressBar:
                {
                    var pb = (AbstractProgressBar)ve;
                    w.WriteF32(pb.value);
                    w.WriteVarU32(ctx.Tables.InternString(pb.title ?? ""));
                    break;
                }
                case UiCtrlScrollOffset:
                    w.WriteVector2(((ScrollView)ve).scrollOffset);
                    break;
            }
        }

        static bool TryClassifySimpleUserData(object ud, out byte kind)
        {
            kind = UiUserDataNull;
            if (ud == null) return false;
            if (ud is string) { kind = UiUserDataString; return true; }
            if (ud is int) { kind = UiUserDataInt; return true; }
            if (ud is float) { kind = UiUserDataFloat; return true; }
            if (ud is bool) { kind = UiUserDataBool; return true; }
            if (ud is Object uo && !uo.m_Destroyed) { kind = UiUserDataUnityObject; return true; }
            return false;
        }

        static void WriteSimpleUserData(CaptureContext ctx, object ud, byte kind, BinWriter w)
        {
            w.WriteU8(kind);
            switch (kind)
            {
                case UiUserDataString:
                    w.WriteVarU32(ctx.Tables.InternString((string)ud));
                    break;
                case UiUserDataInt:
                    w.WriteZigZag32((int)ud);
                    break;
                case UiUserDataFloat:
                    w.WriteF32((float)ud);
                    break;
                case UiUserDataBool:
                    w.WriteBool((bool)ud);
                    break;
                case UiUserDataUnityObject:
                    ctx.WriteObjectRef(w, (Object)ud);
                    break;
            }
        }

        static void WriteStyleLength(StyleLength sl, BinWriter w)
        {
            w.WriteU8((byte)sl.keyword);
            w.WriteF32(sl.value.value);
            w.WriteU8((byte)sl.value.unit);
        }

        static StyleLength ReadStyleLength(ref BinReader r)
        {
            var kw = (StyleKeyword)r.ReadU8();
            float val = r.ReadF32();
            var unit = (LengthUnit)r.ReadU8();
            return kw == StyleKeyword.Undefined
                ? new StyleLength(new Length(val, unit))
                : new StyleLength(kw);
        }

        // ------------------------------------------------------------------ UIDocument Restore

        static void ApplyUIDocumentPayload(RestoreContext ctx, UIDocument doc, ref BinReader r)
        {
            var panelSettings = ctx.ReadObjectRef(ref r) as PanelSettings;
            var sourceAsset = ctx.ReadObjectRef(ref r) as VisualTreeAsset;
            float sortingOrder = r.ReadF32();
            bool hasRoot = r.ReadBool();

            doc.EnsureVisualTreeForRestore(panelSettings, sourceAsset, sortingOrder);
            if (!hasRoot) return;

            int nodeBudget = MaxUiNodesPerDocument;
            ApplyVisualElementSubtree(ctx, doc.rootVisualElement, ref r, depth: 0, ref nodeBudget);
        }

        static void ApplyVisualElementSubtree(
            RestoreContext ctx,
            VisualElement ve,
            ref BinReader r,
            int depth,
            ref int nodeBudget)
        {
            if (depth > MaxUiTreeDepth || --nodeBudget < 0)
                throw new InvalidDataException("UIDocument visual tree exceeds bounds.");

            string savedName = ctx.Tables.GetString(r.ReadVarU32());
            ushort mask = r.ReadU16();

            bool savedEnabled = (mask & UiPropDisabledSelf) == 0;
            PickingMode savedPicking = (mask & UiPropPickingIgnore) != 0 ? PickingMode.Ignore : PickingMode.Position;

            string[] savedClasses = null;
            if ((mask & UiPropClasses) != 0)
            {
                uint rawClassCount = r.ReadVarU32();
                if (rawClassCount > (uint)MaxUiClassesPerElement || rawClassCount > (uint)r.Remaining)
                    throw new InvalidDataException($"UIDocument class count {rawClassCount} out of bounds.");
                savedClasses = new string[rawClassCount];
                for (int i = 0; i < savedClasses.Length; i++)
                    savedClasses[i] = ctx.Tables.GetString(r.ReadVarU32());
            }

            StyleEnum<DisplayStyle> savedDisplay = default;
            if ((mask & UiPropInlineDisplay) != 0)
            {
                var kw = (StyleKeyword)r.ReadU8();
                var v = (DisplayStyle)r.ReadU8();
                savedDisplay = kw == StyleKeyword.Undefined ? new StyleEnum<DisplayStyle>(v) : new StyleEnum<DisplayStyle>(kw);
            }

            StyleEnum<Visibility> savedVis = default;
            if ((mask & UiPropInlineVisibility) != 0)
            {
                var kw = (StyleKeyword)r.ReadU8();
                var v = (Visibility)r.ReadU8();
                savedVis = kw == StyleKeyword.Undefined ? new StyleEnum<Visibility>(v) : new StyleEnum<Visibility>(kw);
            }

            StyleFloat savedOpacity = default;
            if ((mask & UiPropInlineOpacity) != 0)
            {
                var kw = (StyleKeyword)r.ReadU8();
                float v = r.ReadF32();
                savedOpacity = kw == StyleKeyword.Undefined ? new StyleFloat(v) : new StyleFloat(kw);
            }

            StyleColor savedColor = default;
            if ((mask & UiPropInlineColor) != 0)
            {
                var kw = (StyleKeyword)r.ReadU8();
                var v = r.ReadColor();
                savedColor = kw == StyleKeyword.Undefined ? new StyleColor(v) : new StyleColor(kw);
            }

            StyleColor savedBgColor = default;
            if ((mask & UiPropInlineBgColor) != 0)
            {
                var kw = (StyleKeyword)r.ReadU8();
                var v = r.ReadColor();
                savedBgColor = kw == StyleKeyword.Undefined ? new StyleColor(v) : new StyleColor(kw);
            }

            StyleLength savedWidth = (mask & UiPropInlineWidth) != 0 ? ReadStyleLength(ref r) : default;
            StyleLength savedHeight = (mask & UiPropInlineHeight) != 0 ? ReadStyleLength(ref r) : default;
            string savedText = (mask & UiPropText) != 0 ? ctx.Tables.GetString(r.ReadVarU32()) : null;

            byte ctrlKind = 0;
            bool ctrlBool = false;
            float ctrlFloat = 0f;
            int ctrlInt = 0;
            string ctrlStr = null;
            Vector2 ctrlVec2 = default;
            if ((mask & UiPropControlValue) != 0)
            {
                ctrlKind = r.ReadU8();
                switch (ctrlKind)
                {
                    case UiCtrlBool: ctrlBool = r.ReadBool(); break;
                    case UiCtrlFloat: ctrlFloat = r.ReadF32(); break;
                    case UiCtrlInt: ctrlInt = r.ReadZigZag32(); break;
                    case UiCtrlString: ctrlStr = ctx.Tables.GetString(r.ReadVarU32()); break;
                    case UiCtrlProgressBar:
                        ctrlFloat = r.ReadF32();
                        ctrlStr = ctx.Tables.GetString(r.ReadVarU32());
                        break;
                    case UiCtrlScrollOffset:
                        ctrlVec2 = r.ReadVector2();
                        break;
                    default:
                        throw new InvalidDataException($"Unknown UI control value kind {ctrlKind}.");
                }
            }

            bool hasUserData = (mask & UiPropUserData) != 0;
            object savedUserData = null;
            if (hasUserData)
            {
                byte udKind = r.ReadU8();
                savedUserData = udKind switch
                {
                    UiUserDataString => ctx.Tables.GetString(r.ReadVarU32()),
                    UiUserDataInt => r.ReadZigZag32(),
                    UiUserDataFloat => r.ReadF32(),
                    UiUserDataBool => r.ReadBool(),
                    UiUserDataUnityObject => ctx.ReadObjectRef(ref r),
                    _ => throw new InvalidDataException($"Unknown UI userData kind {udKind}."),
                };
            }

            // Apply mutable state to the live VisualElement in-place (preserving Panel, YogaNode,
            // and all registered event callbacks!).
            if (ve != null)
            {
                if (ve.enabledSelf != savedEnabled)
                    ve.SetEnabled(savedEnabled);
                if (ve.pickingMode != savedPicking)
                    ve.pickingMode = savedPicking;

                SyncClassList(ve, savedClasses);

                var liveInline = ve.uaInlineStyle;
                if ((mask & UiPropInlineDisplay) != 0)
                {
                    if (liveInline == null || liveInline.display != savedDisplay)
                        ve.style.display = savedDisplay;
                }
                else if (liveInline != null && liveInline.display.keyword != StyleKeyword.Null)
                {
                    ve.style.display = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineVisibility) != 0)
                {
                    if (liveInline == null || liveInline.visibility != savedVis)
                        ve.style.visibility = savedVis;
                }
                else if (liveInline != null && liveInline.visibility.keyword != StyleKeyword.Null)
                {
                    ve.style.visibility = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineOpacity) != 0)
                {
                    if (liveInline == null || liveInline.opacity != savedOpacity)
                        ve.style.opacity = savedOpacity;
                }
                else if (liveInline != null && liveInline.opacity.keyword != StyleKeyword.Null)
                {
                    ve.style.opacity = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineColor) != 0)
                {
                    if (liveInline == null || liveInline.color != savedColor)
                        ve.style.color = savedColor;
                }
                else if (liveInline != null && liveInline.color.keyword != StyleKeyword.Null)
                {
                    ve.style.color = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineBgColor) != 0)
                {
                    if (liveInline == null || liveInline.backgroundColor != savedBgColor)
                        ve.style.backgroundColor = savedBgColor;
                }
                else if (liveInline != null && liveInline.backgroundColor.keyword != StyleKeyword.Null)
                {
                    ve.style.backgroundColor = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineWidth) != 0)
                {
                    if (liveInline == null || liveInline.width != savedWidth)
                        ve.style.width = savedWidth;
                }
                else if (liveInline != null && liveInline.width.keyword != StyleKeyword.Null)
                {
                    ve.style.width = StyleKeyword.Null;
                }

                if ((mask & UiPropInlineHeight) != 0)
                {
                    if (liveInline == null || liveInline.height != savedHeight)
                        ve.style.height = savedHeight;
                }
                else if (liveInline != null && liveInline.height.keyword != StyleKeyword.Null)
                {
                    ve.style.height = StyleKeyword.Null;
                }

                if ((mask & UiPropText) != 0 && ve is TextElement te)
                {
                    if (!string.Equals(te.text, savedText, StringComparison.Ordinal))
                    {
                        if (te is Button btn)
                            btn.SetTextWithoutNotify(savedText);
                        else
                            ((INotifyValueChanged<string>)te).SetValueWithoutNotify(savedText);
                    }
                }

                if (ctrlKind != 0)
                    ApplyUiControlValue(ve, ctrlKind, ctrlBool, ctrlFloat, ctrlInt, ctrlStr, ctrlVec2);

                if (hasUserData)
                    ve.userData = savedUserData;
                else if (ve.userData != null && TryClassifySimpleUserData(ve.userData, out _))
                    ve.userData = null;
            }

            uint rawChildCount = r.ReadVarU32();
            if (rawChildCount > (uint)MaxUiNodesPerDocument || rawChildCount > (uint)r.Remaining)
                throw new InvalidDataException($"UIDocument child count {rawChildCount} out of bounds.");
            int childCount = (int)rawChildCount;
            for (int i = 0; i < childCount; i++)
            {
                int savedChildIdx = (int)r.ReadVarU32();
                // Peek saved child name without advancing? Better: resolve child inside a helper
                // by peeking/matching after reading child's name, OR resolve by index first and
                // verify/fallback by name! Let's resolve via child index + optional name match.
                VisualElement targetChild = null;
                if (ve != null)
                {
                    int liveCount = ve.hierarchy.childCount;
                    if (savedChildIdx >= 0 && savedChildIdx < liveCount)
                        targetChild = ve.hierarchy[savedChildIdx];
                }
                ApplyVisualElementSubtreeWithNameFallback(ctx, ve, targetChild, ref r, depth + 1, ref nodeBudget);
            }
        }

        static void ApplyVisualElementSubtreeWithNameFallback(
            RestoreContext ctx,
            VisualElement parent,
            VisualElement candidateByIndex,
            ref BinReader r,
            int depth,
            ref int nodeBudget)
        {
            // Peek the child's saved name (first varU32 of the child record) so if siblings shifted
            // after T0 we can still re-locate the exact named child element!
            int savedPos = r.Position;
            string savedName = ctx.Tables.GetString(r.ReadVarU32());
            r.Position = savedPos;

            VisualElement resolved = candidateByIndex;
            if (parent != null && !string.IsNullOrEmpty(savedName))
            {
                if (resolved == null || !string.Equals(resolved.name, savedName, StringComparison.Ordinal))
                {
                    int liveCount = parent.hierarchy.childCount;
                    VisualElement byName = null;
                    for (int k = 0; k < liveCount; k++)
                    {
                        var c = parent.hierarchy[k];
                        if (string.Equals(c.name, savedName, StringComparison.Ordinal))
                        {
                            byName = c;
                            break;
                        }
                    }
                    resolved = byName;
                }
            }

            ApplyVisualElementSubtree(ctx, resolved, ref r, depth, ref nodeBudget);
        }

        static void SyncClassList(VisualElement ve, string[] savedClasses)
        {
            var live = ve.uaClassList;
            int targetCount = savedClasses != null ? savedClasses.Length : 0;
            if (live.Count == targetCount)
            {
                bool same = true;
                for (int i = 0; i < targetCount; i++)
                {
                    if (!string.Equals(live[i], savedClasses[i], StringComparison.Ordinal))
                    {
                        same = false;
                        break;
                    }
                }
                if (same) return;
            }
            ve.ClearClassList();
            for (int i = 0; i < targetCount; i++)
                ve.AddToClassList(savedClasses[i]);
        }

        static void ApplyUiControlValue(
            VisualElement ve,
            byte ctrlKind,
            bool bVal,
            float fVal,
            int iVal,
            string sVal,
            Vector2 v2Val)
        {
            switch (ctrlKind)
            {
                case UiCtrlBool:
                    if (ve is BaseField<bool> bfBool && bfBool.value != bVal)
                        bfBool.SetValueWithoutNotify(bVal);
                    break;
                case UiCtrlFloat:
                    if (ve is BaseField<float> bfFloat && bfFloat.value != fVal)
                        bfFloat.SetValueWithoutNotify(fVal);
                    break;
                case UiCtrlInt:
                    if (ve is BaseField<int> bfInt && bfInt.value != iVal)
                        bfInt.SetValueWithoutNotify(iVal);
                    break;
                case UiCtrlString:
                    if (ve is BaseField<string> bfStr && !string.Equals(bfStr.value, sVal, StringComparison.Ordinal))
                        bfStr.SetValueWithoutNotify(sVal);
                    break;
                case UiCtrlProgressBar:
                    if (ve is AbstractProgressBar pb)
                    {
                        if (pb.value != fVal) pb.SetValueWithoutNotify(fVal);
                        if (!string.Equals(pb.title, sVal, StringComparison.Ordinal)) pb.title = sVal;
                    }
                    break;
                case UiCtrlScrollOffset:
                    if (ve is ScrollView sv && sv.scrollOffset != v2Val)
                        sv.scrollOffset = v2Val;
                    break;
            }
        }

        static VisualElement ResolveVisualElementByPath(RestoreContext ctx, uint uiDocCompId, int[] path)
        {
            if (!ctx.IdToObject.TryGetValue(uiDocCompId, out var obj) || obj is not UIDocument doc || doc.m_Destroyed)
                return null;
            var cur = doc.rootVisualElement;
            if (cur == null) return null;
            if (path == null) return cur;
            for (int i = 0; i < path.Length; i++)
            {
                int idx = path[i];
                if (idx < 0 || idx >= cur.hierarchy.childCount) return null;
                cur = cur.hierarchy[idx];
                if (cur == null) return null;
            }
            return cur;
        }
    }
}
