using System;
using System.Collections.Generic;
using V = System.Numerics.Vector2;

namespace Unbound.Runtime
{
    /// <summary>
    /// Splits a simple polygon outline into convex pieces Box2D can use (at most eight vertices
    /// each): ear clipping into triangles, then Hertel–Mehlhorn merging of triangles across their
    /// diagonals while the result stays convex.
    /// </summary>
    internal static class PolygonDecomposition
    {
        const int MaxVertices = Unbound.Box2D.Common.Settings.MaxPolygonVertices;
        const float DedupEpsilon = 1e-6f;
        const float DedupEpsilonSq = DedupEpsilon * DedupEpsilon;
        const float ConvexTolerance = -1e-9f;
        const float BlockerCrossTolerance = 1e-7f;

        internal static List<List<V>> ConvexPieces(IReadOnlyList<V> outline)
        {
            var result = new List<List<V>>();
            if (outline == null || outline.Count < 3) return result;
            var points = Clean(outline);
            if (points.Count < 3) return result;
            float area = SignedArea(points);
            if (MathF.Abs(area) <= 1e-12f) return result;
            if (area < 0f) points.Reverse();
            if (IsConvex(points))
            {
                if (points.Count <= MaxVertices)
                {
                    result.Add(points);
                    return result;
                }
                SliceConvex(points, result);
                return result;
            }

            var triangles = Triangulate(points);
            if (triangles.Count == 0) return result;
            MergeAndEmit(points, triangles, reverseOrder: false, result);
            return result;
        }

        /// <summary>Directly partitions a counter-clockwise convex polygon with more than
        /// <see cref="MaxVertices"/> vertices into convex fan slices in O(N) time.</summary>
        static void SliceConvex(List<V> points, List<List<V>> result)
        {
            int n = points.Count;
            const int step = MaxVertices - 2;
            var anchor = points[0];
            for (int start = 1; start < n - 1; start += step)
            {
                int end = Math.Min(start + step, n - 1);
                var piece = new List<V>(end - start + 2) { anchor };
                for (int k = start; k <= end; k++) piece.Add(points[k]);
                result.Add(piece);
            }
        }

        static bool IsCollinearBetween(V a, V b, V c)
        {
            float scale = MathF.Max(1e-12f, V.Distance(a, c));
            return MathF.Abs(Cross(b - a, c - a)) / scale <= 1e-6f && V.Dot(b - a, c - b) >= 0f;
        }

        static List<V> Clean(IReadOnlyList<V> outline)
        {
            int rawCount = outline.Count;
            var dedup = new List<V>(rawCount);
            for (int i = 0; i < rawCount; i++)
            {
                var p = outline[i];
                if (!float.IsFinite(p.X) || !float.IsFinite(p.Y)) continue;
                if (dedup.Count == 0 || V.DistanceSquared(dedup[dedup.Count - 1], p) > DedupEpsilonSq)
                    dedup.Add(p);
            }
            while (dedup.Count > 1 && V.DistanceSquared(dedup[0], dedup[dedup.Count - 1]) <= DedupEpsilonSq)
                dedup.RemoveAt(dedup.Count - 1);

            int m = dedup.Count;
            if (m <= 3) return dedup;

            // O(N) cyclic collinear removal using a doubly-linked ring and worklist stack:
            // removing vertex i only changes collinearity for prev[i] and next[i], so each
            // vertex is pushed initially once and at most twice per removal (< 3m pops total).
            var prev = new int[m];
            var next = new int[m];
            var alive = new bool[m];
            var inQueue = new bool[m];
            var stack = new int[m * 3];
            int sp = 0;
            for (int i = 0; i < m; i++)
            {
                prev[i] = i == 0 ? m - 1 : i - 1;
                next[i] = i == m - 1 ? 0 : i + 1;
                alive[i] = true;
                inQueue[i] = true;
            }
            // Push in reverse so index 0 is popped first, matching sequential scan order.
            for (int i = m - 1; i >= 0; i--) stack[sp++] = i;

            int remaining = m;
            while (sp > 0 && remaining > 3)
            {
                int i = stack[--sp];
                inQueue[i] = false;
                if (!alive[i]) continue;
                int p = prev[i];
                int n = next[i];
                if (IsCollinearBetween(dedup[p], dedup[i], dedup[n]))
                {
                    alive[i] = false;
                    next[p] = n;
                    prev[n] = p;
                    remaining--;
                    if (!inQueue[n]) { inQueue[n] = true; stack[sp++] = n; }
                    if (!inQueue[p]) { inQueue[p] = true; stack[sp++] = p; }
                }
            }

            if (remaining == m) return dedup;
            var cleaned = new List<V>(remaining);
            int first = 0;
            while (first < m && !alive[first]) first++;
            int cur = first;
            for (int k = 0; k < remaining; k++)
            {
                cleaned.Add(dedup[cur]);
                cur = next[cur];
            }
            return cleaned;
        }

