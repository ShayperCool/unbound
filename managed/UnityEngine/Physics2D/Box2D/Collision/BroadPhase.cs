using System;
using System.Buffers;
using System.Numerics;
using System.Runtime.CompilerServices;
using Unbound.Box2D.Collision.Collider;
using Unbound.Box2D.Dynamics;
using Unbound.Box2D.Dynamics.Internal;

namespace Unbound.Box2D.Collision
{
    internal class BroadPhase
    {
        public const int NullProxy = -1;

        private DynamicTree _tree;

        private int _proxyCount;

        private int[] _moveBuffer;

        private int _moveCapacity;

        private int _moveCount;

        // Packed (ProxyIdA << 32) | ProxyIdB keys for fast primitive sort without IComparer dispatch.
        private ulong[] _pairBuffer;

        private int _pairCapacity;

        private int _pairCount;

        public BroadPhase()
        {
            _proxyCount = 0;
            _tree = new DynamicTree();
            _pairCapacity = 16;
            _pairCount = 0;
            _pairBuffer = ArrayPool<ulong>.Shared.Rent(_pairCapacity);
            _moveCapacity = 16;
            _moveCount = 0;
            _moveBuffer = ArrayPool<int>.Shared.Rent(_moveCapacity);
        }

        ~BroadPhase()
        {
            if (_pairBuffer != null)
            {
                ArrayPool<ulong>.Shared.Return(_pairBuffer);
            }

            if (_moveBuffer != null)
            {
                ArrayPool<int>.Shared.Return(_moveBuffer);
            }
        }

        /// Create a proxy with an initial AABB. Pairs are not reported until
        /// UpdatePairs is called.
        public int CreateProxy(in AABB aabb, FixtureProxy userData)
        {
            var proxyId = _tree.CreateProxy(aabb, userData);
            ++_proxyCount;
            BufferMove(proxyId);
            return proxyId;
        }

        /// Destroy a proxy. It is up to the client to remove any pairs.
        public void DestroyProxy(int proxyId)
        {
            UnBufferMove(proxyId);
            --_proxyCount;
            _tree.DestroyProxy(proxyId);
        }

        /// Call MoveProxy as many times as you like, then when you are done
        /// call UpdatePairs to finalized the proxy pairs (for your time step).
        public void MoveProxy(int proxyId, in AABB aabb, in Vector2 displacement)
        {
            var buffer = _tree.MoveProxy(proxyId, aabb, displacement);
            if (buffer)
            {
                BufferMove(proxyId);
            }
        }

        /// Call to trigger a re-processing of it's pairs on the next call to UpdatePairs.
        public void TouchProxy(int proxyId)
        {
            BufferMove(proxyId);
        }

        /// Get the fat AABB for a proxy.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public AABB GetFatAABB(int proxyId)
        {
            return _tree.GetFatAABB(proxyId);
        }

        /// Unbound: the bounds of every proxy; false when there is none.
        public bool TryGetBounds(out AABB aabb) => _tree.TryGetRootAABB(out aabb);

        /// Get user data from a proxy. Returns nullptr if the id is invalid.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal object GetUserData(int proxyId)
        {
            return _tree.GetUserData(proxyId);
        }

        /// Test overlap of fat AABBs.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public bool TestOverlap(int proxyIdA, int proxyIdB)
        {
            return CollisionUtils.TestOverlap(in _tree.GetFatAABBRef(proxyIdA), in _tree.GetFatAABBRef(proxyIdB));
        }

        /// Get the number of proxies.
        public int GetProxyCount()
        {
            return _proxyCount;
        }

