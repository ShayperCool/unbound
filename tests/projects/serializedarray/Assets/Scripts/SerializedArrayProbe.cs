using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
#if UNITY_EDITOR
using UnityEditor;
#endif

public class SerializedArrayProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    bool m_Done;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("SerializedArrayProbe").AddComponent<SerializedArrayProbe>();

    void Update()
    {
        if (m_Done) return;
        m_Done = true;
        var dir = Environment.GetEnvironmentVariable("SERIALIZED_ARRAY_OUT");
        try
        {
#if UNITY_EDITOR
            Run();
#endif
        }
        catch (Exception e)
        {
            Put("error", e.GetType().Name + ": " + e.Message + "\n" + e.StackTrace);
        }
        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(dir);
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    void Put(string key, string value) => m_Out.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

    static string Json(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '"': sb.Append("\\\""); break;
                case '\\': sb.Append("\\\\"); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default: sb.Append(c); break;
            }
        }
        return sb.Append('"').ToString();
    }

#if UNITY_EDITOR
    static string B(bool v) => v ? "1" : "0";

    static string Desc(SerializedProperty p, bool includeElementTypeOnSize = false)
    {
        if (p == null) return "null";
        var sb = new StringBuilder();
        sb.Append(p.propertyPath)
          .Append("|n=").Append(p.name)
          .Append("|dn=").Append(p.displayName)
          .Append("|t=").Append(p.type)
          .Append("|pt=").Append(p.propertyType)
          .Append("|nt=").Append(p.numericType)
          .Append("|d=").Append(p.depth)
          .Append("|arr=").Append(B(p.isArray))
          .Append("|fb=").Append(B(p.isFixedBuffer))
          .Append("|c=").Append(B(p.hasChildren))
          .Append("|vc=").Append(B(p.hasVisibleChildren));
        if (p.isArray)
        {
            sb.Append("|sz=").Append(p.arraySize)
              .Append("|msz=").Append(p.minArraySize)
              .Append("|et=").Append(p.arrayElementType);
        }
        else if (includeElementTypeOnSize && p.propertyType == SerializedPropertyType.ArraySize)
        {
            sb.Append("|et=").Append(p.arrayElementType);
        }
        return sb.ToString();
    }

    static string Row(SerializedProperty p) =>
        $"{p.propertyPath}:{p.name}:{p.type}:{p.propertyType}:d{p.depth}:a{B(p.isArray)}:c{B(p.hasChildren)}:v{B(p.hasVisibleChildren)}";

    static string WalkSubtree(SerializedProperty root, bool visible)
    {
        if (root == null) return "null";
        var parts = new List<string>();
        var it = root.Copy();
        var end = root.GetEndProperty(!visible);
        do
        {
            parts.Add(Row(it));
        }
        while ((visible ? it.NextVisible(true) : it.Next(true)) && !SerializedProperty.EqualContents(it, end));
        return string.Join(" / ", parts);
    }

    void RecordField(string prefix, SerializedObject so, string fieldPath, bool walkTrees = true)
    {
        var p = so.FindProperty(fieldPath);
        Put(prefix + ".self", Desc(p));
        if (p == null) return;
        var arr = p.FindPropertyRelative("Array");
        var size = p.FindPropertyRelative("Array.size");
        var d0 = p.FindPropertyRelative("Array.data[0]");
        Put(prefix + ".Array", Desc(arr));
        Put(prefix + ".size", Desc(size, includeElementTypeOnSize: true));
        Put(prefix + ".data0", Desc(d0));
        if (arr != null)
        {
            var relSize = arr.FindPropertyRelative("size");
            var relData0 = arr.FindPropertyRelative("data[0]");
            Put(prefix + ".arrRelSize", relSize == null ? "null" : relSize.propertyPath + "|d=" + relSize.depth + "|t=" + relSize.type);
            Put(prefix + ".arrRelData0", relData0 == null ? "null" : relData0.propertyPath + "|d=" + relData0.depth + "|t=" + relData0.type);
        }
        if (p.isArray && p.arraySize > 0)
        {
            var e0 = p.GetArrayElementAtIndex(0);
            Put(prefix + ".elem0", Desc(e0));
            if (arr != null && arr.isArray)
            {
                var ae0 = arr.GetArrayElementAtIndex(0);
                Put(prefix + ".arrElem0", Desc(ae0));
            }
        }
        if (walkTrees)
        {
            Put(prefix + ".nextAll", WalkSubtree(p, visible: false));
            Put(prefix + ".nextVis", WalkSubtree(p, visible: true));
        }
    }

    static string Step(SerializedProperty start, bool visible, bool enter)
    {
        if (start == null) return "null";
        var it = start.Copy();
        bool ok = visible ? it.NextVisible(enter) : it.Next(enter);
        return ok ? Row(it) : "END";
    }

    static string ReadInts(SerializedProperty arr)
    {
        var list = new List<string>();
        for (int i = 0; i < arr.arraySize; i++)
            list.Add(arr.GetArrayElementAtIndex(i).intValue.ToString(CultureInfo.InvariantCulture));
        return arr.arraySize + ":[" + string.Join(",", list) + "]";
    }

    void Run()
    {
        var shader = Shader.Find("Sprites/Default");
        var matA = new Material(shader) { name = "MatA" };
        var matB = new Material(shader) { name = "MatB" };
        var goRoot = new GameObject("RootGo");
        var goChildA = new GameObject("ChildA");
        var goChildB = new GameObject("ChildB");
        goChildA.transform.SetParent(goRoot.transform, false);
        goChildB.transform.SetParent(goRoot.transform, false);
        var mr = goRoot.AddComponent<MeshRenderer>();
        mr.sharedMaterials = new[] { matA, matB };
        var beh = goRoot.AddComponent<ArrayBehaviour>();

        var sample = ScriptableObject.CreateInstance<ArraySample>();
        sample.name = "Sample";
        sample.gameObjects = new[] { goRoot, null };
        sample.materials = new[] { matA };
        sample.curves = new[] { new AnimationCurve(new Keyframe(0f, 1f)) };
        sample.gradients = new[] { new Gradient() };
        sample.refArray = new IArrayPoly[]
        {
            new CirclePoly { radius = 2.5f },
            null,
            new GroupPoly { label = "g", values = new[] { 1, 2 } },
        };

        var so = new SerializedObject(sample);

        // 1. Primitive arrays and lists
        RecordField("prim.ints", so, "ints");
        RecordField("prim.floats", so, "floats");
        RecordField("prim.bytes", so, "bytes");
        RecordField("prim.sbytes", so, "sbytes");
        RecordField("prim.shorts", so, "shorts");
        RecordField("prim.ushorts", so, "ushorts");
        RecordField("prim.uints", so, "uints");
        RecordField("prim.longs", so, "longs");
        RecordField("prim.ulongs", so, "ulongs");
        RecordField("prim.bools", so, "bools");
        RecordField("prim.chars", so, "chars");
        RecordField("prim.intList", so, "intList");
        RecordField("prim.strList", so, "strList");

        // 2. Strings (ASCII, UTF-8 multi-byte, empty, hidden)
        RecordField("str.ascii", so, "ascii");
        RecordField("str.utf8", so, "utf8");
        RecordField("str.empty", so, "emptyStr");
        RecordField("str.hidden", so, "hiddenStr");
        Put("str.ascii.vals", so.FindProperty("ascii.Array.data[0]").intValue + "," + so.FindProperty("ascii.Array.data[1]").intValue);
        Put("str.utf8.vals", so.FindProperty("utf8.Array.data[0]").intValue + "," + so.FindProperty("utf8.Array.data[1]").intValue + "," + so.FindProperty("utf8.Array.data[2]").intValue);

        // 3. Object references & built-in struct arrays
        RecordField("obj.gos", so, "gameObjects");
        RecordField("obj.mats", so, "materials");
        RecordField("val.vectors", so, "vectors");
        RecordField("val.masks", so, "masks");
        RecordField("val.shs", so, "shs", walkTrees: false);
        Put("val.shs.header", Desc(so.FindProperty("shs")) + " || " + Desc(so.FindProperty("shs.Array")) + " || " + Desc(so.FindProperty("shs.Array.size"), true));
        Put("val.curves.header", Desc(so.FindProperty("curves")) + " || " + Desc(so.FindProperty("curves.Array")) + " || " + Desc(so.FindProperty("curves.Array.size"), true) + " || " + Desc(so.FindProperty("curves.Array.data[0]")));
        Put("val.gradients.header", Desc(so.FindProperty("gradients")) + " || " + Desc(so.FindProperty("gradients.Array")) + " || " + Desc(so.FindProperty("gradients.Array.size"), true) + " || " + Desc(so.FindProperty("gradients.Array.data[0]")));

        // 4. Struct/class arrays & nested arrays
        RecordField("comp.structs", so, "structs");
        RecordField("comp.outers", so, "outers");
        RecordField("comp.nested", so, "nested");
        RecordField("comp.nested.innerInts", so, "nested.innerInts");
        RecordField("comp.nested.deepNums", so, "nested.innerOuters.Array.data[0].nums");

        // 5. Empty and hidden arrays
        RecordField("edge.emptyInts", so, "emptyInts");
        RecordField("edge.emptyList", so, "emptyList");
        RecordField("edge.hiddenInts", so, "hiddenInts");
        Put("edge.oob", so.FindProperty("ints.Array.data[2]") == null ? "null" : "found");
        Put("edge.emptyOob", so.FindProperty("emptyInts.Array.data[0]") == null ? "null" : "found");
        Put("edge.tail", Desc(so.FindProperty("tail")));

        // 6. [SerializeReference] arrays & lists
        RecordField("ref.array", so, "refArray");
        Put("ref.array.data1", Desc(so.FindProperty("refArray.Array.data[1]")));
        Put("ref.array.data2", Desc(so.FindProperty("refArray.Array.data[2]")));
        RecordField("ref.array.data2.values", so, "refArray.Array.data[2].values");
        RecordField("ref.list", so, "refList");

        // 7. Step controls: Next/NextVisible with enter=false and enter=true from array, .Array, .size, data[i], string, string.Array
        Put("step.ints.nextF", Step(so.FindProperty("ints"), false, false));
        Put("step.ints.nextVisF", Step(so.FindProperty("ints"), true, false));
        Put("step.ints.nextT", Step(so.FindProperty("ints"), false, true));
        Put("step.ints.nextVisT", Step(so.FindProperty("ints"), true, true));
        Put("step.intsArr.nextF", Step(so.FindProperty("ints.Array"), false, false));
        Put("step.intsArr.nextVisF", Step(so.FindProperty("ints.Array"), true, false));
        Put("step.intsArr.nextT", Step(so.FindProperty("ints.Array"), false, true));
        Put("step.intsArr.nextVisT", Step(so.FindProperty("ints.Array"), true, true));
        Put("step.intsSize.nextF", Step(so.FindProperty("ints.Array.size"), false, false));
        Put("step.intsSize.nextVisF", Step(so.FindProperty("ints.Array.size"), true, false));
        Put("step.ascii.nextT", Step(so.FindProperty("ascii"), false, true));
        Put("step.ascii.nextVisT", Step(so.FindProperty("ascii"), true, true));
        Put("step.asciiArr.nextT", Step(so.FindProperty("ascii.Array"), false, true));
        Put("step.asciiArr.nextVisT", Step(so.FindProperty("ascii.Array"), true, true));
        Put("step.asciiArr.nextF", Step(so.FindProperty("ascii.Array"), false, false));
        Put("step.asciiArr.nextVisF", Step(so.FindProperty("ascii.Array"), true, false));
        Put("step.hiddenInts.nextVisT", Step(so.FindProperty("hiddenInts"), true, true));
        Put("step.hiddenIntsArr.nextVisT", Step(so.FindProperty("hiddenInts.Array"), true, true));
        Put("step.emptyInts.nextVisT", Step(so.FindProperty("emptyInts"), true, true));
        Put("step.emptyIntsSize.nextVisF", Step(so.FindProperty("emptyInts.Array.size"), true, false));

        // 8. MonoBehaviour script fields
        var soBeh = new SerializedObject(beh);
        RecordField("beh.items", soBeh, "items");
        RecordField("beh.label", soBeh, "label");

        // 9. Built-in Unity engine components & assets
        var soGo = new SerializedObject(goRoot);
        RecordField("builtin.go.m_Component", soGo, "m_Component");
        var soTr = new SerializedObject(goRoot.transform);
        RecordField("builtin.tr.m_Children", soTr, "m_Children");
        var soMr = new SerializedObject(mr);
        RecordField("builtin.mr.m_Materials", soMr, "m_Materials");

        var tex = new Texture2D(4, 4);
        var sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));
        var soSprite = new SerializedObject(sprite);
        RecordField("builtin.sprite.m_ScriptableObjects", soSprite, "m_ScriptableObjects");

        var soMat = new SerializedObject(matA);
        Put("builtin.mat.floats.self", Desc(soMat.FindProperty("m_SavedProperties.m_Floats")));
        Put("builtin.mat.floats.Array", Desc(soMat.FindProperty("m_SavedProperties.m_Floats.Array")));
        Put("builtin.mat.floats.size", Desc(soMat.FindProperty("m_SavedProperties.m_Floats.Array.size"), true));

        // 10. Enumerator on field vs .Array
        var enumField = new List<string>();
        foreach (SerializedProperty e in so.FindProperty("ints")) enumField.Add(e.propertyPath + "=" + e.intValue);
        Put("enum.field", string.Join(",", enumField));
        var enumArr = new List<string>();
        foreach (SerializedProperty e in so.FindProperty("ints.Array")) enumArr.Add(e.propertyPath + "=" + e.intValue);
        Put("enum.Array", string.Join(",", enumArr));

        // 11. Mutations: resize, insert, delete, move, clear via field, .Array, and .Array.size
        var mutSample = ScriptableObject.CreateInstance<ArraySample>();
        var soMut = new SerializedObject(mutSample);
        var mInts = soMut.FindProperty("ints");
        mInts.arraySize = 4;
        Put("mut.growField", ReadInts(mInts) + "|d3=" + mInts.GetArrayElementAtIndex(3).depth);
        mInts.InsertArrayElementAtIndex(1);
        mInts.GetArrayElementAtIndex(1).intValue = 77;
        Put("mut.insertField", ReadInts(mInts));
        mInts.DeleteArrayElementAtIndex(0);
        Put("mut.deleteField", ReadInts(mInts));

        // Mutate directly through .Array container property
        var mIntsArr = soMut.FindProperty("ints.Array");
        mIntsArr.arraySize = 3;
        Put("mut.resizeArr", ReadInts(mIntsArr));
        mIntsArr.InsertArrayElementAtIndex(0);
        mIntsArr.GetArrayElementAtIndex(0).intValue = 55;
        Put("mut.insertArr", ReadInts(mIntsArr));
        mIntsArr.DeleteArrayElementAtIndex(3);
        Put("mut.deleteArr", ReadInts(mIntsArr));
        Put("mut.moveArr", B(mIntsArr.MoveArrayElement(0, 2)) + "|" + ReadInts(mIntsArr));

        // Mutate via .Array.size
        soMut.FindProperty("ints.Array.size").intValue = 2;
        Put("mut.sizeProp", ReadInts(mInts));
        Put("mut.beforeApply", string.Join(",", mutSample.ints));
        soMut.ApplyModifiedPropertiesWithoutUndo();
        Put("mut.afterApply", string.Join(",", mutSample.ints));

        // Grow empty array
        var mEmpty = soMut.FindProperty("emptyInts");
        mEmpty.arraySize = 2;
        Put("mut.emptyGrow", Desc(mEmpty.GetArrayElementAtIndex(1)) + "|v=" + mEmpty.GetArrayElementAtIndex(1).intValue);

        // String mutation updates .Array.size and .Array.data[i]
        var mStr = soMut.FindProperty("ascii");
        mStr.stringValue = "XYZ";
        Put("mut.strWrite", mStr.arraySize + "|" + mStr.FindPropertyRelative("Array.size").intValue + "|" + mStr.FindPropertyRelative("Array.data[2]").intValue + "|d=" + mStr.FindPropertyRelative("Array.data[2]").depth);
        soMut.ApplyModifiedPropertiesWithoutUndo();
        Put("mut.strApplied", mutSample.ascii);

        // MeshRenderer.m_Materials mutation control
        var mrMats = soMr.FindProperty("m_Materials");
        mrMats.arraySize = 3;
        mrMats.GetArrayElementAtIndex(2).objectReferenceValue = matA;
        Put("mut.mrBeforeApply", mr.sharedMaterials.Length.ToString(CultureInfo.InvariantCulture));
        soMr.ApplyModifiedPropertiesWithoutUndo();
        Put("mut.mrAfterApply", mr.sharedMaterials.Length + "|" + (mr.sharedMaterials[2] == matA ? "MatA" : "other"));

        // 12. Multi-object SerializedObject: arraySize vs minArraySize on field, .Array, and string
        var multiA = ScriptableObject.CreateInstance<ArraySample>();
        multiA.ints = new[] { 1, 2, 3 };
        multiA.ascii = "abcd";
        var multiB = ScriptableObject.CreateInstance<ArraySample>();
        multiB.ints = new[] { 9 };
        multiB.ascii = "xy";
        var soMulti = new SerializedObject(new UnityEngine.Object[] { multiA, multiB });
        var multiInts = soMulti.FindProperty("ints");
        var multiIntsArr = soMulti.FindProperty("ints.Array");
        var multiStr = soMulti.FindProperty("ascii");
        var multiStrArr = soMulti.FindProperty("ascii.Array");
        Put("multi.ints", multiInts.arraySize + "|" + multiInts.minArraySize);
        Put("multi.intsArr", multiIntsArr.arraySize + "|" + multiIntsArr.minArraySize);
        Put("multi.str", multiStr.arraySize + "|" + multiStr.minArraySize);
        Put("multi.strArr", multiStrArr.arraySize + "|" + multiStrArr.minArraySize);

        UnityEngine.Object.DestroyImmediate(sample);
        UnityEngine.Object.DestroyImmediate(mutSample);
        UnityEngine.Object.DestroyImmediate(multiA);
        UnityEngine.Object.DestroyImmediate(multiB);
        UnityEngine.Object.DestroyImmediate(goRoot);
        UnityEngine.Object.DestroyImmediate(sprite);
        UnityEngine.Object.DestroyImmediate(tex);
        UnityEngine.Object.DestroyImmediate(matA);
        UnityEngine.Object.DestroyImmediate(matB);
    }
#endif
}
