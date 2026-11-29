using System;
using System.Collections.Generic;
using System.Text.RegularExpressions;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Edit mode: [SerializeReference] holding nested closed generics, array type arguments,
/// engine-module type arguments, and Mono class-library type arguments; records both
/// SerializedProperty.managedReferenceFullTypename and the saved YAML asset.
/// </summary>
public class GenericRefExtTests
{
    const string Path = "Assets/Data/GenericRefsExt.asset";

    [Test]
    public void GenericRefsExt()
    {
        var refs = ScriptableObject.CreateInstance<GenericRefs>();
        refs.one = new OuterClass.InnerGeneric<int> { item = 7 };
        refs.two = new OuterGeneric<int>.InnerGeneric<string> { first = 12, second = "s" };

        // Nested closed generics (direct instances)
        refs.many.Add(new OuterClass.InnerGeneric<int> { item = 7 });
        refs.many.Add(new OuterGeneric<int>.InnerPlain { outerValue = 11, tag = "p" });
        refs.many.Add(new OuterGeneric<int>.InnerGeneric<string> { first = 12, second = "s" });
        refs.many.Add(new DeepOuter.MidGeneric<int>.LeafGeneric<Vector3> { mid = 3, leaf = new Vector3(1, 2, 3) });
        refs.many.Add(new Probe.Generic.NsOuter.NsInnerGeneric<float> { val = 1.5f });
        refs.many.Add(new Probe.Generic.NsOuterGeneric<string>.NsInnerGeneric<int> { a = "x", b = 9 });

        // Nested types (plain & generic) as type arguments
        refs.many.Add(new Box<OuterClass.PlainInner> { value = new OuterClass.PlainInner { n = 4 } });
        refs.many.Add(new Box<OuterClass.InnerGeneric<int>> { value = new OuterClass.InnerGeneric<int> { item = 8 } });
        refs.many.Add(new Box<OuterGeneric<int>.InnerPlain> { value = new OuterGeneric<int>.InnerPlain { outerValue = 5, tag = "q" } });
        refs.many.Add(new Box<OuterGeneric<int>.InnerGeneric<string>> { value = new OuterGeneric<int>.InnerGeneric<string> { first = 6, second = "r" } });

        // Array type arguments
        refs.many.Add(new Box<int[]> { value = new[] { 1, 2, 3 } });
        refs.many.Add(new Box<string[]> { value = new[] { "a", "b" } });
        refs.many.Add(new Box<Vector3[]> { value = new[] { Vector3.one } });
        refs.many.Add(new Box<Circle[]> { value = new[] { new Circle() } });
        refs.many.Add(new Box<List<int>[]> { value = null });
        refs.many.Add(new Box<Box<float>[]> { value = new[] { new Box<float> { value = 2.5f } } });
        refs.many.Add(new Box<OuterClass.InnerGeneric<int>[]> { value = new[] { new OuterClass.InnerGeneric<int> { item = 9 } } });
        refs.many.Add(new Box<int[,]> { value = null });
        refs.many.Add(new Box<int[][]> { value = null });
        refs.many.Add(new Box<Rigidbody[]> { value = new Rigidbody[0] });
        refs.many.Add(new Box<HashSet<int>[]> { value = null });

        // Engine-module type arguments (CoreModule, PhysicsModule, IMGUIModule)
        refs.many.Add(new Box<Color> { value = Color.red });
        refs.many.Add(new Box<GameObject> { value = null });
        refs.many.Add(new Box<Rigidbody> { value = null });
        refs.many.Add(new Box<PhysicsMaterial> { value = null });
        refs.many.Add(new Box<GUIStyle> { value = null });

        // Mono class-library type arguments (mscorlib, System.Core, System)
        refs.many.Add(new Box<Guid> { value = default });
        refs.many.Add(new Box<DateTime> { value = default });
        refs.many.Add(new Box<decimal> { value = 0m });
        refs.many.Add(new Box<KeyValuePair<string, int>> { value = default });
        refs.many.Add(new Box<HashSet<int>> { value = null });
        refs.many.Add(new Box<Queue<int>> { value = null });
        refs.many.Add(new Box<Stack<string>> { value = null });
        refs.many.Add(new Box<Uri> { value = null });
        refs.many.Add(new Box<Regex> { value = null });
        refs.many.Add(new Pair<HashSet<int>, Rigidbody> { first = null, second = null });

        AssetDatabase.CreateAsset(refs, Path);
        ProbeLog.Snapshot("created.file", Path);

        var so = new SerializedObject(refs);
        ProbeLog.Row("sp.one", so.FindProperty("one").managedReferenceFullTypename);
        ProbeLog.Row("sp.two", so.FindProperty("two").managedReferenceFullTypename);
        var many = so.FindProperty("many");
        ProbeLog.Row("sp.many.count", many.arraySize);
        for (int i = 0; i < many.arraySize; i++)
            ProbeLog.Row("sp.many." + i, many.GetArrayElementAtIndex(i).managedReferenceFullTypename);

        refs.many.Add(new OuterClass.InnerGeneric<Rigidbody[]> { item = new Rigidbody[0] });
        EditorUtility.SetDirty(refs);
        AssetDatabase.SaveAssets();
        ProbeLog.Snapshot("saved.file", Path);
    }
}
