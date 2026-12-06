using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine;

namespace UnityEditor
{
    public enum ClipAnimationMaskType
    {
        CreateFromThisModel = 0,
        CopyFromOther = 1,
        None = 3,
    }

    public partial struct ClipAnimationInfoCurve
    {
        public string name;
        public AnimationCurve curve;
    }

    /// <summary>An imported model's animation clip specification (<see cref="ModelImporter.clipAnimations"/>
    /// and <see cref="ModelImporter.defaultClipAnimations"/>; matches Unity 6000.0.71f1,
    /// <c>tests/projects/assetpostprocessors2</c>).</summary>
    [Serializable]
    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
    public sealed partial class ModelImporterClipAnimation
    {
        internal long m_InternalId;

        public ModelImporterClipAnimation() { }

        public string takeName { get; set; } = "";
        public string name { get; set; } = "";
        public float firstFrame { get; set; }
        public float lastFrame { get; set; }
        public WrapMode wrapMode { get; set; }
        public bool loop { get; set; }
        public float rotationOffset { get; set; }
        public float heightOffset { get; set; }
        public float cycleOffset { get; set; }
        public bool loopTime { get; set; }
        public bool loopPose { get; set; }
        public bool lockRootRotation { get; set; }
        public bool lockRootHeightY { get; set; }
        public bool lockRootPositionXZ { get; set; }
        public bool keepOriginalOrientation { get; set; }
        public bool keepOriginalPositionY { get; set; } = true;
        public bool keepOriginalPositionXZ { get; set; }
        public bool heightFromFeet { get; set; }
        public bool mirror { get; set; }
        public ClipAnimationMaskType maskType { get; set; } = ClipAnimationMaskType.None;
        public AvatarMask maskSource { get; set; }
        public AnimationEvent[] events { get; set; } = Array.Empty<AnimationEvent>();
        public ClipAnimationInfoCurve[] curves { get; set; } = Array.Empty<ClipAnimationInfoCurve>();
        public bool maskNeedsUpdating
        {
            get
            {
                Stubs.Ignored("UnityEditor.ModelImporterClipAnimation.maskNeedsUpdating", "mask update tracking is not implemented yet");
                return false;
            }
        }
        public float additiveReferencePoseFrame { get; set; }
        public bool hasAdditiveReferencePose { get; set; }

        public override bool Equals(object o)
        {
            if (o is not ModelImporterClipAnimation other) return false;
            return takeName == other.takeName
                && name == other.name
                && firstFrame == other.firstFrame
                && lastFrame == other.lastFrame
                && wrapMode == other.wrapMode
                && loop == other.loop
                && rotationOffset == other.rotationOffset
                && heightOffset == other.heightOffset
                && cycleOffset == other.cycleOffset
                && loopTime == other.loopTime
                && loopPose == other.loopPose
                && lockRootRotation == other.lockRootRotation
                && lockRootHeightY == other.lockRootHeightY
                && lockRootPositionXZ == other.lockRootPositionXZ
                && keepOriginalOrientation == other.keepOriginalOrientation
                && keepOriginalPositionY == other.keepOriginalPositionY
                && keepOriginalPositionXZ == other.keepOriginalPositionXZ
                && heightFromFeet == other.heightFromFeet
                && mirror == other.mirror
                && maskType == other.maskType
                && ReferenceEquals(maskSource, other.maskSource)
                && additiveReferencePoseFrame == other.additiveReferencePoseFrame
                && hasAdditiveReferencePose == other.hasAdditiveReferencePose;
        }

        public override int GetHashCode() => (name ?? "").GetHashCode(StringComparison.Ordinal);

