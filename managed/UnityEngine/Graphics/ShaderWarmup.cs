using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text.Json;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.Runtime
{
    internal static class ShaderWarmup
    {
        /// <summary>Wire prefix in <c>ShaderWarmupRequest.shader</c> carrying a JSON batch array.</summary>
        internal const string BatchShaderPrefix = "\0shader-warmup-batch:";

        internal static Action<Shader, PassType, string[]> s_PrepareForTests;
        internal static Action<string> s_SendForTests;
        internal static Action s_FlushForTests;
        /// <summary>Shaders warm-up skipped, warned once each.</summary>
        static readonly HashSet<string> s_Unprepared = new HashSet<string>();

        sealed class BatchRequestItem
        {
            public string shader { get; set; }
            public List<int> passes { get; set; }
            public string[] keywords { get; set; }
            public bool all_variants { get; set; }
        }

        internal static void PrepareAll()
        {
            var shaders = Resources.FindObjectsOfTypeAll<Shader>();
            Flush();
            // Batch every known loaded shader into a single native warmup RPC so the renderer can
            // strip dead/inactive-RP passes, deduplicate identical shader programs across shaders,
            // and parallelize compilation once instead of round-tripping per shader.
            var batch = new List<BatchRequestItem>(shaders.Length);
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (var shader in shaders)
            {
                if (shader == null) continue;
                if (Info(shader).Known)
                {
                    var name = shader.SourceName;
                    if (seen.Add(name))
                    {
                        batch.Add(new BatchRequestItem
                        {
                            shader = name,
                            passes = new List<int>(),
                            keywords = Array.Empty<string>(),
                            all_variants = true,
                        });
                    }
                }
                else
                {
                    Skip(shader, NoSource);
                }
            }
            SendBatch(batch);
        }

        // The Editor warms every shader, built-in ones whose source Unity does not publish included
        // (tests/projects/warmupbuiltin). Warming changes no result, so a shader the renderer cannot
        // prepare is skipped with one warning (a collection counts its variants as warm); drawing
        // with it draws the error shader.
        const string NoSource = "has no source the renderer can compile";
        const string NothingDrawn = "draws no SubShader under the current pipeline and maximum LOD";

        static ShaderPassInfo Info(Shader shader) => ShaderPassInfo.Of(shader)
            ?? throw new NotSupportedException("Unbound: shader warm-up requires an active renderer.");

        static void Skip(Shader shader, string why)
        {
            lock (s_Unprepared)
                if (s_Unprepared.Add(shader.name))
                    Debug.LogWarning($"Unbound: shader `{shader.name}` {why}; warm-up skips it.");
        }

        static void Flush()
        {
            s_FlushForTests?.Invoke();
            if (s_SendForTests != null) return;
            GfxStream.SetColorSpace(QualitySettings.activeColorSpace);
            GfxStream.Flush();
        }

        static void Send(string shader, IEnumerable<int> passes, string[] keywords, bool allVariants)
        {
            var request = JsonSerializer.Serialize(new { shader, passes, keywords, all_variants = allVariants });
            if (s_SendForTests != null) s_SendForTests(request);
            else Native.Call("shader-warmup", request);
        }

        static void SendBatch(List<BatchRequestItem> batch)
        {
            if (batch.Count == 0) return;
            if (batch.Count == 1)
            {
                var item = batch[0];
                Send(item.shader, item.passes, item.keywords, item.all_variants);
                return;
            }
            var payload = BatchShaderPrefix + JsonSerializer.Serialize(batch);
            Send(payload, Array.Empty<int>(), Array.Empty<string>(), false);
        }

        static string[] SplitKeywords(string keywords) =>
            string.IsNullOrEmpty(keywords)
                ? Array.Empty<string>()
                : keywords.Split(' ', StringSplitOptions.RemoveEmptyEntries);

        static BatchRequestItem ResolveVariant(Shader shader, PassType type, string keywords)
        {
            var info = Info(shader);
            if (!info.Found)
            {
                Skip(shader, info.Known ? NothingDrawn : NoSource);
                return null;
            }
            var passes = new List<int>();
            var source = ShaderPassInfo.FindPassSource(shader, candidate =>
            {
                for (int i = 0; i < candidate.Passes.Count; i++)
                {
                    candidate.Passes[i].Tags.TryGetValue("LightMode", out var mode);
                    if (ShaderVariantCollection.ShaderVariant.PassTypeOf(mode) == type) passes.Add(i);
                }
                return passes.Count > 0;
            }, out _);
            if (source == null) return null;
            return new BatchRequestItem
            {
                shader = source.DrawnName,
                passes = passes,
                keywords = SplitKeywords(keywords),
                all_variants = false,
            };
        }

        internal static void Prepare(Shader shader, PassType type, string keywords)
        {
            var single = (shader, type, keywords ?? "");
            int completed = 0;
            PrepareBatch(MemoryMarshal.CreateReadOnlySpan(ref single, 1), ref completed);
        }

        /// <summary>
        /// Prepares a batch of shader variants with a single <see cref="GfxStream.Flush"/> and a
        /// single batched native <c>shader-warmup</c> RPC so cold variants compile in parallel on
        /// the renderer instead of flushing and round-tripping per variant.
        /// </summary>
        internal static void PrepareBatch(
            ReadOnlySpan<(Shader Shader, PassType Pass, string Keywords)> entries,
            ref int warmed)
        {
            if (entries.IsEmpty) return;
            if (s_PrepareForTests != null)
            {
                for (int i = 0; i < entries.Length; i++)
                {
                    var entry = entries[i];
                    if (entry.Shader != null) s_PrepareForTests(entry.Shader, entry.Pass, SplitKeywords(entry.Keywords));
                    warmed++;
                }
                return;
            }

            bool hasShader = false;
            for (int i = 0; i < entries.Length; i++)
            {
                if (entries[i].Shader != null) { hasShader = true; break; }
            }
            if (!hasShader)
            {
                warmed += entries.Length;
                return;
            }

            Flush();
            var batch = new List<BatchRequestItem>(entries.Length);
            for (int i = 0; i < entries.Length; i++)
            {
                var entry = entries[i];
                if (entry.Shader == null) continue;
                var item = ResolveVariant(entry.Shader, entry.Pass, entry.Keywords);
                if (item != null) batch.Add(item);
            }
            SendBatch(batch);
            warmed += entries.Length;
        }
    }
}
