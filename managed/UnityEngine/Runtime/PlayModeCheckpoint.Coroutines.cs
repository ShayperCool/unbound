using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class PlayModeCheckpoint
    {
        // Coroutine wait-condition wire tags (UBCK v2).
        const byte CoroutineWaitNextFrame = 0;
        const byte CoroutineWaitForSeconds = 1;
        const byte CoroutineWaitForSecondsRealtime = 2;
        const byte CoroutineWaitForFixedUpdate = 3;
        const byte CoroutineWaitForEndOfFrame = 4;
        const byte CoroutineWaitOtherCoroutine = 5;
        const byte CoroutineWaitUntil = 6;
        const byte CoroutineWaitWhile = 7;
        const byte CoroutineWaitCustomYield = 8;

        // Compact yield-instruction subtags for ValYieldInstruction.
        const byte YieldSubFixedUpdate = 1;
        const byte YieldSubEndOfFrame = 2;
        const byte YieldSubSeconds = 3;
        const byte YieldSubSecondsRealtime = 4;
        const byte YieldSubWaitUntil = 5;
        const byte YieldSubWaitWhile = 6;

        const int MaxActiveCoroutines = 65_536;
        const int MaxCoroutineStackDepth = 64;
        const int MaxDelegateParams = 32;

        static readonly Dictionary<Type, TypePlan> s_CoroutineTypePlans = new Dictionary<Type, TypePlan>();

        internal static void ClearCoroutineCaches()
        {
            s_CoroutineTypePlans.Clear();
        }

        static TypePlan GetCoroutineTypePlan(Type type)
        {
            if (s_CoroutineTypePlans.TryGetValue(type, out var plan)) return plan;
            plan = new TypePlan(type, coroutineMode: true);
            s_CoroutineTypePlans[type] = plan;
            return plan;
        }

        // ------------------------------------------------------------------ Active Coroutine Indexing

        static void IndexActiveCoroutines(CaptureContext ctx)
        {
            var live = new List<CoroutineState>();
            Coroutines.SnapshotActive(live);
            for (int i = 0; i < live.Count; i++)
            {
                var st = live[i];
                if (st == null || st.Done || st.Owner == null || st.Owner.m_Destroyed || st.Top == null)
                    continue;
                if (!ctx.ObjToCheckpointId.TryGetValue(st.Owner, out uint ownerCompId))
                    continue;
                uint cid = (uint)(ctx.ActiveCoroutines.Count + 1);
                ctx.ActiveCoroutines.Add((cid, ownerCompId, st));
                ctx.CoroutineStateToId[st] = cid;
                if (st.Handle != IntPtr.Zero)
                    ctx.CoroutineHandleToId[st.Handle] = cid;
            }
        }

        // ------------------------------------------------------------------ Active Coroutine Capture

        sealed class CapturedCoroutineEntry
        {
            public uint Cid;
            public uint OwnerCompId;
            public uint MethodNameIdx;
            public uint WaitingOnCid; // non-zero only when WaitKind == CoroutineWaitOtherCoroutine
            public string OwnerTypeName;
            public string MethodName;
            public byte[] Payload;
        }

        static List<CapturedCoroutineEntry> CaptureActiveCoroutines(CaptureContext ctx)
        {
            var entries = new List<CapturedCoroutineEntry>(ctx.ActiveCoroutines.Count);
            if (ctx.ActiveCoroutines.Count == 0)
                return entries;

            var excludedCids = new HashSet<uint>();
            var passAddedObjs = new List<object>();
            var buf = new BinWriter(512);

            // Capture in a pass; if fixed-point pruning drops any coroutine that depended on a failed
            // target coroutine, roll back all managed object IDs registered during this pass and
            // re-capture only the surviving set so no ValManagedObject definition is orphaned behind
            // a dangling ValManagedBackRef in a later coroutine.
            while (true)
            {
                entries.Clear();
                passAddedObjs.Clear();
                uint passBaselineNextManagedId = ctx.NextManagedId;

                for (int i = 0; i < ctx.ActiveCoroutines.Count; i++)
                {
                    var (cid, ownerCompId, state) = ctx.ActiveCoroutines[i];
                    if (excludedCids.Contains(cid))
                        continue;

                    var stack = state.SnapshotStack();
                    string ownerName = state.Owner != null ? state.Owner.GetType().Name : "MonoBehaviour";
                    string methodLabel = !string.IsNullOrEmpty(state.MethodName)
                        ? state.MethodName
                        : (stack.Length > 0 ? stack[0].GetType().Name : "Coroutine");

                    if (stack.Length == 0 || stack.Length > MaxCoroutineStackDepth)
                    {
                        excludedCids.Add(cid);
                        ctx.RecordSkipped("coroutine_non_serializable", ownerName, $"{ownerName}.{methodLabel} (invalid stack depth {stack.Length})");
                        continue;
                    }

                    buf.Reset();
                    ctx.BeginCoroutineCapture();
                    uint waitingOnCid = 0;
                    try
                    {
                        // 1. Serialize wait condition first so non-serializable waits (AsyncOperation,
                        //    unrestorable WaitUntil predicate, etc.) reject immediately.
                        if (!TryWriteCoroutineWait(ctx, state, buf, out waitingOnCid))
                        {
                            if (!ctx.CoroutineCaptureFailed)
                                ctx.FailCoroutineCapture("coroutine_non_serializable_wait", state.Waiting?.GetType().Name ?? "wait", $"{ownerName}.{methodLabel}");
                        }

                        // 2. Serialize every IEnumerator frame on the call stack [bottom..top].
                        if (!ctx.CoroutineCaptureFailed)
                        {
                            buf.WriteVarU32((uint)stack.Length);
                            for (int s = 0; s < stack.Length; s++)
                            {
                                var frame = stack[s];
                                if (frame == null)
                                {
                                    ctx.FailCoroutineCapture("null_enumerator_frame", "IEnumerator", $"{ownerName}.{methodLabel}[{s}]");
                                    break;
                                }
                                WriteValue(ctx, frame, typeof(object), buf, depth: 0, $"{ownerName}.{methodLabel}[{s}]");
                                if (ctx.CoroutineCaptureFailed) break;
                            }
                        }
                    }
                    catch (Exception ex)
                    {
                        ctx.FailCoroutineCapture("coroutine_capture_exception", ex.GetType().Name, $"{ownerName}.{methodLabel}: {ex.Message}");
                    }

                    if (ctx.CoroutineCaptureFailed)
                    {
                        string reason = ctx.CoroutineFailReason ?? "coroutine_non_serializable";
                        string failType = ctx.CoroutineFailType ?? (stack[0]?.GetType().Name ?? "Coroutine");
                        string failField = ctx.CoroutineFailField ?? $"{ownerName}.{methodLabel}";
                        ctx.RollbackCoroutineCapture();
                        excludedCids.Add(cid);
                        ctx.RecordSkipped("coroutine_non_serializable", failType, $"{ownerName}.{methodLabel}: {reason} ({failField})");
                        continue;
                    }

                    ctx.CommitCoroutineCapture(passAddedObjs);
                    entries.Add(new CapturedCoroutineEntry
                    {
                        Cid = cid,
                        OwnerCompId = ownerCompId,
                        MethodNameIdx = ctx.Tables.InternString(state.MethodName ?? ""),
                        WaitingOnCid = waitingOnCid,
                        OwnerTypeName = ownerName,
                        MethodName = methodLabel,
                        Payload = buf.ToArray(),
                    });
                }

                // Fixed-point prune: if coroutine A was waiting on coroutine B (yield return StartCoroutine(B))
                // and B failed serialization, exclude A cleanly rather than leaving it stalled forever.
                bool prunedAny = false;
                if (entries.Count > 0)
                {
                    var capturedIds = new HashSet<uint>();
                    for (int i = 0; i < entries.Count; i++) capturedIds.Add(entries[i].Cid);

                    bool removedInRound;
                    do
                    {
                        removedInRound = false;
                        for (int i = entries.Count - 1; i >= 0; i--)
                        {
                            var e = entries[i];
                            if (e.WaitingOnCid != 0 && !capturedIds.Contains(e.WaitingOnCid))
                            {
                                capturedIds.Remove(e.Cid);
                                entries.RemoveAt(i);
                                excludedCids.Add(e.Cid);
                                ctx.RecordSkipped("coroutine_non_serializable", e.OwnerTypeName,
                                    $"{e.OwnerTypeName}.{e.MethodName}: waiting_on_skipped_coroutine");
                                removedInRound = true;
                                prunedAny = true;
                            }
                        }
                    } while (removedInRound);
                }

                if (!prunedAny)
                    return entries;

                // Roll back managed object IDs registered during this pass and re-capture surviving
                // coroutines cleanly so shared managed objects are defined in a surviving coroutine.
                ctx.RollbackManagedObjects(passAddedObjs, passBaselineNextManagedId);
                if (entries.Count == 0)
                    return entries;
            }
        }

        static bool TryWriteCoroutineWait(CaptureContext ctx, CoroutineState state, BinWriter w, out uint waitingOnCid)
        {
            waitingOnCid = 0;
            int waitFrameOffset = state.WaitFrame - Time.s_FrameCount;
            object waiting = state.Waiting;

            if (waiting == null)
            {
                w.WriteU8(CoroutineWaitNextFrame);
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitForSeconds wfs)
            {
                w.WriteU8(CoroutineWaitForSeconds);
                w.WriteF32(wfs.m_Seconds);
                w.WriteZigZag32(state.Timed.Frame - Time.s_FrameCount);
                w.WriteF64(state.Timed.Until - Time.s_Time);
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitForSecondsRealtime wfsr)
            {
                w.WriteU8(CoroutineWaitForSecondsRealtime);
                WriteWaitForSecondsRealtimeBody(wfsr, w);
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitForFixedUpdate)
            {
                w.WriteU8(CoroutineWaitForFixedUpdate);
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitForEndOfFrame)
            {
                w.WriteU8(CoroutineWaitForEndOfFrame);
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is CoroutineState otherState)
            {
                if (otherState.Done)
                {
                    w.WriteU8(CoroutineWaitNextFrame);
                    w.WriteZigZag32(waitFrameOffset);
                    return true;
                }
                if (!ctx.CoroutineStateToId.TryGetValue(otherState, out uint targetCid))
                {
                    ctx.FailCoroutineCapture("untracked_target_coroutine", nameof(CoroutineState), "yield return StartCoroutine");
                    return false;
                }
                waitingOnCid = targetCid;
                w.WriteU8(CoroutineWaitOtherCoroutine);
                w.WriteVarU32(targetCid);
                w.WriteBool(ReferenceEquals(otherState.Waiter, state));
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is Coroutine otherHandle)
            {
                var resolved = Coroutines.Find(otherHandle.m_Ptr);
                if (resolved == null || resolved.Done)
                {
                    w.WriteU8(CoroutineWaitNextFrame);
                    w.WriteZigZag32(waitFrameOffset);
                    return true;
                }
                if (!ctx.CoroutineStateToId.TryGetValue(resolved, out uint targetCid))
                {
                    ctx.FailCoroutineCapture("untracked_target_coroutine", nameof(Coroutine), "yield return Coroutine");
                    return false;
                }
                waitingOnCid = targetCid;
                w.WriteU8(CoroutineWaitOtherCoroutine);
                w.WriteVarU32(targetCid);
                w.WriteBool(ReferenceEquals(resolved.Waiter, state));
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitUntil wu)
            {
                w.WriteU8(CoroutineWaitUntil);
                if (!TryWriteWaitPredicateBody(ctx, wu.Predicate, wu.TimeoutCallback, wu.TimeoutMode, wu.MaxExecutionTime, w, depth: 0, "WaitUntil"))
                    return false;
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is WaitWhile ww)
            {
                w.WriteU8(CoroutineWaitWhile);
                if (!TryWriteWaitPredicateBody(ctx, ww.Predicate, ww.TimeoutCallback, ww.TimeoutMode, ww.MaxExecutionTime, w, depth: 0, "WaitWhile"))
                    return false;
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }
            if (waiting is AsyncOperation)
            {
                ctx.FailCoroutineCapture("async_operation_wait", SafeTypeName(waiting.GetType()), "yield return AsyncOperation");
                return false;
            }
            if (waiting is CustomYieldInstruction custom)
            {
                w.WriteU8(CoroutineWaitCustomYield);
                WriteValue(ctx, custom, typeof(object), w, depth: 0, SafeTypeName(custom.GetType()));
                if (ctx.CoroutineCaptureFailed) return false;
                w.WriteZigZag32(waitFrameOffset);
                return true;
            }

            // Unity treats any other yielded object (numbers, strings, etc.) identically to `yield return null`.
            w.WriteU8(CoroutineWaitNextFrame);
            w.WriteZigZag32(waitFrameOffset);
            return true;
        }

        // ------------------------------------------------------------------ YieldInstruction & Delegate Helpers

        static void WriteWaitForSecondsRealtimeBody(WaitForSecondsRealtime wfsr, BinWriter w)
        {
            w.WriteF32(wfsr.waitTime);
            bool hasDeadline = wfsr.WaitUntilTime >= 0f;
            w.WriteBool(hasDeadline);
            if (hasDeadline)
                w.WriteF32(Math.Max(0f, wfsr.WaitUntilTime - Time.realtimeSinceStartup));
        }

        static WaitForSecondsRealtime ReadWaitForSecondsRealtimeBody(ref BinReader r)
        {
            float waitTime = r.ReadF32();
            bool hasDeadline = r.ReadBool();
            float remaining = hasDeadline ? r.ReadF32() : -1f;
            var inst = new WaitForSecondsRealtime(waitTime);
            if (hasDeadline)
                inst.WaitUntilTime = Time.realtimeSinceStartup + Math.Max(0f, remaining);
            return inst;
        }

        static bool TryWriteWaitPredicateBody(
            CaptureContext ctx,
            Func<bool> predicate,
            Action timeoutCallback,
            WaitTimeoutMode timeoutMode,
            double maxExecutionTime,
            BinWriter w,
            int depth,
            string fieldPath)
        {
            if (predicate == null)
            {
                ctx.FailCoroutineCapture("null_wait_predicate", fieldPath, fieldPath);
                return false;
            }
            if (!TryWriteRestorableDelegate(ctx, predicate, w, depth + 1, $"{fieldPath}.Predicate"))
                return false;

            bool hasTimeout = maxExecutionTime != -1.0;
            w.WriteBool(hasTimeout);
            if (hasTimeout)
            {
                w.WriteU8((byte)timeoutMode);
                double remaining = maxExecutionTime - Coroutines.WaitTimeoutClock(timeoutMode);
                w.WriteF64(remaining);
                bool hasCb = timeoutCallback != null;
                w.WriteBool(hasCb);
                if (hasCb && !TryWriteRestorableDelegate(ctx, timeoutCallback, w, depth + 1, $"{fieldPath}.TimeoutCallback"))
                    return false;
            }
            return true;
        }

        static bool TryReadWaitPredicateBody(
            RestoreContext ctx,
            ref BinReader r,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache,
            out Func<bool> predicate,
            out Action timeoutCallback,
            out WaitTimeoutMode timeoutMode,
            out double maxExecutionTime)
        {
            predicate = ReadRestorableDelegate(ctx, ref r, instCache, statCache) as Func<bool>;
            timeoutCallback = null;
            timeoutMode = WaitTimeoutMode.Realtime;
            maxExecutionTime = -1.0;
            bool hasTimeout = r.ReadBool();
            if (hasTimeout)
            {
                timeoutMode = (WaitTimeoutMode)r.ReadU8();
                double remaining = r.ReadF64();
                double deadline = Coroutines.WaitTimeoutClock(timeoutMode) + remaining;
                maxExecutionTime = deadline == -1.0 ? Math.BitDecrement(-1.0) : deadline;
                bool hasCb = r.ReadBool();
                if (hasCb)
                {
                    timeoutCallback = ReadRestorableDelegate(ctx, ref r, instCache, statCache) as Action;
                    if (timeoutCallback == null) return false;
                }
            }
            return predicate != null;
        }

        /// <summary>Serializes a single-cast delegate whose method is statically resolvable and whose
        /// target (if any) is serializable in Tier 2. Used for WaitUntil/WaitWhile predicates and
        /// coroutine closures.</summary>
        static bool TryWriteRestorableDelegate(CaptureContext ctx, Delegate del, BinWriter w, int depth, string fieldPath)
        {
            if (del == null)
            {
                w.WriteBool(false);
                return true;
            }
            var invocationList = del.GetInvocationList();
            if (invocationList.Length != 1)
            {
                ctx.FailCoroutineCapture("multicast_delegate", SafeTypeName(del.GetType()), fieldPath);
                return false;
            }
            var method = del.Method;
            if (method == null || method.DeclaringType == null || method.ContainsGenericParameters
                || method is System.Reflection.Emit.DynamicMethod)
            {
                ctx.FailCoroutineCapture("dynamic_or_open_delegate", SafeTypeName(del.GetType()), fieldPath);
                return false;
            }
            var parameters = method.GetParameters();
            if (parameters.Length > MaxDelegateParams)
            {
                ctx.FailCoroutineCapture("delegate_too_many_params", SafeTypeName(del.GetType()), fieldPath);
                return false;
            }
            Type[] genericArgs = method.IsGenericMethod ? method.GetGenericArguments() : Array.Empty<Type>();
            if (genericArgs.Length > MaxDelegateParams)
            {
                ctx.FailCoroutineCapture("delegate_too_many_generics", SafeTypeName(del.GetType()), fieldPath);
                return false;
            }

            bool hasTarget = del.Target != null;
            w.WriteBool(true);
            w.WriteVarU32(ctx.Tables.InternType(del.GetType()));
            w.WriteVarU32(ctx.Tables.InternType(method.DeclaringType));
            w.WriteVarU32(ctx.Tables.InternString(method.Name));
            w.WriteBool(method.IsStatic);
            w.WriteBool(hasTarget);
            w.WriteVarU32((uint)parameters.Length);
            for (int i = 0; i < parameters.Length; i++)
                w.WriteVarU32(ctx.Tables.InternType(parameters[i].ParameterType));
            w.WriteVarU32((uint)genericArgs.Length);
            for (int i = 0; i < genericArgs.Length; i++)
                w.WriteVarU32(ctx.Tables.InternType(genericArgs[i]));

            if (hasTarget)
            {
                WriteValue(ctx, del.Target, typeof(object), w, depth + 1, $"{fieldPath}.Target");
                if (ctx.CoroutineCaptureFailed) return false;
            }
            return true;
        }

        static Delegate ReadRestorableDelegate(
            RestoreContext ctx,
            ref BinReader r,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache)
        {
            bool present = r.ReadBool();
            if (!present) return null;

            var delegateType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
            var declaringType = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
            string methodName = ctx.Tables.GetString(r.ReadVarU32());
            bool isStatic = r.ReadBool();
            bool hasTarget = r.ReadBool();

            uint rawParamCount = r.ReadVarU32();
            if (rawParamCount > (uint)MaxDelegateParams)
                throw new InvalidDataException($"Checkpoint delegate param count {rawParamCount} exceeds limit.");
            int paramCount = (int)rawParamCount;
            var paramTypes = paramCount > 0 ? new Type[paramCount] : Type.EmptyTypes;
            bool paramsOk = true;
            for (int i = 0; i < paramCount; i++)
            {
                paramTypes[i] = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                if (paramTypes[i] == null) paramsOk = false;
            }

            uint rawGenCount = r.ReadVarU32();
            if (rawGenCount > (uint)MaxDelegateParams)
                throw new InvalidDataException($"Checkpoint delegate generic arg count {rawGenCount} exceeds limit.");
            int genCount = (int)rawGenCount;
            var genArgs = genCount > 0 ? new Type[genCount] : Type.EmptyTypes;
            bool gensOk = true;
            for (int i = 0; i < genCount; i++)
            {
                genArgs[i] = ctx.Tables.GetTypeByIndex(r.ReadVarU32());
                if (genArgs[i] == null) gensOk = false;
            }

            object target = null;
            bool targetSkipped = false;
            if (hasTarget)
                target = ReadValue(ctx, ref r, typeof(object), existingTarget: null, instCache, statCache, out targetSkipped);

            if (delegateType == null || declaringType == null || !paramsOk || !gensOk || targetSkipped || (hasTarget && target == null))
                return null;

            var method = FindExactDelegateMethod(declaringType, methodName, isStatic, paramTypes, genArgs);
            if (method == null) return null;

            try
            {
                return hasTarget
                    ? Delegate.CreateDelegate(delegateType, target, method, throwOnBindFailure: false)
                    : Delegate.CreateDelegate(delegateType, method, throwOnBindFailure: false);
            }
            catch (Exception)
            {
                return null;
            }
        }

        static MethodInfo FindExactDelegateMethod(Type declaringType, string name, bool isStatic, Type[] paramTypes, Type[] genArgs)
        {
            var flags = (isStatic ? BindingFlags.Static : BindingFlags.Instance)
                | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            MethodInfo[] methods;
            try { methods = declaringType.GetMethods(flags); }
            catch (Exception) { return null; }

            for (int i = 0; i < methods.Length; i++)
            {
                var m = methods[i];
                if (!string.Equals(m.Name, name, StringComparison.Ordinal)) continue;
                if (m.IsGenericMethodDefinition != (genArgs.Length > 0)) continue;
                if (genArgs.Length > 0 && m.GetGenericArguments().Length != genArgs.Length) continue;

                MethodInfo candidate = m;
                if (genArgs.Length > 0)
                {
                    try { candidate = m.MakeGenericMethod(genArgs); }
                    catch (Exception) { continue; }
                }
                var ps = candidate.GetParameters();
                if (ps.Length != paramTypes.Length) continue;
                bool match = true;
                for (int p = 0; p < ps.Length; p++)
                {
                    if (ps[p].ParameterType != paramTypes[p]) { match = false; break; }
                }
                if (match) return candidate;
            }
            return null;
        }

        static bool TryWriteYieldInstructionValue(CaptureContext ctx, object val, BinWriter w, int depth, string fieldPath)
        {
            if (val is WaitForFixedUpdate)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubFixedUpdate);
                return true;
            }
            if (val is WaitForEndOfFrame)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubEndOfFrame);
                return true;
            }
            if (val is WaitForSeconds wfs)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubSeconds);
                w.WriteF32(wfs.m_Seconds);
                return true;
            }
            if (val is WaitForSecondsRealtime wfsr)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubSecondsRealtime);
                WriteWaitForSecondsRealtimeBody(wfsr, w);
                return true;
            }
            if (ctx.InCoroutineCapture && val is WaitUntil wu)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubWaitUntil);
                TryWriteWaitPredicateBody(ctx, wu.Predicate, wu.TimeoutCallback, wu.TimeoutMode, wu.MaxExecutionTime, w, depth, fieldPath);
                return true;
            }
            if (ctx.InCoroutineCapture && val is WaitWhile ww)
            {
                w.WriteU8(ValYieldInstruction);
                w.WriteU8(YieldSubWaitWhile);
                TryWriteWaitPredicateBody(ctx, ww.Predicate, ww.TimeoutCallback, ww.TimeoutMode, ww.MaxExecutionTime, w, depth, fieldPath);
                return true;
            }
            return false;
        }

        static object ReadYieldInstructionValue(
            RestoreContext ctx,
            ref BinReader r,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache,
            out bool wasSkipped)
        {
            wasSkipped = false;
            byte sub = r.ReadU8();
            switch (sub)
            {
                case YieldSubFixedUpdate:
                    return new WaitForFixedUpdate();
                case YieldSubEndOfFrame:
                    return new WaitForEndOfFrame();
                case YieldSubSeconds:
                    return new WaitForSeconds(r.ReadF32());
                case YieldSubSecondsRealtime:
                    return ReadWaitForSecondsRealtimeBody(ref r);
                case YieldSubWaitUntil:
                {
                    if (!TryReadWaitPredicateBody(ctx, ref r, instCache, statCache, out var pred, out var cb, out var mode, out var maxTime))
                    {
                        wasSkipped = true;
                        return null;
                    }
                    return new WaitUntil(pred, cb, mode, maxTime);
                }
                case YieldSubWaitWhile:
                {
                    if (!TryReadWaitPredicateBody(ctx, ref r, instCache, statCache, out var pred, out var cb, out var mode, out var maxTime))
                    {
                        wasSkipped = true;
                        return null;
                    }
                    return new WaitWhile(pred, cb, mode, maxTime);
                }
                default:
                    throw new InvalidDataException($"Unknown ValYieldInstruction subtag {sub}.");
            }
        }

        // ------------------------------------------------------------------ Active Coroutine Restore

        struct RestoredCoroutineRecord
        {
            public uint Cid;
            public uint OwnerCompId;
            public string MethodName;
            public BinReader Payload;
            public CoroutineState Shell;
        }

        static RestoredCoroutineRecord[] ParseAndPreallocateCoroutines(RestoreContext ctx, ref BinReader r)
        {
            uint rawCount = r.ReadVarU32();
            if (rawCount > (uint)MaxActiveCoroutines || rawCount > (uint)r.Remaining)
                throw new InvalidDataException($"Checkpoint coroutine count {rawCount} out of bounds (remaining {r.Remaining}).");
            int count = (int)rawCount;
            var records = new RestoredCoroutineRecord[count];
            var seenCids = new HashSet<uint>();
            try
            {
                for (int i = 0; i < count; i++)
                {
                    uint cid = r.ReadVarU32();
                    if (cid == 0 || !seenCids.Add(cid))
                        throw new InvalidDataException($"Invalid or duplicate checkpoint coroutine id {cid}.");
                    uint ownerCompId = r.ReadVarU32();
                    string methodName = ctx.Tables.GetString(r.ReadVarU32());
                    var payload = r.ReadSubSlice();

                    CoroutineState shell = null;
                    if (ctx.IdToObject.TryGetValue(ownerCompId, out var obj) && obj is MonoBehaviour owner && !owner.m_Destroyed)
                    {
                        var handle = Coroutines.CreateRestoredShell(owner, string.IsNullOrEmpty(methodName) ? null : methodName, out shell);
                        ctx.RestoredCoroutines[cid] = handle;
                        ctx.RestoredCoroutineStates[cid] = shell;
                    }
                    records[i] = new RestoredCoroutineRecord
                    {
                        Cid = cid,
                        OwnerCompId = ownerCompId,
                        MethodName = methodName,
                        Payload = payload,
                        Shell = shell,
                    };
                }
            }
            catch
            {
                DiscardPreallocatedCoroutines(ctx, records);
                throw;
            }
            return records;
        }

        static void DiscardPreallocatedCoroutines(RestoreContext ctx, RestoredCoroutineRecord[] records)
        {
            if (records == null) return;
            for (int i = 0; i < records.Length; i++)
            {
                var shell = records[i].Shell;
                if (shell != null && !shell.Done)
                    Coroutines.DiscardRestoredShell(shell);
                if (records[i].Cid != 0)
                {
                    ctx.RestoredCoroutineStates.Remove(records[i].Cid);
                    ctx.RestoredCoroutines.Remove(records[i].Cid);
                }
            }
        }

        static void PopulateAndEnqueueCoroutines(
            RestoreContext ctx,
            RestoredCoroutineRecord[] records,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache)
        {
            if (records == null || records.Length == 0) return;

            // Track failed/discarded shells so any coroutine waiting on a failed shell is skipped cleanly.
            var ready = new List<(uint Cid, CoroutineState Shell)>(records.Length);
            var waiterLinks = new List<(CoroutineState Waiter, CoroutineState Target)>();

            ctx.InCoroutineRestore = true;
            try
            {
                for (int i = 0; i < records.Length; i++)
                {
                    var rec = records[i];
                    if (rec.Shell == null) continue;
                    var sub = rec.Payload;
                    bool ok = false;
                    try
                    {
                        ok = TryPopulateSingleCoroutine(ctx, rec.Shell, ref sub, instCache, statCache, out var directWaitTarget);
                        if (ok && directWaitTarget != null)
                            waiterLinks.Add((rec.Shell, directWaitTarget));
                    }
                    catch (Exception ex)
                    {
                        ctx.Report.RecordSkipped("coroutine_restore_failed", rec.Shell.Owner?.GetType().Name ?? "Coroutine",
                            $"{rec.MethodName}: {ex.Message}");
                        ok = false;
                    }

                    if (ok)
                    {
                        ready.Add((rec.Cid, rec.Shell));
                    }
                    else
                    {
                        Coroutines.DiscardRestoredShell(rec.Shell);
                        ctx.RestoredCoroutineStates.Remove(rec.Cid);
                        ctx.RestoredCoroutines.Remove(rec.Cid);
                    }
                }
            }
            finally
            {
                ctx.InCoroutineRestore = false;
                ctx.CoroutineRestoreFailed = false;
            }

            // Fixed-point prune BEFORE wiring waiter links or enqueuing: handles multi-level chains
            // (e.g. A waits on B, B waits on C, C failed -> both B and A are discarded cleanly).
            bool pruned;
            do
            {
                pruned = false;
                for (int i = ready.Count - 1; i >= 0; i--)
                {
                    var (cid, st) = ready[i];
                    if (st.Done || st.Owner == null || st.Owner.m_Destroyed)
                    {
                        if (!st.Done) Coroutines.DiscardRestoredShell(st);
                        ctx.RestoredCoroutineStates.Remove(cid);
                        ctx.RestoredCoroutines.Remove(cid);
                        ready.RemoveAt(i);
                        pruned = true;
                        continue;
                    }
                    if (st.Waiting is CoroutineState waitTarget && waitTarget.Done)
                    {
                        Coroutines.DiscardRestoredShell(st);
                        ctx.RestoredCoroutineStates.Remove(cid);
                        ctx.RestoredCoroutines.Remove(cid);
                        ctx.Report.RecordSkipped("coroutine_restore_failed", st.Owner.GetType().Name,
                            $"{st.MethodName}: target_coroutine_failed");
                        ready.RemoveAt(i);
                        pruned = true;
                    }
                }
            } while (pruned);

            // Wire up direct waiter links only for surviving target shells, and enqueue in exact captured order!
            for (int i = 0; i < waiterLinks.Count; i++)
            {
                var (waiter, target) = waiterLinks[i];
                if (!waiter.Done && !target.Done)
                    target.Waiter = waiter;
            }
            for (int i = 0; i < ready.Count; i++)
            {
                var st = ready[i].Shell;
                if (st.Done || st.Owner == null || st.Owner.m_Destroyed) continue;
                Coroutines.EnqueueRestored(st);
            }
        }

        static bool TryPopulateSingleCoroutine(
            RestoreContext ctx,
            CoroutineState shell,
            ref BinReader r,
            FieldInfo[][] instCache,
            FieldInfo[][] statCache,
            out CoroutineState directWaitTarget)
        {
            directWaitTarget = null;
            ctx.CoroutineRestoreFailed = false;
            byte waitKind = r.ReadU8();
            object waiting = null;
            FrameTimedWait timed = default;
            int waitFrame;

            switch (waitKind)
            {
                case CoroutineWaitNextFrame:
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                case CoroutineWaitForSeconds:
                {
                    float seconds = r.ReadF32();
                    int timedFrame = Time.s_FrameCount + r.ReadZigZag32();
                    double untilTime = Time.s_Time + r.ReadF64();
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    waiting = new WaitForSeconds(seconds);
                    timed = FrameTimedWait.FromAbsolute(timedFrame, untilTime);
                    break;
                }
                case CoroutineWaitForSecondsRealtime:
                    waiting = ReadWaitForSecondsRealtimeBody(ref r);
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                case CoroutineWaitForFixedUpdate:
                    waiting = new WaitForFixedUpdate();
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                case CoroutineWaitForEndOfFrame:
                    waiting = new WaitForEndOfFrame();
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                case CoroutineWaitOtherCoroutine:
                {
                    uint targetCid = r.ReadVarU32();
                    bool isDirectWaiter = r.ReadBool();
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    if (!ctx.RestoredCoroutineStates.TryGetValue(targetCid, out var target) || target == null || target.Done)
                    {
                        ctx.Report.RecordSkipped("coroutine_restore_failed", shell.Owner?.GetType().Name ?? "Coroutine",
                            $"{shell.MethodName}: missing target coroutine #{targetCid}");
                        return false;
                    }
                    waiting = target;
                    if (isDirectWaiter) directWaitTarget = target;
                    break;
                }
                case CoroutineWaitUntil:
                {
                    if (!TryReadWaitPredicateBody(ctx, ref r, instCache, statCache, out var pred, out var cb, out var mode, out var maxTime)
                        || ctx.CoroutineRestoreFailed)
                    {
                        ctx.Report.RecordSkipped("coroutine_restore_failed", "WaitUntil", $"{shell.MethodName}: predicate restore failed");
                        return false;
                    }
                    waiting = new WaitUntil(pred, cb, mode, maxTime);
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                }
                case CoroutineWaitWhile:
                {
                    if (!TryReadWaitPredicateBody(ctx, ref r, instCache, statCache, out var pred, out var cb, out var mode, out var maxTime)
                        || ctx.CoroutineRestoreFailed)
                    {
                        ctx.Report.RecordSkipped("coroutine_restore_failed", "WaitWhile", $"{shell.MethodName}: predicate restore failed");
                        return false;
                    }
                    waiting = new WaitWhile(pred, cb, mode, maxTime);
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    break;
                }
                case CoroutineWaitCustomYield:
                {
                    object custom = ReadValue(ctx, ref r, typeof(object), existingTarget: null, instCache, statCache, out bool skipped);
                    waitFrame = Time.s_FrameCount + r.ReadZigZag32();
                    if (skipped || ctx.CoroutineRestoreFailed || custom is not CustomYieldInstruction)
                    {
                        ctx.Report.RecordSkipped("coroutine_restore_failed", "CustomYieldInstruction", $"{shell.MethodName}: custom yield restore failed");
                        return false;
                    }
                    waiting = custom;
                    break;
                }
                default:
                    throw new InvalidDataException($"Unknown coroutine wait kind {waitKind}.");
            }

            uint rawStackCount = r.ReadVarU32();
            if (rawStackCount == 0 || rawStackCount > (uint)MaxCoroutineStackDepth)
                throw new InvalidDataException($"Invalid coroutine stack depth {rawStackCount}.");
            int stackCount = (int)rawStackCount;
            var stack = new IEnumerator[stackCount];
            for (int s = 0; s < stackCount; s++)
            {
                object frameObj = ReadValue(ctx, ref r, typeof(object), existingTarget: null, instCache, statCache, out bool frameSkipped);
                if (frameSkipped || ctx.CoroutineRestoreFailed || frameObj is not IEnumerator enumerator)
                {
                    ctx.Report.RecordSkipped("coroutine_restore_failed", shell.Owner?.GetType().Name ?? "Coroutine",
                        $"{shell.MethodName}: state machine frame[{s}] missing or invalid");
                    return false;
                }
                stack[s] = enumerator;
            }

            shell.RestoreRuntimeState(stack, waiting, timed, waitFrame);
            return true;
        }
    }
}
