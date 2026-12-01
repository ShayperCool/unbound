using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;

namespace UnityEditor
{
    /// <summary>Menu item descriptor returned by <see cref="Menu.GetMenuItems"/> (matches Unity
    /// 6000.0.71f1, <c>tests/projects/editorsnapmenu</c> <c>smi.*</c> and <c>menu.getItems.*</c>).</summary>
    internal partial struct ScriptingMenuItem
    {
        string m_Path;
        bool m_IsSeparator;
        int m_Priority;

        public string path => m_Path;
        public bool isSeparator => m_IsSeparator;
        public int priority => m_Priority;

        public ScriptingMenuItem(string path, int priority = -1, bool isSeparator = false)
        {
            m_Path = path;
            m_Priority = priority;
            m_IsSeparator = isSeparator;
        }
    }

    public sealed partial class Menu
    {
        sealed class Item
        {
            internal Action Execute;
            internal Func<bool> Validate;
            internal bool Checked;
            internal bool Supported = true;
            internal bool Builtin;
            internal bool IsSubmenu;
            internal bool IsSeparator;
            internal int Priority = 1000;
            internal bool HasPriority;
            internal string Hotkey = "";
            internal string DefaultHotkey = "";
        }
        static Dictionary<string, Item> s_Items = new Dictionary<string, Item>(StringComparer.Ordinal);
        static object s_Assemblies;
        static int s_Generation = -1;
        static int s_AssemblyCount;

        internal static void Clear()
        {
            s_Items.Clear();
            s_Assemblies = null;
            s_Generation = -1;
            s_AssemblyCount = 0;
        }
        internal static event Action menuChanged;

        static bool SnapMenuMeasured(string member)
        {
            if (Compat.EditorSnapMenuMeasured) return true;
            Stubs.NotImplemented("UnityEditor.Menu." + member);
            return false;
        }

        public static void SetChecked(string menuPath, bool isChecked)
        {
            MainThreadCheck.Check("SetChecked");
            EnsureItems();
            if (menuPath != null && s_Items.TryGetValue(menuPath, out var item)) item.Checked = isChecked;
        }
        public static bool GetChecked(string menuPath)
        {
            MainThreadCheck.Check("GetChecked");
            EnsureItems();
            return menuPath != null && s_Items.TryGetValue(menuPath, out var item) && item.Checked;
        }
        public static bool GetEnabled(string menuPath)
        {
            MainThreadCheck.Check("GetEnabled");
            EnsureItems();
            if (menuPath == null || !s_Items.TryGetValue(menuPath, out var item)) return false;
            return Enabled(item);
        }
        static bool Enabled(Item item)
        {
            if (item.Builtin)
            {
                if (Compat.EditorPlayMenusMeasured && EditorSession.IsPlaying) return true;
                Stubs.NotImplemented("Built-in menu availability outside the measured Play-mode profile");
                return false;
            }
            if (!item.Supported)
            {
                Stubs.NotImplemented("Menu commands with this method signature");
                return false;
            }
            try { return item.Validate?.Invoke() ?? true; }
            catch (TargetInvocationException error) { UnityEngine.Debug.LogException(error.InnerException ?? error); return false; }
            catch (Exception error) { UnityEngine.Debug.LogException(error); return false; }
        }
        internal static bool TryExecute(string path, out bool result)
        {
            EnsureItems();
            result = false;
            if (path == null || !s_Items.TryGetValue(path, out var item) || item.Execute == null) return false;
            if (!Enabled(item)) return true;
            item.Execute();
            result = true;
            return true;
        }
        internal static void AddMenuItem(string name, string shortcut, bool @checked, int priority, Action execute, Func<bool> validate)
        {
            MainThreadCheck.Check("AddMenuItem");
            EnsureItems();
            if (string.IsNullOrEmpty(name)) return;
            string normalized = NormalizeItemPath(name);
            string hk = !string.IsNullOrEmpty(shortcut) ? shortcut : ExtractHotkey(name);
            if (s_Items.TryGetValue(normalized, out var existing))
            {
                existing.Checked = @checked;
                if (!string.IsNullOrEmpty(hk)) existing.Hotkey = hk;
                return;
            }
            AddParents(normalized, priority);
            s_Items[normalized] = new Item
            {
                Execute = execute,
                Validate = validate,
                Checked = @checked,
                Priority = priority,
                HasPriority = true,
                Hotkey = hk,
                DefaultHotkey = hk,
            };
        }
        internal static void RemoveMenuItem(string name)
        {
            MainThreadCheck.Check("RemoveMenuItem");
            EnsureItems();
            if (name == null) return;
            string normalized = NormalizeItemPath(name);
            var removed = new List<string>();
            foreach (var path in s_Items.Keys)
                if (path == normalized || path.StartsWith(normalized + "/", StringComparison.Ordinal)) removed.Add(path);
            foreach (var path in removed) s_Items.Remove(path);
        }