        internal static ModelImporterClipAnimation FromNode(YNode item)
        {
            var name = item.Get("name")?.AsString() ?? "";
            var take = item.Get("takeName")?.AsString();
            var clip = new ModelImporterClipAnimation
            {
                m_InternalId = item.Long("internalID"),
                name = name,
                takeName = string.IsNullOrEmpty(take) ? name : take,
                firstFrame = item.Float("firstFrame"),
                lastFrame = item.Float("lastFrame"),
                wrapMode = (WrapMode)item.Int("wrapMode"),
                loop = item.Bool("loop"),
                rotationOffset = item.Float("orientationOffsetY"),
                heightOffset = item.Float("level"),
                cycleOffset = item.Float("cycleOffset"),
                loopTime = item.Bool("loopTime"),
                loopPose = item.Bool("loopBlend"),
                lockRootRotation = item.Bool("loopBlendOrientation"),
                lockRootHeightY = item.Bool("loopBlendPositionY"),
                lockRootPositionXZ = item.Bool("loopBlendPositionXZ"),
                keepOriginalOrientation = item.Bool("keepOriginalOrientation"),
                keepOriginalPositionY = item.Bool("keepOriginalPositionY", true),
                keepOriginalPositionXZ = item.Bool("keepOriginalPositionXZ"),
                heightFromFeet = item.Bool("heightFromFeet"),
                mirror = item.Bool("mirror"),
                maskType = (ClipAnimationMaskType)item.Int("maskType", (int)ClipAnimationMaskType.None),
                hasAdditiveReferencePose = item.Bool("hasAdditiveReferencePose"),
                additiveReferencePoseFrame = item.Float("additiveReferencePoseFrame"),
            };
            if (item.Get("events") is { Kind: YKind.Seq } evSeq && evSeq.Items.Length > 0)
            {
                var evs = new AnimationEvent[evSeq.Items.Length];
                for (int i = 0; i < evSeq.Items.Length; i++)
                {
                    var e = evSeq.Items[i];
                    evs[i] = new AnimationEvent
                    {
                        time = e.Float("time"),
                        functionName = e.Str("functionName"),
                        stringParameter = e.Str("data"),
                        floatParameter = e.Float("floatParameter"),
                        intParameter = e.Int("intParameter"),
                    };
                }
                clip.events = evs;
            }
            return clip;
        }