        private struct UpdatePairsCallback : ITreeNodeCallback
        {
            public BroadPhase BroadPhase;
            public int QueryProxyId;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public bool OnLeaf(int proxyId, object userData)
            {
                return BroadPhase.AddPair(proxyId, QueryProxyId);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        private bool AddPair(int proxyId, int queryProxyId)
        {
            // A proxy cannot form a pair with itself.
            if (proxyId == queryProxyId)
            {
                return true;
            }

            if (_tree.WasMoved(proxyId) && proxyId > queryProxyId)
            {
                // Both proxies are moving. Avoid duplicate pairs.
                return true;
            }

            // Grow the pair buffer as needed.
            if (_pairCount == _pairCapacity)
            {
                GrowPairBuffer();
            }

            int idA = proxyId < queryProxyId ? proxyId : queryProxyId;
            int idB = proxyId < queryProxyId ? queryProxyId : proxyId;
            _pairBuffer[_pairCount++] = ((ulong)(uint)idA << 32) | (uint)idB;

            return true;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        private void GrowPairBuffer()
        {
            var oldBuffer = _pairBuffer;
            _pairCapacity += _pairCapacity >> 1;
            _pairBuffer = ArrayPool<ulong>.Shared.Rent(_pairCapacity);
            Array.Copy(oldBuffer, _pairBuffer, _pairCount);
            ArrayPool<ulong>.Shared.Return(oldBuffer);
        }

        /// Update the pairs. This results in pair callbacks. This can only add pairs.
        internal void UpdatePairs<T>(T callback)
            where T : IAddPairCallback
        {
            // Reset pair buffer
            _pairCount = 0;

            if (_moveCount == 0)
            {
                return;
            }

            var queryCb = new UpdatePairsCallback { BroadPhase = this };

            // Perform tree queries for all moving proxies.
            for (var j = 0; j < _moveCount; ++j)
            {
                var queryProxyId = _moveBuffer[j];
                if (queryProxyId == NullProxy)
                {
                    continue;
                }

                // We have to query the tree with the fat AABB so that
                // we don't fail to create a pair that may touch later.
                ref readonly var fatAABB = ref _tree.GetFatAABBRef(queryProxyId);
                queryCb.QueryProxyId = queryProxyId;

                // Query tree, create pairs and add them pair buffer.
                _tree.Query(ref queryCb, in fatAABB);
            }

            // Native sorts numeric proxy pairs before contact creation.
            if (_pairCount > 1)
            {
                if (_pairCount <= 16)
                {
                    var pairs = _pairBuffer;
                    for (int i = 1; i < _pairCount; ++i)
                    {
                        ulong key = pairs[i];
                        int k = i - 1;
                        while (k >= 0 && pairs[k] > key)
                        {
                            pairs[k + 1] = pairs[k];
                            --k;
                        }
                        pairs[k + 1] = key;
                    }
                }
                else
                {
                    Array.Sort(_pairBuffer, 0, _pairCount);
                }
            }

            // Send pairs to caller
            var pairBuffer = _pairBuffer;
            for (var i = 0; i < _pairCount; ++i)
            {
                ulong primaryKey = pairBuffer[i];
                int proxyIdA = (int)(primaryKey >> 32);
                int proxyIdB = (int)(uint)primaryKey;
                var userDataA = _tree.GetUserData(proxyIdA);
                var userDataB = _tree.GetUserData(proxyIdB);

                callback.AddPairCallback(userDataA, userDataB);
                while (i + 1 < _pairCount && pairBuffer[i + 1] == primaryKey) ++i;
            }

            // Clear move flags
            for (var i = 0; i < _moveCount; ++i)
            {
                var proxyId = _moveBuffer[i];
                if (proxyId == NullProxy)
                {
                    continue;
                }

                _tree.ClearMoved(proxyId);
            }

            // Reset move buffer
            _moveCount = 0;
        }

        /// Query an AABB for overlapping proxies. The callback class
        /// is called for each proxy that overlaps the supplied AABB.
        public void Query(in ITreeQueryCallback callback, in AABB aabb)
        {
            _tree.Query(callback, aabb);
        }

        public void Query<TCallback>(ref TCallback callback, in AABB aabb)
            where TCallback : struct, ITreeNodeCallback
        {
            _tree.Query(ref callback, in aabb);
        }

        public void QuerySweptAABB<TCallback>(
            ref TCallback callback,
            in AABB sweptAABB,
            in Vector2 startCenter,
            in Vector2 halfExtents,
            in Vector2 delta)
            where TCallback : struct, ITreeNodeCallback
        {
            _tree.QuerySweptAABB(ref callback, in sweptAABB, in startCenter, in halfExtents, in delta);
        }

        /// Ray-cast against the proxies in the tree. This relies on the callback
        /// to perform a exact ray-cast in the case were the proxy contains a shape.
        /// The callback also performs the any collision filtering. This has performance
        /// roughly equal to k * log(n), where k is the number of collisions and n is the
        /// number of proxies in the tree.
        /// @param input the ray-cast input data. The ray extends from p1 to p1 + maxFraction * (p2 - p1).
        /// @param callback a callback class that is called for each proxy that is hit by the ray.
        public void RayCast(in ITreeRayCastCallback callback, in RayCastInput input)
        {
            _tree.RayCast(callback, input);
        }

        public void RayCast<TCallback>(ref TCallback callback, in RayCastInput input)
            where TCallback : struct, ITreeRayCallback
        {
            _tree.RayCast(ref callback, in input);
        }

        /// Get the height of the embedded tree.
        public int GetTreeHeight()
        {
            return _tree.GetHeight();
        }

        /// Get the balance of the embedded tree.
        public int GetTreeBalance()
        {
            return _tree.GetMaxBalance();
        }

        /// Get the quality metric of the embedded tree.
        public float GetTreeQuality()
        {
            return _tree.GetAreaRatio();
        }

        /// Shift the world origin. Useful for large worlds.
        /// The shift formula is: position -= newOrigin
        /// @param newOrigin the new origin with respect to the old origin
        public void ShiftOrigin(in Vector2 newOrigin)
        {
            _tree.ShiftOrigin(newOrigin);
        }

        private void BufferMove(int proxyId)
        {
            if (_moveCount == _moveCapacity)
            {
                var oldBuffer = _moveBuffer;
                _moveCapacity *= 2;
                _moveBuffer = ArrayPool<int>.Shared.Rent(_moveCapacity);
                Array.Copy(oldBuffer, _moveBuffer, _moveCount);
                ArrayPool<int>.Shared.Return(oldBuffer);
            }

            _moveBuffer[_moveCount] = proxyId;
            ++_moveCount;
        }

        private void UnBufferMove(int proxyId)
        {
            for (var i = 0; i < _moveCount; ++i)
            {
                if (_moveBuffer[i] == proxyId)
                {
                    _moveBuffer[i] = NullProxy;
                }
            }
        }
    }
}