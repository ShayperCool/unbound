using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Profiling;
using UnityEditor;
using UnityEditor.Profiling;
using UnityEditorInternal;
using UnityEngine;

public static class ProfilerFrameDataRunner
{
    const string OutVar = "PROFILER_FRAME_DATA_OUT";
    const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else if (value is double d) text = d.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try
        {
            var r = f();
            return r == null ? "null" : r.ToString();
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return "ERR:" + e.GetType().Name;
        }
        catch (Exception e)
        {
            return "ERR:" + e.GetType().Name;
        }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordConstantsAndStructs();
            RecordInvalidRawView();
            RecordInvalidHierarchyView();
            RecordStaticHelpers();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    static void RecordConstantsAndStructs()
    {
        Emit("const.fdv",
            $"{FrameDataView.invalidMarkerId}|{FrameDataView.invalidThreadIndex}|{FrameDataView.invalidThreadId}");
        Emit("const.raw", RawFrameDataView.invalidSampleIndex);
        Emit("const.hier",
            $"{HierarchyFrameDataView.invalidSampleId}|{HierarchyFrameDataView.columnDontSort}|" +
            $"{HierarchyFrameDataView.columnName}|{HierarchyFrameDataView.columnTotalPercent}|" +
            $"{HierarchyFrameDataView.columnSelfPercent}|{HierarchyFrameDataView.columnCalls}|" +
            $"{HierarchyFrameDataView.columnGcMemory}|{HierarchyFrameDataView.columnTotalTime}|" +
            $"{HierarchyFrameDataView.columnSelfTime}|{HierarchyFrameDataView.columnWarningCount}|" +
            $"{HierarchyFrameDataView.columnObjectName}|{HierarchyFrameDataView.columnStartTime}");

        var uoi = default(FrameDataView.UnityObjectInfo);
        Emit("struct.uoi", $"name={uoi.name ?? "null"}|nt={uoi.nativeTypeIndex}|go={uoi.relatedGameObjectInstanceId}|alloc={uoi.allocationRootId}");
        var nti = default(FrameDataView.UnityObjectNativeTypeInfo);
        Emit("struct.nti", $"name={nti.name ?? "null"}|base={nti.baseNativeTypeIndex}");
        var gfx = default(FrameDataView.GfxResourceInfo);
        Emit("struct.gfx", $"alloc={gfx.relatedAllocationRootId}|inst={gfx.relatedInstanceId}");
        var cat = default(ProfilerCategoryInfo);
        Emit("struct.cat", $"id={cat.id}|name={cat.name ?? "null"}|flags={(int)cat.flags}|rgba={cat.color.r},{cat.color.g},{cat.color.b},{cat.color.a}");
    }

