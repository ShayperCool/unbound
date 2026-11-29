using System;
using System.Collections.Generic;
using System.Linq.Expressions;
using System.Reflection;

namespace UnityEngine
{
    /// <summary>Axes for <see cref="Snapping.Snap(Vector3, Vector3, SnapAxis)"/>.</summary>
    [Flags]
    public enum SnapAxis : byte
    {
        None = 0,
        X = 1,
        Y = 2,
        Z = 4,
        All = 7,
    }

    /// <summary>Rounding values to multiples of a snap increment (matches the Unity 6000.0.71f1
    /// Editor, tests/projects/coreutils).</summary>
    public static partial class Snapping
    {
        internal static bool IsCardinalDirection(Vector3 direction)
        {
            return (Mathf.Abs(direction.x) > 0f && Mathf.Approximately(direction.y, 0f) && Mathf.Approximately(direction.z, 0f))
                || (Mathf.Abs(direction.y) > 0f && Mathf.Approximately(direction.x, 0f) && Mathf.Approximately(direction.z, 0f))
                || (Mathf.Abs(direction.z) > 0f && Mathf.Approximately(direction.x, 0f) && Mathf.Approximately(direction.y, 0f));
        }

        public static float Snap(float val, float snap)
        {
            if (snap == 0f) return val;
            return snap * Mathf.Round(val / snap);
        }

        public static Vector2 Snap(Vector2 val, Vector2 snap) =>
            new Vector2(Snap(val.x, snap.x), Snap(val.y, snap.y));

        public static Vector3 Snap(Vector3 val, Vector3 snap, SnapAxis axis = SnapAxis.All)
        {
            return new Vector3(
                (axis & SnapAxis.X) == SnapAxis.X ? Snap(val.x, snap.x) : val.x,
                (axis & SnapAxis.Y) == SnapAxis.Y ? Snap(val.y, snap.y) : val.y,
                (axis & SnapAxis.Z) == SnapAxis.Z ? Snap(val.z, snap.z) : val.z);
        }
    }

    /// <summary>Internal list/array helpers avoiding intermediate allocations (matches the Unity
    /// 6000.0.71f1 Editor, tests/projects/coreutils).</summary>
    internal static partial class NoAllocHelpers
    {
        static class ListAccessor<T>
        {
            internal static readonly Func<List<T>, T[]> GetItems;
            internal static readonly Action<List<T>, T[]> SetItems;
            internal static readonly Action<List<T>, int> SetSize;
            internal static readonly Action<List<T>> BumpVersion;

            static ListAccessor()
            {
                const BindingFlags flags = BindingFlags.Instance | BindingFlags.NonPublic;
                var listParam = Expression.Parameter(typeof(List<T>), "list");
                var itemsParam = Expression.Parameter(typeof(T[]), "items");
                var sizeParam = Expression.Parameter(typeof(int), "size");

                var itemsField = typeof(List<T>).GetField("_items", flags);
                var sizeField = typeof(List<T>).GetField("_size", flags);
                var versionField = typeof(List<T>).GetField("_version", flags);

                GetItems = Expression.Lambda<Func<List<T>, T[]>>(
                    Expression.Field(listParam, itemsField), listParam).Compile();
                SetItems = Expression.Lambda<Action<List<T>, T[]>>(
                    Expression.Assign(Expression.Field(listParam, itemsField), itemsParam), listParam, itemsParam).Compile();
                SetSize = Expression.Lambda<Action<List<T>, int>>(
                    Expression.Assign(Expression.Field(listParam, sizeField), sizeParam), listParam, sizeParam).Compile();
                var v = Expression.Field(listParam, versionField);
                BumpVersion = Expression.Lambda<Action<List<T>>>(
                    Expression.Assign(v, Expression.Add(v, Expression.Constant(1))), listParam).Compile();
            }
        }

        public static void EnsureListElemCount<T>(List<T> list, int count)
        {
            if (list == null) throw new ArgumentNullException(nameof(list));
            if (count < 0) throw new ArgumentException("invalid size to resize.", nameof(list));
            list.Clear();
            if (list.Capacity < count) list.Capacity = count;
            if (count > 0)
            {
                ListAccessor<T>.SetSize(list, count);
                ListAccessor<T>.BumpVersion(list);
            }
        }

        public static int SafeLength(Array values) => values != null ? values.Length : 0;

        public static int SafeLength<T>(List<T> values) => values != null ? values.Count : 0;

        [Obsolete("Use ExtractArrayFromList", false)]
        public static T[] ExtractArrayFromListT<T>(List<T> list) => ExtractArrayFromList(list);

        public static T[] ExtractArrayFromList<T>(List<T> list) => list != null ? ListAccessor<T>.GetItems(list) : null;

        public static void ResetListContents<T>(List<T> list, ReadOnlySpan<T> span)
        {
            if (list == null) throw new NullReferenceException();
            ListAccessor<T>.SetItems(list, span.ToArray());
            ListAccessor<T>.SetSize(list, span.Length);
            ListAccessor<T>.BumpVersion(list);
        }

        public static void ResetListSize<T>(List<T> list, int size) where T : unmanaged
        {
            if (list == null) throw new NullReferenceException();
            Debug.Assert(list.Capacity >= size);
            ListAccessor<T>.SetSize(list, size);
            ListAccessor<T>.BumpVersion(list);
        }
    }
}

namespace UnityEngine.TestTools
{
    [AttributeUsage(AttributeTargets.Assembly | AttributeTargets.Class | AttributeTargets.Struct | AttributeTargets.Constructor | AttributeTargets.Method)]
    public partial class ExcludeFromCoverageAttribute : Attribute
    {
        public ExcludeFromCoverageAttribute() { }
    }
}
