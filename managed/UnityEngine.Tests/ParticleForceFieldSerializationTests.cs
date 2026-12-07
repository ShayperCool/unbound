using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    public sealed class ParticleForceFieldSerializationTests
    {
        sealed class MapResolver : IReferenceResolver
        {
            readonly Dictionary<long, Object> m_Objects = new Dictionary<long, Object>();
            public void Add(long id, Object obj) => m_Objects[id] = obj;
            public Object Resolve(ObjectRef reference, Type expected) =>
                m_Objects.TryGetValue(reference.FileId, out var obj) ? obj : null;
        }

        [Fact]
        public void ClassIdAndClassCoverageRegisterForceFieldAsRead()
        {
            Assert.Equal(typeof(ParticleSystemForceField), EngineTypes.ForClassId(330, "ParticleSystemForceField", warn: false));
            Assert.Equal(330, EngineTypes.EngineClassIdOf(typeof(ParticleSystemForceField)));
            var (reading, detail) = ClassCoverage.Classify(330, null);
            Assert.Equal(ClassReading.Read, reading);
            Assert.Contains("ParticleSystemForceField", detail);
        }

        [Fact]
        public void FieldCoverageConsumesAllSerializedForceFieldPathsAndFlagsUnknownControl()
        {
            const string json = "{"
                + "\"m_GameObject\":{\"fileID\":\"1\"},"
                + "\"m_Enabled\":\"1\","
                + "\"m_Parameters\":{"
                + "  \"m_Shape\":\"2\","
                + "  \"m_StartRange\":\"0.5\","
                + "  \"m_EndRange\":\"4.5\","
                + "  \"m_Length\":\"6.25\","
                + "  \"m_GravityFocus\":\"0.35\","
                + "  \"m_RotationRandomness\":{\"x\":\"0.15\",\"y\":\"0.45\"},"
                + "  \"m_DirectionCurveX\":{\"minMaxState\":\"0\",\"scalar\":\"2.25\",\"minScalar\":\"0\"},"
                + "  \"m_DirectionCurveY\":{\"minMaxState\":\"1\",\"scalar\":\"3\",\"minScalar\":\"0\",\"maxCurve\":{\"m_PreInfinity\":\"2\",\"m_PostInfinity\":\"2\",\"m_Curve\":[{\"time\":\"0\",\"value\":\"1\"}]}},"
                + "  \"m_DirectionCurveZ\":{\"minMaxState\":\"3\",\"scalar\":\"2.5\",\"minScalar\":\"-1.5\"},"
                + "  \"m_GravityCurve\":{\"minMaxState\":\"0\",\"scalar\":\"1\",\"minScalar\":\"0\"},"
                + "  \"m_RotationSpeedCurve\":{\"minMaxState\":\"0\",\"scalar\":\"4.5\",\"minScalar\":\"0\"},"
                + "  \"m_RotationAttractionCurve\":{\"minMaxState\":\"0\",\"scalar\":\"0.25\",\"minScalar\":\"0\"},"
                + "  \"m_DragCurve\":{\"minMaxState\":\"0\",\"scalar\":\"0.8\",\"minScalar\":\"0\"},"
                + "  \"m_VectorField\":{\"fileID\":\"11700000\",\"guid\":\"aac018babc3e210c79c3d35a87bde01c\",\"type\":\"2\"},"
                + "  \"m_VectorFieldSpeedCurve\":{\"minMaxState\":\"0\",\"scalar\":\"3.5\",\"minScalar\":\"0\"},"
                + "  \"m_VectorFieldAttractionCurve\":{\"minMaxState\":\"0\",\"scalar\":\"0.6\",\"minScalar\":\"0\"},"
                + "  \"m_MultiplyDragByParticleSize\":\"0\","
                + "  \"m_MultiplyDragByParticleVelocity\":\"1\","
                + "  \"m_UnknownControl\":\"1\""
                + "}}";
            using var doc = JsonDocument.Parse(json);
            var report = FieldCoverage.Report(new List<FieldCoverage.Input>
            {
                new FieldCoverage.Input { ClassId = 330, FileId = 330, TypeName = "ParticleSystemForceField", Body = doc.RootElement },
            });
            var entry = Assert.Single(report);
            Assert.Null(entry.Error);
            var consumed = new HashSet<string>(entry.Consumed, StringComparer.Ordinal);
            foreach (var expected in new[]
            {
                "m_GameObject.fileID",
                "m_Enabled",
                "m_Parameters.m_Shape",
                "m_Parameters.m_StartRange",
                "m_Parameters.m_EndRange",
                "m_Parameters.m_Length",
                "m_Parameters.m_GravityFocus",
                "m_Parameters.m_RotationRandomness.x",
                "m_Parameters.m_RotationRandomness.y",
                "m_Parameters.m_DirectionCurveX.scalar",
                "m_Parameters.m_DirectionCurveY.maxCurve.m_PreInfinity",
                "m_Parameters.m_DirectionCurveY.maxCurve.m_PostInfinity",
                "m_Parameters.m_DirectionCurveZ.minScalar",
                "m_Parameters.m_GravityCurve.scalar",
                "m_Parameters.m_RotationSpeedCurve.scalar",
                "m_Parameters.m_RotationAttractionCurve.scalar",
                "m_Parameters.m_DragCurve.scalar",
                "m_Parameters.m_VectorField.fileID",
                "m_Parameters.m_VectorField.guid",
                "m_Parameters.m_VectorFieldSpeedCurve.scalar",
                "m_Parameters.m_VectorFieldAttractionCurve.scalar",
                "m_Parameters.m_MultiplyDragByParticleSize",
                "m_Parameters.m_MultiplyDragByParticleVelocity",
            })
            {
                Assert.Contains(expected, consumed);
            }
            Assert.DoesNotContain("m_Parameters.m_UnknownControl", consumed);
        }

        [Fact]
        public void ReadSerializedReadsAllFieldsResolvesVectorFieldAndClampsOutOfRangeValues()
        {
            var go = new GameObject("ff");
            var tex = new Texture3D(2, 2, 2, TextureFormat.RGBAFloat, false);
            try
            {
                var ff = go.AddComponent<ParticleSystemForceField>();
                var resolver = new MapResolver();
                resolver.Add(77, tex);
                var body = UnityYaml.Parse(
                    "--- !u!330 &1\nParticleSystemForceField:\n"
                    + "  m_Enabled: 1\n"
                    + "  m_Parameters:\n"
                    + "    m_Shape: 3\n"
                    + "    m_StartRange: 5\n"
                    + "    m_EndRange: 2\n"
                    + "    m_Length: -3\n"
                    + "    m_GravityFocus: 2.5\n"
                    + "    m_RotationRandomness: {x: -0.5, y: 1.5}\n"
                    + "    m_DirectionCurveX: {minMaxState: 0, scalar: -4, minScalar: 0}\n"
                    + "    m_GravityCurve: {minMaxState: 3, scalar: 2, minScalar: -1}\n"
                    + "    m_RotationAttractionCurve: {minMaxState: 3, scalar: 2.5, minScalar: -0.5}\n"
                    + "    m_DragCurve: {minMaxState: 3, scalar: -2, minScalar: 1.5}\n"
                    + "    m_VectorField: {fileID: 77}\n"
                    + "    m_VectorFieldSpeedCurve: {minMaxState: 0, scalar: 3.25, minScalar: 0}\n"
                    + "    m_VectorFieldAttractionCurve: {minMaxState: 3, scalar: 1.5, minScalar: -0.25}\n"
                    + "    m_MultiplyDragByParticleSize: 0\n"
                    + "    m_MultiplyDragByParticleVelocity: 0\n"
                ).Single().Body;
                ff.ReadSerialized(body, resolver);

                Assert.Equal(ParticleSystemForceFieldShape.Box, ff.shape);
                Assert.Equal(2f, ff.endRange);
                Assert.Equal(2f, ff.startRange);
                Assert.Equal(0f, ff.length);
                Assert.Equal(1f, ff.gravityFocus);
                Assert.Equal(new Vector2(0f, 1f), ff.rotationRandomness);
                Assert.Equal(-4f, ff.directionX.constant);
                Assert.Equal(-1f, ff.gravity.constantMin);
                Assert.Equal(2f, ff.gravity.constantMax);
                Assert.Equal(0f, ff.rotationAttraction.constantMin);
                Assert.Equal(1f, ff.rotationAttraction.constantMax);
                Assert.Equal(1.5f, ff.drag.constantMin);
                Assert.Equal(0f, ff.drag.constantMax);
                Assert.Same(tex, ff.vectorField);
                Assert.Equal(3.25f, ff.vectorFieldSpeed.constant);
                Assert.Equal(0f, ff.vectorFieldAttraction.constantMin);
                Assert.Equal(1f, ff.vectorFieldAttraction.constantMax);
                Assert.False(ff.multiplyDragByParticleSize);
                Assert.False(ff.multiplyDragByParticleVelocity);

                // Runtime setters remain unclamped after serialized load.
                ff.drag = -2f;
                ff.rotationAttraction = -0.75f;
                ff.vectorFieldAttraction = 2.5f;
                Assert.Equal(-2f, ff.drag.constant);
                Assert.Equal(-0.75f, ff.rotationAttraction.constant);
                Assert.Equal(2.5f, ff.vectorFieldAttraction.constant);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void MissingParametersKeepsDefaultsAndCopyFromIsolatesClones()
        {
            var go = new GameObject("source");
            var tex = new Texture3D(2, 2, 2, TextureFormat.RGBAFloat, false);
            GameObject clone = null;
            try
            {
                var ff = go.AddComponent<ParticleSystemForceField>();
                float defaultLength = ff.length;
                ff.ReadSerialized(UnityYaml.Parse("--- !u!330 &1\nParticleSystemForceField:\n  m_Enabled: 1\n").Single().Body, null);
                Assert.Equal(ParticleSystemForceFieldShape.Sphere, ff.shape);
                Assert.Equal(1f, ff.endRange);
                Assert.Equal(defaultLength, ff.length);
                Assert.Equal(1f, ff.gravity.constant);
                Assert.Equal(1f, ff.vectorFieldSpeed.constant);
                Assert.True(ff.multiplyDragByParticleSize);
                Assert.True(ff.multiplyDragByParticleVelocity);

                ff.shape = ParticleSystemForceFieldShape.Cylinder;
                ff.endRange = 5f;
                ff.length = 4f;
                ff.directionX = new ParticleSystem.MinMaxCurve(2f, AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f));
                ff.vectorField = tex;

                clone = Object.Instantiate(go);
                var cloned = clone.GetComponent<ParticleSystemForceField>();
                Assert.Equal(ParticleSystemForceFieldShape.Cylinder, cloned.shape);
                Assert.Equal(5f, cloned.endRange);
                Assert.Equal(4f, cloned.length);
                Assert.Equal(2f, cloned.directionX.curveMultiplier);
                Assert.Same(tex, cloned.vectorField);

                cloned.shape = ParticleSystemForceFieldShape.Box;
                cloned.endRange = 99f;
                cloned.directionX = 42f;
                cloned.vectorField = null;
                Assert.Equal(ParticleSystemForceFieldShape.Cylinder, ff.shape);
                Assert.Equal(5f, ff.endRange);
                Assert.Equal(2f, ff.directionX.curveMultiplier);
                Assert.Same(tex, ff.vectorField);
            }
            finally
            {
                if (clone != null) Object.DestroyImmediate(clone);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void InstantiatePreservesDisabledStateAndExcludesCloneFromFindAll()
        {
            var sourceGo = new GameObject("disabled_source");
            GameObject cloneGo = null;
            try
            {
                var source = sourceGo.AddComponent<ParticleSystemForceField>();
                source.enabled = false;
                source.shape = ParticleSystemForceFieldShape.Box;
                source.endRange = 7f;
                Assert.DoesNotContain(source, ParticleSystemForceField.FindAll());

                cloneGo = Object.Instantiate(sourceGo);
                var cloned = cloneGo.GetComponent<ParticleSystemForceField>();
                Assert.False(cloned.enabled);
                Assert.Equal(ParticleSystemForceFieldShape.Box, cloned.shape);
                Assert.Equal(7f, cloned.endRange);
                Assert.DoesNotContain(cloned, ParticleSystemForceField.FindAll());

                cloned.enabled = true;
                Assert.Contains(cloned, ParticleSystemForceField.FindAll());
                Assert.False(source.enabled);
                Assert.DoesNotContain(source, ParticleSystemForceField.FindAll());
            }
            finally
            {
                if (cloneGo != null) Object.DestroyImmediate(cloneGo);
                Object.DestroyImmediate(sourceGo);
            }
        }

        [Fact]
        public void ExternalForcesSerializedInfluenceListPreservesNullSlotsAndIsAffectedByRequiresActiveEnabled()
        {
            var psGo = new GameObject("ps");
            var fieldGo = new GameObject("ff");
            try
            {
                var ps = psGo.AddComponent<ParticleSystem>();
                var field = fieldGo.AddComponent<ParticleSystemForceField>();
                var resolver = new MapResolver();
                resolver.Add(500, field);
                var body = UnityYaml.Parse(
                    "--- !u!198 &1\nParticleSystem:\n"
                    + "  ExternalForcesModule:\n"
                    + "    enabled: 1\n"
                    + "    influenceFilter: 1\n"
                    + "    influenceList:\n"
                    + "    - {fileID: 0}\n"
                    + "    - {fileID: 500}\n"
                ).Single().Body;
                ps.ReadSerialized(body, resolver);

                Assert.Equal(2, ps.externalForces.influenceCount);
                Assert.Null(ps.externalForces.GetInfluence(0));
                Assert.Same(field, ps.externalForces.GetInfluence(1));
                Assert.True(ps.externalForces.IsAffectedBy(field));

                field.enabled = false;
                Assert.False(ps.externalForces.IsAffectedBy(field));

                field.enabled = true;
                fieldGo.SetActive(false);
                Assert.False(ps.externalForces.IsAffectedBy(field));
            }
            finally
            {
                Object.DestroyImmediate(psGo);
                Object.DestroyImmediate(fieldGo);
            }
        }
    }
}