        static float Cross(V a, V b) => a.X * b.Y - a.Y * b.X;

        static float SignedArea(List<V> points)
        {
            float area = 0f;
            int n = points.Count;
            for (int i = 0, j = n - 1; i < n; j = i++)
                area += Cross(points[j], points[i]);
            return area * 0.5f;
        }

        static bool IsConvex(List<V> points)
        {
            int n = points.Count;
            for (int i = 0; i < n; i++)
            {
                var a = points[i];
                var b = points[i + 1 < n ? i + 1 : i + 1 - n];
                var c = points[i + 2 < n ? i + 2 : i + 2 - n];
                if (Cross(b - a, c - b) < ConvexTolerance) return false;
            }
            return true;
        }

        struct Triangle
        {
            public int A, B, C;
        }

        static List<Triangle> Triangulate(List<V> points)
        {
            int n = points.Count;
            var triangles = new List<Triangle>(Math.Max(0, n - 2));
            if (n < 3) return triangles;

            var prev = new int[n];
            var next = new int[n];
            // Blocker list tracks reflex or collinear vertices (Cross <= 0); in a simple polygon,
            // any candidate ear containing another vertex must contain at least one blocker.
            var blockers = new int[n];
            var blockerPos = new int[n];
            int blockerCount = 0;

            for (int i = 0; i < n; i++)
            {
                prev[i] = i == 0 ? n - 1 : i - 1;
                next[i] = i == n - 1 ? 0 : i + 1;
                blockerPos[i] = -1;
            }
            for (int i = 0; i < n; i++)
            {
                if (Cross(points[i] - points[prev[i]], points[next[i]] - points[i]) <= BlockerCrossTolerance)
                {
                    blockerPos[i] = blockerCount;
                    blockers[blockerCount++] = i;
                }
            }

            void RemoveBlocker(int v)
            {
                int pos = blockerPos[v];
                if (pos < 0) return;
                int last = blockers[--blockerCount];
                blockers[pos] = last;
                blockerPos[last] = pos;
                blockerPos[v] = -1;
            }

            void UpdateBlocker(int v)
            {
                bool isBlocker = Cross(points[v] - points[prev[v]], points[next[v]] - points[v]) <= BlockerCrossTolerance;
                if (isBlocker)
                {
                    if (blockerPos[v] < 0)
                    {
                        blockerPos[v] = blockerCount;
                        blockers[blockerCount++] = v;
                    }
                }
                else
                {
                    RemoveBlocker(v);
                }
            }

            int remaining = n;
            int cursor = 0;
            int noClipSteps = 0;
            while (remaining > 3)
            {
                int ib = cursor;
                int ia = prev[ib];
                int ic = next[ib];
                if (IsEarWithBlockers(points, blockers, blockerCount, ia, ib, ic))
                {
                    triangles.Add(new Triangle { A = ia, B = ib, C = ic });
                    RemoveBlocker(ib);
                    next[ia] = ic;
                    prev[ic] = ia;
                    remaining--;
                    UpdateBlocker(ia);
                    UpdateBlocker(ic);
                    cursor = ic;
                    noClipSteps = 0;
                    continue;
                }

                cursor = ic;
                if (++noClipSteps < remaining) continue;

                // Not a simple polygon (self-intersecting or degenerate): clip the most convex
                // corner and go on, as there is no exact answer.
                int best = cursor;
                float bestCross = float.NegativeInfinity;
                int walk = cursor;
                for (int k = 0; k < remaining; k++)
                {
                    int wa = prev[walk];
                    int wc = next[walk];
                    float cross = Cross(points[walk] - points[wa], points[wc] - points[walk]);
                    if (cross > bestCross) { bestCross = cross; best = walk; }
                    walk = wc;
                }
                int ja = prev[best];
                int jc = next[best];
                if (bestCross > 0f) triangles.Add(new Triangle { A = ja, B = best, C = jc });
                RemoveBlocker(best);
                next[ja] = jc;
                prev[jc] = ja;
                remaining--;
                UpdateBlocker(ja);
                UpdateBlocker(jc);
                cursor = jc;
                noClipSteps = 0;
            }

            if (remaining == 3)
            {
                int ia = cursor;
                int ib = next[ia];
                int ic = next[ib];
                if (Cross(points[ib] - points[ia], points[ic] - points[ib]) > 0f)
                    triangles.Add(new Triangle { A = ia, B = ib, C = ic });
            }
            return triangles;
        }

