using System;

namespace UnityEditor
{
    internal partial class TextureImporterInspector : AssetImporters.AssetImporterEditor
    {
        public static string s_DefaultPlatformName = TextureImporterPlatformSettings.DefaultPlatformName;

        [Unbound.Stub]
        public TextureImporterInspector() =>
            Unbound.Runtime.Stubs.NotImplemented("UnityEditor.TextureImporterInspector.ctor");

        internal override void PostSerializedObjectCreation()
        {
            base.PostSerializedObjectCreation();
            // Unity 6000.0 TextureImporterInspector.PostSerializedObjectCreation -> Initialize -> BuildTargetList
            // dereferences targets, throwing NullReferenceException on a targetless inspector (defaultstate).
            if (targets == null)
                throw new NullReferenceException("Object reference not set to an instance of an object");
        }
    }
}
