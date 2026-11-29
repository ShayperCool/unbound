using System.Collections.Generic;
using System.Globalization;
using UnityEngine;
using Object = UnityEngine.Object;

public sealed class CoreUtilsReceiver : MonoBehaviour
{
    public static readonly List<string> Calls = new List<string>();
    public void Ping() => Calls.Add(name + ".Ping");
    public void TakeInt(int v) => Calls.Add(name + ".TakeInt:" + v);
    public void TakeFloat(float v) => Calls.Add(name + ".TakeFloat:" + v.ToString("R", CultureInfo.InvariantCulture));
    public void TakeBool(bool v) => Calls.Add(name + ".TakeBool:" + v);
    public void TakeString(string v) => Calls.Add(name + ".TakeString:" + (v ?? "<null>"));
    public void TakeObject(Object v) => Calls.Add(name + ".TakeObject:" + (v != null ? v.name : "<null>"));
    public void TakeTransform(Transform v) => Calls.Add(name + ".TakeTransform:" + (v != null ? v.name : "<null>"));
    public void Pair(int a, string b) => Calls.Add(name + ".Pair:" + a + ":" + (b ?? "<null>"));
    public void Triple(int a, string b, bool c) => Calls.Add(name + ".Triple:" + a + ":" + b + ":" + c);
    public void Quad(int a, string b, bool c, float d) => Calls.Add(name + ".Quad:" + a + ":" + b + ":" + c + ":" + d.ToString("R", CultureInfo.InvariantCulture));
    public static void StaticPing() => Calls.Add("StaticPing");
}