        static bool IsEarWithBlockers(List<V> points, int[] blockers, int blockerCount, int ia, int ib, int ic)
        {
            var a = points[ia];
            var b = points[ib];
            var c = points[ic];
            var ab = b - a;
            var bc = c - b;
            if (Cross(ab, bc) <= 0f) return false;
            var ca = a - c;

            float minX = MathF.Min(a.X, MathF.Min(b.X, c.X));
            float maxX = MathF.Max(a.X, MathF.Max(b.X, c.X));
            float minY = MathF.Min(a.Y, MathF.Min(b.Y, c.Y));
            float maxY = MathF.Max(a.Y, MathF.Max(b.Y, c.Y));

            for (int k = 0; k < blockerCount; k++)
            {
                int j = blockers[k];
                if (j == ia || j == ib || j == ic) continue;
                var p = points[j];
                if (p.X < minX || p.X > maxX || p.Y < minY || p.Y > maxY) continue;
                if (p == a || p == b || p == c) continue;
                if (Cross(ab, p - a) >= 0f && Cross(bc, p - b) >= 0f && Cross(ca, p - c) >= 0f) return false;
            }
            return true;
        }

        /// <summary>
        /// Convex pieces of a tilemap cell's or a composite's outline, as Unity splits them
        /// (measured): a convex outline stays whole; otherwise ear clipping walks the outline from
        /// its first vertex, clipping the ear at each vertex in turn when no other vertex is strictly
        /// inside (degenerate ears are skipped), and the triangles merge across their diagonals,
        /// the last triangle first.
        /// </summary>
        internal static List<List<V>> TilePieces(IReadOnlyList<V> outline)
        {
            var result = new List<List<V>>();
            if (outline == null || outline.Count < 3) return result;
            var points = new List<V>(outline);
            if (points.Count <= MaxVertices && (IsConvex(points) || IsConvexClockwise(points)))
            {
                if (SignedArea(points) < 0f) points.Reverse();
                result.Add(points);
                return result;
            }
            var triangles = WalkingEars(points);
            if (triangles.Count == 0) return result;
            MergeAndEmit(points, triangles, reverseOrder: true, result);
            return result;
        }

        static bool IsConvexClockwise(List<V> points)
        {
            int n = points.Count;
            for (int i = 0; i < n; i++)
            {
                var a = points[i];
                var b = points[i + 1 < n ? i + 1 : i + 1 - n];
                var c = points[i + 2 < n ? i + 2 : i + 2 - n];
                if (Cross(b - a, c - b) > 1e-9f) return false;
            }
            return true;
        }

        /// <summary>Preserves the exact walking ear order of Unity's triangulation while removing
        /// O(N) array shifts (doubly-linked ring) and pruning point-in-triangle tests via AABB +
        /// reflex/collinear blockers.</summary>
        static List<Triangle> WalkingEars(List<V> points)
        {
            int n = points.Count;
            var triangles = new List<Triangle>(Math.Max(0, n - 2));
            if (n < 3) return triangles;

            bool ccw = SignedArea(points) > 0f;
            var vert = new int[n];
            var prev = new int[n];
            var next = new int[n];
            var blockers = new int[n];
            var blockerPos = new int[n];
            int blockerCount = 0;

            for (int i = 0; i < n; i++)
            {
                vert[i] = ccw ? i : n - 1 - i;
                prev[i] = i == 0 ? n - 1 : i - 1;
                next[i] = i == n - 1 ? 0 : i + 1;
                blockerPos[i] = -1;
            }
            for (int i = 0; i < n; i++)
            {
                var pa = points[vert[prev[i]]];
                var pb = points[vert[i]];
                var pc = points[vert[next[i]]];
                if (Cross(pb - pa, pc - pb) <= BlockerCrossTolerance)
                {
                    blockerPos[i] = blockerCount;
                    blockers[blockerCount++] = i;
                }
            }

            void RemoveBlocker(int node)
            {
                int pos = blockerPos[node];
                if (pos < 0) return;
                int last = blockers[--blockerCount];
                blockers[pos] = last;
                blockerPos[last] = pos;
                blockerPos[node] = -1;
            }

            void UpdateBlocker(int node)
            {
                var pa = points[vert[prev[node]]];
                var pb = points[vert[node]];
                var pc = points[vert[next[node]]];
                bool isBlocker = Cross(pb - pa, pc - pb) <= BlockerCrossTolerance;
                if (isBlocker)
                {
                    if (blockerPos[node] < 0)
                    {
                        blockerPos[node] = blockerCount;
                        blockers[blockerCount++] = node;
                    }
                }
                else
                {
                    RemoveBlocker(node);
                }
            }

            int nv = n;
            int count = 2 * nv;
            // Start with u = last node (n - 1), v = 0, w = 1 — identical to array-shift walker.
            int u = n - 1;
            while (nv > 2)
            {
                if (count-- <= 0) break;
                int v = next[u];
                int w = next[v];
                if (!IsWalkingEar(points, vert, blockers, blockerCount, u, v, w))
                {
                    u = v;
                    continue;
                }
                triangles.Add(new Triangle { A = vert[u], B = vert[v], C = vert[w] });
                RemoveBlocker(v);
                next[u] = w;
                prev[w] = u;
                nv--;
                UpdateBlocker(u);
                UpdateBlocker(w);
                // After removing v, the next iteration's u is w (matching the left-shifted index).
                u = w;
                count = 2 * nv;
            }
            return triangles;
        }