    static void RecordInvalidRawView()
    {
        var raw = ProfilerDriver.GetRawFrameDataView(-1, 0);
        Emit("raw.negFrame.null", raw == null);
        if (raw == null) return;

        try
        {
            Emit("raw.invalid.props",
                $"valid={raw.valid}|fi={TryEval(() => raw.frameIndex)}|ti={TryEval(() => raw.threadIndex)}|" +
                $"tg={TryEval(() => raw.threadGroupName)}|tn={TryEval(() => raw.threadName)}|tid={TryEval(() => raw.threadId)}|" +
                $"stMs={TryEval(() => raw.frameStartTimeMs)}|stNs={TryEval(() => raw.frameStartTimeNs)}|" +
                $"tMs={TryEval(() => raw.frameTimeMs)}|tNs={TryEval(() => raw.frameTimeNs)}|" +
                $"gMs={TryEval(() => raw.frameGpuTimeMs)}|gNs={TryEval(() => raw.frameGpuTimeNs)}|" +
                $"fps={TryEval(() => raw.frameFps)}|sc={TryEval(() => raw.sampleCount)}|md={TryEval(() => raw.maxDepth)}");

            Emit("raw.invalid.markers",
                $"idNull={TryEval(() => raw.GetMarkerId(null))}|idEmpty={TryEval(() => raw.GetMarkerId(""))}|" +
                $"idMain={TryEval(() => raw.GetMarkerId("Main Thread"))}|name={TryEval(() => raw.GetMarkerName(0))}|" +
                $"cat={TryEval(() => raw.GetMarkerCategoryIndex(0))}|flags={TryEval(() => (int)raw.GetMarkerFlags(0))}|" +
                $"meta={TryEval(() => raw.GetMarkerMetadataInfo(0)?.Length)}");

            var markers = new List<FrameDataView.MarkerInfo>();
            Emit("raw.invalid.getMarkers", TryEval(() => { raw.GetMarkers(markers); return markers.Count; }));
            var cats = new List<ProfilerCategoryInfo>();
            Emit("raw.invalid.getCats", TryEval(() => { raw.GetAllCategories(cats); return cats.Count; }));
            Emit("raw.invalid.catInfo", TryEval(() => raw.GetCategoryInfo(0).name ?? "null"));

            Emit("raw.invalid.counters",
                $"has={TryEval(() => raw.HasCounterValue(0))}|i={TryEval(() => raw.GetCounterValueAsInt(0))}|" +
                $"l={TryEval(() => raw.GetCounterValueAsLong(0))}|f={TryEval(() => raw.GetCounterValueAsFloat(0))}|" +
                $"d={TryEval(() => raw.GetCounterValueAsDouble(0))}");

            Emit("raw.invalid.metadata",
                $"fCnt={TryEval(() => raw.GetFrameMetaDataCount(Guid.Empty, 0))}|" +
                $"sCnt={TryEval(() => raw.GetSessionMetaDataCount(Guid.Empty, 0))}|" +
                $"fArr={TryEval(() => { using var a = raw.GetFrameMetaData<byte>(Guid.Empty, 0); return a.Length; })}");

            Emit("raw.invalid.objects",
                $"uoi={TryEval(() => raw.GetUnityObjectInfo(0, out _))}|" +
                $"nti={TryEval(() => raw.GetUnityObjectNativeTypeInfo(0, out _))}|" +
                $"ntiCnt={TryEval(() => raw.GetUnityObjectNativeTypeInfoCount())}|" +
                $"gfx={TryEval(() => raw.GetGfxResourceInfo(0, out _))}|" +
                $"meth={TryEval(() => raw.ResolveMethodInfo(0).methodName ?? "null")}");

            Emit("raw.invalid.samples",
                $"name={TryEval(() => raw.GetSampleName(0))}|mid={TryEval(() => raw.GetSampleMarkerId(0))}|" +
                $"flags={TryEval(() => (int)raw.GetSampleFlags(0))}|cat={TryEval(() => raw.GetSampleCategoryIndex(0))}|" +
                $"stMs={TryEval(() => raw.GetSampleStartTimeMs(0))}|stNs={TryEval(() => raw.GetSampleStartTimeNs(0))}|" +
                $"tMs={TryEval(() => raw.GetSampleTimeMs(0))}|tNs={TryEval(() => raw.GetSampleTimeNs(0))}|" +
                $"ch={TryEval(() => raw.GetSampleChildrenCount(0))}|chr={TryEval(() => raw.GetSampleChildrenCountRecursive(0))}|" +
                $"mc={TryEval(() => raw.GetSampleMetadataCount(0))}|ms={TryEval(() => raw.GetSampleMetadataAsString(0, 0))}|" +
                $"mi={TryEval(() => raw.GetSampleMetadataAsInt(0, 0))}|ml={TryEval(() => raw.GetSampleMetadataAsLong(0, 0))}|" +
                $"mf={TryEval(() => raw.GetSampleMetadataAsFloat(0, 0))}|md={TryEval(() => raw.GetSampleMetadataAsDouble(0, 0))}");

            var cs = new List<ulong>();
            var fe = new List<RawFrameDataView.FlowEvent>();
            Emit("raw.invalid.lists",
                $"cs={TryEval(() => { raw.GetSampleCallstack(0, cs); return cs.Count; })}|" +
                $"sfe={TryEval(() => { raw.GetSampleFlowEvents(0, fe); return fe.Count; })}|" +
                $"fe={TryEval(() => { raw.GetFlowEvents(fe); return fe.Count; })}");
            Emit("raw.invalid.nullLists",
                $"markers={TryEval(() => { raw.GetMarkers(null); return 0; })}|" +
                $"cats={TryEval(() => { raw.GetAllCategories(null); return 0; })}|" +
                $"cs={TryEval(() => { raw.GetSampleCallstack(0, null); return 0; })}|" +
                $"sfe={TryEval(() => { raw.GetSampleFlowEvents(0, null); return 0; })}|" +
                $"fe={TryEval(() => { raw.GetFlowEvents(null); return 0; })}");

            var raw2 = ProfilerDriver.GetRawFrameDataView(-1, 0);
            Emit("raw.invalid.eq",
                $"sameEq={raw.Equals(raw)}|otherEq={raw.Equals(raw2)}|nullEq={raw.Equals(null)}|hash={TryEval(() => raw.GetHashCode())}");
            raw2?.Dispose();
        }
        finally
        {
            raw.Dispose();
            raw.Dispose();
            Emit("raw.afterDoubleDispose", $"valid={raw.valid}");
        }
    }

