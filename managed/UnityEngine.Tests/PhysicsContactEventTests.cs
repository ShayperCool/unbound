using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unity.Collections;
using Xunit;

namespace UnityEngine.Tests
{
    public class PhysicsContactEventTests : IDisposable
    {
        readonly List<GameObject> objects = new List<GameObject>();
        readonly List<Exception> callbackFailures = new List<Exception>();
        readonly List<Physics.ContactEventDelegate> handlers = new List<Physics.ContactEventDelegate>();
        // Restored for the tests that run after these (particle gravity follows it).
        readonly Vector3 gravity = Physics.gravity;
        public PhysicsContactEventTests()
        {
            Physics.simulationMode=SimulationMode.Script;
            Physics.gravity=Vector3.zero;
            Physics.invokeCollisionCallbacks=true;
            Physics.autoSyncTransforms=false;
        }
        Collider Box(string name, Vector3 position, bool dynamic)
        {
            var go=new GameObject(name);objects.Add(go);go.transform.position=position;
            if(dynamic){var rb=go.AddComponent<Rigidbody>();rb.useGravity=false;}
            var collider=go.AddComponent<BoxCollider>();collider.providesContacts=true;return collider;
        }
        void Subscribe(Physics.ContactEventDelegate handler)
        {
            Physics.ContactEventDelegate checkedHandler = (scene, headers) =>
            { try { handler(scene, headers); } catch (Exception e) { callbackFailures.Add(e); } };
            handlers.Add(checkedHandler);Physics.ContactEvent+=checkedHandler;
        }
        public void Dispose()
        {
            foreach(var handler in handlers)Physics.ContactEvent-=handler;
            foreach(var go in objects)Object.DestroyImmediate(go);
            Physics.invokeCollisionCallbacks=true;
            Physics.gravity=gravity;
            Assert.Empty(callbackFailures);
        }
        [Fact]
        public void LayoutMatchesInstalledUnity()
        {
            Assert.Equal(40,Marshal.SizeOf<ContactPairHeader>());
            Assert.Equal(40,Marshal.SizeOf<ContactPair>());
            Assert.Equal(48,Marshal.SizeOf<ContactPairPoint>());
            Assert.Equal(8,Marshal.OffsetOf<ContactPairHeader>("m_StartPtr").ToInt32());
            Assert.Equal(24,Marshal.OffsetOf<ContactPair>("m_ImpulseSum").ToInt32());
            Assert.Equal(32,Marshal.OffsetOf<ContactPairPoint>("m_Impulse").ToInt32());
        }
        [Fact]
        public void DefaultIndexedAccessThrows()
        {
            Assert.Throws<IndexOutOfRangeException>(()=>default(ContactPairHeader).GetContactPair(0));
            Assert.Throws<IndexOutOfRangeException>(()=>default(ContactPair).GetContactPoint(0));
        }
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void ConvexContactPropertyKeepsUnsyncedChildFrame(bool kinematic)
        {
            var root=new GameObject("convex-frame");objects.Add(root);
            var body=root.AddComponent<Rigidbody>();body.useGravity=false;body.isKinematic=kinematic;
            var child=GameObject.CreatePrimitive(PrimitiveType.Cube);objects.Add(child);
            child.transform.SetParent(root.transform,false);
            child.transform.localScale=new Vector3(.2f,.3f,.4f);
            Object.DestroyImmediate(child.GetComponent<BoxCollider>());
            var collider=child.AddComponent<MeshCollider>();
            collider.sharedMesh=child.GetComponent<MeshFilter>().sharedMesh;collider.convex=true;
            Physics.SyncTransforms();
            var before=collider.bounds;
            child.transform.localRotation=Quaternion.Euler(0,0,90);
            collider.isTrigger=true;
            Assert.InRange((collider.bounds.size-before.size).magnitude,0,1e-5f);
            Assert.Contains(collider,Physics.OverlapSphere(new Vector3(.08f,0,0),.005f,~0,QueryTriggerInteraction.Collide));
            Physics.SyncTransforms();
            Assert.InRange(collider.bounds.size.x,.29999f,.30001f);
            Assert.InRange(collider.bounds.size.y,.19999f,.20001f);
            Assert.Contains(collider,Physics.OverlapSphere(new Vector3(.08f,0,0),.005f,~0,QueryTriggerInteraction.Collide));
        }
        [Fact]
        public void PublicReportHasActualIdentityAndSdkPoints()
        {
            var a=Box("contactA",Vector3.zero,true);var b=Box("contactB",Vector3.right*.75f,false);
            int reports=0;bool checkedReport=false;
            Subscribe((scene,headers)=>
            {
                reports++;
                Assert.Equal(Physics.defaultPhysicsScene,scene);
                for(int i=0;i<headers.Length;i++)
                {
                    ref readonly var header=ref headers.UnsafeElementAt(i);
                    for(int j=0;j<header.pairCount;j++)
                    {
                        ref readonly var pair=ref header.GetContactPair(j);
                        if(pair.collider!=a && pair.otherCollider!=a)continue;
                        checkedReport=true;
                        Assert.Equal(a.attachedRigidbody.GetInstanceID(),header.bodyInstanceID);
                        Assert.Same(a.attachedRigidbody,header.body);
                        Assert.Equal(0,header.otherBodyInstanceID);
                        Assert.Equal(pair.collider.GetInstanceID(),pair.colliderInstanceID);
                        Assert.Equal(pair.otherCollider.GetInstanceID(),pair.otherColliderInstanceID);
                        Assert.True(pair.isCollisionEnter);Assert.False(pair.isCollisionStay);Assert.False(pair.isCollisionExit);
                        Assert.Equal(4,pair.contactCount);
                        var sum=Vector3.zero;
                        using var copy=new NativeArray<ContactPairPoint>(pair.contactCount,Allocator.Temp);
                        pair.CopyToNativeArray(copy);
                        for(int p=0;p<pair.contactCount;p++)
                        {
                            ref readonly var point=ref pair.GetContactPoint(p);
                            Assert.Equal(point,copy[p]);Assert.Equal(uint.MaxValue,pair.GetContactPointFaceIndex(p));
                            Assert.InRange(point.normal.magnitude,.99999f,1.00001f);
                            Assert.InRange(point.separation,-.25001f,-.24999f);
                            sum+=point.impulse;
                        }
                        Assert.Equal(sum,pair.impulseSum);
                        Assert.True(pair.impulseSum.sqrMagnitude>0);
                    }
                }
            });
            Physics.Simulate(.02f);Assert.Equal(1,reports);Assert.True(checkedReport);
        }
        [Fact]
        public void BorrowedArrayIsInvalidAfterSimulate()
        {
            Box("contactA",Vector3.zero,true);Box("contactB",Vector3.right*.75f,false);
            NativeArray<ContactPairHeader>.ReadOnly saved=default;bool seen=false;
            Subscribe((scene,headers)=>{saved=headers;seen=true;Assert.True(headers.IsCreated);Assert.True(headers[0].pairCount>0);});
            Physics.Simulate(.02f);Assert.True(seen);Assert.True(saved.IsCreated);Assert.True(saved.Length>0);
            Assert.Throws<ObjectDisposedException>(()=>saved[0]);
        }
        [Fact]
        public void InvokeCollisionCallbacksDoesNotSuppressContactEvent()
        {
            Box("contactA",Vector3.zero,true);Box("contactB",Vector3.right*.75f,false);
            Physics.invokeCollisionCallbacks=false;int calls=0;
            Subscribe((scene,headers)=>calls++);Physics.Simulate(.02f);Assert.Equal(1,calls);
        }
        [Fact]
        public void CompoundShapesShareAnActorHeader()
        {
            var a=Box("contactA",Vector3.zero,true);Box("contactB",Vector3.right*.75f,false);
            var child=new GameObject("contactChild");child.transform.SetParent(a.transform,false);child.transform.localPosition=Vector3.up*.2f;
            var extra=child.AddComponent<BoxCollider>();extra.providesContacts=true;bool seen=false;
            Subscribe((scene,headers)=>
            {
                for(int i=0;i<headers.Length;i++)
                {
                    var h=headers[i];if(h.body!=a.attachedRigidbody && h.otherBody!=a.attachedRigidbody)continue;
                    seen=true;Assert.Equal(2,h.pairCount);
                    var shapes=new HashSet<Collider>();for(int j=0;j<h.pairCount;j++){var p=h.GetContactPair(j);shapes.Add(p.collider);shapes.Add(p.otherCollider);}
                    Assert.Contains(a,shapes);Assert.Contains(extra,shapes);
                }
            });
            Physics.Simulate(.02f);Assert.True(seen);
        }
        [Fact]
        public void ShortCopyTruncatesAndLongCopyLeavesTail()
        {
            Box("contactA",Vector3.zero,true);Box("contactB",Vector3.right*.75f,false);bool seen=false;
            Subscribe((scene,headers)=>
            {
                for(int i=0;i<headers.Length;i++)for(int j=0;j<headers[i].pairCount;j++)
                {
                    var p=headers[i].GetContactPair(j);if(p.contactCount==0)continue;seen=true;
                    using var shortCopy=new NativeArray<ContactPairPoint>(1,Allocator.Temp);
                    using var longCopy=new NativeArray<ContactPairPoint>(p.contactCount+1,Allocator.Temp);
                    p.CopyToNativeArray(shortCopy);p.CopyToNativeArray(longCopy);
                    Assert.Equal(p.GetContactPoint(0),shortCopy[0]);Assert.Equal(default(ContactPairPoint),longCopy[p.contactCount]);
                }
            });
            Physics.Simulate(.02f);Assert.True(seen);
        }
        [Fact]
        public void DefaultCapsuleUsesMeasuredComponentHeight()
        {
            var go=new GameObject("capsuleDefault");objects.Add(go);
            var c=go.AddComponent<CapsuleCollider>();
            Assert.Equal(1f,c.height);Assert.Equal(.5f,c.radius);Assert.Equal(1,c.direction);
            var primitive=GameObject.CreatePrimitive(PrimitiveType.Capsule);objects.Add(primitive);
            Assert.Equal(2f,primitive.GetComponent<CapsuleCollider>().height);
            var cylinder=GameObject.CreatePrimitive(PrimitiveType.Cylinder);objects.Add(cylinder);
            Assert.Equal(2f,cylinder.GetComponent<CapsuleCollider>().height);
        }
        [Theory]
        [InlineData(0,1f)] [InlineData(1,1f)] [InlineData(2,1f)]
        [InlineData(0,2f)] [InlineData(1,2f)] [InlineData(2,2f)]
        public void CapsuleKeepsMeasuredEndpointsAndSdkPointOrder(int axis,float height)
        {
            var a=new GameObject("capsuleA");objects.Add(a);
            var c=a.AddComponent<CapsuleCollider>();c.direction=axis;c.height=height;c.providesContacts=true;
            var direction=axis==0 ? Vector3.right : axis==1 ? Vector3.up : Vector3.forward;
            Physics.SyncTransforms();
            Assert.True(c.Raycast(new Ray(direction*3,-direction),out var hit,10));
            float half=height==1f ? .000005f : .5f;
            Assert.InRange(hit.point[axis],.5f+half-1e-6f,.5f+half+1e-6f);
            var b=new GameObject("capsuleB");objects.Add(b);
            b.transform.position=(axis==0 ? Vector3.forward : Vector3.right)*.75f;
            b.AddComponent<Rigidbody>().useGravity=false;
            var d=b.AddComponent<CapsuleCollider>();d.direction=axis;d.height=height;d.providesContacts=true;
            bool seen=false;
            Subscribe((scene,headers)=>
            {
                for(int i=0;i<headers.Length;i++)for(int j=0;j<headers[i].pairCount;j++)
                {
                    var pair=headers[i].GetContactPair(j);
                    if(pair.collider!=c && pair.otherCollider!=c)continue;
                    seen=true;Assert.Equal(height==1f ? 1 : axis==0 ? 4 : 2,pair.contactCount);
                    float first=axis==0 ? half : -half;
                    Assert.InRange(pair.GetContactPoint(0).position[axis],first-1e-6f,first+1e-6f);
                }
            });
            Physics.Simulate(.02f);Assert.True(seen);
        }
        public sealed class DestroyReceiver : MonoBehaviour
        {
            internal static bool Requested,Alive;
            void OnCollisionEnter(Collision c)
            {
                if(!Requested)return;
                Object.DestroyImmediate(gameObject);Alive=gameObject!=null;
            }
        }
        [Theory] [InlineData(true)] [InlineData(false)]
        public void ImmediateGameObjectDestructionIsRejectedDuringContactCallbacks(bool publicCallback)
        {
            Box("guardA",Vector3.zero,false);var b=Box("guardB",Vector3.right*.75f,true);
            b.gameObject.AddComponent<DestroyReceiver>();DestroyReceiver.Requested=!publicCallback;DestroyReceiver.Alive=false;
            bool publicAlive=false;
            if(publicCallback)Subscribe((scene,headers)=>{Object.DestroyImmediate(b.gameObject);publicAlive=b.gameObject!=null;});
            try
            {
                Physics.Simulate(.02f);Assert.True(b!=null);
                Assert.True(publicCallback ? publicAlive : DestroyReceiver.Alive);
            }
            finally { DestroyReceiver.Requested=false; }
        }
        [Fact]
        public void DefaultSceneMatchesMeasuredValueSemantics()
        {
            Assert.Equal(default(PhysicsScene),Physics.defaultPhysicsScene);
            Assert.True(Physics.defaultPhysicsScene.IsValid());
            Assert.Equal("PhysicsScene(Index: 0, Version: 0)",Physics.defaultPhysicsScene.ToString());
            Assert.Equal(default(PhysicsScene).GetHashCode(),Physics.defaultPhysicsScene.GetHashCode());
        }
        public sealed class EmptyCollisionReceiver : MonoBehaviour { internal static int Calls; void OnCollisionEnter(Collision c) { Calls++; } }
        [Theory]
        [InlineData(false,false,false)] [InlineData(true,false,true)]
        [InlineData(false,true,true)] [InlineData(true,true,true)]
        public void ReportsRequireProvidedContactsOrCollisionMessages(bool provides,bool receiver,bool expected)
        {
            var a=Box("selectionA",Vector3.zero,false);var b=Box("selectionB",Vector3.right*.75f,true);
            a.providesContacts=provides;b.providesContacts=false;
            if(receiver)b.gameObject.AddComponent<EmptyCollisionReceiver>();
            bool seen=false;Subscribe((scene,headers)=>
            {
                for(int i=0;i<headers.Length;i++)for(int j=0;j<headers[i].pairCount;j++)
                { var pair=headers[i].GetContactPair(j);if(pair.collider==a || pair.otherCollider==a)seen=true; }
            });
            Physics.Simulate(.02f);Assert.Equal(expected,seen);
        }
        [Theory] [InlineData(true)] [InlineData(false)]
        public void UncreatedCopiesOnlyAccessSafetyWhenWriting(bool disposed)
        {
            Box("copyA",Vector3.zero,false);Box("copyB",Vector3.right*.75f,true);bool seen=false;
            Subscribe((scene,headers)=>
            {
                ContactPair pair=default;
                for(int i=0;i<headers.Length;i++)for(int j=0;j<headers[i].pairCount;j++)
                {var candidate=headers[i].GetContactPair(j);if(candidate.contactCount>0)pair=candidate;}
                if(pair.contactCount==0)return;
                seen=true;
                NativeArray<ContactPairPoint> buffer=default;
                if(disposed){buffer=new NativeArray<ContactPairPoint>(pair.contactCount,Allocator.Temp);buffer.Dispose();}
                if(disposed)Assert.Throws<ObjectDisposedException>(()=>pair.CopyToNativeArray(buffer));
                else pair.CopyToNativeArray(buffer);
            });
            Physics.Simulate(.02f);Assert.True(seen);
        }
        [Theory] [InlineData(true)] [InlineData(false)]
        public void SubscriberExceptionStopsMulticastButPreservesLegacyCallbacks(bool throwing)
        {
            Box("throwA",Vector3.zero,false);var b=Box("throwB",Vector3.right*.75f,true);
            b.gameObject.AddComponent<EmptyCollisionReceiver>();EmptyCollisionReceiver.Calls=0;
            bool first=false,second=false;
            Physics.ContactEventDelegate one=(scene,headers)=>{first=true;if(throwing)throw new InvalidOperationException("measured sentinel");};
            Physics.ContactEventDelegate two=(scene,headers)=>second=true;
            handlers.Add(one);handlers.Add(two);Physics.ContactEvent+=one;Physics.ContactEvent+=two;
            Physics.Simulate(.02f);Assert.True(first);Assert.Equal(!throwing,second);Assert.Equal(1,EmptyCollisionReceiver.Calls);
        }
        [Fact]
        public void CapsuleSweepKeepsMeasuredParallelFeatureWitness()
        {
            var go=new GameObject("sweepTarget");objects.Add(go);
            var c=go.AddComponent<CapsuleCollider>();c.height=3f;
            Physics.SyncTransforms();var a=new Vector3(-10,-1,.2f);
            Assert.True(Physics.CapsuleCast(a,a+Vector3.up*.8f,.25f,Vector3.right,out var hit,30));
            Assert.Same(c,hit.collider);Assert.InRange(hit.point.y,-.200001f,-.199999f);
        }