        static bool IsWalkingEar(List<V> points, int[] vert, int[] blockers, int blockerCount, int u, int v, int w)
        {
            var a = points[vert[u]];
            var b = points[vert[v]];
            var c = points[vert[w]];
            var ab = b - a;
            if (Cross(ab, c - a) < 1e-10f) return false;
            var bc = c - b;
            var ca = a - c;

            float minX = MathF.Min(a.X, MathF.Min(b.X, c.X));
            float maxX = MathF.Max(a.X, MathF.Max(b.X, c.X));
            float minY = MathF.Min(a.Y, MathF.Min(b.Y, c.Y));
            float maxY = MathF.Max(a.Y, MathF.Max(b.Y, c.Y));

            for (int k = 0; k < blockerCount; k++)
            {
                int p = blockers[k];
                if (p == u || p == v || p == w) continue;
                var q = points[vert[p]];
                if (q.X <= minX || q.X >= maxX || q.Y <= minY || q.Y >= maxY) continue;
                if (Cross(ab, q - a) > 0f && Cross(bc, q - b) > 0f && Cross(ca, q - c) > 0f) return false;
            }
            return true;
        }

        /// <summary>Convex pieces of outlines with holes (counter-clockwise outers, clockwise
        /// holes): each hole joins its outer polygon through a cut to a visible vertex.</summary>
        internal static List<List<V>> ConvexPiecesWithHoles(List<List<V>> paths)
        {
            var outers = new List<List<V>>();
            var outerAreas = new List<float>();
            var holes = new List<List<V>>();
            foreach (var path in paths)
            {
                if (path.Count < 3) continue;
                float area = SignedArea(path);
                if (area >= 0f)
                {
                    outers.Add(new List<V>(path));
                    outerAreas.Add(area);
                }
                else
                {
                    holes.Add(new List<V>(path));
                }
            }
            var owned = new List<(List<V> Hole, float MaxX)>[outers.Count];
            for (int i = 0; i < outers.Count; i++) owned[i] = new List<(List<V>, float)>();
            foreach (var hole in holes)
            {
                int best = -1;
                float bestArea = float.MaxValue;
                var sample = hole[0];
                for (int i = 0; i < outers.Count; i++)
                {
                    float area = outerAreas[i];
                    if (area < bestArea && Contains(outers[i], sample)) { best = i; bestArea = area; }
                }
                if (best >= 0) owned[best].Add((hole, MaxX(hole)));
            }
            var result = new List<List<V>>();
            for (int i = 0; i < outers.Count; i++)
            {
                var polygon = outers[i];
                // Holes from the rightmost in.
                owned[i].Sort((a, b) => b.MaxX.CompareTo(a.MaxX));
                foreach (var entry in owned[i]) polygon = Bridge(polygon, entry.Hole);
                result.AddRange(TilePieces(polygon));
            }
            return result;
        }

        static float MaxX(List<V> path)
        {
            float x = float.MinValue;
            for (int i = 0; i < path.Count; i++) x = MathF.Max(x, path[i].X);
            return x;
        }

