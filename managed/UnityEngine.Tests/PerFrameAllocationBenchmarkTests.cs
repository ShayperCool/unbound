using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Text;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine.LowLevel;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class PerFrameAllocationBenchmarkTests
    {
        readonly ITestOutputHelper m_Output;
        const BindingFlags StaticPrivate = BindingFlags.Static | BindingFlags.NonPublic;

        public PerFrameAllocationBenchmarkTests(ITestOutputHelper output) => m_Output = output;

        sealed class MoverBehaviour : MonoBehaviour
        {
            internal float Speed = 1.5f;
            internal float Phase;
            internal int UpdateCount;
            internal int LateCount;
            internal int FixedCount;
            internal int CoroutineTicks;
            internal int FixedCoroutineTicks;
            internal int EndOfFrameTicks;

            static readonly WaitForFixedUpdate s_WaitFixed = new WaitForFixedUpdate();
            static readonly WaitForEndOfFrame s_WaitEof = new WaitForEndOfFrame();
            readonly WaitForSeconds m_WaitSec = new WaitForSeconds(0.05f);

            internal bool RunCoroutines;

            void Start()
            {
                if (RunCoroutines)
                {
                    StartCoroutine(NullLoop());
                    StartCoroutine(FixedLoop());
                    StartCoroutine(EofLoop());
                    StartCoroutine(TimedLoop());
                }
            }

            IEnumerator NullLoop()
            {
                while (true)
                {
                    CoroutineTicks++;
                    yield return null;
                }
            }

            IEnumerator FixedLoop()
            {
                while (true)
                {
                    FixedCoroutineTicks++;
                    yield return s_WaitFixed;
                }
            }

            IEnumerator EofLoop()
            {
                while (true)
                {
                    EndOfFrameTicks++;
                    yield return s_WaitEof;
                }
            }

            IEnumerator TimedLoop()
            {
                while (true)
                {
                    yield return m_WaitSec;
                }
            }

            void FixedUpdate() => FixedCount++;

            void Update()
            {
                UpdateCount++;
                float t = Time.time * Speed + Phase;
                var tr = transform;
                tr.localPosition = new Vector3(Mathf.Sin(t) * 2f, Mathf.Cos(t) * 0.5f, tr.localPosition.z);
                tr.localRotation = Quaternion.Euler(0f, t * 20f, 0f);
            }

            void LateUpdate() => LateCount++;
        }

        sealed class Physics3DProbeBehaviour : MonoBehaviour
        {
            static readonly RaycastHit[] s_Hits = new RaycastHit[8];
            static readonly Collider[] s_Cols = new Collider[8];
            internal int TotalHits;

            void FixedUpdate()
            {
                TotalHits += Physics.RaycastNonAlloc(new Vector3(0f, 20f, 0f), Vector3.down, s_Hits, 50f);
                TotalHits += Physics.SphereCastNonAlloc(new Vector3(0f, 20f, 0f), 0.5f, Vector3.down, s_Hits, 50f);
                TotalHits += Physics.BoxCastNonAlloc(new Vector3(0f, 20f, 0f), Vector3.one * 0.5f, Vector3.down, s_Hits, Quaternion.identity, 50f);
                TotalHits += Physics.CapsuleCastNonAlloc(new Vector3(0f, 20f, 0f), new Vector3(0f, 21f, 0f), 0.4f, Vector3.down, s_Hits, 50f);
                TotalHits += Physics.OverlapSphereNonAlloc(new Vector3(0f, -4.5f, 0f), 2f, s_Cols);
                TotalHits += Physics.OverlapBoxNonAlloc(new Vector3(0f, -4.5f, 0f), Vector3.one * 2f, s_Cols);
                TotalHits += Physics.OverlapCapsuleNonAlloc(new Vector3(0f, -5f, 0f), new Vector3(0f, -3f, 0f), 1f, s_Cols);
                if (Physics.SphereCast(new Vector3(0f, 20f, 0f), 0.5f, Vector3.down, out _, 50f)) TotalHits++;
                if (Physics.BoxCast(new Vector3(0f, 20f, 0f), Vector3.one * 0.5f, Vector3.down, out _, Quaternion.identity, 50f)) TotalHits++;
                if (Physics.CapsuleCast(new Vector3(0f, 20f, 0f), new Vector3(0f, 21f, 0f), 0.4f, Vector3.down, out _, 50f)) TotalHits++;
                if (Physics.CheckSphere(new Vector3(0f, -4.5f, 0f), 2f)) TotalHits++;
                if (Physics.CheckBox(new Vector3(0f, -4.5f, 0f), Vector3.one * 2f)) TotalHits++;
                if (Physics.CheckCapsule(new Vector3(0f, -5f, 0f), new Vector3(0f, -3f, 0f), 1f)) TotalHits++;
            }
        }

        sealed class Physics2DProbeBehaviour : MonoBehaviour
        {
            static readonly RaycastHit2D[] s_Hits2D = new RaycastHit2D[8];
            static readonly Collider2D[] s_Cols2D = new Collider2D[8];
            static readonly ContactPoint2D[] s_Contacts2D = new ContactPoint2D[4];
            internal Collider2D CollidingBox;
            internal int TotalHits;
            internal int CollisionStayCount;

            void FixedUpdate()
            {
                var filter = new ContactFilter2D().NoFilter();
                TotalHits += Physics2D.Raycast(new Vector2(0f, 10f), Vector2.down, filter, s_Hits2D, 30f);
                TotalHits += Physics2D.CircleCast(new Vector2(0f, 10f), 0.5f, Vector2.down, filter, s_Hits2D, 30f);
                TotalHits += Physics2D.BoxCast(new Vector2(0f, 10f), Vector2.one, 0f, Vector2.down, filter, s_Hits2D, 30f);
                TotalHits += Physics2D.OverlapCircle(new Vector2(0f, -2f), 2f, filter, s_Cols2D);
                TotalHits += Physics2D.OverlapBox(new Vector2(0f, -2f), Vector2.one * 2f, 0f, filter, s_Cols2D);
                TotalHits += Physics2D.OverlapPoint(new Vector2(0f, -2f), filter, s_Cols2D);
                if (Physics2D.Raycast(new Vector2(0f, 10f), Vector2.down, 30f).collider != null) TotalHits++;
                if (Physics2D.OverlapCircle(new Vector2(0f, -2f), 2f) != null) TotalHits++;
                if (CollidingBox != null)
                    TotalHits += Physics2D.GetContacts(CollidingBox, s_Contacts2D);
            }

            void OnCollisionStay2D(Collision2D collision) => CollisionStayCount += collision.contactCount;
        }

        sealed class UiAnimatorBehaviour : MonoBehaviour
        {
            internal List<CanvasRenderer> Renderers;
            internal List<RectTransform> Rects;
            internal CanvasRenderer DynamicQuadRenderer;
            internal List<UIVertex> QuadVerts;
            int m_Step;

            void LateUpdate()
            {
                m_Step++;
                if (Renderers != null && Renderers.Count > 0)
                {
                    for (int i = 0; i < 6; i++)
                    {
                        var cr = Renderers[(m_Step * 6 + i) % Renderers.Count];
                        float v = 0.5f + 0.5f * Mathf.Sin(m_Step * 0.1f + i);
                        cr.SetColor(new Color(1f, v, 1f, 1f));
                    }
                }
                if (Rects != null && Rects.Count > 0)
                {
                    var r = Rects[m_Step % Rects.Count];
                    r.anchoredPosition = new Vector2((m_Step % 50) * 4f, r.anchoredPosition.y);
                }
                if (DynamicQuadRenderer != null && QuadVerts != null)
                {
                    #pragma warning disable CS0618
                    DynamicQuadRenderer.SetVertices(QuadVerts);
                    #pragma warning restore CS0618
                }
            }
        }

        sealed class ParticleUpdaterBehaviour : MonoBehaviour
        {
            internal ParticleSystem System;
            internal NativeArray<ParticleSystem.Particle> Buffer;

            void Update()
            {
                if (System != null && Buffer.IsCreated)
                {
                    int n = System.GetParticles(Buffer);
                    if (n > 0) System.SetParticles(Buffer, n);
                }
            }
        }

        sealed class Collision2DReuseProbe : MonoBehaviour
        {
            internal Collision2D First;
            internal Collision2D Second;
            internal int StayCount;
            internal int LastContactCount;

            void OnCollisionStay2D(Collision2D collision)
            {
                StayCount++;
                LastContactCount = collision.contactCount;
                if (First == null) First = collision;
                else if (Second == null) Second = collision;
            }
        }

        sealed class ReentrantCameraProbe : MonoBehaviour
        {
            internal Camera NestedCamera;
            internal Camera OwnerCamera;
            internal CommandBuffer RemovableBuffer;
            internal int PreRenderCount;
            internal int NestedPreRenderCount;
            internal int RenderImageCount;

            void OnPreRender()
            {
                PreRenderCount++;
                if (NestedCamera != null)
                {
                    NestedCamera.Render();
                    NestedPreRenderCount++;
                }
                if (OwnerCamera != null && RemovableBuffer != null)
                {
                    OwnerCamera.RemoveCommandBuffer(CameraEvent.AfterForwardOpaque, RemovableBuffer);
                    OwnerCamera.AddCommandBuffer(CameraEvent.AfterForwardOpaque, RemovableBuffer);
                }
            }

            void OnRenderImage(RenderTexture src, RenderTexture dest)
            {
                RenderImageCount++;
                if (NestedCamera != null)
                    NestedCamera.Render();
                if (OwnerCamera != null && RemovableBuffer != null)
                {
                    OwnerCamera.RemoveCommandBuffer(CameraEvent.AfterForwardOpaque, RemovableBuffer);
                    OwnerCamera.AddCommandBuffer(CameraEvent.AfterForwardOpaque, RemovableBuffer);
                }
                Graphics.Blit(src, dest);
            }
        }

        sealed class ChildToggleReuseProbe : MonoBehaviour
        {
            internal bool NextReuseValue;
            internal Collision2D Received;
            void OnCollisionStay2D(Collision2D collision)
            {
                Received = collision;
                Physics2D.reuseCollisionCallbacks = NextReuseValue;
            }
        }

        sealed class ParentCollisionCaptureProbe : MonoBehaviour
        {
            internal Collision2D Received;
            void OnCollisionStay2D(Collision2D collision) => Received = collision;
        }

        struct ReadOnlyParticleJob : IJob
        {
            [ReadOnly] public NativeArray<ParticleSystem.Particle> Input;
            public void Execute() { }
        }

        [Fact]
        public unsafe void FullFrameStressBenchmark_SteadyStateAllocationsStayBelowCeiling()
        {
            var prevLoop = PlayerLoopDriver.CurrentLoop;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            bool prevBooted = (bool)bootedField.GetValue(null);
            double prevTime = Time.s_Time;
            double prevUnscaled = Time.s_UnscaledTime;
            double prevFixed = Time.s_FixedTime;
            bool prevFixedStarted = Time.s_FixedStarted;
            int prevFrameCount = Time.s_FrameCount;
            float prevTimeScale = Time.timeScale;
            float prevFixedDelta = Time.fixedDeltaTime;
            float prevMaxDelta = Time.maximumDeltaTime;
            bool prevReuse2D = Physics2D.reuseCollisionCallbacks;
            var prevSim2D = Physics2D.simulationMode;
            var prevGravity2D = Physics2D.gravity;
            var prevSim3D = Physics.simulationMode;
            bool prevPaused = EditorHooks.Current.IsPaused;
            int prevRenderInterval = OnDemandRendering.renderFrameInterval;

            var owned = new List<Object>(600);
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            var particleBuf = new NativeArray<ParticleSystem.Particle>(64, Allocator.Persistent);
            CommandBuffer cmdBuf = null;
            RenderTexture offscreenRt = null;

            try
            {
                Physics2D.reuseCollisionCallbacks = true;
                Physics2D.simulationMode = SimulationMode2D.FixedUpdate;
                Physics2D.gravity = new Vector2(0f, -9.81f);
                Physics.simulationMode = SimulationMode.FixedUpdate;
                Time.timeScale = 1f;
                Time.fixedDeltaTime = 1f / 60f;
                Time.maximumDeltaTime = 0.3333333f;
                EditorHooks.Current.IsPaused = false;
                OnDemandRendering.renderFrameInterval = 1;
                EditorSession.IsPlaying = true;
                EditorSession.InteractiveEditMode = false;
                FrameBuilder.EnsureRegistered();
                CanvasSystem.EnsureRegistered();
                GuiDispatch.EnsureRegistered();
                PhysicsWorld.EnsureRegistered();
                Physics2DWorld.EnsureRegistered();
                PlayerLoopDriver.CurrentLoop = PlayerLoopDriver.DefaultLoop();
                bootedField.SetValue(null, true);
                Time.s_Time = 0.0;
                Time.s_UnscaledTime = 0.0;
                Time.s_FixedTime = 0.0;
                Time.s_FixedStarted = false;

                var shader = Own(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Bench/Lit\" { Properties { _Color (\"Color\", Color) = (1,1,1,1) _MainTex (\"Tex\", 2D) = \"white\" {} } SubShader { Tags { \"RenderType\"=\"Opaque\" \"Queue\"=\"Geometry\" } Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }"));
                var uiShader = Own(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Bench/UI\" { Properties { _MainTex (\"Tex\", 2D) = \"white\" {} } SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } } }"));
                var matOpaque = Own(new Material(shader) { name = "BenchOpaque" });
                var matUi = Own(new Material(uiShader) { name = "BenchUI" });

                var mesh = Own(new Mesh { name = "BenchQuad" });
                mesh.vertices = new[]
                {
                    new Vector3(-0.5f, -0.5f, 0f), new Vector3(0.5f, -0.5f, 0f),
                    new Vector3(0.5f, 0.5f, 0f), new Vector3(-0.5f, 0.5f, 0f),
                };
                mesh.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                mesh.uv = new[] { new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1) };
                mesh.colors32 = new[]
                {
                    new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255),
                    new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255),
                };
                mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
                mesh.RecalculateBounds();

                var camGo = Own(new GameObject("MainCamera"));
                camGo.tag = "MainCamera";
                var cam = camGo.AddComponent<Camera>();
                cam.transform.position = new Vector3(0f, 5f, -20f);
                cam.transform.LookAt(Vector3.zero);
                camGo.AddComponent<AudioListener>();
                cmdBuf = new CommandBuffer { name = "BenchEvent" };
                cmdBuf.SetGlobalFloat("_BenchParam", 1f);
                cam.AddCommandBuffer(CameraEvent.AfterForwardOpaque, cmdBuf);

                offscreenRt = Own(new RenderTexture(128, 128, 16));
                var rtCamGo = Own(new GameObject("MinimapCamera"));
                var rtCam = rtCamGo.AddComponent<Camera>();
                rtCam.targetTexture = offscreenRt;
                rtCam.depth = -1f;
                rtCam.transform.position = new Vector3(0f, 15f, 0f);
                rtCam.transform.LookAt(Vector3.zero);

                var sunGo = Own(new GameObject("Sun"));
                var sun = sunGo.AddComponent<Light>();
                sun.type = LightType.Directional;
                sun.shadows = LightShadows.None;
                sunGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
                for (int i = 0; i < 4; i++)
                {
                    var plGo = Own(new GameObject("PointLight_" + i));
                    plGo.transform.position = new Vector3((i - 1.5f) * 6f, 3f, 0f);
                    var pl = plGo.AddComponent<Light>();
                    pl.type = LightType.Point;
                    pl.range = 15f;
                    pl.intensity = 1.5f;
                }

                MoverBehaviour firstMover = null;
                var sceneRoot = Own(new GameObject("SceneRoot"));
                for (int i = 0; i < 80; i++)
                {
                    var parent = Own(new GameObject("Group_" + i));
                    parent.transform.SetParent(sceneRoot.transform, false);
                    parent.transform.localPosition = new Vector3((i % 10 - 4.5f) * 2f, (i / 10) * 1.2f, 0f);
                    var mover = parent.AddComponent<MoverBehaviour>();
                    mover.Phase = i * 0.2f;
                    mover.RunCoroutines = i < 16;
                    firstMover ??= mover;

                    for (int c = 0; c < 3; c++)
                    {
                        var child = Own(new GameObject("Child_" + i + "_" + c));
                        child.transform.SetParent(parent.transform, false);
                        child.transform.localPosition = new Vector3(c * 0.5f, 0f, c * 0.3f);
                        var mf = child.AddComponent<MeshFilter>();
                        mf.sharedMesh = mesh;
                        var mr = child.AddComponent<MeshRenderer>();
                        mr.sharedMaterial = matOpaque;
                    }
                }

                var floorGo = Own(new GameObject("Floor3D"));
                floorGo.transform.position = new Vector3(0f, -5f, 0f);
                var floorCol = floorGo.AddComponent<BoxCollider>();
                floorCol.size = new Vector3(100f, 1f, 100f);

                for (int i = 0; i < 32; i++)
                {
                    var rbGo = Own(new GameObject("Body3D_" + i));
                    rbGo.transform.position = new Vector3((i % 8 - 3.5f) * 2.5f, 2f + (i / 8) * 2f, 2f);
                    var rb = rbGo.AddComponent<Rigidbody>();
                    rb.isKinematic = (i & 1) == 0;
                    var col = rbGo.AddComponent<BoxCollider>();
                    col.size = Vector3.one;
                    var mf = rbGo.AddComponent<MeshFilter>();
                    mf.sharedMesh = mesh;
                    var mr = rbGo.AddComponent<MeshRenderer>();
                    mr.sharedMaterial = matOpaque;
                    if (rb.isKinematic)
                    {
                        var m = rbGo.AddComponent<MoverBehaviour>();
                        m.Phase = i * 0.3f;
                    }
                }
                var probe3DGo = Own(new GameObject("Physics3DProbe"));
                var probe3D = probe3DGo.AddComponent<Physics3DProbeBehaviour>();

                var floor2DGo = Own(new GameObject("Floor2D"));
                floor2DGo.transform.position = new Vector3(0f, -2.5f, 0f);
                var floor2DCol = floor2DGo.AddComponent<BoxCollider2D>();
                floor2DCol.size = new Vector2(20f, 1f);

                var box2DGo = Own(new GameObject("Box2D"));
                box2DGo.transform.position = new Vector3(0f, -1.5f, 0f);
                var rb2D = box2DGo.AddComponent<Rigidbody2D>();
                rb2D.sleepMode = RigidbodySleepMode2D.NeverSleep;
                var box2DCol = box2DGo.AddComponent<BoxCollider2D>();
                box2DCol.size = Vector2.one;
                var probe2D = box2DGo.AddComponent<Physics2DProbeBehaviour>();
                probe2D.CollidingBox = box2DCol;

                var canvasGo = Own(new GameObject("HudCanvas", typeof(RectTransform), typeof(Canvas)));
                var canvas = canvasGo.GetComponent<Canvas>();
                canvas.renderMode = RenderMode.ScreenSpaceOverlay;
                var groupGo = Own(new GameObject("HudGroup", typeof(RectTransform), typeof(CanvasGroup)));
                groupGo.transform.SetParent(canvasGo.transform, false);
                var uiRenderers = new List<CanvasRenderer>(60);
                var uiRects = new List<RectTransform>(60);
                for (int i = 0; i < 60; i++)
                {
                    var elem = Own(new GameObject("UiElem_" + i, typeof(RectTransform), typeof(CanvasRenderer)));
                    elem.transform.SetParent(groupGo.transform, false);
                    var rt = elem.GetComponent<RectTransform>();
                    rt.sizeDelta = new Vector2(40f, 20f);
                    rt.anchoredPosition = new Vector2((i % 10) * 45f, (i / 10) * 25f);
                    var cr = elem.GetComponent<CanvasRenderer>();
                    cr.SetMesh(mesh);
                    cr.SetMaterial(matUi, 0);
                    cr.SetColor(Color.white);
                    uiRenderers.Add(cr);
                    uiRects.Add(rt);
                }
                var dynUiGo = Own(new GameObject("DynUiQuad", typeof(RectTransform), typeof(CanvasRenderer)));
                dynUiGo.transform.SetParent(groupGo.transform, false);
                var dynCr = dynUiGo.GetComponent<CanvasRenderer>();
                dynCr.SetMaterial(matUi, 0);
                var quadVerts = new List<UIVertex>(4)
                {
                    new UIVertex { position = new Vector3(0, 0, 0), color = new Color32(255, 255, 255, 255), uv0 = new Vector4(0, 0, 0, 0) },
                    new UIVertex { position = new Vector3(10, 0, 0), color = new Color32(255, 255, 255, 255), uv0 = new Vector4(1, 0, 0, 0) },
                    new UIVertex { position = new Vector3(10, 10, 0), color = new Color32(255, 255, 255, 255), uv0 = new Vector4(1, 1, 0, 0) },
                    new UIVertex { position = new Vector3(0, 10, 0), color = new Color32(255, 255, 255, 255), uv0 = new Vector4(0, 1, 0, 0) },
                };
                var uiAnim = canvasGo.AddComponent<UiAnimatorBehaviour>();
                uiAnim.Renderers = uiRenderers;
                uiAnim.Rects = uiRects;
                uiAnim.DynamicQuadRenderer = dynCr;
                uiAnim.QuadVerts = quadVerts;

                var psGo = Own(new GameObject("Particles"));
                var ps = psGo.AddComponent<ParticleSystem>();
                var psMain = ps.main;
                psMain.startLifetime = 0.5f;
                ps.Play();
                var psUpdater = psGo.AddComponent<ParticleUpdaterBehaviour>();
                psUpdater.System = ps;
                psUpdater.Buffer = particleBuf;

                var audioGo = Own(new GameObject("AudioSrc"));
                audioGo.AddComponent<AudioSource>();

                var keys = new byte[64];
                fixed (byte* pKeys = keys)
                {
                    // Finish pending Gen2 collections and finalizers before warmup so unloaded
                    // collectible AssemblyLoadContexts and Gen2 ArrayPool trims flush before
                    // warmup rather than right before frame 0 of the steady-state measurement.
                    for (int g = 0; g < 2; g++)
                    {
                        GC.Collect();
                        GC.WaitForPendingFinalizers();
                    }

                    for (int i = 0; i < 40; i++)
                    {
                        var input = new FrameInput
                        {
                            RealDeltaTime = 1.0 / 60.0,
                            ScreenWidth = 1280,
                            ScreenHeight = 720,
                            MouseX = 100f + (i % 20),
                            MouseY = 100f + (i % 20),
                            PointerKnown = 1,
                            Focused = 1,
                            Keys = pKeys,
                            FixedStep = 1.0 / 60.0,
                        };
                        PlayerLoopDriver.Tick(&input);
                    }

                    EmptyAllocationContext();

                    const int SteadyFrames = 200;
                    int gen0Before = GC.CollectionCount(0);
                    int gen1Before = GC.CollectionCount(1);
                    int gen2Before = GC.CollectionCount(2);
                    long heapBefore = GC.GetTotalMemory(false);
                    long totalBefore = GC.GetTotalAllocatedBytes(precise: true);
                    long threadBefore = GC.GetAllocatedBytesForCurrentThread();
                    long t0 = Stopwatch.GetTimestamp();

                    for (int i = 0; i < SteadyFrames; i++)
                    {
                        var input = new FrameInput
                        {
                            RealDeltaTime = 1.0 / 60.0,
                            ScreenWidth = 1280,
                            ScreenHeight = 720,
                            MouseX = 100f + (i % 20),
                            MouseY = 100f + (i % 20),
                            PointerKnown = 1,
                            Focused = 1,
                            Keys = pKeys,
                            FixedStep = 1.0 / 60.0,
                        };
                        PlayerLoopDriver.Tick(&input);
                    }

                    long elapsed = Stopwatch.GetTimestamp() - t0;
                    long threadAfter = GC.GetAllocatedBytesForCurrentThread();
                    long totalAfter = GC.GetTotalAllocatedBytes(precise: true);
                    long heapAfter = GC.GetTotalMemory(false);
                    int gen0 = GC.CollectionCount(0) - gen0Before;
                    int gen1 = GC.CollectionCount(1) - gen1Before;
                    int gen2 = GC.CollectionCount(2) - gen2Before;

                    double msPerFrame = elapsed * 1000.0 / Stopwatch.Frequency / SteadyFrames;
                    double totalBytesPerFrame = (double)(totalAfter - totalBefore) / SteadyFrames;
                    double threadBytesPerFrame = (double)(threadAfter - threadBefore) / SteadyFrames;

                    var phaseBytes = new Dictionary<string, long>(StringComparer.Ordinal);
                    var phaseTicks = new Dictionary<string, long>(StringComparer.Ordinal);
                    var engineField = typeof(PlayerLoopDriver).GetField("s_Engine", StaticPrivate);
                    var engineDict = (Dictionary<Type, List<Action>>)engineField.GetValue(null);
                    var loop = PlayerLoopDriver.CurrentLoop;

                    const int ProfileFrames = 20;
                    for (int f = 0; f < ProfileFrames; f++)
                    {
                        var input = new FrameInput
                        {
                            RealDeltaTime = 1.0 / 60.0,
                            ScreenWidth = 1280,
                            ScreenHeight = 720,
                            MouseX = 100f + (f % 20),
                            MouseY = 100f + (f % 20),
                            PointerKnown = 1,
                            Focused = 1,
                            Keys = pKeys,
                            FixedStep = 1.0 / 60.0,
                        };
                        var inputField = typeof(PlayerLoopDriver).GetField("s_Input", StaticPrivate);
                        inputField.SetValue(null, Pointer.Box(&input, typeof(FrameInput*)));
                        try
                        {
                            void MeasureStep(string key, Action act)
                            {
                                long b0 = GC.GetAllocatedBytesForCurrentThread();
                                long ts0 = Stopwatch.GetTimestamp();
                                act();
                                long dt = Stopwatch.GetTimestamp() - ts0;
                                long db = GC.GetAllocatedBytesForCurrentThread() - b0;
                                phaseBytes[key] = phaseBytes.GetValueOrDefault(key) + db;
                                phaseTicks[key] = phaseTicks.GetValueOrDefault(key) + dt;
                            }

                            MeasureStep("Wrapper.FrameTimings.BeginFrame", FrameTimings.BeginFrame);

                            foreach (var phase in loop.subSystemList)
                            {
                                if (phase.subSystemList == null) continue;
                                foreach (var sub in phase.subSystemList)
                                {
                                    if (sub.type == null || !engineDict.TryGetValue(sub.type, out var actions)) continue;
                                    string key = phase.type.Name + "." + sub.type.Name;
                                    MeasureStep(key, () =>
                                    {
                                        for (int a = 0; a < actions.Count; a++) actions[a]();
                                    });
                                }
                            }
                            var renderField = typeof(PlayerLoopDriver).GetField("s_FrameRendering", StaticPrivate);
                            var renderAct = (Action)renderField.GetValue(null);
                            MeasureStep("AfterLoop.FrameRendering", () => renderAct?.Invoke());
                            MeasureStep("Wrapper.EndOfFrameAndSafety", () =>
                            {
                                Coroutines.Run(Coroutines.Phase.EndOfFrame);
                                Safety.EndFrame();
                                Unbound.Runtime.Jobs.JobSystem.ReclaimFinishedRecords();
                                Unbound.Runtime.Profiling.ProfilerCore.EndFrame();
                                FrameTimings.Present();
                                PlayerLoopDriver.SyncPacingToNative();
                            });
                        }
                        finally
                        {
                            inputField.SetValue(null, Pointer.Box(null, typeof(FrameInput*)));
                        }
                    }

                    var sb = new StringBuilder();
                    sb.AppendLine($"=== FULL FRAME STRESS BENCHMARK ({SteadyFrames} steady frames) ===");
                    sb.AppendLine($"RenderWorldNative.HasNativeSort : {RenderWorldNative.HasNativeSort}");
                    sb.AppendLine($"TotalAllocatedBytes/frame       : {totalBytesPerFrame:F1} B/f (total {totalAfter - totalBefore} B)");
                    sb.AppendLine($"ThreadAllocatedBytes/frame      : {threadBytesPerFrame:F1} B/f (total {threadAfter - threadBefore} B)");
                    sb.AppendLine($"Time/frame                      : {msPerFrame:F4} ms/f");
                    sb.AppendLine($"GC counts (Gen0/1/2)            : {gen0} / {gen1} / {gen2}");
                    sb.AppendLine($"Managed heap before/after       : {heapBefore / 1024.0:F1} KiB -> {heapAfter / 1024.0:F1} KiB");
                    sb.AppendLine("--- Per-node breakdown (avg over 20 frames, sorted by bytes) ---");
                    var entries = new List<(string Key, double Bytes, double Ms)>();
                    double sumBytes = 0;
                    foreach (var kv in phaseBytes)
                    {
                        double b = (double)kv.Value / ProfileFrames;
                        double ms = phaseTicks[kv.Key] * 1000.0 / Stopwatch.Frequency / ProfileFrames;
                        sumBytes += b;
                        if (b > 0 || ms > 0.01)
                            entries.Add((kv.Key, b, ms));
                    }
                    entries.Sort((a, b) => b.Bytes.CompareTo(a.Bytes));
                    foreach (var e in entries)
                        sb.AppendLine($"  {e.Key,-52} : {e.Bytes,10:F1} B/f | {e.Ms,8:F4} ms/f");
                    sb.AppendLine($"  [Sum of profiled nodes]                              : {sumBytes,10:F1} B/f");
                    m_Output.WriteLine(sb.ToString());

                    // Functional sanity checks so empty/skipped subsystems can never hide regressions.
                    Assert.True(firstMover.UpdateCount >= SteadyFrames);
                    Assert.True(firstMover.CoroutineTicks >= SteadyFrames);
                    Assert.True(probe3D.TotalHits > 0);
                    Assert.True(probe2D.TotalHits > 0);
                    Assert.True(probe2D.CollisionStayCount > 0);
                    Assert.Equal(4, dynCr.GetMesh().vertexCount);
                    Assert.True(ps.particleCount > 0);

                    // Regression ceilings (pre-optimization baseline was ~24,700 B/f).
                    Assert.True(threadBytesPerFrame <= 512.0,
                        $"Steady-state per-frame thread allocation {threadBytesPerFrame:F1} B/f exceeded 512 B/f ceiling.\n{sb}");
                    Assert.Equal(0, gen0);
                    Assert.Equal(0, gen1);
                    Assert.Equal(0, gen2);
                    Assert.Equal(0L, phaseBytes.GetValueOrDefault("FixedUpdate.ScriptRunBehaviourFixedUpdate"));
                    Assert.Equal(0L, phaseBytes.GetValueOrDefault("FixedUpdate.Physics2DFixedUpdate"));
                    Assert.Equal(0L, phaseBytes.GetValueOrDefault("Update.ScriptRunBehaviourUpdate"));
                    Assert.Equal(0L, phaseBytes.GetValueOrDefault("PreLateUpdate.ScriptRunBehaviourLateUpdate"));
                }
            }
            finally
            {
                if (particleBuf.IsCreated) particleBuf.Dispose();
                cmdBuf?.Dispose();
                for (int i = owned.Count - 1; i >= 0; i--)
                {
                    if (owned[i] != null) Object.DestroyImmediate(owned[i]);
                }
                Physics2D.reuseCollisionCallbacks = prevReuse2D;
                Physics2D.simulationMode = prevSim2D;
                Physics2D.gravity = prevGravity2D;
                Physics.simulationMode = prevSim3D;
                Time.timeScale = prevTimeScale;
                Time.fixedDeltaTime = prevFixedDelta;
                Time.maximumDeltaTime = prevMaxDelta;
                EditorHooks.Current.IsPaused = prevPaused;
                OnDemandRendering.renderFrameInterval = prevRenderInterval;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                bootedField.SetValue(null, prevBooted);
                PlayerLoopDriver.CurrentLoop = prevLoop;
                Time.s_Time = prevTime;
                Time.s_UnscaledTime = prevUnscaled;
                Time.s_FixedTime = prevFixed;
                Time.s_FixedStarted = prevFixedStarted;
                Time.s_FrameCount = prevFrameCount;
            }
        }

        [Fact]
        public void Physics3D_NonAllocCastAndCheck_ZeroSteadyAllocationsAndEdgeCases()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            try
            {
                var boxA = Own(new GameObject("Box3D_A"));
                boxA.transform.position = new Vector3(0f, 0f, 0f);
                boxA.AddComponent<BoxCollider>().size = new Vector3(4f, 1f, 4f);

                var boxB = Own(new GameObject("Box3D_B"));
                boxB.transform.position = new Vector3(0f, -2f, 0f);
                boxB.AddComponent<BoxCollider>().size = new Vector3(4f, 1f, 4f);

                Physics.SyncTransforms();

                var hits = new RaycastHit[4];
                var smallHits = new RaycastHit[1];
                var cols = new Collider[4];
                var smallCols = new Collider[1];

                // Edge cases: RaycastNonAlloc returns 0 on null buffer (6000.0 Scripting API);
                // CastNonAlloc/OverlapNonAlloc throw ArgumentNullException; small buffers truncate cleanly.
                Assert.Equal(0, Physics.RaycastNonAlloc(new Vector3(0f, 5f, 0f), Vector3.down, null, 20f));
                Assert.Throws<ArgumentNullException>(() => Physics.SphereCastNonAlloc(new Vector3(0f, 5f, 0f), 0.5f, Vector3.down, null, 20f));
                Assert.Throws<ArgumentNullException>(() => Physics.OverlapSphereNonAlloc(Vector3.zero, 5f, null));
                Assert.Equal(1, Physics.RaycastNonAlloc(new Vector3(0f, 5f, 0f), Vector3.down, smallHits, 20f));
                Assert.Equal(1, Physics.OverlapSphereNonAlloc(Vector3.zero, 5f, smallCols));
                Assert.Equal(2, Physics.RaycastNonAlloc(new Vector3(0f, 5f, 0f), Vector3.down, hits, 20f));
                Assert.Equal(2, Physics.OverlapSphereNonAlloc(Vector3.zero, 5f, cols));

                int RunOnce()
                {
                    int n = 0;
                    n += Physics.RaycastNonAlloc(new Vector3(0f, 5f, 0f), Vector3.down, hits, 20f);
                    n += Physics.SphereCastNonAlloc(new Vector3(0f, 5f, 0f), 0.4f, Vector3.down, hits, 20f);
                    n += Physics.BoxCastNonAlloc(new Vector3(0f, 5f, 0f), Vector3.one * 0.4f, Vector3.down, hits, Quaternion.identity, 20f);
                    n += Physics.CapsuleCastNonAlloc(new Vector3(0f, 5f, 0f), new Vector3(0f, 6f, 0f), 0.3f, Vector3.down, hits, 20f);
                    n += Physics.OverlapSphereNonAlloc(Vector3.zero, 5f, cols);
                    n += Physics.OverlapBoxNonAlloc(Vector3.zero, Vector3.one * 5f, cols);
                    n += Physics.OverlapCapsuleNonAlloc(new Vector3(0f, -3f, 0f), new Vector3(0f, 3f, 0f), 2f, cols);
                    if (Physics.SphereCast(new Vector3(0f, 5f, 0f), 0.4f, Vector3.down, out _, 20f)) n++;
                    if (Physics.BoxCast(new Vector3(0f, 5f, 0f), Vector3.one * 0.4f, Vector3.down, out _, Quaternion.identity, 20f)) n++;
                    if (Physics.CapsuleCast(new Vector3(0f, 5f, 0f), new Vector3(0f, 6f, 0f), 0.3f, Vector3.down, out _, 20f)) n++;
                    if (Physics.CheckSphere(Vector3.zero, 5f)) n++;
                    if (Physics.CheckBox(Vector3.zero, Vector3.one * 5f)) n++;
                    if (Physics.CheckCapsule(new Vector3(0f, -3f, 0f), new Vector3(0f, 3f, 0f), 2f)) n++;
                    return n;
                }

                // Warmup pools
                int expected = RunOnce();
                Assert.True(expected >= 18);

                long before = GC.GetAllocatedBytesForCurrentThread();
                int total = 0;
                for (int i = 0; i < 200; i++)
                    total += RunOnce();
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(expected * 200, total);
                Assert.Equal(0L, allocated);
            }
            finally
            {
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
            }
        }

        [Fact]
        public void Physics2D_QueriesAndContacts_ZeroSteadyAllocationsAndControls()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            float prevOffset = Physics2D.defaultContactOffset;
            var prevSimMode = Physics2D.simulationMode;
            try
            {
                Physics2D.simulationMode = SimulationMode2D.Script;
                var floor = Own(new GameObject("Floor2D_Test"));
                floor.transform.position = new Vector3(0f, 0f, 0f);
                var floorCol = floor.AddComponent<BoxCollider2D>();
                floorCol.size = new Vector2(10f, 1f);

                var mover = Own(new GameObject("Mover2D_Test"));
                mover.transform.position = new Vector3(0f, 1f, 0f);
                var rb = mover.AddComponent<Rigidbody2D>();
                rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
                var boxCol = mover.AddComponent<BoxCollider2D>();
                boxCol.size = Vector2.one;

                Physics2D.SyncTransforms();
                for (int i = 0; i < 10; i++) Physics2D.Simulate(1f / 60f);

                var filter = new ContactFilter2D().NoFilter();
                var hits = new RaycastHit2D[4];
                var cols = new Collider2D[4];
                var contacts = new ContactPoint2D[4];
                var contactList = new List<ContactPoint2D>(4);

                void AssertZeroAlloc(string name, Func<int> call)
                {
                    int expectedCount = call();
                    int sum = 0;
                    long b0 = GC.GetAllocatedBytesForCurrentThread();
                    for (int i = 0; i < 100; i++)
                        sum += call();
                    long delta = GC.GetAllocatedBytesForCurrentThread() - b0;
                    Assert.Equal(expectedCount * 100, sum);
                    Assert.True(delta == 0, $"{name} allocated {delta} B over 100 calls ({delta / 100.0:F1} B/call)");
                }

                AssertZeroAlloc("Raycast(NonAlloc)", () => Physics2D.Raycast(new Vector2(0f, 5f), Vector2.down, filter, hits, 20f));
                AssertZeroAlloc("Linecast(NonAlloc)", () => Physics2D.Linecast(new Vector2(0f, 5f), new Vector2(0f, -5f), filter, hits));
                AssertZeroAlloc("CircleCast(NonAlloc)", () => Physics2D.CircleCast(new Vector2(0f, 5f), 0.3f, Vector2.down, filter, hits, 20f));
                AssertZeroAlloc("BoxCast(NonAlloc)", () => Physics2D.BoxCast(new Vector2(0f, 5f), Vector2.one * 0.5f, 0f, Vector2.down, filter, hits, 20f));
                AssertZeroAlloc("OverlapPoint(NonAlloc)", () => Physics2D.OverlapPoint(new Vector2(0f, 0f), filter, cols));
                AssertZeroAlloc("OverlapCircle(NonAlloc)", () => Physics2D.OverlapCircle(new Vector2(0f, 0f), 3f, filter, cols));
                AssertZeroAlloc("OverlapBox(NonAlloc)", () => Physics2D.OverlapBox(new Vector2(0f, 0f), new Vector2(4f, 4f), 0f, filter, cols));
                #pragma warning disable CS0618
                AssertZeroAlloc("GetRayIntersectionNonAlloc", () => Physics2D.GetRayIntersectionNonAlloc(new Ray(new Vector3(0f, 0f, -5f), Vector3.forward), hits, 20f));
                #pragma warning restore CS0618
                AssertZeroAlloc("Collider2D.Cast", () => boxCol.Cast(Vector2.down, filter, hits, 5f));
                AssertZeroAlloc("Collider2D.Overlap", () => boxCol.Overlap(filter, cols));
                AssertZeroAlloc("Collider2D.Raycast", () => boxCol.Raycast(Vector2.down, filter, hits, 5f));
                AssertZeroAlloc("GetContacts(Collider2D[])", () => Physics2D.GetContacts(boxCol, contacts));
                AssertZeroAlloc("GetContacts(Rigidbody2D,List)", () => Physics2D.GetContacts(rb, contactList));
                AssertZeroAlloc("Raycast(First)", () => Physics2D.Raycast(new Vector2(0f, 5f), Vector2.down, 20f).collider != null ? 1 : 0);
                AssertZeroAlloc("OverlapCircle(First)", () => Physics2D.OverlapCircle(new Vector2(0f, 0f), 3f) != null ? 1 : 0);

                // Control: 2-collider GetContacts must return 0 when collider2 is null or destroyed
                // (never silently fall back to unfiltered contacts of collider1).
                Assert.True(Physics2D.GetContacts(boxCol, floorCol, filter, contacts) > 0);
                Assert.True(Physics2D.GetContacts(boxCol, floorCol, filter, contactList) > 0);
                Assert.Equal(0, Physics2D.GetContacts(boxCol, null, filter, contacts));
                Assert.Equal(0, Physics2D.GetContacts(boxCol, null, filter, contactList));
                Assert.Empty(contactList);
                var doomedGo = new GameObject("DestroyedCollider2D");
                var doomedCol = doomedGo.AddComponent<BoxCollider2D>();
                Object.DestroyImmediate(doomedGo);
                Assert.Equal(0, Physics2D.GetContacts(boxCol, doomedCol, filter, contacts));
                contactList.Add(default);
                Assert.Equal(0, Physics2D.GetContacts(boxCol, doomedCol, filter, contactList));
                Assert.Empty(contactList);

                // Control: changing Physics2D.defaultContactOffset updates pooled BoxCast skin radius.
                Physics2D.defaultContactOffset = 0.01f;
                var hitSmall = Physics2D.BoxCast(new Vector2(0f, 5f), new Vector2(1f, 1f), 0f, Vector2.down, 20f);
                Physics2D.defaultContactOffset = 0.25f;
                var hitLarge = Physics2D.BoxCast(new Vector2(0f, 5f), new Vector2(1f, 1f), 0f, Vector2.down, 20f);
                Assert.NotNull(hitSmall.collider);
                Assert.NotNull(hitLarge.collider);
                Assert.True(hitLarge.distance < hitSmall.distance - 0.15f,
                    $"Expected larger defaultContactOffset to shorten BoxCast distance: small={hitSmall.distance}, large={hitLarge.distance}");
            }
            finally
            {
                Physics2D.defaultContactOffset = prevOffset;
                Physics2D.simulationMode = prevSimMode;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
            }
        }

        [Fact]
        public void Physics2D_ReuseCollisionCallbacks_TrueZeroAllocAndFalseDistinctInstances()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            bool prevReuse = Physics2D.reuseCollisionCallbacks;
            var prevSimMode = Physics2D.simulationMode;
            var prevGravity = Physics2D.gravity;
            try
            {
                Physics2D.simulationMode = SimulationMode2D.Script;
                Physics2D.gravity = new Vector2(0f, -9.81f);
                var floor = Own(new GameObject("Floor2D_Reuse"));
                floor.transform.position = new Vector3(0f, -1f, 0f);
                floor.AddComponent<BoxCollider2D>().size = new Vector2(10f, 1f);

                var box = Own(new GameObject("Box2D_Reuse"));
                box.transform.position = new Vector3(0f, 0.2f, 0f);
                var rb = box.AddComponent<Rigidbody2D>();
                rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
                box.AddComponent<BoxCollider2D>().size = Vector2.one;
                var probe = box.AddComponent<Collision2DReuseProbe>();

                Physics2D.SyncTransforms();

                // Control 1: reuseCollisionCallbacks = true reuses the Collision2D object with 0 B allocated on steady stay.
                Physics2D.reuseCollisionCallbacks = true;
                for (int i = 0; i < 30; i++) Physics2D.Simulate(1f / 60f);
                Assert.True(probe.StayCount > 0);
                Assert.NotNull(probe.First);
                Assert.NotNull(probe.Second);
                Assert.Same(probe.First, probe.Second);

                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 50; i++) Physics2D.Simulate(1f / 60f);
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0L, allocated);

                // Control 2: reuseCollisionCallbacks = false allocates distinct Collision2D snapshots per callback.
                Physics2D.reuseCollisionCallbacks = false;
                probe.First = null;
                probe.Second = null;
                for (int i = 0; i < 10; i++) Physics2D.Simulate(1f / 60f);
                Assert.NotNull(probe.First);
                Assert.NotNull(probe.Second);
                Assert.NotSame(probe.First, probe.Second);
                Assert.True(probe.LastContactCount > 0);

                // Control 3: toggling reuseCollisionCallbacks mid-delivery (child collider -> parent Rigidbody2D)
                // clones the reused Collision2D instead of aliasing it across the toggle.
                var parentGo = Own(new GameObject("ParentRb2D_Toggle"));
                parentGo.transform.position = new Vector3(3f, 0.2f, 0f);
                var parentRb = parentGo.AddComponent<Rigidbody2D>();
                parentRb.sleepMode = RigidbodySleepMode2D.NeverSleep;
                var parentProbe = parentGo.AddComponent<ParentCollisionCaptureProbe>();
                var childGo = Own(new GameObject("ChildCol2D_Toggle"));
                childGo.transform.SetParent(parentGo.transform, false);
                childGo.AddComponent<BoxCollider2D>().size = Vector2.one;
                var childProbe = childGo.AddComponent<ChildToggleReuseProbe>();
                childProbe.NextReuseValue = false;
                Physics2D.SyncTransforms();

                Physics2D.reuseCollisionCallbacks = true;
                for (int i = 0; i < 30 && parentProbe.Received == null; i++)
                {
                    Physics2D.reuseCollisionCallbacks = true;
                    Physics2D.Simulate(1f / 60f);
                }
                Assert.NotNull(childProbe.Received);
                Assert.NotNull(parentProbe.Received);
                Assert.NotSame(childProbe.Received, parentProbe.Received);
            }
            finally
            {
                Physics2D.reuseCollisionCallbacks = prevReuse;
                Physics2D.simulationMode = prevSimMode;
                Physics2D.gravity = prevGravity;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
            }
        }

        [Fact]
        public void ParticleSystem_SetParticlesNativeArray_ZeroSteadyAllocationsAndSemantics()
        {
            var go = new GameObject("ParticleNativeArrayTest");
            var buffer = new NativeArray<ParticleSystem.Particle>(16, Allocator.Persistent);
            try
            {
                var ps = go.AddComponent<ParticleSystem>();
                var main = ps.main;
                main.maxParticles = 32;
                ps.Emit(8);
                int count = ps.GetParticles(buffer);
                Assert.Equal(8, count);

                // Warmup
                ps.SetParticles(buffer, count);

                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 200; i++)
                {
                    int n = ps.GetParticles(buffer);
                    ps.SetParticles(buffer, n);
                }
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0L, allocated);

                // Control: offset preserves prefix, modified fields persist, dead particle is compacted out.
                var p0 = buffer[0];
                p0.position = new Vector3(11f, 22f, 33f);
                p0.remainingLifetime = 5f;
                p0.startLifetime = 5f;
                buffer[0] = p0;
                ps.SetParticles(buffer, 1, 0);
                Assert.Equal(1, ps.particleCount);

                var p1 = p0;
                p1.position = new Vector3(44f, 55f, 66f);
                var pDead = p0;
                pDead.remainingLifetime = 0f;
                buffer[0] = p1;
                buffer[1] = pDead;
                ps.SetParticles(buffer, 2, 1);

                Assert.Equal(2, ps.particleCount);
                int read = ps.GetParticles(buffer);
                Assert.Equal(2, read);
                Assert.Equal(new Vector3(11f, 22f, 33f), buffer[0].position);
                Assert.Equal(new Vector3(44f, 55f, 66f), buffer[1].position);

                Assert.Throws<ArgumentNullException>(() => ps.SetParticles((ParticleSystem.Particle[])null, 0, 0));
                Assert.Throws<ArgumentOutOfRangeException>(() => ps.SetParticles(buffer, 1, -1));

                // Control: SetParticles(NativeArray) only requires read safety access (succeeds while a
                // [ReadOnly] job holds a read lock on the buffer, where writes throw).
                var readJob = new ReadOnlyParticleJob { Input = buffer }.Schedule();
                try
                {
                    Assert.Throws<InvalidOperationException>(() => buffer[0] = p0);
                    ps.SetParticles(buffer, 2);
                    Assert.Equal(2, ps.particleCount);
                }
                finally
                {
                    readJob.Complete();
                }
            }
            finally
            {
                if (buffer.IsCreated) buffer.Dispose();
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CanvasRenderer_SetVertices_ZeroSteadyAllocationsAndGeometryLifecycle()
        {
            var go = new GameObject("CanvasRendererSetVerticesTest", typeof(RectTransform), typeof(CanvasRenderer));
            try
            {
                var cr = go.GetComponent<CanvasRenderer>();

                static UIVertex Vert(float x, float y, byte r, float u, float v) => new UIVertex
                {
                    position = new Vector3(x, y, 0f),
                    color = new Color32(r, 128, 64, 255),
                    uv0 = new Vector4(u, v, 0f, 0f),
                    normal = Vector3.back,
                    tangent = new Vector4(1f, 0f, 0f, -1f),
                };

                var list = new List<UIVertex>(12)
                {
                    Vert(0, 0, 200, 0, 0), Vert(10, 0, 200, 1, 0),
                    Vert(10, 20, 200, 1, 1), Vert(0, 20, 200, 0, 1),
                };
                var array = list.ToArray();

                #pragma warning disable CS0618
                // Warmup both overloads
                cr.SetVertices(list);
                cr.SetVertices(array, array.Length);

                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 200; i++)
                {
                    cr.SetVertices(list);
                    cr.SetVertices(array, array.Length);
                }
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0L, allocated);

                // Control: growing (1 -> 2 quads), shrinking (2 -> 1 quad), and empty (< 4 verts).
                list.Add(Vert(20, 0, 100, 0, 0));
                list.Add(Vert(30, 0, 100, 1, 0));
                list.Add(Vert(30, 20, 100, 1, 1));
                list.Add(Vert(20, 20, 100, 0, 1));
                cr.SetVertices(list);
                var mesh = cr.GetMesh();
                Assert.Equal(8, mesh.vertexCount);
                Assert.Equal(new[] { 0, 1, 2, 2, 3, 0, 4, 5, 6, 6, 7, 4 }, mesh.triangles);
                Assert.Equal(new Vector3(15f, 10f, 0f), mesh.bounds.center);
                Assert.Equal(new Vector3(30f, 20f, 0f), mesh.bounds.size);

                // Shrink back to 1 quad (must not log "Mesh.vertices is too small").
                cr.SetVertices(array, 4);
                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(new[] { 0, 1, 2, 2, 3, 0 }, mesh.triangles);
                Assert.Equal(new Vector3(5f, 10f, 0f), mesh.bounds.center);

                // Empty / partial quad (<4 verts) clears vertices & bounds.
                cr.SetVertices(array, 3);
                Assert.Equal(0, mesh.vertexCount);
                Assert.Empty(mesh.triangles);
                Assert.Equal(default, mesh.bounds);

                cr.SetVertices((UIVertex[])null, 0);
                Assert.Equal(0, mesh.vertexCount);
                Assert.Throws<NullReferenceException>(() => cr.SetVertices((List<UIVertex>)null));
                Assert.Throws<NullReferenceException>(() => cr.SetVertices((UIVertex[])null, 4));
                Assert.Throws<IndexOutOfRangeException>(() => cr.SetVertices(array, 8));
                #pragma warning restore CS0618
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void FrameBuilder_CameraRenderReentrancyAndCommandBufferMutation_IsSafe()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            CommandBuffer cb = null;
            try
            {
                FrameBuilder.EnsureRegistered();
                var rt1 = Own(new RenderTexture(64, 64, 16));
                var rt2 = Own(new RenderTexture(64, 64, 16));

                var nestedGo = Own(new GameObject("NestedCam"));
                var nestedCam = nestedGo.AddComponent<Camera>();
                nestedCam.targetTexture = rt2;

                var outerGo = Own(new GameObject("OuterCam"));
                var outerCam = outerGo.AddComponent<Camera>();
                outerCam.targetTexture = rt1;

                cb = new CommandBuffer { name = "MutateSelf" };
                cb.SetGlobalFloat("_ReentrancyCheck", 1f);
                outerCam.AddCommandBuffer(CameraEvent.AfterForwardOpaque, cb);

                var nestedProbe = nestedGo.AddComponent<ReentrantCameraProbe>();

                var probe = outerGo.AddComponent<ReentrantCameraProbe>();
                probe.NestedCamera = nestedCam;
                probe.OwnerCamera = outerCam;
                probe.RemovableBuffer = cb;

                outerCam.Render();
                outerCam.Render();

                Assert.Equal(2, probe.PreRenderCount);
                Assert.Equal(2, probe.NestedPreRenderCount);
                Assert.Equal(2, probe.RenderImageCount);
                Assert.Equal(4, nestedProbe.PreRenderCount);
                Assert.Equal(4, nestedProbe.RenderImageCount);
                Assert.Equal(1, outerCam.GetCommandBuffers(CameraEvent.AfterForwardOpaque).Length);
            }
            finally
            {
                cb?.Dispose();
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
            }
        }
    }
}