        sealed class DisableOwnColliderOnEnter : MonoBehaviour
        {
            internal Collider OwnCollider;
            internal bool DisableOnEnter;
            internal int EnterCount;
            internal int MinContacts = int.MaxValue;
            internal float FirstNormalLength;

            void OnCollisionEnter(Collision c)
            {
                EnterCount++;
                MinContacts = Math.Min(MinContacts, c.contactCount);
                // Indexing c.contacts[0] must never throw IndexOutOfRangeException on OnCollisionEnter.
                FirstNormalLength = c.contacts[0].normal.magnitude;
                if (DisableOnEnter && OwnCollider != null)
                    OwnCollider.enabled = false;
            }
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void OnCollisionEnter_SideDisablingOwnCollider_PreservesContactsForOppositeSideAndOtherPairs(bool reuseCallbacks)
        {
            bool prevReuse = Physics.reuseCollisionCallbacks;
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            try
            {
                // Center dynamic box simultaneously contacts left and right static walls in one step.
                // Whichever side fires first disables its own collider; the opposite side and the
                // other wall must still receive buffered contacts (contactCount > 0, valid contacts[0]).
                var center = Box("disableCenter", Vector3.zero, dynamic: true);
                center.providesContacts = false;
                var centerRec = center.gameObject.AddComponent<DisableOwnColliderOnEnter>();
                centerRec.OwnCollider = center;
                centerRec.DisableOnEnter = true;

                var wallL = Box("disableWallL", Vector3.left * 0.8f, dynamic: false);
                wallL.providesContacts = false;
                var wallLRec = wallL.gameObject.AddComponent<DisableOwnColliderOnEnter>();
                wallLRec.OwnCollider = wallL;
                wallLRec.DisableOnEnter = true;

                var wallR = Box("disableWallR", Vector3.right * 0.8f, dynamic: false);
                wallR.providesContacts = false;
                var wallRRec = wallR.gameObject.AddComponent<DisableOwnColliderOnEnter>();
                wallRRec.OwnCollider = wallR;
                wallRRec.DisableOnEnter = true;

                Physics.Simulate(0.02f);

                Assert.True(centerRec.EnterCount >= 1);
                Assert.Equal(1, wallLRec.EnterCount);
                Assert.Equal(1, wallRRec.EnterCount);
                Assert.True(centerRec.MinContacts > 0, $"center received {centerRec.MinContacts} contacts");
                Assert.True(wallLRec.MinContacts > 0, $"wallL received {wallLRec.MinContacts} contacts");
                Assert.True(wallRRec.MinContacts > 0, $"wallR received {wallRRec.MinContacts} contacts");
                Assert.InRange(centerRec.FirstNormalLength, 0.99f, 1.01f);
                Assert.InRange(wallLRec.FirstNormalLength, 0.99f, 1.01f);
                Assert.InRange(wallRRec.FirstNormalLength, 0.99f, 1.01f);
            }
            finally
            {
                Physics.reuseCollisionCallbacks = prevReuse;
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly List<string> m_Errors;
            internal CapturingLogHandler(List<string> errors) => m_Errors = errors;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Error || logType == LogType.Exception || logType == LogType.Assert)
                    m_Errors.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            }
            public void LogException(Exception exception, Object context) => m_Errors.Add(exception.ToString());
        }

