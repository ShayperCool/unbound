using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Pool;

namespace UnityEditor
{
    /// <summary>Runs a class's static constructor when scripts load (honoured by
    /// <c>EditorInitialization</c>).</summary>
    [AttributeUsage(AttributeTargets.Class)]
    public partial class InitializeOnLoadAttribute : Attribute
    {
        public InitializeOnLoadAttribute() { }
    }

    /// <summary>Calls a static method when scripts load (honoured by <c>EditorInitialization</c>).</summary>
    [AttributeUsage(AttributeTargets.Method)]
    public partial class InitializeOnLoadMethodAttribute : Attribute
    {
        public InitializeOnLoadMethodAttribute() { }
    }

    /// <summary>Calls a static method on entering Play mode (honoured by
    /// <c>EditorInitialization</c>).</summary>
    [AttributeUsage(AttributeTargets.Method)]
    public partial class InitializeOnEnterPlayModeAttribute : Attribute
    {
        public InitializeOnEnterPlayModeAttribute() { }
    }
}

namespace UnityEditor
{
    /// <summary>An editor callback attribute with an order: lower orders are called first.</summary>
    public abstract partial class CallbackOrderAttribute : Attribute
    {
        protected int m_CallbackOrder;

        protected CallbackOrderAttribute() { }

        internal int callbackOrder => m_CallbackOrder;
    }

    [Obsolete("PostProcessAttribute has been renamed to CallbackOrderAttribute.")]
    public abstract partial class PostProcessAttribute : CallbackOrderAttribute
    {
        [Obsolete("PostProcessAttribute has been renamed. Use m_CallbackOrder of CallbackOrderAttribute.")]
        protected int m_PostprocessOrder;

        protected PostProcessAttribute()
        {
            if (!Compat.EditorGoCallbacksMeasured)
                Stubs.NotImplemented("UnityEditor.PostProcessAttribute.ctor");
        }

        [Obsolete("PostProcessAttribute has been renamed. Use callbackOrder of CallbackOrderAttribute.")]
        internal int GetPostprocessOrder
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.PostProcessAttribute.GetPostprocessOrder");
                    return default;
                }
                return m_PostprocessOrder;
            }
        }
    }
}

