using System;
using System.Globalization;
using System.Threading;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>The OS's user interface language, as Application.systemLanguage reports it: on
    /// Android the JVM's default locale (Java <c>Locale.getDefault()</c> / Android system properties),
    /// on macOS the first of the user's preferred languages, elsewhere the POSIX locale variables
    /// (LC_ALL, LC_MESSAGES, LANG), else .NET's UI culture.</summary>
    internal static class SystemLocale
    {
        // Cached as a 32-bit int (-1 = uncached) so concurrent first reads on ARM64 cannot observe
        // a torn Nullable<SystemLanguage> struct.
        static int s_Language = -1;
        static string s_AndroidLocale;

        internal static SystemLanguage Language
        {
            get
            {
                int cached = Volatile.Read(ref s_Language);
                if (cached >= 0) return (SystemLanguage)cached;
                var resolved = LanguageOf(Name());
                Volatile.Write(ref s_Language, (int)resolved);
                return resolved;
            }
        }

        static bool IsUndeterminedLocale(string trimmed)
        {
            if (string.IsNullOrEmpty(trimmed)) return true;
            int sep = trimmed.IndexOfAny(new[] { '-', '_', '.', '@' });
            var primary = sep >= 0 ? trimmed.AsSpan(0, sep) : trimmed.AsSpan();
            return primary.IsEmpty || primary.Equals("und", StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>Sets the Android locale tag read at startup from <c>java.util.Locale.getDefault()</c>
        /// (or Android system properties) and invalidates the cached <see cref="Language"/>.</summary>
        internal static void SetAndroidLocale(string locale)
        {
            var trimmed = string.IsNullOrWhiteSpace(locale) ? null : locale.Trim();
            Volatile.Write(ref s_AndroidLocale, trimmed != null && IsUndeterminedLocale(trimmed) ? null : trimmed);
            Volatile.Write(ref s_Language, -1);
        }

        internal static string AndroidLocale => Volatile.Read(ref s_AndroidLocale);

        internal static void ResetCacheForTests() => Volatile.Write(ref s_Language, -1);

        /// <summary>
        /// Makes the OS culture the game's, with the invariant culture's string comparisons. Unity's
        /// Mono compares strings with its own collator, close to the root collation; .NET's ICU
        /// applies each language's tailoring, under which, for one, Thai ignores '/' (there
        /// <c>"Hit".LastIndexOf("/")</c> is 3, not -1). Formatting and casing stay the culture's,
        /// as on a device. On macOS the game's culture and UI culture are en-US whatever the
        /// system's language, region or POSIX variables: the Unity 6000.0.71f1 macOS Editor
        /// reports en-US under LANG=de_DE.UTF-8, preferred language German, locale fr_FR or a
        /// German region, where .NET would take the system region (en-RU, with decimal commas, for
        /// English in Russia).
        /// </summary>
        internal static void InstallCulture()
        {
            bool mac = OperatingSystem.IsMacOS();
            var culture = WithInvariantCollation(mac ? CultureInfo.GetCultureInfo(MacEditorCulture) : CultureInfo.CurrentCulture);
            CultureInfo.DefaultThreadCurrentCulture = culture;
            CultureInfo.CurrentCulture = culture;
            var ui = mac ? culture : WithInvariantCollation(CultureInfo.CurrentUICulture);
            CultureInfo.DefaultThreadCurrentUICulture = ui;
            CultureInfo.CurrentUICulture = ui;
        }

        const string MacEditorCulture = "en-US";

        internal static CultureInfo WithInvariantCollation(CultureInfo culture) =>
            culture.Name.Length == 0 || culture is MonoCollationCulture ? culture : new MonoCollationCulture(culture.Name);

        sealed class MonoCollationCulture : CultureInfo
        {
            internal MonoCollationCulture(string name) : base(name) { }

            public override CompareInfo CompareInfo => InvariantCulture.CompareInfo;
        }

        /// <summary>The locale name the language comes from. On Android uses the JVM default locale
        /// passed from native boot; the Unity 6000.0.71f1 macOS Editor follows the preferred-language
        /// list (German, Traditional Chinese) and ignores LANG and LC_ALL (de_DE.UTF-8 stays English)
        /// and the locale (fr_FR stays English).</summary>
        internal static string Name()
        {
            if (ProjectInfo.IsAndroidPlayer)
            {
                var androidLocale = Volatile.Read(ref s_AndroidLocale);
                if (!string.IsNullOrEmpty(androidLocale))
                    return androidLocale;
            }
            if (OperatingSystem.IsMacOS())
            {
                try { return MacPreferences.PreferredLanguage() ?? ""; }
                catch (Exception) { return ""; }
            }
            foreach (var variable in new[] { "LC_ALL", "LC_MESSAGES", "LANG" })
            {
                var value = Environment.GetEnvironmentVariable(variable);
                if (!string.IsNullOrEmpty(value)) return value;
            }
            try { return CultureInfo.CurrentUICulture.Name; }
            catch (Exception) { return ""; }
        }

        /// <summary>The language of a locale name: POSIX (<c>zh_TW.UTF-8</c>, <c>sr@latin</c>) or
        /// BCP 47 (<c>zh-Hant-HK</c>). Chinese is Simplified or Traditional by script or region.</summary>
        internal static SystemLanguage LanguageOf(string locale)
        {
            if (string.IsNullOrWhiteSpace(locale)) return SystemLanguage.Unknown;
            locale = locale.Trim();
            int cut = locale.IndexOfAny(new[] { '.', '@' });
            var parts = (cut >= 0 ? locale.Substring(0, cut) : locale).Split(new[] { '_', '-', '#' }, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length == 0) return SystemLanguage.Unknown;
            var language = parts[0].ToLowerInvariant();
            if (language == "c" || language == "posix") return SystemLanguage.English;
            if (language == "zh")
            {
                bool traditionalRegion = false;
                for (int i = 1; i < parts.Length; i++)
                {
                    var part = parts[i];
                    if (part.Length == 1) break; // BCP-47 extension / private-use singleton (u, t, x, ...)
                    if (part.Equals("Hans", StringComparison.OrdinalIgnoreCase)) return SystemLanguage.ChineseSimplified;
                    if (part.Equals("Hant", StringComparison.OrdinalIgnoreCase)) return SystemLanguage.ChineseTraditional;
                    if (part.Equals("TW", StringComparison.OrdinalIgnoreCase)
                        || part.Equals("HK", StringComparison.OrdinalIgnoreCase)
                        || part.Equals("MO", StringComparison.OrdinalIgnoreCase))
                    {
                        traditionalRegion = true;
                    }
                }
                return traditionalRegion ? SystemLanguage.ChineseTraditional : SystemLanguage.ChineseSimplified;
            }
            switch (language)
            {
                case "af": return SystemLanguage.Afrikaans;
                case "ar": return SystemLanguage.Arabic;
                case "eu": return SystemLanguage.Basque;
                case "be": return SystemLanguage.Belarusian;
                case "bg": return SystemLanguage.Bulgarian;
                case "ca": return SystemLanguage.Catalan;
                case "cs": return SystemLanguage.Czech;
                case "da": return SystemLanguage.Danish;
                case "nl": return SystemLanguage.Dutch;
                case "en": return SystemLanguage.English;
                case "et": return SystemLanguage.Estonian;
                case "fo": return SystemLanguage.Faroese;
                case "fi": return SystemLanguage.Finnish;
                case "fr": return SystemLanguage.French;
                case "de": return SystemLanguage.German;
                case "el": return SystemLanguage.Greek;
                case "he": case "iw": return SystemLanguage.Hebrew;
                case "hu": return SystemLanguage.Hungarian;
                case "is": return SystemLanguage.Icelandic;
                case "id": case "in": return SystemLanguage.Indonesian;
                case "it": return SystemLanguage.Italian;
                case "ja": return SystemLanguage.Japanese;
                case "ko": return SystemLanguage.Korean;
                case "lv": return SystemLanguage.Latvian;
                case "lt": return SystemLanguage.Lithuanian;
                case "no": case "nb": case "nn": return SystemLanguage.Norwegian;
                case "pl": return SystemLanguage.Polish;
                case "pt": return SystemLanguage.Portuguese;
                case "ro": return SystemLanguage.Romanian;
                case "ru": return SystemLanguage.Russian;
                case "sh": case "sr": case "hr": case "bs": return SystemLanguage.SerboCroatian;
                case "sk": return SystemLanguage.Slovak;
                case "sl": return SystemLanguage.Slovenian;
                case "es": return SystemLanguage.Spanish;
                case "sv": return SystemLanguage.Swedish;
                case "th": return SystemLanguage.Thai;
                case "tr": return SystemLanguage.Turkish;
                case "uk": return SystemLanguage.Ukrainian;
                case "vi": return SystemLanguage.Vietnamese;
                case "hi": return SystemLanguage.Hindi;
                default: return SystemLanguage.Unknown;
            }
        }
    }
}
