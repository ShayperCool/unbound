using System;
using UnityEngine;

/// <summary>Additional nested generic types for [SerializeReference] type-naming parity.</summary>
public class OuterClass
{
    [Serializable]
    public class PlainInner
    {
        public int n;
    }

    [Serializable]
    public class InnerGeneric<T>
    {
        public T item;
    }
}

[Serializable]
public class OuterGeneric<T>
{
    [Serializable]
    public class InnerPlain
    {
        public T outerValue;
        public string tag;
    }

    [Serializable]
    public class InnerGeneric<U>
    {
        public T first;
        public U second;
    }
}

public class DeepOuter
{
    [Serializable]
    public class MidGeneric<T>
    {
        [Serializable]
        public class LeafGeneric<U>
        {
            public T mid;
            public U leaf;
        }
    }
}

namespace Probe.Generic
{
    public class NsOuter
    {
        [Serializable]
        public class NsInnerGeneric<T>
        {
            public T val;
        }
    }

    [Serializable]
    public class NsOuterGeneric<T>
    {
        [Serializable]
        public class NsInnerGeneric<U>
        {
            public T a;
            public U b;
        }
    }
}
