using Disunity.Hosting;
using UnityEngine;

/// <summary>AddComponent adds the components a script's RequireComponent attributes name, before the script itself.</summary>
internal static class RequireComponentTests
{
    private static readonly List<string> Seen = [];

    [RequireComponent(typeof(RectTransform))]
    private class NeedsRect : MonoBehaviour
    {
        private void Awake() => Seen.Add($"NeedsRect sees rect={GetComponent<RectTransform>() is not null}");
    }

    private sealed class DerivedNeedsRect : NeedsRect { }

    [RequireComponent(typeof(ChainB))]
    private sealed class ChainA : MonoBehaviour
    {
        private void Awake() => Seen.Add($"A sees B={GetComponent<ChainB>() is not null} C={GetComponent<ChainC>() is not null}");
    }

    [RequireComponent(typeof(ChainC))]
    private sealed class ChainB : MonoBehaviour
    {
        private void Awake() => Seen.Add("B");
    }

    private sealed class ChainC : MonoBehaviour
    {
        private void Awake() => Seen.Add("C");
    }

    [RequireComponent(typeof(Camera))]
    private sealed class NeedsCamera : MonoBehaviour { }

    [RequireComponent(typeof(CanvasRenderer), typeof(Camera))]
    private sealed class NeedsTwo : MonoBehaviour { }

    [RequireComponent(typeof(CanvasRenderer), typeof(Camera), typeof(CanvasGroup))]
    private sealed class NeedsThree : MonoBehaviour { }

    [RequireComponent(typeof(Collider2D))]
    private sealed class NeedsAbstract : MonoBehaviour
    {
        private void Awake() => Seen.Add("NeedsAbstract awake");
    }

    [RequireComponent(typeof(CycleB))]
    private sealed class CycleA : MonoBehaviour { }

    [RequireComponent(typeof(CycleA))]
    private sealed class CycleB : MonoBehaviour { }

    [RequireComponent(typeof(Transform))]
    private sealed class NeedsTransform : MonoBehaviour { }

    private class TwoLevelBase : MonoBehaviour { }

    private sealed class TwoLevelDerived : TwoLevelBase { }

    [RequireComponent(typeof(TwoLevelBase))]
    private class TwoLevelBaseScript : MonoBehaviour { }

    [RequireComponent(typeof(TwoLevelDerived))]
    private sealed class TwoLevelDerivedScript : TwoLevelBaseScript { }

    private class ThreeLevelBase : MonoBehaviour { }

    private class ThreeLevelMiddle : ThreeLevelBase { }

    private sealed class ThreeLevelDerived : ThreeLevelMiddle { }

    [RequireComponent(typeof(ThreeLevelBase))]
    private class ThreeLevelBaseScript : MonoBehaviour { }

    [RequireComponent(typeof(ThreeLevelMiddle))]
    private class ThreeLevelMiddleScript : ThreeLevelBaseScript { }

    [RequireComponent(typeof(ThreeLevelDerived))]
    private sealed class ThreeLevelDerivedScript : ThreeLevelMiddleScript { }

    private sealed class UnrelatedBaseReq : MonoBehaviour
    {
        private void Awake() => Seen.Add("unrelated-base");
    }

    private sealed class UnrelatedDerivedReq : MonoBehaviour
    {
        private void Awake() => Seen.Add("unrelated-derived");
    }

    [RequireComponent(typeof(UnrelatedBaseReq))]
    private class UnrelatedBaseScript : MonoBehaviour { }

    [RequireComponent(typeof(UnrelatedDerivedReq))]
    private sealed class UnrelatedDerivedScript : UnrelatedBaseScript { }

    [RequireComponent(typeof(Camera))]
    private class CameraBaseScript : MonoBehaviour { }

    private sealed class NoAttributeDerivedScript : CameraBaseScript { }

