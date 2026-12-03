namespace Probe.Cons
{
    public static class ConsumerAsmMarker
    {
        public static int Get() => Probe.Rt.RuntimeAsmMarker.Value + 1;
    }
}