        sealed class MutateAndRecordOnEnter : MonoBehaviour
        {
            internal bool DestroySelfOnEnter;
            internal bool DeactivateSelfOnEnter;
            internal int EnterCount;
            internal int ExitCount;
            internal int MinEnterContacts = int.MaxValue;
            internal int LastExitContacts = -1;
            internal float FirstNormalLength;

            void OnCollisionEnter(Collision c)
            {
                EnterCount++;
                if (c.contactCount < MinEnterContacts) MinEnterContacts = c.contactCount;
                if (c.contactCount > 0) FirstNormalLength = c.contacts[0].normal.magnitude;
                if (DestroySelfOnEnter) Object.Destroy(gameObject);
                else if (DeactivateSelfOnEnter) gameObject.SetActive(false);
            }

            void OnCollisionExit(Collision c)
            {
                ExitCount++;
                LastExitContacts = c.contactCount;
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OnCollisionEnter_SideDestroyingOrDeactivatingGameObject_PreservesOppositeContactsAndExitControl(bool reuseCallbacks)
        {
            bool prevReuse = Physics.reuseCollisionCallbacks;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            Debug.unityLogger.logHandler = new CapturingLogHandler(errors);
            try
            {
                // Pair 1: dynamic body A calls deferred Object.Destroy(gameObject) in OnCollisionEnter;
                // opposite side B must still receive buffered contacts with valid normal, and A is
                // destroyed cleanly when deferred destroys flush.
                var colA = Box("destroySelfA", Vector3.zero, dynamic: true);
                colA.providesContacts = false;
                var recA = colA.gameObject.AddComponent<MutateAndRecordOnEnter>();
                recA.DestroySelfOnEnter = true;

                var colB = Box("survivingB", new Vector3(0.5f, 0f, 0f), dynamic: false);
                colB.providesContacts = false;
                var recB = colB.gameObject.AddComponent<MutateAndRecordOnEnter>();

                // Pair 2: dynamic body C deactivates its own GameObject in OnCollisionEnter;
                // opposite side D must still receive buffered contacts.
                var colC = Box("deactivateSelfC", new Vector3(10f, 0f, 0f), dynamic: true);
                colC.providesContacts = false;
                var recC = colC.gameObject.AddComponent<MutateAndRecordOnEnter>();
                recC.DeactivateSelfOnEnter = true;

                var colD = Box("survivingD", new Vector3(10.5f, 0f, 0f), dynamic: false);
                colD.providesContacts = false;
                var recD = colD.gameObject.AddComponent<MutateAndRecordOnEnter>();

                // Pair 3 (control): normal pair enters on step 1, separates on step 2,
                // verifying OnCollisionExit still delivers 0 contacts.
                var colE = Box("controlE", new Vector3(20f, 0f, 0f), dynamic: true);
                colE.providesContacts = false;
                var recE = colE.gameObject.AddComponent<MutateAndRecordOnEnter>();

                var colF = Box("controlF", new Vector3(20.5f, 0f, 0f), dynamic: false);
                colF.providesContacts = false;
                var recF = colF.gameObject.AddComponent<MutateAndRecordOnEnter>();

                Physics.Simulate(0.02f);

                Assert.Equal(1, recA.EnterCount);
                Assert.Equal(1, recB.EnterCount);
                Assert.True(recB.MinEnterContacts > 0, $"survivingB received {recB.MinEnterContacts} contacts");
                Assert.InRange(recB.FirstNormalLength, 0.99f, 1.01f);

                Assert.Equal(1, recC.EnterCount);
                Assert.False(colC.gameObject.activeSelf);
                Assert.Equal(1, recD.EnterCount);
                Assert.True(recD.MinEnterContacts > 0, $"survivingD received {recD.MinEnterContacts} contacts");
                Assert.InRange(recD.FirstNormalLength, 0.99f, 1.01f);

                Assert.Equal(1, recE.EnterCount);
                Assert.Equal(1, recF.EnterCount);
                Assert.True(recE.MinEnterContacts > 0);

                Unbound.Runtime.Destruction.BeginDelivery();
                Unbound.Runtime.Destruction.DeliverRequested();
                Unbound.Runtime.Destruction.FlushEndOfFrame();
                Assert.True(colA == null, "Expected colA to be destroyed after flushing deferred Object.Destroy.");

                // Separate control pair and confirm OnCollisionExit receives 0 contacts.
                colE.transform.position = new Vector3(25f, 0f, 0f);
                Physics.SyncTransforms();
                Physics.Simulate(0.02f);

                Assert.Equal(1, recE.ExitCount);
                Assert.Equal(0, recE.LastExitContacts);
                Assert.Equal(1, recF.ExitCount);
                Assert.Equal(0, recF.LastExitContacts);
                Assert.Empty(errors);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
                Physics.reuseCollisionCallbacks = prevReuse;
            }
        }
    }
}