        internal YNode ToNode()
        {
            var keys = new List<string>();
            var values = new List<YNode>();
            void Add(string k, YNode v) { keys.Add(k); values.Add(v); }
            void AddStr(string k, string v) => Add(k, YNode.MakeScalar(v ?? ""));
            void AddInt(string k, long v) => Add(k, YNode.MakeScalar(v.ToString(CultureInfo.InvariantCulture)));
            void AddBool(string k, bool v) => Add(k, YNode.MakeScalar(v ? "1" : "0"));
            void AddFloat(string k, float v) => Add(k, YNode.MakeScalar(v.ToString("R", CultureInfo.InvariantCulture)));

            AddInt("serializedVersion", 16);
            AddStr("name", name);
            AddStr("takeName", string.IsNullOrEmpty(takeName) ? name : takeName);
            AddInt("internalID", m_InternalId);
            AddFloat("firstFrame", firstFrame);
            AddFloat("lastFrame", lastFrame);
            AddInt("wrapMode", (int)wrapMode);
            AddFloat("orientationOffsetY", rotationOffset);
            AddFloat("level", heightOffset);
            AddFloat("cycleOffset", cycleOffset);
            AddBool("loop", loop);
            AddBool("hasAdditiveReferencePose", hasAdditiveReferencePose);
            AddBool("loopTime", loopTime);
            AddBool("loopBlend", loopPose);
            AddBool("loopBlendOrientation", lockRootRotation);
            AddBool("loopBlendPositionY", lockRootHeightY);
            AddBool("loopBlendPositionXZ", lockRootPositionXZ);
            AddBool("keepOriginalOrientation", keepOriginalOrientation);
            AddBool("keepOriginalPositionY", keepOriginalPositionY);
            AddBool("keepOriginalPositionXZ", keepOriginalPositionXZ);
            AddBool("heightFromFeet", heightFromFeet);
            AddBool("mirror", mirror);
            AddInt("maskType", (int)maskType);
            AddFloat("additiveReferencePoseFrame", additiveReferencePoseFrame);
            if (events != null && events.Length > 0)
            {
                var evItems = new YNode[events.Length];
                for (int i = 0; i < events.Length; i++)
                {
                    var e = events[i];
                    evItems[i] = new YNode
                    {
                        Kind = YKind.Map,
                        Keys = new[] { "time", "functionName", "data", "floatParameter", "intParameter", "messageOptions" },
                        Values = new[]
                        {
                            YNode.MakeScalar(e.time.ToString("R", CultureInfo.InvariantCulture)),
                            YNode.MakeScalar(e.functionName ?? ""),
                            YNode.MakeScalar(e.stringParameter ?? ""),
                            YNode.MakeScalar(e.floatParameter.ToString("R", CultureInfo.InvariantCulture)),
                            YNode.MakeScalar(e.intParameter.ToString(CultureInfo.InvariantCulture)),
                            YNode.MakeScalar("0"),
                        },
                    };
                }
                Add("events", new YNode { Kind = YKind.Seq, Items = evItems });
            }
            else
            {
                Add("events", new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() });
            }
            Add("curves", new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() });
            return new YNode { Kind = YKind.Map, Keys = keys.ToArray(), Values = values.ToArray() };
        }
    }

    public partial class ModelImporter
    {
        public ModelImporterClipAnimation[] clipAnimations
        {
            [Unbound.ImplementedIn(Compat.AssetPostprocessorParityFamily)]
            get
            {
                CheckImporterState("get_clipAnimations");
                if (!Compat.AssetPostprocessorParityMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ModelImporter.clipAnimations");
                    return Array.Empty<ModelImporterClipAnimation>();
                }
                var seq = MetaSettings.Find(m_Settings, "animations.clipAnimations");
                if (seq == null || seq.Kind != YKind.Seq || seq.Items.Length == 0)
                    return Array.Empty<ModelImporterClipAnimation>();
                var result = new ModelImporterClipAnimation[seq.Items.Length];
                for (int i = 0; i < seq.Items.Length; i++)
                    result[i] = ModelImporterClipAnimation.FromNode(seq.Items[i]);
                return result;
            }
            [Unbound.ImplementedIn(Compat.AssetPostprocessorParityFamily)]
            set
            {
                CheckImporterState("set_clipAnimations");
                if (!Compat.AssetPostprocessorParityMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ModelImporter.clipAnimations");
                    return;
                }
                var anim = MetaSettings.Find(m_Settings, "animations");
                if (anim == null || anim.Kind != YKind.Map)
                {
                    anim = new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
                    MetaSettings.SetDirectNode(m_Settings, "animations", anim);
                }
                var items = value == null || value.Length == 0
                    ? Array.Empty<YNode>()
                    : Array.ConvertAll(value, c => (c ?? new ModelImporterClipAnimation()).ToNode());
                MetaSettings.SetDirectNode(anim, "clipAnimations", new YNode { Kind = YKind.Seq, Items = items });
                Changed();
            }
        }

        public ModelImporterClipAnimation[] defaultClipAnimations
        {
            [Unbound.ImplementedIn(Compat.AssetPostprocessorParityFamily)]
            get
            {
                CheckImporterState("get_defaultClipAnimations");
                if (!Compat.AssetPostprocessorParityMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ModelImporter.defaultClipAnimations");
                    return Array.Empty<ModelImporterClipAnimation>();
                }
                if (!Native.IsReady || string.IsNullOrEmpty(m_Guid))
                    return Array.Empty<ModelImporterClipAnimation>();
                try
                {
                    using var doc = JsonDocument.Parse(Native.Call("model-takes", "{\"guid\":" + JsonSerializer.Serialize(m_Guid) + "}"));
                    var takes = doc.RootElement.GetProperty("takes");
                    var list = new List<ModelImporterClipAnimation>();
                    foreach (var t in takes.EnumerateArray())
                    {
                        var takeName = t.GetProperty("name").GetString() ?? "";
                        list.Add(new ModelImporterClipAnimation
                        {
                            takeName = takeName,
                            name = takeName,
                            firstFrame = t.GetProperty("firstFrame").GetSingle(),
                            lastFrame = t.GetProperty("lastFrame").GetSingle(),
                            maskType = ClipAnimationMaskType.None,
                            keepOriginalPositionY = true,
                        });
                    }
                    return list.ToArray();
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"Unbound: reading takes of {assetPath}: {e.Message}");
                    return Array.Empty<ModelImporterClipAnimation>();
                }
            }
        }
    }
}
