using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>Constraints run after animation and before script LateUpdate. Source constraints
    /// evaluate first, even when their components were enabled after their dependents.</summary>
    internal static class ConstraintSystem
    {
        static readonly List<ConstraintData> s_Constraints = new List<ConstraintData>();
        static readonly Dictionary<Transform, List<ConstraintData>> s_ByTransform = new Dictionary<Transform, List<ConstraintData>>();
        static readonly Stack<List<ConstraintData>> s_ListPool = new Stack<List<ConstraintData>>();
        const int MaxPooledLists = 256;
        static readonly Dictionary<ConstraintData, byte> s_Visited = new Dictionary<ConstraintData, byte>();
        static bool s_Registered;

        internal static void Add(ConstraintData data)
        {
            if (!s_Registered)
            {
                s_Registered = true;
                PlayerLoopDriver.Register(typeof(UnityEngine.PlayerLoop.PreLateUpdate.ConstraintManagerUpdate), Update);
            }
            if (!s_Constraints.Contains(data)) s_Constraints.Add(data);
        }
        internal static void Remove(ConstraintData data) => s_Constraints.Remove(data);
        internal static void Update()
        {
            if (s_Constraints.Count == 0) return;
            try
            {
                for (int i = 0; i < s_Constraints.Count; i++)
                {
                    var c = s_Constraints[i];
                    if (!c.Owner.isActiveAndEnabled || !c.Active) continue;
                    var tr = c.Owner.transform;
                    if (!s_ByTransform.TryGetValue(tr, out var list))
                    {
                        list = s_ListPool.Count > 0 ? s_ListPool.Pop() : new List<ConstraintData>(2);
                        s_ByTransform[tr] = list;
                    }
                    list.Add(c);
                }
                for (int i = 0; i < s_Constraints.Count; i++) Visit(s_Constraints[i]);
            }
            finally
            {
                s_Visited.Clear();
                foreach (var list in s_ByTransform.Values)
                {
                    list.Clear();
                    if (s_ListPool.Count < MaxPooledLists) s_ListPool.Push(list);
                }
                s_ByTransform.Clear();
            }
        }
        static void Visit(ConstraintData c)
        {
            if (s_Visited.ContainsKey(c) || !c.Owner.isActiveAndEnabled || !c.Active) return;
            s_Visited[c] = 1;
            VisitTransform(c.Owner.transform.parent);
            foreach (var source in c.Sources) VisitTransform(source.sourceTransform);
            VisitTransform(c.UpObject);
            c.Evaluate();
            s_Visited[c] = 2;
        }
        static void VisitTransform(Transform transform)
        {
            for (var t = transform; t != null; t = t.parent)
                if (s_ByTransform.TryGetValue(t, out var constraints))
                    foreach (var c in constraints) Visit(c);
        }
    }
}