        static bool Contains(List<V> polygon, V p)
        {
            bool inside = false;
            for (int i = 0, j = polygon.Count - 1; i < polygon.Count; j = i++)
            {
                var a = polygon[i];
                var b = polygon[j];
                if ((a.Y > p.Y) != (b.Y > p.Y) && p.X < (b.X - a.X) * (p.Y - a.Y) / (b.Y - a.Y) + a.X) inside = !inside;
            }
            return inside;
        }

        /// <summary>The outer polygon with a hole spliced in through a cut from the hole's rightmost
        /// vertex to the nearest outer vertex the cut can reach without crossing an edge.</summary>
        static List<V> Bridge(List<V> outer, List<V> hole)
        {
            int m = 0;
            for (int i = 1; i < hole.Count; i++)
                if (hole[i].X > hole[m].X || (hole[i].X == hole[m].X && hole[i].Y < hole[m].Y)) m = i;
            var from = hole[m];
            int best = -1;
            float bestDistance = float.MaxValue;
            for (int i = 0; i < outer.Count; i++)
            {
                var to = outer[i];
                float d = V.DistanceSquared(from, to);
                if (d >= bestDistance) continue;
                if (Crosses(from, to, outer) || Crosses(from, to, hole)) continue;
                best = i;
                bestDistance = d;
            }
            if (best < 0) return outer;
            var result = new List<V>(outer.Count + hole.Count + 2);
            for (int i = 0; i <= best; i++) result.Add(outer[i]);
            for (int k = 0; k <= hole.Count; k++) result.Add(hole[(m + k) % hole.Count]);
            for (int i = best; i < outer.Count; i++) result.Add(outer[i]);
            return result;
        }

        static bool Crosses(V a, V b, List<V> path)
        {
            var ab = b - a;
            int n = path.Count;
            for (int i = 0; i < n; i++)
            {
                var c = path[i];
                var d = path[i + 1 < n ? i + 1 : 0];
                if (c == a || c == b || d == a || d == b) continue;
                float d1 = Cross(ab, c - a), d2 = Cross(ab, d - a);
                if (!((d1 > 0f && d2 < 0f) || (d1 < 0f && d2 > 0f))) continue;
                var cd = d - c;
                float d3 = Cross(cd, a - c), d4 = Cross(cd, b - c);
                if ((d3 > 0f && d4 < 0f) || (d3 < 0f && d4 > 0f)) return true;
            }
            return false;
        }

        static int HashEdge(int u, int v)
        {
            unchecked
            {
                uint h = (uint)u * 2654435761u ^ ((uint)v * 2246822519u);
                h ^= h >> 16;
                return (int)h;
            }
        }

        static int FindEdge(int[] polyVert, int off, int count, int u, int v)
        {
            for (int k = 0; k < count; k++)
            {
                if (polyVert[off + k] == u && polyVert[off + (k + 1 == count ? 0 : k + 1)] == v)
                    return k;
            }
            return -1;
        }