    [ManagedTest("--require-one", Library = LibraryUse.Before, Early = true)]
    public static void RunOne()
    {
        DisunityHost.LoadWorld();
        try
        {
            switch (Environment.GetEnvironmentVariable("REQUIRE_ONE"))
            {
                case "1": DerivedRequirementSatisfiesBaseRequirement(); break;
                case "2": ThreeLevelsDerivedRequirementSatisfiesAll(); break;
                case "3": UnrelatedRequirementsWakeDerivedFirst(); break;
                case "4": DerivedClassWithoutAttributeKeepsBaseRequirement(); break;
                case "5": CloneHoldsOneDerivedRequirement(); break;
                default: throw new InvalidOperationException("REQUIRE_ONE must be 1..5");
            }
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    [ManagedTest("RequireComponentTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 126)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            RectTransformReplacesTransformKeepingPose();
            Console.WriteLine("PASS: RequireComponent(RectTransform) turns a plain transform into a RectTransform and keeps parent, children and pose");
            InheritedRequirements();
            Console.WriteLine("PASS: RequireComponent is inherited from base classes");
            Chain();
            Console.WriteLine("PASS: a chain of requirements adds C, B, A in that order and A's Awake sees B and C");
            ExistingComponentsAreKept();
            Console.WriteLine("PASS: a required component the object already has is not added again");
            ManyTypes();
            Console.WriteLine("PASS: the two- and three-type RequireComponent constructors add each type once");
            AbstractRequirement();
            Console.WriteLine("PASS: an abstract required type with no match logs an error naming both types and the script is still added");
            Cycle();
            Console.WriteLine("PASS: requirements that name each other add both once");
            UnresolvableRequirements();
            Console.WriteLine("PASS: a RequireComponent attribute that cannot be read logs one error for its level, and the other levels' requirements and the script are still added");
            DerivedRequirementSatisfiesBaseRequirement();
            Console.WriteLine("PASS: a derived class's requirement that derives from a base requirement adds one component of the derived type");
            ThreeLevelsDerivedRequirementSatisfiesAll();
            Console.WriteLine("PASS: with three class and component levels, one component of the most derived type is added");
            UnrelatedRequirementsWakeDerivedFirst();
            Console.WriteLine("PASS: unrelated requirements from derived and base classes are all added, derived waking first");
            DerivedClassWithoutAttributeKeepsBaseRequirement();
            Console.WriteLine("PASS: a derived class with no attribute still gets its base class's requirement");
            CloneHoldsOneDerivedRequirement();
            Console.WriteLine("PASS: a clone of an object with a derived requirement holds one component of the derived type");
            Expect.Equal(0, new GameObject("plain").GetComponents<Component>().Length - 1, "a plain object has only its transform");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void RectTransformReplacesTransformKeepingPose()
    {
        var parent = new GameObject("parent");
        var owner = new GameObject("owner");
        var sibling = new GameObject("sibling");
        var child = new GameObject("child");
        owner.transform.SetParent(parent.transform, false);
        sibling.transform.SetParent(parent.transform, false);
        child.transform.SetParent(owner.transform, false);
        owner.transform.SetSiblingIndex(1);
        owner.transform.localPosition = new Vector3(3, 4, 5);
        owner.transform.localRotation = Quaternion.Euler(0, 0, 30);
        owner.transform.localScale = new Vector3(2, 3, 4);
        var before = owner.transform;
        Expect.That(before is not RectTransform, "the object starts with a plain transform");
        owner.AddComponent<NeedsRect>();
        var rect = owner.transform as RectTransform;
        Expect.That(rect is not null, "the transform is now a RectTransform");
        Expect.That(ReferenceEquals(owner.GetComponent<Transform>(), rect), "GetComponent<Transform> returns the RectTransform");
        Expect.That(ReferenceEquals(owner.GetComponent<RectTransform>(), rect), "GetComponent<RectTransform> returns it too");
        Expect.That(owner.transform.parent == parent.transform, "the parent is kept");
        Expect.Equal(1, owner.transform.GetSiblingIndex(), "sibling index");
        Expect.Equal(1, owner.transform.childCount, "child count");
        Expect.That(owner.transform.GetChild(0) == child.transform, "the child is kept");
        Expect.That(child.transform.parent == owner.transform, "the child's parent is the object");
        Expect.That(owner.transform.localPosition == new Vector3(3, 4, 5), $"local position {owner.transform.localPosition}");
        Expect.Near(30f, owner.transform.localRotation.eulerAngles.z, "local rotation");
        Expect.That(owner.transform.localScale == new Vector3(2, 3, 4), $"local scale {owner.transform.localScale}");
        Expect.Equal("NeedsRect sees rect=True", Seen[^1], "Awake sees the RectTransform");
        Expect.Equal(1, owner.GetComponents<Transform>().Length, "one transform");
    }

    private static void InheritedRequirements()
    {
        var owner = new GameObject("derived");
        owner.AddComponent<DerivedNeedsRect>();
        Expect.That(owner.transform is RectTransform, "the base class requirement was applied");
    }

    private static void Chain()
    {
        Seen.Clear();
        var owner = new GameObject("chain");
        owner.AddComponent<ChainA>();
        Expect.Sequence(["C", "B", "A sees B=True C=True"], Seen, "awake order");
        Expect.Equal(1, owner.GetComponents<ChainC>().Length, "one C");
    }

    private static void ExistingComponentsAreKept()
    {
        var owner = new GameObject("existing");
        var camera = owner.AddComponent<Camera>();
        owner.AddComponent<NeedsCamera>();
        Expect.Equal(1, owner.GetComponents<Camera>().Length, "one camera");
        Expect.That(ReferenceEquals(owner.GetComponent<Camera>(), camera), "the camera is the original");
        var ui = new GameObject("ui");
        var rect = ui.AddComponent<RectTransform>();
        ui.AddComponent<NeedsRect>();
        Expect.That(ReferenceEquals(ui.transform, rect), "the RectTransform is the original");
        owner.AddComponent<NeedsTransform>();
        Expect.Equal(1, owner.GetComponents<Transform>().Length, "a Transform requirement adds nothing");
    }

    private static void ManyTypes()
    {
        var two = new GameObject("two");
        two.AddComponent<NeedsTwo>();
        Expect.Equal(1, two.GetComponents<CanvasRenderer>().Length, "renderer of two");
        Expect.Equal(1, two.GetComponents<Camera>().Length, "camera of two");
        var three = new GameObject("three", typeof(NeedsThree));
        Expect.Equal(1, three.GetComponents<CanvasRenderer>().Length, "renderer of three");
        Expect.Equal(1, three.GetComponents<Camera>().Length, "camera of three");
        Expect.Equal(1, three.GetComponents<CanvasGroup>().Length, "group of three");
    }

    private static void AbstractRequirement()
    {
        var errors = new List<string>();
        void Collect(string condition, string stack, LogType type) { if (type == LogType.Error) errors.Add(condition); }
        Application.logMessageReceived += Collect;
        Seen.Clear();
        GameObject owner;
        try { owner = new GameObject("abstract"); owner.AddComponent<NeedsAbstract>(); }
        finally { Application.logMessageReceived -= Collect; }
        Expect.Equal(1, errors.Count, "one error was logged");
        Expect.That(errors[0].Contains("NeedsAbstract") && errors[0].Contains("Collider2D"), $"the error names both types: {errors[0]}");
        Expect.Equal(1, owner.GetComponents<NeedsAbstract>().Length, "the script was still added");
        Expect.Equal("NeedsAbstract awake", Seen[^1], "the script woke");
        owner.AddComponent<BoxCollider2D>();
        var satisfied = new GameObject("satisfied");
        satisfied.AddComponent<BoxCollider2D>();
        Application.logMessageReceived += Collect;
        errors.Clear();
        try { satisfied.AddComponent<NeedsAbstract>(); }
        finally { Application.logMessageReceived -= Collect; }
        Expect.Equal(0, errors.Count, "a collider that matches the abstract type satisfies it");
    }

    private static void Cycle()
    {
        var owner = new GameObject("cycle");
        owner.AddComponent<CycleA>();
        Expect.Equal(1, owner.GetComponents<CycleA>().Length, "one A");
        Expect.Equal(1, owner.GetComponents<CycleB>().Length, "one B");
    }

    private static void UnresolvableRequirements()
    {
        UnresolvableRequirementTypes.Build();
        var errors = new List<string>();
        void Collect(string condition, string stack, LogType type) { if (type == LogType.Error) errors.Add(condition); }
        Application.logMessageReceived += Collect;
        GameObject own, inherited;
        try
        {
            own = new GameObject("own");
            own.AddComponent(UnresolvableRequirementTypes.BrokenOverGood);
            inherited = new GameObject("inherited");
            inherited.AddComponent(UnresolvableRequirementTypes.GoodOverBroken);
        }
        finally { Application.logMessageReceived -= Collect; }
        Expect.Equal(2, errors.Count, $"one error per unreadable level: {string.Join(" | ", errors)}");
        Expect.That(errors[0].StartsWith("BrokenOverGood ") && errors[0].Contains("on BrokenOverGood (") && errors[0].Contains("FileNotFoundException") && errors[0].Contains("Missing.Assembly.NotDeployed"), $"the error names the type and the cause: {errors[0]}");
        Expect.That(errors[1].StartsWith("GoodOverBroken ") && errors[1].Contains("on Broken (TypeLoadException"), $"the error names the level and the requesting type: {errors[1]}");
        Expect.Equal(1, own.GetComponents(UnresolvableRequirementTypes.BrokenOverGood).Length, "the script with an unreadable attribute was added");
        Expect.Equal(1, own.GetComponents<Camera>().Length, "the base level's requirement was still added");
        Expect.Equal(1, inherited.GetComponents(UnresolvableRequirementTypes.GoodOverBroken).Length, "the script over an unreadable base was added");
        Expect.Equal(1, inherited.GetComponents<Camera>().Length, "the script's own requirement was still added");
    }

    private static void DerivedRequirementSatisfiesBaseRequirement()
    {
        var owner = new GameObject("two-level");
        owner.AddComponent<TwoLevelDerivedScript>();
        Expect.Equal(1, owner.GetComponents<TwoLevelBase>().Length, "one component assignable to the base requirement");
        Expect.That(owner.GetComponent<TwoLevelBase>() is TwoLevelDerived, "GetComponent<Base> returns the derived component");
        Expect.Equal(1, owner.GetComponents<TwoLevelDerived>().Length, "one derived component");
        Expect.Equal(1, owner.GetComponents<TwoLevelDerivedScript>().Length, "the script was added");
    }

    private static void ThreeLevelsDerivedRequirementSatisfiesAll()
    {
        var owner = new GameObject("three-level");
        owner.AddComponent<ThreeLevelDerivedScript>();
        Expect.Equal(1, owner.GetComponents<ThreeLevelBase>().Length, "one component assignable to the base requirement");
        Expect.That(owner.GetComponent<ThreeLevelBase>() is ThreeLevelDerived, "GetComponent<Base> returns the most derived component");
        Expect.Equal(1, owner.GetComponents<ThreeLevelMiddle>().Length, "one middle component");
        Expect.Equal(1, owner.GetComponents<ThreeLevelDerived>().Length, "one most-derived component");
        Expect.Equal(1, owner.GetComponents<ThreeLevelDerivedScript>().Length, "the script was added");
    }

    private static void UnrelatedRequirementsWakeDerivedFirst()
    {
        Seen.Clear();
        var owner = new GameObject("unrelated");
        owner.AddComponent<UnrelatedDerivedScript>();
        Expect.Equal(1, owner.GetComponents<UnrelatedBaseReq>().Length, "the base requirement was added");
        Expect.Equal(1, owner.GetComponents<UnrelatedDerivedReq>().Length, "the derived requirement was added");
        Expect.Equal(1, owner.GetComponents<UnrelatedDerivedScript>().Length, "the script was added");
        Expect.Sequence(["unrelated-derived", "unrelated-base"], Seen, "the derived requirement wakes before the base requirement");
    }

    private static void DerivedClassWithoutAttributeKeepsBaseRequirement()
    {
        var owner = new GameObject("no-attribute");
        owner.AddComponent<NoAttributeDerivedScript>();
        Expect.Equal(1, owner.GetComponents<Camera>().Length, "the base class requirement was added");
        Expect.Equal(1, owner.GetComponents<NoAttributeDerivedScript>().Length, "the script was added");
    }

    private static void CloneHoldsOneDerivedRequirement()
    {
        var owner = new GameObject("two-level-clone-source");
        owner.AddComponent<TwoLevelDerivedScript>();
        var clone = UnityEngine.Object.Instantiate(owner);
        Expect.Equal(1, clone.GetComponents<TwoLevelBase>().Length, "the clone holds one component assignable to the base requirement");
        Expect.That(clone.GetComponent<TwoLevelBase>() is TwoLevelDerived, "the clone's base requirement is the derived component");
        Expect.Equal(1, clone.GetComponents<TwoLevelDerived>().Length, "the clone holds one derived component");
        Expect.Equal(1, clone.GetComponents<TwoLevelDerivedScript>().Length, "the clone holds the script");
    }
}
