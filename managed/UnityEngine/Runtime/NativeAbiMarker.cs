using System.Reflection;

[assembly: AssemblyMetadata("Unbound.PlaybackAbi", Unbound.Runtime.NativeAbiMarker.Value)]

namespace Unbound.Runtime
{
    /// <summary>
    /// Compile-time ASCII ABI fingerprint embedded into <c>UnityEngine.CoreModule.dll</c> metadata
    /// so <c>tools/release/package.py</c> can verify that staged native staticlibs
    /// (<c>libunbound_ios.a</c>) and managed assemblies agree on every native/managed bridge API
    /// version at package time instead of failing at device/simulator boot.
    /// </summary>
    internal static class NativeAbiMarker
    {
        internal const string Value =
            "UNBOUND_PLAYBACK_ABI_V1:jobs=1;world=4;render_world=11;particle=5;particle_mesh=2;skinning=2;END";

        internal static string ExpectedFromConstants() =>
            $"UNBOUND_PLAYBACK_ABI_V1:jobs={Unbound.Runtime.Jobs.JobsApi.CurrentVersion};world={WorldApi.CurrentVersion};render_world={RenderWorldApi.CurrentVersion};particle={ParticleApi.CurrentVersion};particle_mesh={ParticleMeshApi.CurrentVersion};skinning={SkinningApi.CurrentVersion};END";
    }
}