namespace UnityEditor.Callbacks
{
    internal sealed partial class RegisterPluginsAttribute : CallbackOrderAttribute
    {
        public RegisterPluginsAttribute()
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RegisterPluginsAttribute.ctor");
                return;
            }
            m_CallbackOrder = 1;
        }

        public RegisterPluginsAttribute(int callbackOrder)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RegisterPluginsAttribute.ctor");
                return;
            }
            m_CallbackOrder = callbackOrder;
        }
    }

    /// <summary>Calls a static method after the editor domain's scripts loaded, by callback order
    /// (honoured by <c>EditorInitialization</c>).</summary>
    public sealed partial class DidReloadScripts : CallbackOrderAttribute
    {
        public DidReloadScripts() { m_CallbackOrder = DefaultOrder; }

        public DidReloadScripts(int callbackOrder) { m_CallbackOrder = callbackOrder; }

        /// <summary>The order of a method that names none: after order 0, before 3 (measured:
        /// tests/projects/editorcallbacks).</summary>
        internal const int DefaultOrder = 1;
    }

    /// <summary>Calls a static method for each scene loaded in Play mode, by callback order
    /// (honoured by <c>EditorInitialization.ProcessScene</c>).</summary>
    public sealed partial class PostProcessSceneAttribute : CallbackOrderAttribute
    {
        int m_version;

        public PostProcessSceneAttribute() { m_CallbackOrder = DefaultOrder; }

        public PostProcessSceneAttribute(int callbackOrder) { m_CallbackOrder = callbackOrder; }

        public PostProcessSceneAttribute(int callbackOrder, int version)
        {
            m_CallbackOrder = callbackOrder;
            m_version = version;
        }

        internal int GetVersion() => m_version;

        /// <summary>The order of a method that names none: after order 0, before 3 (measured:
        /// tests/projects/editorcallbacks).</summary>
        internal const int DefaultOrder = 1;
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunAfterClassAttribute : Attribute
    {
        readonly Type m_ClassType;

        public Type classType
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterClassAttribute.classType");
                    return default;
                }
                return m_ClassType;
            }
        }

        public RunAfterClassAttribute(Type type)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterClassAttribute.ctor");
                return;
            }
            m_ClassType = type;
        }

        public RunAfterClassAttribute(string assemblyQualifiedName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterClassAttribute.ctor");
                return;
            }
            m_ClassType = ResolveCallbackType(assemblyQualifiedName);
        }

        internal static Type ResolveCallbackType(string assemblyQualifiedName)
        {
            if (string.IsNullOrEmpty(assemblyQualifiedName)) return null;
            return Type.GetType(assemblyQualifiedName, false) ?? GameDomain.ResolveType(assemblyQualifiedName);
        }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunBeforeClassAttribute : Attribute
    {
        readonly Type m_ClassType;

        public Type classType
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforeClassAttribute.classType");
                    return default;
                }
                return m_ClassType;
            }
        }

        public RunBeforeClassAttribute(Type type)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforeClassAttribute.ctor");
                return;
            }
            m_ClassType = type;
        }

        public RunBeforeClassAttribute(string assemblyQualifiedName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforeClassAttribute.ctor");
                return;
            }
            m_ClassType = RunAfterClassAttribute.ResolveCallbackType(assemblyQualifiedName);
        }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunAfterAssemblyAttribute : Attribute
    {
        readonly string m_AssemblyName;

        public string assemblyName
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterAssemblyAttribute.assemblyName");
                    return default;
                }
                return m_AssemblyName;
            }
        }

        public RunAfterAssemblyAttribute(string assemblyName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterAssemblyAttribute.ctor");
                return;
            }
            m_AssemblyName = assemblyName;
        }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunBeforeAssemblyAttribute : Attribute
    {
        readonly string m_AssemblyName;

        public string assemblyName
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforeAssemblyAttribute.assemblyName");
                    return default;
                }
                return m_AssemblyName;
            }
        }

        public RunBeforeAssemblyAttribute(string assemblyName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforeAssemblyAttribute.ctor");
                return;
            }
            m_AssemblyName = assemblyName;
        }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunAfterPackageAttribute : Attribute
    {
        readonly string m_PackageName;

        public string packageName
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterPackageAttribute.packageName");
                    return default;
                }
                return m_PackageName;
            }
        }

        public RunAfterPackageAttribute(string packageName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunAfterPackageAttribute.ctor");
                return;
            }
            m_PackageName = packageName;
        }
    }

    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public partial class RunBeforePackageAttribute : Attribute
    {
        readonly string m_PackageName;

        public string packageName
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforePackageAttribute.packageName");
                    return default;
                }
                return m_PackageName;
            }
        }

        public RunBeforePackageAttribute(string packageName)
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.RunBeforePackageAttribute.ctor");
                return;
            }
            m_PackageName = packageName;
        }
    }

    internal abstract partial class OrderedCallbackCollection
    {
        public abstract partial class Callback : IComparable
        {
            string m_PackageName;
            readonly HashSet<Callback> m_Outgoing = new HashSet<Callback>();
            readonly HashSet<Callback> m_Incoming = new HashSet<Callback>();

            protected Callback()
            {
                if (!Compat.EditorGoCallbacksMeasured)
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.ctor");
            }

            public abstract Type classType { get; }

            public abstract string name { get; }

            public string packageName
            {
                get
                {
                    if (!Compat.EditorGoCallbacksMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.packageName");
                        return default;
                    }
                    if (m_PackageName == null)
                    {
                        var pkg = PackageManager.PackageInfo.FindForAssembly(classType.Assembly);
                        m_PackageName = pkg != null ? pkg.name : string.Empty;
                    }
                    return m_PackageName;
                }
            }

            public HashSet<Callback> outgoing
            {
                get
                {
                    if (!Compat.EditorGoCallbacksMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.outgoing");
                        return new HashSet<Callback>();
                    }
                    return m_Outgoing;
                }
            }

            public HashSet<Callback> incoming
            {
                get
                {
                    if (!Compat.EditorGoCallbacksMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.incoming");
                        return new HashSet<Callback>();
                    }
                    return m_Incoming;
                }
            }

            public abstract IEnumerable<T> GetCustomAttributes<T>() where T : Attribute;

            public void AddIncomingConnection(Callback method)
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.AddIncomingConnection");
                    return;
                }
                m_Incoming.Add(method);
                method.m_Outgoing.Add(this);
            }

            public void AddIncomingConnections(IList<Callback> methods)
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.AddIncomingConnections");
                    return;
                }
                foreach (var m in methods)
                    AddIncomingConnection(m);
            }

            public void AddOutgoingConnection(Callback method)
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.AddOutgoingConnection");
                    return;
                }
                m_Outgoing.Add(method);
                method.m_Incoming.Add(this);
            }

            public void AddOutgoingConnections(IList<Callback> methods)
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.AddOutgoingConnections");
                    return;
                }
                foreach (var m in methods)
                    AddOutgoingConnection(m);
            }

            public int CompareTo(object obj)
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.Callback.CompareTo");
                    return default;
                }
                if (obj is Callback other)
                    return string.Compare(classType?.FullName, other.classType?.FullName, StringComparison.CurrentCulture);
                return 0;
            }
        }

        List<Callback> m_SortedCallbacks;

        protected OrderedCallbackCollection()
        {
            if (!Compat.EditorGoCallbacksMeasured)
                Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.ctor");
        }

        public abstract string name { get; }

        public List<Callback> sortedCallbacks
        {
            get
            {
                if (!Compat.EditorGoCallbacksMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.sortedCallbacks");
                    return new List<Callback>();
                }
                m_SortedCallbacks ??= GenerateSortedCallbacks();
                return m_SortedCallbacks;
            }
        }

        public abstract List<Callback> GetCallbacks();

        public List<Callback> GenerateDependencyGraph()
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateDependencyGraph");
                return new List<Callback>();
            }
            var callbacks = GetCallbacks();
            var packageLookup = DictionaryPool<string, List<Callback>>.Get();
            var assemblyLookup = DictionaryPool<string, List<Callback>>.Get();
            var classLookup = DictionaryPool<Type, Callback>.Get();

            try
            {
                foreach (var cb in callbacks)
                {
                    classLookup[cb.classType] = cb;

                    var assemblyName = cb.classType.Assembly.GetName().Name;
                    if (!assemblyLookup.TryGetValue(assemblyName, out var assemblies))
                    {
                        assemblies = new List<Callback>();
                        assemblyLookup[assemblyName] = assemblies;
                    }
                    assemblies.Add(cb);

                    var package = cb.packageName;
                    if (package != null)
                    {
                        if (!packageLookup.TryGetValue(package, out var packages))
                        {
                            packages = new List<Callback>();
                            packageLookup[package] = packages;
                        }
                        packages.Add(cb);
                    }
                }

                callbacks.Sort();

                foreach (var dependency in callbacks)
                {
                    foreach (var runAfter in dependency.GetCustomAttributes<RunAfterClassAttribute>())
                    {
                        if (runAfter.classType == null) continue;
                        if (classLookup.TryGetValue(runAfter.classType, out var target))
                            dependency.AddIncomingConnection(target);
                    }
                    foreach (var runBefore in dependency.GetCustomAttributes<RunBeforeClassAttribute>())
                    {
                        if (runBefore.classType == null) continue;
                        if (classLookup.TryGetValue(runBefore.classType, out var target))
                            dependency.AddOutgoingConnection(target);
                    }
                    foreach (var runAfter in dependency.GetCustomAttributes<RunAfterPackageAttribute>())
                    {
                        if (runAfter.packageName != null && packageLookup.TryGetValue(runAfter.packageName, out var targets))
                            dependency.AddIncomingConnections(targets);
                    }
                    foreach (var runBefore in dependency.GetCustomAttributes<RunBeforePackageAttribute>())
                    {
                        if (runBefore.packageName != null && packageLookup.TryGetValue(runBefore.packageName, out var targets))
                            dependency.AddOutgoingConnections(targets);
                    }
                    foreach (var runAfter in dependency.GetCustomAttributes<RunAfterAssemblyAttribute>())
                    {
                        if (runAfter.assemblyName != null && assemblyLookup.TryGetValue(runAfter.assemblyName, out var targets))
                            dependency.AddIncomingConnections(targets);
                    }
                    foreach (var runBefore in dependency.GetCustomAttributes<RunBeforeAssemblyAttribute>())
                    {
                        if (runBefore.assemblyName != null && assemblyLookup.TryGetValue(runBefore.assemblyName, out var targets))
                            dependency.AddOutgoingConnections(targets);
                    }
                }

                return callbacks;
            }
            finally
            {
                DictionaryPool<string, List<Callback>>.Release(packageLookup);
                DictionaryPool<string, List<Callback>>.Release(assemblyLookup);
                DictionaryPool<Type, Callback>.Release(classLookup);
            }
        }

        public List<Callback> GenerateSortedCallbacks()
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateSortedCallbacks");
                return new List<Callback>();
            }
            return PerformTopologicalSortingKahnAlgorithm(GenerateDependencyGraph());
        }

        List<Callback> PerformTopologicalSortingKahnAlgorithm(List<Callback> dependencyGraph, HashSet<string> cyclicNodes = null)
        {
            int n = dependencyGraph.Count;
            var ordered = new List<Callback>(n);
            var q = new Queue<Callback>();

            foreach (var node in dependencyGraph)
            {
                if (node.incoming.Count == 0)
                    q.Enqueue(node);
            }

            while (q.Count != 0)
            {
                var at = q.Dequeue();
                ordered.Add(at);

                foreach (var o in at.outgoing)
                {
                    o.incoming.Remove(at);
                    if (o.incoming.Count == 0)
                        q.Enqueue(o);
                }
                at.outgoing.Clear();
            }

            if (ordered.Count != dependencyGraph.Count)
            {
                var sb = new StringBuilder();
                sb.Append($"Found cycles in callback dependency graph for {name}.\nThe following nodes could not be added:\n");

                var visited = cyclicNodes ?? new HashSet<string>();
                foreach (var node in dependencyGraph)
                {
                    if (node.incoming.Count == 0) continue;
                    PrintChildren(node, sb, visited, 0);
                }
                Debug.LogError(sb.ToString());
            }

            return ordered;
        }

        static void PrintChildren(Callback callback, StringBuilder stringBuilder, HashSet<string> visited, int depth)
        {
            if (visited.Contains(callback.name))
            {
                if (depth != 0)
                {
                    stringBuilder.Append(new string('-', depth));
                    stringBuilder.AppendLine($"<color=red>{callback.name}</color>");
                }
                return;
            }

            visited.Add(callback.name);

            if (depth != 0)
                stringBuilder.Append(new string('-', depth));

            stringBuilder.AppendLine(callback.name);

            foreach (var node in callback.outgoing)
                PrintChildren(node, stringBuilder, visited, depth + 1);
        }

        public void GenerateDependencyDiagram(string path = "DependenciesDiagram.dot")
        {
            if (!Compat.EditorGoCallbacksMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateDependencyDiagram");
                return;
            }

            var dependencyGraph = GenerateDependencyGraph();
            var cyclicNodes = new HashSet<string>();
            var sorted = PerformTopologicalSortingKahnAlgorithm(GenerateDependencyGraph(), cyclicNodes);

            var graphvizDiagram = new StringBuilder();
            graphvizDiagram.AppendLine("digraph DependenciesDiagram {");
            graphvizDiagram.AppendLine("\tnode [style=\"filled, rounded\", shape=box, fillcolor=\"#FCE5EC\" color=\"#EB417A\"]");
            foreach (var node in cyclicNodes)
                graphvizDiagram.AppendLine($"\t<{node}>");

            graphvizDiagram.AppendLine();
            graphvizDiagram.AppendLine("\tnode [style=\"filled, rounded\", shape=box, fillcolor=\"#DAEDFD\" color=\"#2196F3\"]");
            graphvizDiagram.AppendLine("\tedge [penwidth=1.5, color=\"#2196F3\"]");
            foreach (var node in dependencyGraph)
            {
                if (node.outgoing.Count > 0)
                {
                    graphvizDiagram.Append($"\t<{node.name}> -> ");
                    using var enumerator = node.outgoing.GetEnumerator();
                    enumerator.MoveNext();
                    graphvizDiagram.Append($"<{enumerator.Current.name}>");
                    while (enumerator.MoveNext())
                        graphvizDiagram.Append($", <{enumerator.Current.name}>");
                    graphvizDiagram.AppendLine();
                }
            }
            graphvizDiagram.AppendLine();

            graphvizDiagram.AppendLine("\tedge [penwidth=1.5, color=\"#67BC6B\"]");
            for (var i = 0; i < sorted.Count - 1; ++i)
                graphvizDiagram.AppendLine($"\t<{sorted[i].name}> -> <{sorted[i + 1].name}>");
            graphvizDiagram.AppendLine("}");

            File.WriteAllText(path, graphvizDiagram.ToString());
            Stubs.Ignored("UnityEditor.Callbacks.OrderedCallbackCollection.GenerateDependencyDiagram",
                "wrote Graphviz dependency diagram file without launching an external viewer");
        }
    }
}