        /// <summary>Merges triangles across shared diagonals while they stay convex and within
        /// <see cref="MaxVertices"/> vertices, using flat fixed-stride polygon storage and a
        /// directed half-edge hash table (O(N) amortized, zero per-polygon list allocations) while
        /// preserving exact greedy merge order.</summary>
        static void MergeAndEmit(List<V> points, List<Triangle> triangles, bool reverseOrder, List<List<V>> result)
        {
            int polyCount = triangles.Count;
            if (polyCount == 1)
            {
                var t = triangles[0];
                result.Add(new List<V>(3) { points[t.A], points[t.B], points[t.C] });
                return;
            }

            var polyVert = new int[polyCount * MaxVertices];
            var polyEdge = new int[polyCount * MaxVertices];
            var polyLen = new int[polyCount];

            int totalEdges = polyCount * 3;
            int bucketSize = 16;
            while (bucketSize < totalEdges * 2) bucketSize <<= 1;
            int mask = bucketSize - 1;

            var bucketHead = new int[bucketSize];
            Array.Fill(bucketHead, -1);
            var edgeU = new int[totalEdges];
            var edgeV = new int[totalEdges];
            var edgePoly = new int[totalEdges];
            var edgeNext = new int[totalEdges];

            int edgeCursor = 0;
            for (int i = 0; i < polyCount; i++)
            {
                var t = triangles[reverseOrder ? polyCount - 1 - i : i];
                int off = i * MaxVertices;
                polyVert[off] = t.A;
                polyVert[off + 1] = t.B;
                polyVert[off + 2] = t.C;
                polyLen[i] = 3;

                for (int k = 0; k < 3; k++)
                {
                    int u = polyVert[off + k];
                    int v = polyVert[off + (k == 2 ? 0 : k + 1)];
                    int e = edgeCursor++;
                    edgeU[e] = u;
                    edgeV[e] = v;
                    edgePoly[e] = i;
                    int h = HashEdge(u, v) & mask;
                    edgeNext[e] = bucketHead[h];
                    bucketHead[h] = e;
                    polyEdge[off + k] = e;
                }
            }

            Span<int> mergedV = stackalloc int[MaxVertices];
            Span<int> mergedE = stackalloc int[MaxVertices];

            for (int i = 0; i < polyCount; i++)
            {
                if (polyLen[i] == 0) continue;
                int pOff = i * MaxVertices;
                while (true)
                {
                    int pc = polyLen[i];
                    if (pc >= MaxVertices) break;

                    int bestJ = int.MaxValue;
                    int bestEi = -1;
                    int bestEj = -1;

                    for (int ei = 0; ei < pc; ei++)
                    {
                        int u = polyVert[pOff + ei];
                        int v = polyVert[pOff + (ei + 1 == pc ? 0 : ei + 1)];
                        int h = HashEdge(v, u) & mask;
                        for (int e = bucketHead[h]; e >= 0; e = edgeNext[e])
                        {
                            if (edgeU[e] != v || edgeV[e] != u) continue;
                            int j = edgePoly[e];
                            if (j <= i || j >= bestJ) continue;
                            int qc = polyLen[j];
                            if (qc == 0 || pc + qc - 2 > MaxVertices) continue;
                            int qOff = j * MaxVertices;
                            int ej = FindEdge(polyVert, qOff, qc, v, u);
                            if (ej < 0) continue;

                            // Both polygons are already convex; only the two corners at v and u can become reflex.
                            int pPrevU = polyVert[pOff + (ei == 0 ? pc - 1 : ei - 1)];
                            int pNextV = polyVert[pOff + (ei + 2 >= pc ? ei + 2 - pc : ei + 2)];
                            int qPrevV = polyVert[qOff + (ej == 0 ? qc - 1 : ej - 1)];
                            int qNextU = polyVert[qOff + (ej + 2 >= qc ? ej + 2 - qc : ej + 2)];
                            if (Cross(points[v] - points[qPrevV], points[pNextV] - points[v]) < ConvexTolerance) continue;
                            if (Cross(points[u] - points[pPrevU], points[qNextU] - points[u]) < ConvexTolerance) continue;

                            bestJ = j;
                            bestEi = ei;
                            bestEj = ej;
                        }
                    }

                    if (bestJ == int.MaxValue) break;

                    int mj = bestJ;
                    int mqOff = mj * MaxVertices;
                    int mqc = polyLen[mj];

                    // Retire the two shared interior half-edges.
                    edgePoly[polyEdge[pOff + bestEi]] = -1;
                    edgePoly[polyEdge[mqOff + bestEj]] = -1;

                    int outCount = 0;
                    for (int k = 0; k < pc; k++)
                    {
                        int pk = bestEi + 1 + k;
                        if (pk >= pc) pk -= pc;
                        mergedV[outCount] = polyVert[pOff + pk];
                        mergedE[outCount] = k < pc - 1
                            ? polyEdge[pOff + pk]
                            : polyEdge[mqOff + (bestEj + 1 == mqc ? 0 : bestEj + 1)];
                        outCount++;
                    }
                    for (int k = 2; k < mqc; k++)
                    {
                        int qk = bestEj + k;
                        if (qk >= mqc) qk -= mqc;
                        mergedV[outCount] = polyVert[mqOff + qk];
                        mergedE[outCount] = polyEdge[mqOff + qk];
                        outCount++;
                    }

                    for (int k = 0; k < outCount; k++)
                    {
                        polyVert[pOff + k] = mergedV[k];
                        int e = mergedE[k];
                        polyEdge[pOff + k] = e;
                        edgePoly[e] = i;
                    }
                    polyLen[i] = outCount;
                    polyLen[mj] = 0;
                }
            }

            for (int i = 0; i < polyCount; i++)
            {
                int len = polyLen[i];
                if (len == 0) continue;
                int off = i * MaxVertices;
                var piece = new List<V>(len);
                for (int k = 0; k < len; k++) piece.Add(points[polyVert[off + k]]);
                result.Add(piece);
            }
        }
    }
}
