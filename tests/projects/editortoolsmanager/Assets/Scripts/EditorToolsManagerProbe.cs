#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.EditorTools;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public static class EditorToolsManagerProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    static readonly List<string> s_Events = new List<string>();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const BindingFlags k_AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    // ------------------------------------------------------------------ test tools & contexts

    public class ProbeVariantGroup { }

    [EditorTool("Probe/Global Tool A")]
    public class ProbeGlobalToolA : EditorTool
    {
        public override void OnActivated() => s_Events.Add("ToolA.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("ToolA.OnWillBeDeactivated");
    }

    [EditorTool("Probe/Global Tool B", null, null, 200, typeof(ProbeVariantGroup), 10)]
    public class ProbeGlobalToolB : EditorTool
    {
        public override bool gridSnapEnabled => true;
        public override void OnActivated() => s_Events.Add("ToolB.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("ToolB.OnWillBeDeactivated");
    }

    [EditorTool("Probe/Global Tool B2", null, null, 200, typeof(ProbeVariantGroup), 20)]
    public class ProbeGlobalToolB2 : EditorTool
    {
        public override void OnActivated() => s_Events.Add("ToolB2.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("ToolB2.OnWillBeDeactivated");
    }

    [EditorTool("Probe/Context Move Tool", null, typeof(ProbeCustomContext))]
    public class ProbeContextMoveTool : EditorTool
    {
        public override void OnActivated() => s_Events.Add("CtxMove.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("CtxMove.OnWillBeDeactivated");
    }

    [EditorTool("Probe/Context Extra Tool", null, typeof(ProbeCustomContext))]
    public class ProbeContextExtraTool : EditorTool
    {
        public override void OnActivated() => s_Events.Add("CtxExtra.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("CtxExtra.OnWillBeDeactivated");
    }

    public class Sculpt : EditorTool { }
    public class myTool : EditorTool { }
    public class brush : EditorTool { }

    public class ProbeReentrantTool : EditorTool
    {
        public static bool TriggerInActivated;
        public static bool TriggerInDeactivated;
        public static string CaughtInActivated = "none";
        public static string CaughtInDeactivated = "none";

        public override void OnActivated()
        {
            s_Events.Add("Reentrant.OnActivated");
            if (TriggerInActivated)
            {
                TriggerInActivated = false;
                try { ToolManager.SetActiveTool<ProbeGlobalToolA>(); CaughtInActivated = "no-throw"; }
                catch (Exception e) { CaughtInActivated = e.GetType().Name; }
            }
        }

        public override void OnWillBeDeactivated()
        {
            s_Events.Add("Reentrant.OnWillBeDeactivated");
            if (TriggerInDeactivated)
            {
                TriggerInDeactivated = false;
                try { ToolManager.SetActiveTool<ProbeGlobalToolA>(); CaughtInDeactivated = "no-throw"; }
                catch (Exception e) { CaughtInDeactivated = e.GetType().Name; }
            }
        }
    }

    [EditorTool("Probe/Comp Tool", typeof(BoxCollider))]
    public class ProbeComponentTool : EditorTool
    {
        public override void OnActivated() => s_Events.Add("CompTool.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("CompTool.OnWillBeDeactivated");
    }

    [EditorToolContext("Probe/Custom Context")]
    public class ProbeCustomContext : EditorToolContext
    {
        public override void OnActivated() => s_Events.Add("CustomCtx.OnActivated");
        public override void OnWillBeDeactivated() => s_Events.Add("CustomCtx.OnWillBeDeactivated");

        protected override Type GetEditorToolType(Tool tool)
        {
            if (tool == Tool.Move) return typeof(ProbeContextMoveTool);
            return base.GetEditorToolType(tool);
        }

        public override IEnumerable<Type> GetAdditionalToolTypes()
        {
            yield return typeof(ProbeContextExtraTool);
        }
    }

    [EditorToolContext("Probe/Null Move Context")]
    public class ProbeNullMoveContext : EditorToolContext
    {
        protected override Type GetEditorToolType(Tool tool)
        {
            if (tool == Tool.Move) return null;
            return base.GetEditorToolType(tool);
        }
    }

    [EditorToolContext("Probe/All Null Context")]
    public class ProbeAllNullContext : EditorToolContext
    {
        protected override Type GetEditorToolType(Tool tool) => null;
    }

    [EditorToolContext("Probe/Invalid Resolve Context")]
    public class ProbeInvalidResolveContext : EditorToolContext
    {
        protected override Type GetEditorToolType(Tool tool)
        {
            if (tool == Tool.Move) return typeof(string);
            if (tool == Tool.Rotate) return typeof(EditorTool);
            return base.GetEditorToolType(tool);
        }
    }

    public class ProbeReentrantContext : EditorToolContext
    {
        public static bool TriggerInActivated;
        public static bool TriggerInDeactivated;
        public static string CaughtInActivated = "none";
        public static string CaughtInDeactivated = "none";

        public override void OnActivated()
        {
            s_Events.Add("ReentrantCtx.OnActivated");
            if (TriggerInActivated)
            {
                TriggerInActivated = false;
                try { ToolManager.SetActiveContext<GameObjectToolContext>(); CaughtInActivated = "no-throw"; }
                catch (Exception e) { CaughtInActivated = e.GetType().Name; }
            }
        }

        public override void OnWillBeDeactivated()
        {
            s_Events.Add("ReentrantCtx.OnWillBeDeactivated");
            if (TriggerInDeactivated)
            {
                TriggerInDeactivated = false;
                try { ToolManager.SetActiveContext<GameObjectToolContext>(); CaughtInDeactivated = "no-throw"; }
                catch (Exception e) { CaughtInDeactivated = e.GetType().Name; }
            }
        }
    }

    [EditorToolContext("Probe/Comp Context", typeof(BoxCollider))]
    public class ProbeComponentContext : EditorToolContext { }

    public class ProbeUnattributedTool : EditorTool { }

    public class ProbeUnattributedToolContext : EditorToolContext { }

    [EditorTool("  Line1\nLine2///  ")]
    public class ProbeDirtyPathTool : EditorTool { }

    // ------------------------------------------------------------------ entrypoint

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORTOOLSMANAGER_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("probe.error", e.ToString()); }
        finally { Finish(output); }
    }

    static void Finish(string output)
    {
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static string Esc(string s) => s == null ? "null" : s
        .Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    static void Row(string key, string value)
    {
        s_Rows.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":\"").Append(Esc(value)).Append("\"}\n");
    }

    static void Row(string key, bool value) => Row(key, value ? "true" : "false");
    static void Row(string key, int value) => Row(key, value.ToString());

    static string Catch(Func<string> f)
    {
        try { return "ok:" + f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            var inner = tie.InnerException;
            return "ex:" + inner.GetType().Name + (inner is ArgumentException ae ? ":" + (ae.ParamName ?? "") : "");
        }
        catch (Exception e)
        {
            return "ex:" + e.GetType().Name + (e is ArgumentException ae ? ":" + (ae.ParamName ?? "") : "");
        }
    }

    static string TypeName(Type t) => t == null ? "null" : t.FullName;

    static void Record()
    {
        RecordAttributes();
        RecordToolAndContextBase();
        RecordToolManagerAndEvents();
        RecordContextSwitchingAndResolve();
        RecordSnapIntegration();
        RecordInternalHelpers();
        RecordLocalization();
    }

    // ------------------------------------------------------------------ 1. Attributes

    static void RecordAttributes()
    {
        Row("attr.defaultPriority", ToolAttribute.defaultPriority);

        var a1 = new EditorToolAttribute("My Tool");
        Row("attr.tool.1", $"{a1.displayName}|{TypeName(a1.targetType)}|{TypeName(a1.targetContext)}|{a1.toolPriority}|{TypeName(a1.variantGroup)}|{a1.variantPriority}");

        var a2 = new EditorToolAttribute("Comp Tool", typeof(BoxCollider));
        Row("attr.tool.2", $"{a2.displayName}|{TypeName(a2.targetType)}|{TypeName(a2.targetContext)}|{a2.toolPriority}|{TypeName(a2.variantGroup)}|{a2.variantPriority}");

        var a3 = new EditorToolAttribute("Ctx Tool", typeof(BoxCollider), typeof(ProbeCustomContext));
        Row("attr.tool.3", $"{a3.displayName}|{TypeName(a3.targetType)}|{TypeName(a3.targetContext)}|{a3.toolPriority}|{TypeName(a3.variantGroup)}|{a3.variantPriority}");

        var a4 = new EditorToolAttribute("Var Tool", null, typeof(ProbeCustomContext), typeof(ProbeVariantGroup));
        Row("attr.tool.4", $"{a4.displayName}|{TypeName(a4.targetType)}|{TypeName(a4.targetContext)}|{a4.toolPriority}|{TypeName(a4.variantGroup)}|{a4.variantPriority}");

        var a5 = new EditorToolAttribute("VarPrio Tool", null, typeof(ProbeCustomContext), 50, typeof(ProbeVariantGroup));
        Row("attr.tool.5", $"{a5.displayName}|{TypeName(a5.targetType)}|{TypeName(a5.targetContext)}|{a5.toolPriority}|{TypeName(a5.variantGroup)}|{a5.variantPriority}");

        var a6 = new EditorToolAttribute("Full Tool", typeof(Transform), typeof(ProbeCustomContext), 50, typeof(ProbeVariantGroup), 25);
        Row("attr.tool.6", $"{a6.displayName}|{TypeName(a6.targetType)}|{TypeName(a6.targetContext)}|{a6.toolPriority}|{TypeName(a6.variantGroup)}|{a6.variantPriority}");

        Row("attr.tool.bad_ctx", Catch(() => { _ = new EditorToolAttribute("Bad", null, typeof(string)); return "ok"; }));

        var cDef = new EditorToolContextAttribute();
        Row("attr.ctx.default", $"{cDef.displayName}|{TypeName(cDef.targetType)}|{TypeName(cDef.targetContext)}|{cDef.toolPriority}|{TypeName(cDef.variantGroup)}|{cDef.variantPriority}");

        var cExp = new EditorToolContextAttribute("My Ctx", typeof(BoxCollider));
        Row("attr.ctx.explicit", $"{cExp.displayName}|{TypeName(cExp.targetType)}|{TypeName(cExp.targetContext)}|{cExp.toolPriority}|{TypeName(cExp.variantGroup)}|{cExp.variantPriority}");

        var toolUsage = (AttributeUsageAttribute)Attribute.GetCustomAttribute(typeof(EditorToolAttribute), typeof(AttributeUsageAttribute));
        Row("attr.tool.usage", $"{toolUsage.ValidOn}|{toolUsage.AllowMultiple}|{toolUsage.Inherited}");

        var ctxUsage = (AttributeUsageAttribute)Attribute.GetCustomAttribute(typeof(EditorToolContextAttribute), typeof(AttributeUsageAttribute));
        Row("attr.ctx.usage", $"{ctxUsage.ValidOn}|{ctxUsage.AllowMultiple}|{ctxUsage.Inherited}");
    }

    // ------------------------------------------------------------------ 2. EditorTool & EditorToolContext base

    static void RecordToolAndContextBase()
    {
        var origSel = Selection.objects;
        var go1 = new GameObject("ProbeSel1");
        var go2 = new GameObject("ProbeSel2");
        var tool = ScriptableObject.CreateInstance<ProbeGlobalToolA>();
        var ctx = ScriptableObject.CreateInstance<ProbeCustomContext>();
        var rawCtx = ScriptableObject.CreateInstance<ProbeUnattributedToolContext>();
        var invalidCtx = ScriptableObject.CreateInstance<ProbeInvalidResolveContext>();
        try
        {
            Selection.objects = new Object[] { go1, go2 };
            Selection.activeObject = go1;

            var iconVal = typeof(EditorTool).GetProperty("toolbarIcon").GetValue(tool);
            Row("tool.defaults", $"{(iconVal == null ? "null" : "nonnull")}|{tool.gridSnapEnabled}|{tool.IsAvailable()}");
            Row("tool.target_sel", tool.target == go1);
            Row("tool.targets_sel_count", tool.targets.Count());

            var iEditorType = typeof(EditorTool).Assembly.GetType("UnityEditor.EditorTools.IEditor");
            var setTarget = iEditorType.GetMethod("SetTarget");
            var setTargets = iEditorType.GetMethod("SetTargets");
            setTarget.Invoke(tool, new object[] { go2 });
            setTargets.Invoke(tool, new object[] { new Object[] { go2 } });
            Row("tool.target_explicit", tool.target == go2);
            Row("tool.targets_explicit_count", tool.targets.Count());

            // Empty m_Targets falls back to Selection.objects.
            setTargets.Invoke(tool, new object[] { Array.Empty<Object>() });
            Row("tool.targets_empty_fallback_count", tool.targets.Count());

            // Same for EditorToolContext.
            Row("ctx.target_sel", ctx.target == go1);
            Row("ctx.targets_sel_count", ctx.targets.Count());
            setTarget.Invoke(ctx, new object[] { go2 });
            setTargets.Invoke(ctx, new object[] { new Object[] { go2 } });
            Row("ctx.target_explicit", ctx.target == go2);
            Row("ctx.targets_explicit_count", ctx.targets.Count());
            Row("ctx.default_additional_count", rawCtx.GetAdditionalToolTypes().Count());

            // ResolveTool mapping on default EditorToolContext.
            Row("ctx.resolve.none", TypeName(rawCtx.ResolveTool(Tool.None)));
            Row("ctx.resolve.view", TypeName(rawCtx.ResolveTool(Tool.View)));
            Row("ctx.resolve.custom", TypeName(rawCtx.ResolveTool(Tool.Custom)));
            Row("ctx.resolve.move", TypeName(rawCtx.ResolveTool(Tool.Move)));
            Row("ctx.resolve.rotate", TypeName(rawCtx.ResolveTool(Tool.Rotate)));
            Row("ctx.resolve.scale", TypeName(rawCtx.ResolveTool(Tool.Scale)));
            Row("ctx.resolve.rect", TypeName(rawCtx.ResolveTool(Tool.Rect)));
            Row("ctx.resolve.transform", TypeName(rawCtx.ResolveTool(Tool.Transform)));

            // Protected GetEditorToolType throws ArgumentException for View/Custom/None.
            var getEditorToolType = typeof(EditorToolContext).GetMethod("GetEditorToolType", k_AnyInstance);
            Row("ctx.getType.view", Catch(() => TypeName((Type)getEditorToolType.Invoke(rawCtx, new object[] { Tool.View }))));
            Row("ctx.getType.custom", Catch(() => TypeName((Type)getEditorToolType.Invoke(rawCtx, new object[] { Tool.Custom }))));
            Row("ctx.getType.none", Catch(() => TypeName((Type)getEditorToolType.Invoke(rawCtx, new object[] { Tool.None }))));

            // Invalid ResolveTool return types (non-EditorTool or abstract) log error and return null.
            Row("ctx.resolve.invalid_non_tool", TypeName(invalidCtx.ResolveTool(Tool.Move)));
            Row("ctx.resolve.invalid_abstract", TypeName(invalidCtx.ResolveTool(Tool.Rotate)));

            // Custom context resolves Move to ProbeContextMoveTool.
            Row("ctx.custom.resolve.move", TypeName(ctx.ResolveTool(Tool.Move)));
            Row("ctx.custom.resolve.rotate", TypeName(ctx.ResolveTool(Tool.Rotate)));
        }
        finally
        {
            Selection.objects = origSel;
            Object.DestroyImmediate(tool);
            Object.DestroyImmediate(ctx);
            Object.DestroyImmediate(rawCtx);
            Object.DestroyImmediate(invalidCtx);
            Object.DestroyImmediate(go1);
            Object.DestroyImmediate(go2);
        }
    }

    // ------------------------------------------------------------------ 3. ToolManager & obsolete EditorTools

    static void RecordToolManagerAndEvents()
    {
        var origTool = Tools.current;
        var origCtx = ToolManager.activeContextType;

        Action onToolChanging = () => s_Events.Add("TM.toolChanging");
        Action onToolChanged = () => s_Events.Add("TM.toolChanged");
        Action onCtxChanging = () => s_Events.Add("TM.ctxChanging");
        Action onCtxChanged = () => s_Events.Add("TM.ctxChanged");
#pragma warning disable 618
        Action onOldChanging = () => s_Events.Add("Old.toolChanging");
        Action onOldChanged = () => s_Events.Add("Old.toolChanged");
#pragma warning restore 618

        ToolManager.activeToolChanging += onToolChanging;
        ToolManager.activeToolChanged += onToolChanged;
        ToolManager.activeContextChanging += onCtxChanging;
        ToolManager.activeContextChanged += onCtxChanged;
#pragma warning disable 618
        EditorTools.activeToolChanging += onOldChanging;
        EditorTools.activeToolChanged += onOldChanged;
#pragma warning restore 618

        try
        {
            ToolManager.SetActiveContext<GameObjectToolContext>();
            Tools.current = Tool.Move;
            s_Events.Clear();

            // Switch Move -> ProbeGlobalToolA: exact event & callback order.
            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            Row("tm.setA.events", string.Join(",", s_Events));
            Row("tm.setA.state", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");
#pragma warning disable 618
            Row("tm.setA.old_type", TypeName(EditorTools.activeToolType));
#pragma warning restore 618

            // Re-setting same tool is a no-op.
            s_Events.Clear();
            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            Row("tm.setA.again_events", s_Events.Count);

            // Switch A -> B: A.OnWillBeDeactivated runs before B.OnActivated.
            s_Events.Clear();
            ToolManager.SetActiveTool(typeof(ProbeGlobalToolB));
            Row("tm.setB.events", string.Join(",", s_Events));
            Row("tm.setB.state", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // IsActiveTool with singleton instance vs another instance.
            var managerType = typeof(ToolManager).Assembly.GetType("UnityEditor.EditorTools.EditorToolManager");
            var getActiveTool = managerType.GetMethod("GetActiveTool", k_AnyStatic);
            var activeInst = (EditorTool)getActiveTool.Invoke(null, null);
            var otherInst = ScriptableObject.CreateInstance<ProbeGlobalToolB>();
            try
            {
                Row("tm.isActive.true", ToolManager.IsActiveTool(activeInst));
                Row("tm.isActive.false", ToolManager.IsActiveTool(otherInst));
#pragma warning disable 618
                Row("old.isActive.true", EditorTools.IsActiveTool(activeInst));
                Row("old.isActive.false", EditorTools.IsActiveTool(otherInst));
#pragma warning restore 618
            }
            finally { Object.DestroyImmediate(otherInst); }

            // SetActiveTool((EditorTool)null) -> NoneTool.
            ToolManager.SetActiveTool((EditorTool)null);
            Row("tm.setNullTool.state", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // Invalid SetActiveTool(Type) calls.
            Row("tm.setType.abstract", Catch(() => { ToolManager.SetActiveTool(typeof(EditorTool)); return "ok"; }));
            Row("tm.setType.nonTool", Catch(() => { ToolManager.SetActiveTool(typeof(string)); return "ok"; }));
            Row("tm.setType.null", Catch(() => { ToolManager.SetActiveTool((Type)null); return "ok"; }));

            // RestorePreviousTool & RestorePreviousPersistentTool sequence.
            Tools.current = Tool.Rotate;
            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            ToolManager.RestorePreviousTool();
            Row("tm.restorePrev.after_rotate_A", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // Move -> A -> B: previousTool is Custom (A), lastBuiltinTool is Move.
            Tools.current = Tool.Move;
            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            ToolManager.SetActiveTool<ProbeGlobalToolB>();
            ToolManager.RestorePreviousTool();
            Row("tm.restorePrev.after_move_A_B", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");
            ToolManager.RestorePreviousPersistentTool();
            Row("tm.restorePersist.after_move_A_B", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // Tools.current = Tool.Custom restores lastCustomTool (which is now ProbeGlobalToolA!).
            Tools.current = Tool.Custom;
            Row("tm.tools_custom_restores_last", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // Variant group: switching between B and B2 in same variantGroup does not overwrite previousTool.
            Tools.current = Tool.Scale;
            ToolManager.SetActiveTool<ProbeGlobalToolB>();
            ToolManager.SetActiveTool<ProbeGlobalToolB2>();
            ToolManager.RestorePreviousTool();
            Row("tm.variant_same_group_restore", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // View & None are not recorded as previousTool.
            Tools.current = Tool.Rect;
            Tools.current = Tool.View;
            ToolManager.RestorePreviousTool();
            Row("tm.restorePrev.after_view", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            // Obsolete EditorTools.SetActiveTool / RestorePreviousTool / RestorePreviousPersistentTool.
#pragma warning disable 618
            Tools.current = Tool.Rotate;
            EditorTools.SetActiveTool<ProbeGlobalToolA>();
            EditorTools.SetActiveTool<ProbeGlobalToolB>();
            EditorTools.RestorePreviousPersistentTool();
            Row("old.restorePersist_calls_restorePrev", $"{Tools.current}|{TypeName(EditorTools.activeToolType)}");
            EditorTools.RestorePreviousTool();
            Row("old.restorePrev", $"{Tools.current}|{TypeName(EditorTools.activeToolType)}");
#pragma warning restore 618

            // Reentrancy guards in EditorTool.OnActivated and OnWillBeDeactivated.
            Tools.current = Tool.Move;
            ProbeReentrantTool.TriggerInActivated = true;
            ProbeReentrantTool.CaughtInActivated = "none";
            ToolManager.SetActiveTool<ProbeReentrantTool>();
            Row("tm.reentrant.onActivated", ProbeReentrantTool.CaughtInActivated);
            // Guard was popped, so switching away succeeds.
            ProbeReentrantTool.TriggerInDeactivated = true;
            ProbeReentrantTool.CaughtInDeactivated = "none";
            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            Row("tm.reentrant.onDeactivated", ProbeReentrantTool.CaughtInDeactivated);
            Row("tm.reentrant.after_deact_type", TypeName(ToolManager.activeToolType));

            // Component tool without matching selection throws InvalidOperationException.
            Selection.objects = Array.Empty<Object>();
            Row("tm.compTool.no_sel", Catch(() => { ToolManager.SetActiveTool(typeof(ProbeComponentTool)); return "ok"; }));
            Row("tm.compCtx.no_sel", Catch(() => { ToolManager.SetActiveContext(typeof(ProbeComponentContext)); return "ok"; }));

            // Component tool with BoxCollider selected in batch mode (measure before & after ForceTrackerRebuild).
            var boxGo = new GameObject("ProbeBox");
            boxGo.AddComponent<BoxCollider>();
            try
            {
                Selection.activeGameObject = boxGo;
                Row("tm.compTool.sel_before_rebuild", Catch(() => { ToolManager.SetActiveTool(typeof(ProbeComponentTool)); return TypeName(ToolManager.activeToolType); }));
                var forceRebuild = managerType.GetMethod("ForceTrackerRebuild", k_AnyStatic);
                forceRebuild.Invoke(null, null);
                Row("tm.compTool.sel_after_rebuild", Catch(() => { ToolManager.SetActiveTool(typeof(ProbeComponentTool)); return TypeName(ToolManager.activeToolType); }));
                Row("tm.compCtx.sel_after_rebuild", Catch(() => { ToolManager.SetActiveContext(typeof(ProbeComponentContext)); return TypeName(ToolManager.activeContextType); }));
            }
            finally
            {
                Selection.objects = Array.Empty<Object>();
                Object.DestroyImmediate(boxGo);
            }

            // RefreshAvailableTools doesn't throw in batch mode.
            Row("tm.refresh", Catch(() => { ToolManager.RefreshAvailableTools(); return "ok"; }));
        }
        finally
        {
            ToolManager.activeToolChanging -= onToolChanging;
            ToolManager.activeToolChanged -= onToolChanged;
            ToolManager.activeContextChanging -= onCtxChanging;
            ToolManager.activeContextChanged -= onCtxChanged;
#pragma warning disable 618
            EditorTools.activeToolChanging -= onOldChanging;
            EditorTools.activeToolChanged -= onOldChanged;
#pragma warning restore 618
            ToolManager.SetActiveContext(origCtx);
            Tools.current = origTool;
        }
    }

    // ------------------------------------------------------------------ 4. Context switching & resolve

    static void RecordContextSwitchingAndResolve()
    {
        var origTool = Tools.current;
        var origCtx = ToolManager.activeContextType;

        Action onToolChanging = () => s_Events.Add("TM.toolChanging");
        Action onToolChanged = () => s_Events.Add("TM.toolChanged");
        Action onCtxChanging = () => s_Events.Add("TM.ctxChanging");
        Action onCtxChanged = () => s_Events.Add("TM.ctxChanged");

        ToolManager.activeToolChanging += onToolChanging;
        ToolManager.activeToolChanged += onToolChanged;
        ToolManager.activeContextChanging += onCtxChanging;
        ToolManager.activeContextChanged += onCtxChanged;

        try
        {
            ToolManager.SetActiveContext<GameObjectToolContext>();
            Tools.current = Tool.Move;
            s_Events.Clear();

            // Switching context while Move is active resolves Move to ProbeContextMoveTool.
            ToolManager.SetActiveContext<ProbeCustomContext>();
            Row("ctx.switch_move.events", string.Join(",", s_Events));
            Row("ctx.switch_move.state", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");

            // IsActiveContext check.
            var managerType = typeof(ToolManager).Assembly.GetType("UnityEditor.EditorTools.EditorToolManager");
            var activeCtxProp = managerType.GetProperty("activeToolContext", k_AnyStatic);
            var curCtx = (EditorToolContext)activeCtxProp.GetValue(null);
            var otherCtx = ScriptableObject.CreateInstance<ProbeCustomContext>();
            try
            {
                Row("ctx.isActive.true", ToolManager.IsActiveContext(curCtx));
                Row("ctx.isActive.false", ToolManager.IsActiveContext(otherCtx));
            }
            finally { Object.DestroyImmediate(otherCtx); }

            // Re-setting same context is a no-op.
            s_Events.Clear();
            ToolManager.SetActiveContext<ProbeCustomContext>();
            Row("ctx.switch_same.events", s_Events.Count);

            // SetActiveContext(null) returns to GameObjectToolContext and resolves Move back to MoveTool.
            s_Events.Clear();
            ToolManager.SetActiveContext(null);
            Row("ctx.switch_null.events", string.Join(",", s_Events));
            Row("ctx.switch_null.state", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");

            // Additional context tool behavior when returning to GameObjectToolContext.
            Tools.current = Tool.Move;
            ToolManager.SetActiveContext<ProbeCustomContext>();
            var mgrType = typeof(ToolManager).Assembly.GetType("UnityEditor.EditorTools.EditorToolManager");
            var addlCache = mgrType.GetField("additionalContextToolTypesCache", k_AnyStatic).GetValue(null) as IEnumerable<Type>;
            Row("ctx.additional_cache_contains_extra", addlCache != null && addlCache.Contains(typeof(ProbeContextExtraTool)));
            ToolManager.SetActiveTool<ProbeContextExtraTool>();
            Row("ctx.additional_active", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}");
            ToolManager.SetActiveContext(null);
            Row("ctx.additional_after_exit", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");

            // Switching to ProbeNullMoveContext while Move is active falls through to RotateTool.
            Tools.current = Tool.Move;
            ToolManager.SetActiveContext<ProbeNullMoveContext>();
            Row("ctx.null_move_fallback", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");

            // Switching to ProbeAllNullContext while Move/Rotate is active falls back to NoneTool.
            ToolManager.SetActiveContext<ProbeAllNullContext>();
            Row("ctx.all_null_fallback", $"{Tools.current}|{TypeName(ToolManager.activeToolType)}|{TypeName(ToolManager.activeContextType)}");

            // Invalid SetActiveContext arguments.
            Row("ctx.set.abstract", Catch(() => { ToolManager.SetActiveContext(typeof(EditorToolContext)); return "ok"; }));
            Row("ctx.set.nonCtx", Catch(() => { ToolManager.SetActiveContext(typeof(string)); return "ok"; }));

            // Reentrant SetActiveContext in OnActivated / OnWillBeDeactivated.
            ToolManager.SetActiveContext<GameObjectToolContext>();
            ProbeReentrantContext.TriggerInActivated = true;
            ProbeReentrantContext.CaughtInActivated = "none";
            ToolManager.SetActiveContext<ProbeReentrantContext>();
            Row("ctx.reentrant.onActivated", ProbeReentrantContext.CaughtInActivated);

            ProbeReentrantContext.TriggerInDeactivated = true;
            ProbeReentrantContext.CaughtInDeactivated = "none";
            ToolManager.SetActiveContext<GameObjectToolContext>();
            Row("ctx.reentrant.onDeactivated", ProbeReentrantContext.CaughtInDeactivated);
            Row("ctx.reentrant.after_deact_ctx", TypeName(ToolManager.activeContextType));
        }
        finally
        {
            ToolManager.activeToolChanging -= onToolChanging;
            ToolManager.activeToolChanged -= onToolChanged;
            ToolManager.activeContextChanging -= onCtxChanging;
            ToolManager.activeContextChanged -= onCtxChanged;
            ToolManager.SetActiveContext(origCtx);
            Tools.current = origTool;
        }
    }

    // ------------------------------------------------------------------ 5. EditorSnapSettings integration

    static void RecordSnapIntegration()
    {
        var origTool = Tools.current;
        var origPivot = Tools.pivotRotation;
        var origSnap = EditorSnapSettings.snapEnabled;
        var origGrid = EditorSnapSettings.gridSnapEnabled;
        var activeToolSnapProp = typeof(EditorSnapSettings).GetProperty("activeToolGridSnapEnabled", k_AnyStatic);
        try
        {
            EditorSnapSettings.snapEnabled = true;
            EditorSnapSettings.gridSnapEnabled = true;
            Tools.pivotRotation = PivotRotation.Local;

            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            Row("snap.custom_false", $"{(bool)activeToolSnapProp.GetValue(null)}|{EditorSnapSettings.gridSnapActive}");

            ToolManager.SetActiveTool<ProbeGlobalToolB>();
            Row("snap.custom_true", $"{(bool)activeToolSnapProp.GetValue(null)}|{EditorSnapSettings.gridSnapActive}");
        }
        finally
        {
            Tools.current = origTool;
            Tools.pivotRotation = origPivot;
            EditorSnapSettings.snapEnabled = origSnap;
            EditorSnapSettings.gridSnapEnabled = origGrid;
        }
    }

    // ------------------------------------------------------------------ 6. Internal helpers

    static void RecordInternalHelpers()
    {
        var asm = typeof(ToolManager).Assembly;
        var util = asm.GetType("UnityEditor.EditorTools.EditorToolUtility");
        var mgr = asm.GetType("UnityEditor.EditorTools.EditorToolManager");

        string CallStr(string name, params object[] args)
        {
            var types = args.Select(a => a.GetType()).ToArray();
            var m = util.GetMethod(name, k_AnyStatic, null, types, null);
            return (string)m.Invoke(null, args);
        }

        Row("util.sanitize.1", CallStr("SanitizeToolPath", "  Foo/Bar///  "));
        Row("util.sanitize.2", CallStr("SanitizeToolPath", "Line1\nLine2\rLine3/ "));
        Row("util.nameFromPath.1", CallStr("GetNameFromToolPath", "A/B/Leaf"));
        Row("util.nameFromPath.2", CallStr("GetNameFromToolPath", "NoSlash"));
        Row("util.menuPath.attr", CallStr("GetToolMenuPath", typeof(ProbeGlobalToolA)));
        Row("util.menuPath.dirty", CallStr("GetToolMenuPath", typeof(ProbeDirtyPathTool)));
        Row("util.menuPath.unattr_tool", CallStr("GetToolMenuPath", typeof(ProbeUnattributedTool)));
        Row("util.menuPath.unattr_ctx", CallStr("GetToolMenuPath", typeof(ProbeUnattributedToolContext)));
        Row("util.toolName.attr", CallStr("GetToolName", typeof(ProbeGlobalToolA)));
        Row("util.toolName.unattr_ctx", CallStr("GetToolName", typeof(ProbeUnattributedToolContext)));

        var isCompEd = util.GetMethod("IsComponentEditor", k_AnyStatic);
        Row("util.isCompEditor.global", (bool)isCompEd.Invoke(null, new object[] { typeof(ProbeGlobalToolA) }));
        Row("util.isCompEditor.compTool", (bool)isCompEd.Invoke(null, new object[] { typeof(ProbeComponentTool) }));
        Row("util.isCompEditor.compCtx", (bool)isCompEd.Invoke(null, new object[] { typeof(ProbeComponentContext) }));
        Row("util.isCompEditor.unattr", (bool)isCompEd.Invoke(null, new object[] { typeof(ProbeUnattributedTool) }));

        var isCompTool = util.GetMethod("IsComponentTool", k_AnyStatic);
        Row("util.isCompTool.global", (bool)isCompTool.Invoke(null, new object[] { typeof(ProbeGlobalToolA) }));
        Row("util.isCompTool.comp", (bool)isCompTool.Invoke(null, new object[] { typeof(ProbeComponentTool) }));

        var isManip = util.GetMethod("IsManipulationTool", k_AnyStatic);
        Row("util.isManip", string.Join(",", new[] { Tool.None, Tool.View, Tool.Move, Tool.Rotate, Tool.Scale, Tool.Rect, Tool.Transform, Tool.Custom }
            .Select(t => (bool)isManip.Invoke(null, new object[] { t }) ? "1" : "0")));

        // Metadata & variants for ProbeGlobalToolB / B2.
        var getMeta = util.GetMethod("GetMetaData", k_AnyStatic);
        var metaB = getMeta.Invoke(null, new object[] { typeof(ProbeGlobalToolB) });
        var metaType = metaB.GetType();
        Row("util.metaB", $"{TypeName((Type)metaType.GetProperty("editor").GetValue(metaB))}|{TypeName((Type)metaType.GetProperty("variantGroup").GetValue(metaB))}|{(int)metaType.GetProperty("priority").GetValue(metaB)}|{(int)metaType.GetProperty("variantPriority").GetValue(metaB)}");

        var getVariants = util.GetMethod("GetEditorsForVariant", k_AnyStatic);
        var variantsObj = (System.Collections.IEnumerable)getVariants.Invoke(null, new object[] { metaB });
        var variantNames = new List<string>();
        foreach (var v in variantsObj)
            variantNames.Add(TypeName((Type)metaType.GetProperty("editor").GetValue(v)));
        variantNames.Sort(StringComparer.Ordinal);
        Row("util.variantsB", string.Join(",", variantNames));

        // ToolVariantPrefs set/get & serialization round-trip into a fresh instance.
        var prefsType = asm.GetType("UnityEditor.EditorTools.ToolVariantPrefs");
        var prefs = Activator.CreateInstance(prefsType);
        prefsType.GetMethod("SetPreferredVariant").Invoke(prefs, new object[] { typeof(ProbeVariantGroup), typeof(ProbeGlobalToolB2) });
        Row("prefs.get", TypeName((Type)prefsType.GetMethod("GetPreferredVariant").Invoke(prefs, new object[] { typeof(ProbeVariantGroup) })));
        Row("prefs.missing", TypeName((Type)prefsType.GetMethod("GetPreferredVariant").Invoke(prefs, new object[] { typeof(string) })));
        prefsType.GetMethod("OnBeforeSerialize").Invoke(prefs, null);
        var freshPrefs = Activator.CreateInstance(prefsType);
        var keysField = prefsType.GetField("m_Keys", k_AnyInstance);
        var valsField = prefsType.GetField("m_Values", k_AnyInstance);
        keysField.SetValue(freshPrefs, keysField.GetValue(prefs));
        valsField.SetValue(freshPrefs, valsField.GetValue(prefs));
        prefsType.GetMethod("OnAfterDeserialize").Invoke(freshPrefs, null);
        Row("prefs.roundtrip", TypeName((Type)prefsType.GetMethod("GetPreferredVariant").Invoke(freshPrefs, new object[] { typeof(ProbeVariantGroup) })));

        // GameObjectToolContext registration, CycleToolContexts, ExitToolContext, ToolShortcutContext, GetIcon/GetToolbarIcon, ActiveEditorTracker.fallbackTracker.
        var availGlobalCtxs = (System.Collections.IEnumerable)util.GetProperty("availableGlobalToolContexts", k_AnyStatic).GetValue(null);
        bool hasGoCtx = false;
        foreach (var assoc in availGlobalCtxs)
            if ((Type)assoc.GetType().GetProperty("editor").GetValue(assoc) == typeof(GameObjectToolContext))
                hasGoCtx = true;
        Row("util.globalCtxs.has_gameObject", hasGoCtx);
        Row("util.toolContextsInProject.gte2", (int)util.GetProperty("toolContextsInProject", k_AnyStatic).GetValue(null) >= 2);

        var shortcutCtxType = asm.GetType("UnityEditor.EditorTools.ToolShortcutContext");
        var shortcutCtx = Activator.CreateInstance(shortcutCtxType);
        Row("shortcutCtx.active.batch", (bool)shortcutCtxType.GetProperty("active").GetValue(shortcutCtx));

        var fallbackTracker = typeof(ActiveEditorTracker).GetProperty("fallbackTracker", k_AnyStatic).GetValue(null);
        Row("tracker.fallback_nonnull", fallbackTracker != null);

        string DescribeGuiContent(object gc)
        {
            if (gc == null) return "null";
            var t = gc.GetType();
            var text = (string)t.GetProperty("text").GetValue(gc) ?? "";
            var tooltip = (string)t.GetProperty("tooltip").GetValue(gc) ?? "";
            var hasImg = t.GetProperty("image").GetValue(gc) != null;
            return $"{text}|{tooltip}|{hasImg}";
        }
        var getIcon = util.GetMethod("GetIcon", k_AnyStatic);
        Row("util.icon.sculpt", DescribeGuiContent(getIcon.Invoke(null, new object[] { typeof(Sculpt), false })));
        Row("util.icon.myTool", DescribeGuiContent(getIcon.Invoke(null, new object[] { typeof(myTool), false })));
        Row("util.icon.brush", DescribeGuiContent(getIcon.Invoke(null, new object[] { typeof(brush), false })));
        Row("util.icon.globalA", DescribeGuiContent(getIcon.Invoke(null, new object[] { typeof(ProbeGlobalToolA), false })));
        Row("util.icon.goCtx", DescribeGuiContent(getIcon.Invoke(null, new object[] { typeof(GameObjectToolContext), false })));

        var getToolbarIcon = util.GetMethod("GetToolbarIcon", k_AnyStatic).MakeGenericMethod(typeof(EditorTool));
        var moveInst = mgr.GetMethod("GetSingleton", k_AnyStatic, null, new[] { typeof(Type) }, null)
            .Invoke(null, new object[] { asm.GetType("UnityEditor.MoveTool") });
        Row("util.toolbarIcon.move", DescribeGuiContent(getToolbarIcon.Invoke(null, new object[] { moveInst })));
        Row("util.toolbarIcon.null", DescribeGuiContent(getToolbarIcon.Invoke(null, new object[] { null })));

        // EditorToolManager.TryPopToolState & ToolManager.CycleToolContexts / ExitToolContext.
        var origTool = Tools.current;
        var origCtx = ToolManager.activeContextType;
        try
        {
            var cycleMethod = typeof(ToolManager).GetMethod("CycleToolContexts", k_AnyStatic);
            var exitMethod = typeof(ToolManager).GetMethod("ExitToolContext", k_AnyStatic);
            ToolManager.SetActiveContext<GameObjectToolContext>();
            cycleMethod.Invoke(null, null);
            Row("tm.cycle.leaves_go", ToolManager.activeContextType != typeof(GameObjectToolContext));
            exitMethod.Invoke(null, null);
            Row("tm.exit.returns_go", ToolManager.activeContextType == typeof(GameObjectToolContext));

            var tryPop = mgr.GetMethod("TryPopToolState", k_AnyStatic);
            ToolManager.SetActiveContext<GameObjectToolContext>();
            Tools.current = Tool.Move;
            Row("mgr.tryPop.move_go", (bool)tryPop.Invoke(null, null));

            ToolManager.SetActiveTool<ProbeGlobalToolA>();
            Row("mgr.tryPop.custom_to_move", $"{(bool)tryPop.Invoke(null, null)}|{Tools.current}|{TypeName(ToolManager.activeToolType)}");

            ToolManager.SetActiveContext<ProbeCustomContext>();
            Row("mgr.tryPop.customCtx_to_go", $"{(bool)tryPop.Invoke(null, null)}|{TypeName(ToolManager.activeContextType)}|{TypeName(ToolManager.activeToolType)}");

            Tools.current = Tool.View;
            Row("mgr.tryPop.view", (bool)tryPop.Invoke(null, null));
        }
        finally
        {
            ToolManager.SetActiveContext(origCtx);
            Tools.current = origTool;
        }
    }

    // ------------------------------------------------------------------ 7. L10n & LocalizationAttribute

    static void RecordLocalization()
    {
        var locAttrDefault = new LocalizationAttribute();
        var locGroupProp = typeof(LocalizationAttribute).GetProperty("locGroupName", k_AnyInstance);
        Row("loc.attr.default", (string)locGroupProp.GetValue(locAttrDefault) ?? "null");

        var locAttrNamed = new LocalizationAttribute("NamedGroup");
        Row("loc.attr.named", (string)locGroupProp.GetValue(locAttrNamed) ?? "null");

        var getGroupName = typeof(L10n).GetMethod("GetGroupName", k_AnyStatic);
        Row("l10n.group.null", (string)getGroupName.Invoke(null, new object[] { null }) ?? "null");
        Row("l10n.group.noAttr", (string)getGroupName.Invoke(null, new object[] { typeof(string).Assembly }) ?? "null");
        Row("l10n.group.explicit", (string)getGroupName.Invoke(null, new object[] { typeof(LocExplicitMarker).Assembly }) ?? "null");
        Row("l10n.group.defaultName", (string)getGroupName.Invoke(null, new object[] { typeof(LocDefaultMarker).Assembly }) ?? "null");

        var trObj = typeof(L10n).GetMethod("Tr", k_AnyStatic, null, new[] { typeof(string), typeof(object) }, null);
        var trAsm = typeof(L10n).GetMethod("Tr", k_AnyStatic, null, new[] { typeof(string), typeof(Assembly) }, null);
        var clearCache = typeof(L10n).GetMethod("ClearCache", k_AnyStatic);

        Row("l10n.trObj.plain", (string)trObj.Invoke(null, new object[] { "Hello", new object() }) ?? "null");
        Row("l10n.trObj.nullCtx", (string)trObj.Invoke(null, new object[] { "Hello", null }) ?? "null");
        Row("l10n.trObj.nullStr", (string)trObj.Invoke(null, new object[] { null, new object() }) ?? "null");
        Row("l10n.trAsm.plain", (string)trAsm.Invoke(null, new object[] { "World", typeof(LocExplicitMarker).Assembly }) ?? "null");
        Row("l10n.trAsm.nullAsm", (string)trAsm.Invoke(null, new object[] { "World", null }) ?? "null");
        Row("l10n.trAsm.empty", (string)trAsm.Invoke(null, new object[] { "", typeof(LocExplicitMarker).Assembly }) ?? "null");
        Row("l10n.clearCache", Catch(() => { clearCache.Invoke(null, null); return "ok"; }));
    }
}
#endif
