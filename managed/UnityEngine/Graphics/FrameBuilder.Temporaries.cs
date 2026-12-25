using System;
using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime
{
    internal static partial class FrameBuilder
    {
        static readonly Stack<List<(RenderTexture Texture, long Lease)>> s_CameraTemporariesPool =
            new Stack<List<(RenderTexture Texture, long Lease)>>(4);

        struct CameraTemporaries : IDisposable
        {
            List<(RenderTexture Texture, long Lease)> m_Owned;

            internal RenderTexture Own(RenderTexture texture)
            {
                if (m_Owned == null)
                    m_Owned = s_CameraTemporariesPool.Count > 0
                        ? s_CameraTemporariesPool.Pop()
                        : new List<(RenderTexture Texture, long Lease)>(4);
                m_Owned.Add((texture, texture.m_PoolLease));
                return texture;
            }

            public void Dispose()
            {
                var owned = m_Owned;
                if (owned == null) return;
                m_Owned = null;
                try
                {
                    for (int i = owned.Count - 1; i >= 0; i--)
                    {
                        var (texture, lease) = owned[i];
                        // An effect may release and reacquire the same pooled object for another
                        // owner. Only this camera's still-live acquisition belongs to its cleanup.
                        if (texture != null && !texture.m_PooledFree && texture.m_PoolLease == lease)
                            RenderTexture.ReleaseTemporary(texture);
                    }
                }
                finally
                {
                    owned.Clear();
                    if (s_CameraTemporariesPool.Count < 8)
                        s_CameraTemporariesPool.Push(owned);
                }
            }
        }
    }
}