    static void RecordInvalidHierarchyView()
    {
        var hier = ProfilerDriver.GetHierarchyFrameDataView(-1, 0, HierarchyFrameDataView.ViewModes.MergeSamplesWithTheSameName, HierarchyFrameDataView.columnTotalTime, false);
        Emit("hier.negFrame.null", hier == null);
        if (hier == null) return;

        try
        {
            Emit("hier.invalid.props",
                $"valid={hier.valid}|vm={TryEval(() => (int)hier.viewMode)}|sc={TryEval(() => hier.sortColumn)}|asc={TryEval(() => hier.sortColumnAscending)}");
            Emit("hier.invalid.items",
                $"root={TryEval(() => hier.GetRootItemID())}|mid={TryEval(() => hier.GetItemMarkerID(0))}|" +
                $"flags={TryEval(() => (int)hier.GetItemMarkerFlags(0))}|cat={TryEval(() => hier.GetItemCategoryIndex(0))}|" +
                $"depth={TryEval(() => hier.GetItemDepth(0))}|hasCh={TryEval(() => hier.HasItemChildren(0))}|" +
                $"name={TryEval(() => hier.GetItemName(0))}|inst={TryEval(() => hier.GetItemInstanceID(0))}|" +
                $"path={TryEval(() => hier.GetItemPath(0))}|merged={TryEval(() => hier.GetItemMergedSamplesCount(0))}");
            Emit("hier.invalid.cols",
                $"str={TryEval(() => hier.GetItemColumnData(0, HierarchyFrameDataView.columnTotalTime))}|" +
                $"sng={TryEval(() => hier.GetItemColumnDataAsSingle(0, HierarchyFrameDataView.columnTotalTime))}|" +
                $"flt={TryEval(() => hier.GetItemColumnDataAsFloat(0, HierarchyFrameDataView.columnTotalTime))}|" +
                $"dbl={TryEval(() => hier.GetItemColumnDataAsDouble(0, HierarchyFrameDataView.columnTotalTime))}");
            Emit("hier.invalid.meta",
                $"cnt={TryEval(() => hier.GetItemMetadataCount(0))}|str={TryEval(() => hier.GetItemMetadata(0, 0))}|" +
                $"flt={TryEval(() => hier.GetItemMetadataAsFloat(0, 0))}|lng={TryEval(() => hier.GetItemMetadataAsLong(0, 0))}|" +
                $"mcnt={TryEval(() => hier.GetItemMergedSamplesMetadataCount(0, 0))}|mlng={TryEval(() => hier.GetItemMergedSamplesMetadataAsLong(0, 0, 0))}");

            var ints = new List<int>();
            var ulongs = new List<ulong>();
            Emit("hier.invalid.lists",
                $"ch={TryEval(() => { hier.GetItemChildren(0, ints); return ints.Count; })}|" +
                $"anc={TryEval(() => { hier.GetItemAncestors(0, ints); return ints.Count; })}|" +
                $"desc={TryEval(() => { hier.GetItemDescendantsThatHaveChildren(0, ints); return ints.Count; })}|" +
                $"rawIdx={TryEval(() => { hier.GetItemRawFrameDataViewIndices(0, ints); return ints.Count; })}|" +
                $"contains={TryEval(() => hier.ItemContainsRawFrameDataViewIndex(0, 0))}|" +
                $"cs={TryEval(() => { hier.GetItemCallstack(0, ulongs); return ulongs.Count; })}|" +
                $"mcs={TryEval(() => { hier.GetItemMergedSampleCallstack(0, 0, ulongs); return ulongs.Count; })}|" +
                $"rcs={TryEval(() => hier.ResolveItemMergedSampleCallstack(0, 0))}|" +
                $"idPath={TryEval(() => { hier.GetItemMarkerIDPath(0, ints); return ints.Count; })}|" +
                $"sort={TryEval(() => { hier.Sort(HierarchyFrameDataView.columnName, true); return "ok"; })}");
            Emit("hier.invalid.nullLists",
                $"ch={TryEval(() => { hier.GetItemChildren(0, null); return 0; })}|" +
                $"anc={TryEval(() => { hier.GetItemAncestors(0, null); return 0; })}|" +
                $"desc={TryEval(() => { hier.GetItemDescendantsThatHaveChildren(0, null); return 0; })}|" +
                $"rawIdx={TryEval(() => { hier.GetItemRawFrameDataViewIndices(0, null); return 0; })}|" +
                $"cs={TryEval(() => { hier.GetItemCallstack(0, null); return 0; })}|" +
                $"mcs={TryEval(() => { hier.GetItemMergedSampleCallstack(0, 0, null); return 0; })}|" +
                $"idPath={TryEval(() => { hier.GetItemMarkerIDPath(0, null); return 0; })}|" +
                $"mcStr={TryEval(() => { hier.GetItemMergedSamplesColumnData(0, 0, null); return 0; })}|" +
                $"mcFlt={TryEval(() => { hier.GetItemMergedSamplesColumnDataAsFloats(0, 0, null); return 0; })}|" +
                $"mcDbl={TryEval(() => { hier.GetItemMergedSamplesColumnDataAsDoubles(0, 0, null); return 0; })}|" +
                $"mcInst={TryEval(() => { hier.GetItemMergedSamplesInstanceID(0, null); return 0; })}");

            var hier2 = ProfilerDriver.GetHierarchyFrameDataView(-1, 0, HierarchyFrameDataView.ViewModes.Default, HierarchyFrameDataView.columnName, true);
            var rawOther = ProfilerDriver.GetRawFrameDataView(-1, 0);
            Emit("hier.invalid.eq",
                $"sameEq={hier.Equals(hier)}|otherEq={hier.Equals(hier2)}|rawEq={hier.Equals(rawOther)}|nullEq={hier.Equals(null)}|hash={TryEval(() => hier.GetHashCode())}");
            hier2?.Dispose();
            rawOther?.Dispose();
        }
        finally
        {
            hier.Dispose();
            hier.Dispose();
            Emit("hier.afterDoubleDispose", $"valid={hier.valid}");
        }
    }