        internal static void AddSeparator(string name, int priority)
        {
            if (!SnapMenuMeasured(nameof(AddSeparator))) return;
            MainThreadCheck.Check("AddSeparator");
            EnsureItems();
            if (string.IsNullOrEmpty(name)) return;
            string trimmed = name.TrimEnd('/');
            if (trimmed.Length > 0) AddParents(trimmed + "/_", priority);
        }

        internal static void RebuildAllMenus()
        {
            if (!SnapMenuMeasured(nameof(RebuildAllMenus))) return;
            MainThreadCheck.Check("RebuildAllMenus");
            s_Assemblies = null;
            EnsureItems();
            menuChanged?.Invoke();
        }

        internal static bool MenuItemExists(string menuPath)
        {
            if (!SnapMenuMeasured(nameof(MenuItemExists))) return false;
            MainThreadCheck.Check("MenuItemExists");
            if (string.IsNullOrEmpty(menuPath)) return false;
            EnsureItems();
            return s_Items.ContainsKey(NormalizeItemPath(menuPath));
        }

        internal static int FindHotkeyStartIndex(string menuPath)
        {
            if (!SnapMenuMeasured(nameof(FindHotkeyStartIndex))) return 0;
            return FindHotkeyStartIndexUnchecked(menuPath);
        }

        internal static string GetHotkey(string menuPath)
        {
            if (!SnapMenuMeasured(nameof(GetHotkey))) return null;
            MainThreadCheck.Check("GetHotkey");
            if (string.IsNullOrEmpty(menuPath)) return string.Empty;
            EnsureItems();
            return s_Items.TryGetValue(NormalizeItemPath(menuPath), out var item) ? (item.Hotkey ?? string.Empty) : string.Empty;
        }

        internal static void SetHotkey(string menuPath, string hotkey)
        {
            if (!SnapMenuMeasured(nameof(SetHotkey))) return;
            MainThreadCheck.Check("SetHotkey");
            if (string.IsNullOrEmpty(menuPath)) return;
            EnsureItems();
            if (s_Items.TryGetValue(NormalizeItemPath(menuPath), out var item))
                item.Hotkey = hotkey ?? string.Empty;
        }

        internal static string[] ExtractSubmenus(string menuPath)
        {
            if (!SnapMenuMeasured(nameof(ExtractSubmenus))) return Array.Empty<string>();
            var items = GetMenuItems(menuPath, false, false);
            var paths = new string[items.Length];
            for (int i = 0; i < items.Length; i++) paths[i] = items[i].path;
            return paths;
        }

        internal static ScriptingMenuItem[] GetMenuItems(string menuPath, bool includeSeparators, bool localized)
        {
            if (!SnapMenuMeasured(nameof(GetMenuItems))) return Array.Empty<ScriptingMenuItem>();
            MainThreadCheck.Check("GetMenuItems");
            EnsureItems();
            if (menuPath == null) return Array.Empty<ScriptingMenuItem>();
            string prefix = menuPath.Length == 0 ? string.Empty : (menuPath.EndsWith("/", StringComparison.Ordinal) ? menuPath : menuPath + "/");
            var results = new List<ScriptingMenuItem>();
            foreach (var entry in s_Items)
            {
                if (prefix.Length > 0 && !entry.Key.StartsWith(prefix, StringComparison.Ordinal))
                    continue;
                var item = entry.Value;
                if (item.IsSubmenu)
                {
                    if (includeSeparators)
                        results.Add(new ScriptingMenuItem(entry.Key, item.Priority, isSeparator: true));
                    continue;
                }
                if (item.IsSeparator)
                {
                    if (includeSeparators)
                        results.Add(new ScriptingMenuItem(entry.Key, item.Priority, isSeparator: true));
                    continue;
                }
                results.Add(new ScriptingMenuItem(entry.Key, item.Priority, isSeparator: false));
            }
            return results.ToArray();
        }

        internal static void GetMenuItemDefaultShortcuts(List<string> outItemNames, List<string> outItemDefaultShortcuts)
        {
            if (!SnapMenuMeasured(nameof(GetMenuItemDefaultShortcuts))) return;
            MainThreadCheck.Check("GetMenuItemDefaultShortcuts");
            if (outItemNames == null || outItemDefaultShortcuts == null) return;
            EnsureItems();
            outItemNames.Clear();
            outItemDefaultShortcuts.Clear();
            foreach (var entry in s_Items)
            {
                var item = entry.Value;
                if (item.IsSubmenu || item.IsSeparator) continue;
                outItemNames.Add(entry.Key);
                outItemDefaultShortcuts.Add(item.DefaultHotkey ?? string.Empty);
            }
        }

