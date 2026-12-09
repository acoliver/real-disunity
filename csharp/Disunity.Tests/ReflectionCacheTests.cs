using System.Reflection;
using Disunity.Hosting;
using UnityEngine;

internal static class ReflectionCacheTests
{
    [Serializable]
    private struct Payload
    {
        public Payload() { Value = 1; Name = "payload"; }
        public int Value = 1;
        public string Name = "payload";
    }

    private class BaseProbe : MonoBehaviour
    {
        public int PublicValue = 1;
        [SerializeField] private int PrivateValue = 2;
        [NonSerialized] public int Transient = 3;
        public readonly int Readonly = 4;
        public static int StaticValue = 5;
        public Payload StructValue = new();
        public List<int> Values = [];
        [SerializeReference] public Payload? ReferenceValue = null;
        public int ReadPrivate() => PrivateValue;
    }

    private sealed class DerivedProbe : BaseProbe
    {
        public string DerivedValue = "";
    }

    [Serializable]
    private sealed class SerializableProbe
    {
        public int Value = 1;
    }

    private sealed class PlainProbe
    {
        public int Value = 1;
    }

    [ManagedTest("reflection-cache-oracle", Early = true)]
    public static void RunCacheOracle()
    {
        SerializedFieldsMatchReflectionWalk();
        SerializedClassClassificationIsStable();
        Console.WriteLine("PASS: serialized field order, stable cache instance, and serializable class classification");
    }

    [ManagedTest("ReflectionCacheTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 127)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            SerializedFieldsMatchReflectionWalk();
            SerializedClassClassificationIsStable();
            UnreadableRequirementsLogForEveryAdd();
        }
        finally { DisunityHost.UnloadWorld(); }
        Console.WriteLine("PASS: per-type reflection caches preserve field walks, serialization classification, and unreadable requirement diagnostics");
    }

    private static void SerializedFieldsMatchReflectionWalk()
    {
        foreach (var type in new[] { typeof(DerivedProbe), typeof(BaseProbe), typeof(Payload), typeof(List<int>) })
        {
            var expected = ReflectionWalk(type);
            var actual = DisunityHost.SerializedFields(type);
            Expect.Sequence(expected, actual, $"serialized fields for {type}");
            Expect.That(ReferenceEquals(actual, DisunityHost.SerializedFields(type)), $"serialized field cache hit for {type}");
        }
    }

    private static FieldInfo[] ReflectionWalk(Type type)
    {
        var fields = new List<FieldInfo>();
        for (var current = type; current != null && current != typeof(MonoBehaviour); current = current.BaseType)
            foreach (var field in current.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                if (!field.IsStatic && !field.IsInitOnly && !field.IsDefined(typeof(NonSerializedAttribute))
                    && (field.IsPublic || field.IsDefined(typeof(SerializeField)) || field.IsDefined(typeof(SerializeReference))))
                    fields.Add(field);
        return fields.ToArray();
    }

    private static void SerializedClassClassificationIsStable()
    {
        Expect.That(SerializableInstance.IsSerializedClass(typeof(SerializableProbe)), "serializable class classification");
        Expect.That(!SerializableInstance.IsSerializedClass(typeof(PlainProbe)), "plain class classification");
    }

    private static void UnreadableRequirementsLogForEveryAdd()
    {
        UnresolvableRequirementTypes.Build();
        var errors = new List<string>();
        void Collect(string condition, string stack, LogType type)
        {
            if (type == LogType.Error) errors.Add(condition);
        }
        Application.logMessageReceived += Collect;
        GameObject first;
        GameObject second;
        try
        {
            first = new GameObject("first");
            first.AddComponent(UnresolvableRequirementTypes.BrokenOverGood);
            second = new GameObject("second");
            second.AddComponent(UnresolvableRequirementTypes.BrokenOverGood);
        }
        finally { Application.logMessageReceived -= Collect; }
        Expect.Equal(2, errors.Count, "one unreadable-attribute error per AddComponent");
        Expect.Equal(errors[0], errors[1], "cached failure keeps the diagnostic unchanged");
        Expect.That(errors[0].StartsWith("BrokenOverGood ") && errors[0].Contains("on BrokenOverGood (")
            && errors[0].Contains("FileNotFoundException") && errors[0].Contains("Missing.Assembly.NotDeployed"), "diagnostic names requester, level and load failure");
        Expect.Equal(1, first.GetComponents<Camera>().Length, "first add keeps the base requirement");
        Expect.Equal(1, second.GetComponents<Camera>().Length, "second add keeps the base requirement");
    }
}
