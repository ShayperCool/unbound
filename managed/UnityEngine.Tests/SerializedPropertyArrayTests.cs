using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Serializable]
    public struct ArrayLeafStruct
    {
        public int a;
        public string tag;
    }

    [Serializable]
    public class ArrayOuterClass
    {
        public string label = "o0";
        public int[] nums = { 3, 4 };
    }

    public interface IArrayRefItem { }

    [Serializable]
    public class ArrayRefLeaf : IArrayRefItem
    {
        public float radius = 1f;
    }

    [Serializable]
    public class ArrayRefNamed : IArrayRefItem
    {
        public string label = "named";
        public int[] values = { 5, 6 };
    }

    public class ArrayParityTarget : ScriptableObject
    {
        public int[] ints = { 10, 20 };
        public byte[] bytes = { 1, 2, 255 };
        public sbyte[] sbytes = { -1, 2 };
        public short[] shorts = { -3 };
        public ushort[] ushorts = { 4 };
        public uint[] uints = { 5u };
        public long[] longs = { 6L };
        public ulong[] ulongs = { 7UL };
        public char[] chars = { 'Z' };
        public string ascii = "Ab";
        public string utf8 = "a\u00e9";
        public string emptyStr = "";
        public ArrayLeafStruct[] structs = { new ArrayLeafStruct { a = 1, tag = "t" } };
        public List<ArrayOuterClass> outers = new List<ArrayOuterClass> { new ArrayOuterClass() };
        public GameObject[] gameObjects = Array.Empty<GameObject>();
        [HideInInspector] public int[] hiddenInts = { 99 };
        [HideInInspector] public int[] emptyHiddenInts = Array.Empty<int>();
        [SerializeReference] public IArrayRefItem[] refs =
        {
            new ArrayRefLeaf { radius = 2.5f },
            null,
            new ArrayRefNamed { label = "g", values = new[] { 1, 2 } },
        };
        public AnimationCurve[] curves = { new AnimationCurve(new Keyframe(0f, 1f)) };
        public Gradient[] gradients = { new Gradient() };
        public int tail = 42;
    }

    public class SerializedPropertyArrayTests
    {
        static ArrayParityTarget CreateTarget() => ScriptableObject.CreateInstance<ArrayParityTarget>();

        [Fact]
        public void ArrayContainerDepthTypeAndOperationsMatchUnity6000_0()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var target = CreateTarget();
            var so = new SerializedObject(target);

            var ints = so.FindProperty("ints");
            var arr = ints.FindPropertyRelative("Array");
            var size = ints.FindPropertyRelative("Array.size");
            var d0 = ints.FindPropertyRelative("Array.data[0]");

            Assert.Equal(0, ints.depth);
            Assert.Equal(0, arr.depth);
            Assert.Equal(1, size.depth);
            Assert.Equal(1, d0.depth);

            Assert.Equal("vector", ints.type);
            Assert.Equal("Array", arr.type);
            Assert.Equal("ArraySize", size.type);
            Assert.Equal("int", d0.type);

            Assert.True(ints.isArray);
            Assert.True(arr.isArray);
            Assert.False(size.isArray);
            Assert.False(ints.isFixedBuffer);
            Assert.False(arr.isFixedBuffer);

            Assert.True(ints.hasChildren);
            Assert.True(ints.hasVisibleChildren);
            Assert.True(arr.hasChildren);
            Assert.True(arr.hasVisibleChildren);
            Assert.False(size.hasChildren);
            Assert.False(size.hasVisibleChildren);

            Assert.Equal("int", ints.arrayElementType);
            Assert.Equal("int", arr.arrayElementType);
            Assert.Equal("int", size.arrayElementType);

            Assert.Equal("ints.Array.size", arr.FindPropertyRelative("size").propertyPath);
            Assert.Equal("ints.Array.data[0]", arr.FindPropertyRelative("data[0]").propertyPath);
            Assert.Equal(10, arr.GetArrayElementAtIndex(0).intValue);

            var enumerated = new List<int>();
            foreach (SerializedProperty elem in arr) enumerated.Add(elem.intValue);
            Assert.Equal(new[] { 10, 20 }, enumerated);

            // Mutations directly through .Array container property.
            arr.arraySize = 3;
            arr.InsertArrayElementAtIndex(0);
            arr.GetArrayElementAtIndex(0).intValue = 55;
            arr.DeleteArrayElementAtIndex(3);
            Assert.True(arr.MoveArrayElement(0, 2));
            so.ApplyModifiedPropertiesWithoutUndo();
            Assert.Equal(new[] { 10, 20, 55 }, target.ints);
        }

        [Fact]
        public void PrimitiveCompositeNestedAndSerializeReferenceArrayTypesMatchUnity6000_0()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var target = CreateTarget();
            var so = new SerializedObject(target);

            Assert.Equal("byte", so.FindProperty("bytes").arrayElementType);
            Assert.Equal("byte", so.FindProperty("bytes.Array.size").arrayElementType);
            Assert.Equal("byte", so.FindProperty("bytes.Array.data[0]").type);
            Assert.Equal("sbyte", so.FindProperty("sbytes").arrayElementType);
            Assert.Equal("short", so.FindProperty("shorts").arrayElementType);
            Assert.Equal("ushort", so.FindProperty("ushorts").arrayElementType);
            Assert.Equal("uint", so.FindProperty("uints").arrayElementType);
            Assert.Equal("long", so.FindProperty("longs").arrayElementType);
            Assert.Equal("ulong", so.FindProperty("ulongs").arrayElementType);
            Assert.Equal("char", so.FindProperty("chars").arrayElementType);
            Assert.Equal(SerializedPropertyType.Character, so.FindProperty("chars.Array.data[0]").propertyType);
            Assert.Equal(SerializedPropertyNumericType.Unknown, so.FindProperty("chars.Array.data[0]").numericType);

            // Composite arrays use element type name as collection type; nested depths shift by 1 per array.
            Assert.Equal("ArrayLeafStruct", so.FindProperty("structs").type);
            Assert.Equal("ArrayLeafStruct", so.FindProperty("structs").arrayElementType);
            Assert.Equal("ArrayOuterClass", so.FindProperty("outers").type);
            Assert.Equal(2, so.FindProperty("outers.Array.data[0].nums").depth);
            Assert.Equal(2, so.FindProperty("outers.Array.data[0].nums.Array").depth);
            Assert.Equal(3, so.FindProperty("outers.Array.data[0].nums.Array.size").depth);
            Assert.Equal(3, so.FindProperty("outers.Array.data[0].nums.Array.data[0]").depth);

            // [SerializeReference] array: null element reports managedReference<> and Next(true) skips.
            var refs = so.FindProperty("refs");
            Assert.Equal("IArrayRefItem", refs.type);
            Assert.Equal("managedReference<>", refs.arrayElementType);
            Assert.Equal("managedReference<>", refs.FindPropertyRelative("Array").arrayElementType);
            Assert.Equal("managedReference<>", refs.FindPropertyRelative("Array.size").arrayElementType);

            var r0 = refs.GetArrayElementAtIndex(0);
            var r1 = refs.GetArrayElementAtIndex(1);
            var r2 = refs.GetArrayElementAtIndex(2);
            Assert.Equal("managedReference<ArrayRefLeaf>", r0.type);
            Assert.Equal("managedReference<>", r1.type);
            Assert.True(r1.hasChildren);
            Assert.False(r1.hasVisibleChildren);
            var step = r1.Copy();
            Assert.True(step.Next(true));
            Assert.Equal("refs.Array.data[2]", step.propertyPath);
            Assert.Equal("g", r2.displayName);

            // Curves and gradients expose hasChildren=true, hasVisibleChildren=false.
            var curve0 = so.FindProperty("curves.Array.data[0]");
            Assert.True(curve0.hasChildren);
            Assert.False(curve0.hasVisibleChildren);
            var grad0 = so.FindProperty("gradients.Array.data[0]");
            Assert.True(grad0.hasChildren);
            Assert.False(grad0.hasVisibleChildren);
        }

        [Fact]
        public void StringsExposeUtf8CharArrayAndSyncOnWrite()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var target = CreateTarget();
            var so = new SerializedObject(target);

            var utf8 = so.FindProperty("utf8");
            Assert.True(utf8.isArray);
            Assert.True(utf8.hasChildren);
            Assert.False(utf8.hasVisibleChildren);
            Assert.Equal(3, utf8.arraySize);
            Assert.Equal(3, utf8.minArraySize);
            Assert.Equal("char", utf8.arrayElementType);

            var utf8Arr = utf8.FindPropertyRelative("Array");
            Assert.Equal(0, utf8Arr.depth);
            Assert.True(utf8Arr.isArray);
            Assert.True(utf8Arr.hasChildren);
            Assert.False(utf8Arr.hasVisibleChildren);
            Assert.Equal(3, utf8Arr.arraySize);
            Assert.Equal("char", utf8Arr.arrayElementType);

            var utf8Size = utf8.FindPropertyRelative("Array.size");
            Assert.Equal(1, utf8Size.depth);
            Assert.Equal("ArraySize", utf8Size.type);
            Assert.Equal("char", utf8Size.arrayElementType);
            Assert.Equal(3, utf8Size.intValue);

            var b0 = utf8.GetArrayElementAtIndex(0);
            var b1 = utf8.GetArrayElementAtIndex(1);
            var b2 = utf8.GetArrayElementAtIndex(2);
            Assert.Equal("char", b0.type);
            Assert.Equal(SerializedPropertyType.Integer, b0.propertyType);
            Assert.Equal(SerializedPropertyNumericType.Unknown, b0.numericType);
            Assert.Equal(97, b0.intValue);
            Assert.Equal(-61, b1.intValue);
            Assert.Equal(-87, b2.intValue);

            // NextVisible skips string children from both the field and .Array.
            var visFromField = utf8.Copy();
            Assert.True(visFromField.NextVisible(true));
            Assert.Equal("emptyStr", visFromField.propertyPath);
            var visFromArr = utf8Arr.Copy();
            Assert.True(visFromArr.NextVisible(true));
            Assert.Equal("emptyStr", visFromArr.propertyPath);

            // Writing stringValue rebuilds .Array children, refreshes held relative handles, and applies cleanly.
            var ascii = so.FindProperty("ascii");
            var heldArr = ascii.FindPropertyRelative("Array");
            var heldSize = ascii.FindPropertyRelative("Array.size");
            var heldD0 = ascii.FindPropertyRelative("Array.data[0]");
            var heldD1 = ascii.FindPropertyRelative("Array.data[1]");
            ascii.stringValue = "XYZ";
            Assert.Equal(3, ascii.arraySize);
            Assert.Equal(3, heldArr.arraySize);
            Assert.Equal(3, heldSize.intValue);
            Assert.Equal(88, heldD0.intValue);
            Assert.Equal(89, heldD1.intValue);
            Assert.Equal(90, ascii.FindPropertyRelative("Array.data[2]").intValue);
            ascii.stringValue = "A";
            Assert.Equal(1, heldArr.arraySize);
            Assert.Equal(1, heldSize.intValue);
            Assert.Equal(65, heldD0.intValue);
            Assert.Throws<InvalidOperationException>(() => heldD1.intValue);
            Assert.True(so.ApplyModifiedProperties());
            Assert.Equal("A", target.ascii);
        }

        [Fact]
        public void HiddenArraysAndObjectReferencesPropagateVisibilityAndBuiltinFieldsMatch()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("Root");
            var child = new GameObject("Child");
            child.transform.SetParent(go.transform, false);
            var shader = Shader.Create("Sprites/Default", 3000);
            var mat = new Material(shader) { name = "Mat" };
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterials = Array.Empty<Material>();

            try
            {
                var target = CreateTarget();
                target.gameObjects = new[] { go };
                var so = new SerializedObject(target);

                // Hidden array propagates hiddenness, including to newly inserted elements.
                var hidden = so.FindProperty("hiddenInts");
                Assert.True(hidden.hasChildren);
                Assert.False(hidden.hasVisibleChildren);
                Assert.False(hidden.FindPropertyRelative("Array").hasVisibleChildren);
                var step = hidden.Copy();
                Assert.True(step.NextVisible(true));
                Assert.Equal("refs", step.propertyPath);

                var emptyHidden = so.FindProperty("emptyHiddenInts");
                emptyHidden.arraySize = 1;
                Assert.False(emptyHidden.hasVisibleChildren);
                Assert.False(emptyHidden.FindPropertyRelative("Array").hasVisibleChildren);

                // Object reference hidden children (m_FileID, m_PathID) are traversed by Next, skipped by NextVisible.
                var go0 = so.FindProperty("gameObjects.Array.data[0]");
                Assert.True(go0.hasChildren);
                Assert.False(go0.hasVisibleChildren);
                Assert.Equal("int", go0.FindPropertyRelative("m_FileID").type);
                Assert.Equal("long", go0.FindPropertyRelative("m_PathID").type);
                Assert.Equal(go.GetInstanceID(), go0.FindPropertyRelative("m_FileID").intValue);
                Assert.Equal(0L, go0.FindPropertyRelative("m_PathID").longValue);
                go0.objectReferenceValue = child;
                Assert.True(so.ApplyModifiedProperties());
                Assert.Same(child, target.gameObjects[0]);

                // GameObject.m_Component is hidden; Transform.m_Children is hidden.
                var soGo = new SerializedObject(go);
                var comps = soGo.FindProperty("m_Component");
                Assert.False(comps.hasVisibleChildren);
                Assert.Equal("ComponentPair", comps.arrayElementType);
                var soTr = new SerializedObject(go.transform);
                var children = soTr.FindProperty("m_Children");
                Assert.False(children.hasVisibleChildren);
                Assert.Equal("PPtr<Transform>", children.arrayElementType);

                // MeshRenderer.m_Materials grows from empty with native PPtr<Material> element type and applies.
                var soMr = new SerializedObject(mr);
                var mats = soMr.FindProperty("m_Materials");
                Assert.Equal("vector", mats.type);
                Assert.Equal("PPtr<Material>", mats.arrayElementType);
                Assert.Equal("PPtr<Material>", mats.FindPropertyRelative("Array.size").arrayElementType);
                mats.arraySize = 1;
                var m0 = mats.GetArrayElementAtIndex(0);
                Assert.Equal("PPtr<Material>", m0.type);
                m0.objectReferenceValue = mat;
                Assert.True(soMr.ApplyModifiedPropertiesWithoutUndo());
                Assert.Single(mr.sharedMaterials);
                Assert.Same(mat, mr.sharedMaterials[0]);

                // Sprite.m_ScriptableObjects reports PPtr<MonoBehaviour>.
                var tex = new Texture2D(4, 4);
                var sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));
                var soSprite = new SerializedObject(sprite);
                Assert.Equal("PPtr<MonoBehaviour>", soSprite.FindProperty("m_ScriptableObjects").arrayElementType);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mat);
            }
        }

        [Fact]
        public void MultiObjectMinArraySizeAppliesToFieldContainerAndString()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var a = CreateTarget();
            a.ints = new[] { 1, 2, 3 };
            a.ascii = "abcd";
            var b = CreateTarget();
            b.ints = new[] { 9 };
            b.ascii = "xy";

            var so = new SerializedObject(new Object[] { a, b });
            Assert.Equal(1, so.FindProperty("ints").arraySize);
            Assert.Equal(1, so.FindProperty("ints").minArraySize);
            Assert.Equal(1, so.FindProperty("ints.Array").arraySize);
            Assert.Equal(1, so.FindProperty("ints.Array").minArraySize);
            Assert.Equal(2, so.FindProperty("ascii").arraySize);
            Assert.Equal(2, so.FindProperty("ascii").minArraySize);
            Assert.Equal(2, so.FindProperty("ascii.Array").arraySize);
            Assert.Equal(2, so.FindProperty("ascii.Array").minArraySize);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsPreviousArrayLayout()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var target = CreateTarget();
            var so = new SerializedObject(target);

            var ints = so.FindProperty("ints");
            var arr = ints.FindPropertyRelative("Array");
            var size = ints.FindPropertyRelative("Array.size");
            var d0 = ints.FindPropertyRelative("Array.data[0]");

            Assert.Equal(0, ints.depth);
            Assert.Equal(1, arr.depth);
            Assert.Equal(2, size.depth);
            Assert.Equal(2, d0.depth);
            Assert.Equal("int", size.type);
            Assert.False(arr.isArray);
            Assert.Equal("", size.arrayElementType);
            Assert.Equal("UInt8", so.FindProperty("bytes").arrayElementType);
            Assert.Equal("vector", so.FindProperty("structs").type);
            Assert.False(so.FindProperty("ascii").hasChildren);
            Assert.Null(so.FindProperty("ascii.Array"));
        }

        sealed class LogCapture : ILogHandler, IDisposable
        {
            readonly ILogHandler m_Previous;
            public readonly List<string> Lines = new List<string>();
            public LogCapture()
            {
                m_Previous = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = this;
            }
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                Lines.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            }
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
            public void Dispose() => Debug.unityLogger.logHandler = m_Previous;
        }

        [Fact]
        public void IsFixedBufferSuppressesStubWarningOnMeasuredReleaseAndRetainsItOnUnmeasured()
        {
            const string key = "SerializedProperty.isFixedBuffer";
            var target = CreateTarget();

            using (TestRelease.Pin(TestRelease.Measured))
            {
                Unbound.Runtime.Stubs.Forget(key);
                using var logs = new LogCapture();
                var so = new SerializedObject(target);
                Assert.False(so.FindProperty("ints").isFixedBuffer);
                Assert.False(so.FindProperty("ints.Array").isFixedBuffer);
                Assert.DoesNotContain(logs.Lines, l => l.Contains(key));
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Unbound.Runtime.Stubs.Forget(key);
                using var logs = new LogCapture();
                var so = new SerializedObject(target);
                Assert.False(so.FindProperty("ints").isFixedBuffer);
                Assert.Contains(logs.Lines, l => l.Contains(key));
                Unbound.Runtime.Stubs.Forget(key);
            }
        }

        [Fact]
        public void BoxedArrayAssignPreservesNativeElementTypeAndCopyFromArrayContainerApplies()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("BoxedMr");
            var shader = Shader.Create("Sprites/Default", 3000);
            var mat = new Material(shader) { name = "Mat" };
            var mr = go.AddComponent<MeshRenderer>();
            try
            {
                var soMr = new SerializedObject(mr);
                var mats = soMr.FindProperty("m_Materials");
                mats.boxedValue = new[] { mat };
                Assert.Equal("PPtr<Material>", mats.GetArrayElementAtIndex(0).type);
                Assert.True(soMr.ApplyModifiedPropertiesWithoutUndo());
                Assert.Single(mr.sharedMaterials);
                Assert.Same(mat, mr.sharedMaterials[0]);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mat);
            }

            // CopyFromSerializedProperty on an .Array container of the same length marks the array dirty and applies.
            var src = CreateTarget();
            src.ints = new[] { 77, 88 };
            var dst = CreateTarget();
            dst.ints = new[] { 10, 20 };
            var soSrc = new SerializedObject(src);
            var soDst = new SerializedObject(dst);
            soDst.CopyFromSerializedProperty(soSrc.FindProperty("ints.Array"));
            Assert.True(soDst.ApplyModifiedPropertiesWithoutUndo());
            Assert.Equal(new[] { 77, 88 }, dst.ints);
        }
    }
}