        static void AddParents(string path, int childPriority = 1000, Dictionary<string, Item> items = null)
        {
            items ??= s_Items;
            int slash = path.IndexOf('/');
            while (slash >= 0)
            {
                string parent = path.Substring(0, slash);
                if (!items.TryGetValue(parent, out var existing))
                {
                    items[parent] = new Item { IsSubmenu = true, Priority = childPriority, HasPriority = true };
                }
                else if (existing.IsSubmenu && (!existing.HasPriority || childPriority < existing.Priority))
                {
                    existing.Priority = childPriority;
                    existing.HasPriority = true;
                }
                slash = path.IndexOf('/', slash + 1);
            }
        }
        static void EnsureItems()
        {
            var assemblies = GameDomain.Assemblies();
            if (ReferenceEquals(assemblies, s_Assemblies) && s_Generation == GameDomain.Generation && s_AssemblyCount == assemblies.Count) return;
            var items = new Dictionary<string, Item>(StringComparer.Ordinal);
            AddParents("Edit/Play", 1000, items);
            items.Add("Edit/Play", new Item { Builtin = true });
            items.Add("Edit/Pause", new Item { Builtin = true });
            items.Add("Edit/Step", new Item { Builtin = true });
            var validators = new Dictionary<string, MethodInfo>(StringComparer.Ordinal);
            var commands = new Dictionary<string, (MethodInfo Method, int Priority)>(StringComparer.Ordinal);
            foreach (var method in TypeCache.GetMethodsWithAttribute<MenuItem>())
                foreach (MenuItem annotation in method.GetCustomAttributes(typeof(MenuItem), true))
                {
                    if (!method.IsStatic || method.ContainsGenericParameters || annotation.menuItem == null) continue;
                    if (annotation.validate)
                    {
                        if (!validators.ContainsKey(annotation.menuItem)) validators.Add(annotation.menuItem, method);
                    }
                    else
                    {
                        if (!commands.ContainsKey(annotation.menuItem)) commands.Add(annotation.menuItem, (method, annotation.priority));
                    }
                }
            foreach (var command in commands)
            {
                string path = NormalizeItemPath(command.Key);
                string hk = ExtractHotkey(command.Key);
                int priority = command.Value.Priority;
                AddParents(path, priority, items);
                var item = new Item
                {
                    Priority = priority,
                    HasPriority = true,
                    Hotkey = hk,
                    DefaultHotkey = hk,
                };
                var method = command.Value.Method;
                item.Supported = TakesCommand(method, out bool withCommand);
                if (item.Supported)
                {
                    try
                    {
                        if (withCommand)
                        {
                            if (method.ReturnType == typeof(void))
                            {
                                var run = method.CreateDelegate<Action<MenuCommand>>();
                                item.Execute = () => run(PathCommand());
                            }
                            else item.Execute = () => method.Invoke(null, new object[] { PathCommand() });
                        }
                        else item.Execute = method.ReturnType == typeof(void) ? method.CreateDelegate<Action>() : () => method.Invoke(null, null);
                    }
                    catch (ArgumentException error) { item.Supported = false; UnityEngine.Debug.LogWarning(error.Message); }
                }
                if (validators.TryGetValue(command.Key, out var validator)
                    && TakesCommand(validator, out bool validatorWithCommand) && validator.ReturnType == typeof(bool))
                {
                    try
                    {
                        if (validatorWithCommand)
                        {
                            var validate = validator.CreateDelegate<Func<MenuCommand, bool>>();
                            item.Validate = () => validate(PathCommand());
                        }
                        else item.Validate = validator.CreateDelegate<Func<bool>>();
                    }
                    catch (ArgumentException error) { item.Supported = false; UnityEngine.Debug.LogWarning(error.Message); }
                }
                items[path] = item;
            }
            s_Items = items;
            s_Assemblies = assemblies;
            s_Generation = GameDomain.Generation;
            s_AssemblyCount = assemblies.Count;
        }
        /// <summary>Whether a menu method has a signature the registry runs: no parameters, or one
        /// MenuCommand (<paramref name="withCommand"/>).</summary>
        static bool TakesCommand(MethodInfo method, out bool withCommand)
        {
            var parameters = method.GetParameters();
            withCommand = parameters.Length == 1 && parameters[0].ParameterType == typeof(MenuCommand);
            return parameters.Length == 0 || withCommand;
        }

        /// <summary>The command a method run by its menu path receives: no context, user data 0
        /// (tests/projects/menucommand), a new one each call.</summary>
        static MenuCommand PathCommand() => new MenuCommand(null, 0);

        static int FindHotkeyStartIndexUnchecked(string menuPath)
        {
            if (string.IsNullOrEmpty(menuPath)) return 0;
            int space = menuPath.LastIndexOf(' ');
            if (space >= 0 && space + 1 < menuPath.Length && "_%#&".IndexOf(menuPath[space + 1]) >= 0)
                return space + 1;
            return menuPath.Length;
        }

        static string ExtractHotkey(string name)
        {
            if (string.IsNullOrEmpty(name)) return string.Empty;
            int start = FindHotkeyStartIndexUnchecked(name);
            return start < name.Length ? name.Substring(start) : string.Empty;
        }

        internal static string NormalizeItemPath(string name)
        {
            if (string.IsNullOrEmpty(name)) return name;
            int start = FindHotkeyStartIndexUnchecked(name);
            return start < name.Length ? name.Substring(0, start - 1) : name;
        }
    }
}
