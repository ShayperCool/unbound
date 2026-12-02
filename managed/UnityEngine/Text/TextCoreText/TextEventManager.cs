using System.Runtime.Loader;
using Unbound.Runtime;

namespace UnityEngine.TextCore.Text
{
    /// <summary>
    /// Global TextCore event bus notifying text assets and components of property/resource changes
    /// (Scripting API 6000.0 <c>TextEventManager</c>; measured on Unity 6000.0.71f1 in
    /// <c>tests/projects/textcoreevents</c> <c>textevents.*</c>).
    /// </summary>
    public static partial class TextEventManager
    {
        public static readonly FastAction<bool, Material> MATERIAL_PROPERTY_EVENT = new FastAction<bool, Material>();
        public static readonly FastAction<bool, Object> FONT_PROPERTY_EVENT = new FastAction<bool, Object>();
        public static readonly FastAction<bool, Object> SPRITE_ASSET_PROPERTY_EVENT = new FastAction<bool, Object>();
        public static readonly FastAction<bool, Object> TEXTMESHPRO_PROPERTY_EVENT = new FastAction<bool, Object>();
        public static readonly FastAction<GameObject, Material, Material> DRAG_AND_DROP_MATERIAL_EVENT = new FastAction<GameObject, Material, Material>();
        public static readonly FastAction<bool> TEXT_STYLE_PROPERTY_EVENT = new FastAction<bool>();
        public static readonly FastAction<Object> COLOR_GRADIENT_PROPERTY_EVENT = new FastAction<Object>();
        public static readonly FastAction TMP_SETTINGS_PROPERTY_EVENT = new FastAction();
        public static readonly FastAction RESOURCE_LOAD_EVENT = new FastAction();
        public static readonly FastAction<bool, Object> TEXTMESHPRO_UGUI_PROPERTY_EVENT = new FastAction<bool, Object>();
        public static readonly FastAction OnPreRenderObject_Event = new FastAction();
        public static readonly FastAction<Object> TEXT_CHANGED_EVENT = new FastAction<Object>();

        public static void ON_PRE_RENDER_OBJECT_CHANGED()
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_PRE_RENDER_OBJECT_CHANGED"); return; }
            OnPreRenderObject_Event.Call();
        }

        public static void ON_MATERIAL_PROPERTY_CHANGED(bool isChanged, Material mat)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_MATERIAL_PROPERTY_CHANGED"); return; }
            MATERIAL_PROPERTY_EVENT.Call(isChanged, mat);
        }

        public static void ON_FONT_PROPERTY_CHANGED(bool isChanged, Object font)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_FONT_PROPERTY_CHANGED"); return; }
            FONT_PROPERTY_EVENT.Call(isChanged, font);
        }

        public static void ON_SPRITE_ASSET_PROPERTY_CHANGED(bool isChanged, Object obj)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_SPRITE_ASSET_PROPERTY_CHANGED"); return; }
            SPRITE_ASSET_PROPERTY_EVENT.Call(isChanged, obj);
        }

        public static void ON_TEXTMESHPRO_PROPERTY_CHANGED(bool isChanged, Object obj)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_TEXTMESHPRO_PROPERTY_CHANGED"); return; }
            TEXTMESHPRO_PROPERTY_EVENT.Call(isChanged, obj);
        }

        public static void ON_DRAG_AND_DROP_MATERIAL_CHANGED(GameObject sender, Material currentMaterial, Material newMaterial)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_DRAG_AND_DROP_MATERIAL_CHANGED"); return; }
            DRAG_AND_DROP_MATERIAL_EVENT.Call(sender, currentMaterial, newMaterial);
        }

        public static void ON_TEXT_STYLE_PROPERTY_CHANGED(bool isChanged)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_TEXT_STYLE_PROPERTY_CHANGED"); return; }
            TEXT_STYLE_PROPERTY_EVENT.Call(isChanged);
        }

        public static void ON_COLOR_GRADIENT_PROPERTY_CHANGED(Object gradient)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_COLOR_GRADIENT_PROPERTY_CHANGED"); return; }
            COLOR_GRADIENT_PROPERTY_EVENT.Call(gradient);
        }

        public static void ON_TEXT_CHANGED(Object obj)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_TEXT_CHANGED"); return; }
            TEXT_CHANGED_EVENT.Call(obj);
        }

        public static void ON_TMP_SETTINGS_CHANGED()
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_TMP_SETTINGS_CHANGED"); return; }
            TMP_SETTINGS_PROPERTY_EVENT.Call();
        }

        public static void ON_RESOURCES_LOADED()
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_RESOURCES_LOADED"); return; }
            RESOURCE_LOAD_EVENT.Call();
        }

        public static void ON_TEXTMESHPRO_UGUI_PROPERTY_CHANGED(bool isChanged, Object obj)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.TextEventManager.ON_TEXTMESHPRO_UGUI_PROPERTY_CHANGED"); return; }
            TEXTMESHPRO_UGUI_PROPERTY_EVENT.Call(isChanged, obj);
        }

        internal static void RemoveDomainDelegates(AssemblyLoadContext oldContext)
        {
            MATERIAL_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            FONT_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            SPRITE_ASSET_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            TEXTMESHPRO_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            DRAG_AND_DROP_MATERIAL_EVENT.RemoveDomainDelegates(oldContext);
            TEXT_STYLE_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            COLOR_GRADIENT_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            TMP_SETTINGS_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            RESOURCE_LOAD_EVENT.RemoveDomainDelegates(oldContext);
            TEXTMESHPRO_UGUI_PROPERTY_EVENT.RemoveDomainDelegates(oldContext);
            OnPreRenderObject_Event.RemoveDomainDelegates(oldContext);
            TEXT_CHANGED_EVENT.RemoveDomainDelegates(oldContext);
        }
    }
}