    static void RecordStaticHelpers()
    {
        Emit("driver.frameRange", $"first={ProfilerDriver.firstFrameIndex}|last={ProfilerDriver.lastFrameIndex}");
        var mCatColor = typeof(FrameDataView).GetMethod("GetMarkerCategoryColor", AnyStatic);
        string CatColor(ushort id) => TryEval(() =>
        {
            var c = (Color32)mCatColor.Invoke(null, new object[] { id });
            return $"{c.r},{c.g},{c.b},{c.a}";
        });
        var customCat = new ProfilerCategory("ProbeCustomFrameDataCat", ProfilerCategoryColor.Animation);
        Emit("static.catColors",
            $"c0={CatColor(0)}|c1={CatColor(1)}|c5={CatColor(5)}|c38={CatColor(38)}|c39={CatColor(39)}|custom={CatColor((ushort)customCat)}|cMax={CatColor(65535)}");
        Emit("struct.catRef", System.Runtime.CompilerServices.RuntimeHelpers.IsReferenceOrContainsReferences<ProfilerCategoryInfo>());
        var mThreadIdx = typeof(ProfilerTimeSampleSelection).GetMethod("GetThreadIndex", AnyStatic, null, new[] { typeof(int), typeof(string), typeof(string), typeof(ulong) }, null);
        Emit("static.threadIdx",
            $"neg={TryEval(() => mThreadIdx.Invoke(null, new object[] { -1, "", "Main Thread", 0UL }))}|" +
            $"zero={TryEval(() => mThreadIdx.Invoke(null, new object[] { 0, "", "Main Thread", 0UL }))}|" +
            $"nulls={TryEval(() => mThreadIdx.Invoke(null, new object[] { -1, null, null, 0UL }))}");
    }
}
