using Disunity.Hosting;
using UnityEngine;

/// <summary>Tag comparisons. Old World's UI raycaster asks for Camera.main on every raycast, and Camera.main compares the
/// tag of each enabled camera; each comparison read the tag into a new 1 KB buffer and a new string. A comparison must
/// not allocate, and must answer exactly as comparing the tag string would.</summary>
internal static class TagReadTests
{
    [ManagedTest("tag-reads", Library = LibraryUse.Before, InFullRun = true, Order = 286)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ComparisonsAllocateNothing();
            Console.WriteLine("PASS: tag comparisons and Camera.main allocate nothing");
            ComparisonsMatchTheTag();
            Console.WriteLine("PASS: tag comparisons answer as comparing the tag string");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void ComparisonsAllocateNothing()
    {
        for (var i = 0; i < 3; i++)
        {
            var owner = DisunityHost.CreateGameObject();
            owner.tag = i == 2 ? "MainCamera" : "Untagged";
            owner.AddComponent<Camera>();
        }
        var probe = DisunityHost.CreateGameObject();
        probe.tag = "Player";
        void Compare()
        {
            _ = Camera.main;
            _ = probe.CompareTag("Player");
            _ = probe.CompareTag("Enemy");
            _ = probe.transform.CompareTag("Player");
        }
        for (var i = 0; i < 20; i++) Compare();
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < 1000; i++) Compare();
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Expect.That(allocated < 1024, $"1000 rounds of tag comparisons allocated {allocated} bytes");
        Expect.That(Camera.main is { } main && main.gameObject.tag == "MainCamera", "Camera.main finds the tagged camera");
    }

    private static void ComparisonsMatchTheTag()
    {
        var owner = DisunityHost.CreateGameObject();
        string[] tags = ["Untagged", "Player", "Plâyer", "P", "MainCamera", new string('x', 300)];
        string[] probes = ["Untagged", "Player", "Playe", "Players", "player", "Plâyer", "Player\u0000", "", "P", "MainCamera",
            new string('x', 300), new string('x', 299)];
        foreach (var tag in tags)
        {
            owner.tag = tag;
            foreach (var probe in probes)
            {
                var expected = owner.tag == probe;
                Expect.That(owner.CompareTag(probe) == expected, $"tag {tag.Length} chars compared with {probe.Length} chars: expected {expected}");
            }
        }
    }
}
