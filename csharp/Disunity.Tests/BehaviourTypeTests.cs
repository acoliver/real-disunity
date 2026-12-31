using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Tilemaps;

/// <summary>Camera, Canvas, Collider2D and Tilemap are behaviours, so a game compiled to reach <c>enabled</c>
/// through <see cref="Behaviour"/> reads and writes the component's own native state.</summary>
internal static class BehaviourTypeTests
{
    [ManagedTest("BehaviourTypeTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 180)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var owner = new GameObject("Behaviours");
            Behaviour[] behaviours =
            [
                owner.AddComponent<Camera>(),
                new GameObject("Canvas").AddComponent<Canvas>(),
                new GameObject("Box").AddComponent<BoxCollider2D>(),
                new GameObject("Grid").AddComponent<Tilemap>(),
            ];
            foreach (var behaviour in behaviours) Toggles(behaviour);
            Expect.That(owner.GetComponents<Behaviour>().Single() == behaviours[0], "a camera is found as a Behaviour");
            Expect.That(owner.GetComponents<MonoBehaviour>().Length == 0, "a camera is not a MonoBehaviour");
            Console.WriteLine("PASS: Camera, Canvas, Collider2D and Tilemap are behaviours whose enabled state is native");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    /// <summary>Checks a behaviour on its own active object: it is active only while enabled on an active object, and
    /// its object can gain and lose a child, which asks every script on the parent whether it is active.</summary>
    internal static void ActiveState(Behaviour behaviour)
    {
        var name = behaviour.GetType().Name;
        var owner = behaviour.gameObject;
        Expect.That(behaviour.enabled && behaviour.isActiveAndEnabled, $"{name} starts active and enabled");
        behaviour.enabled = false;
        Expect.That(!behaviour.isActiveAndEnabled, $"a disabled {name} is not active and enabled");
        behaviour.enabled = true;
        owner.SetActive(false);
        Expect.That(behaviour.enabled && !behaviour.isActiveAndEnabled, $"{name} on an inactive object stays enabled but is not active");
        owner.SetActive(true);
        Expect.That(behaviour.isActiveAndEnabled, $"{name} is active again with its object");
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(owner.transform, false);
        Expect.That(child.transform.parent == owner.transform, $"an object with {name} takes a child");
        child.transform.SetParent(null, false);
        Expect.That(child.transform.parent is null, $"an object with {name} gives a child up");
    }

    private static void Toggles(Behaviour behaviour)
    {
        var name = behaviour.GetType().Name;
        Expect.That(behaviour.enabled && behaviour.isActiveAndEnabled, $"{name} starts enabled");
        behaviour.enabled = false;
        Expect.That(!behaviour.enabled && !behaviour.isActiveAndEnabled, $"{name} disables through Behaviour.enabled");
        behaviour.enabled = true;
        Expect.That(behaviour.enabled, $"{name} enables through Behaviour.enabled");
    }
}
