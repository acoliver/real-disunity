using System.Text.Json.Nodes;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.TextCore.LowLevel;

/// <summary>Script assets and fonts a player's scene plan holds: a scene script's field names the asset, which
/// is enabled before the scene's scripts, after its fields are bound and every asset of the scene exists, holds its
/// own fields and the font it names, and may name assets that name it back.</summary>
internal static class PlayerSceneAssetTests
{
    public sealed class Settings : ScriptableObject
    {
        public static Settings? Instance;
        public int count = 0;
        public Settings? next = null;
        public Font? face = null;
        public int countAtEnable = -1;
        public bool nextExistedAtEnable;
        public int enables;
        private void OnEnable() { Instance = this; countAtEnable = count; nextExistedAtEnable = next != null; enables++; }
    }

    public sealed class Holder : MonoBehaviour
    {
        public static Holder? Seen;
        public Settings? settings = null;
        public Settings? again = null;
        public Settings? instanceAtEnable;
        private void OnEnable() { Seen = this; instanceAtEnable = Settings.Instance; }
    }

    [ManagedTest("PlayerSceneAssetTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 53)]

    public static void Run()
    {
        var directory = Directory.CreateTempSubdirectory("disunity-scene-assets-");
        try
        {
            var font = Path.Combine(directory.FullName, "fonts.bin");
            var bytes = SyntheticFont.Bytes();
            File.WriteAllBytes(font, [7, 7, .. bytes, 9]);
            DisunityHost.LoadWorld();
            try
            {
                var assembly = typeof(PlayerSceneAssetTests).Assembly;
                var scene = DisunityHost.LoadScene(ScenePlan(font, bytes.Length), new SceneLoadOptions(assembly, _ => []) { Assemblies = _ => assembly });
                try { SceneHoldsTheAssets(); }
                finally { scene.Dispose(); }
            }
            finally { DisunityHost.UnloadWorld(); }
            VerifyMappedPlayerFont(font, bytes);
            VerifyEmbeddedPlayerFontWins(font, bytes);
            VerifyUnmatchedPlayerFont(font);
        }
        finally { directory.Delete(recursive: true); }
    }

    private static void VerifyMappedPlayerFont(string path, byte[] bytes)
    {
        var assembly = typeof(PlayerSceneAssetTests).Assembly;
        DisunityHost.LoadWorld();
        try
        {
            var options = new SceneLoadOptions(assembly, _ => [])
            {
                Assemblies = _ => assembly,
                PlayerFontBytes = name => name == "Sans" ? bytes : null,
            };
            using var scene = DisunityHost.LoadScene(ScenePlan(path, 0), options);
            Expect.That(Settings.Instance!.face!.GetCharacterInfo('A', out _),
                "an exact-name mapped font supplies a zero-length player's font asset");
            Expect.Equal("Sans", Settings.Instance.face.name, "the mapped font keeps the plan's identity");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void VerifyEmbeddedPlayerFontWins(string path, byte[] bytes)
    {
        File.WriteAllBytes(path, [7, 7, .. bytes, 9]);
        var assembly = typeof(PlayerSceneAssetTests).Assembly;
        DisunityHost.LoadWorld();
        try
        {
            var options = new SceneLoadOptions(assembly, _ => [])
            {
                Assemblies = _ => assembly,
                PlayerFontBytes = _ => [0],
            };
            using var scene = DisunityHost.LoadScene(ScenePlan(path, bytes.Length), options);
            Expect.That(Settings.Instance!.face!.GetCharacterInfo('A', out _),
                "the embedded font range remains authoritative over a mapped file");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void VerifyUnmatchedPlayerFont(string path)
    {
        var assembly = typeof(PlayerSceneAssetTests).Assembly;
        DisunityHost.LoadWorld();
        try
        {
            using var scene = DisunityHost.LoadScene(ScenePlan(path, 0),
                new SceneLoadOptions(assembly, _ => []) { Assemblies = _ => assembly, PlayerFontBytes = _ => null });
            Expect.That(!Settings.Instance!.face!.GetCharacterInfo('A', out _),
                "an unmatched empty player font remains undrawable");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void SceneHoldsTheAssets()
    {
        var holder = Holder.Seen!;
        var first = holder.settings!;
        Expect.That(first is { count: 1, name: "first" } && ReferenceEquals(holder.again, first), "a scene script holds the planned asset, two references to it being one object");
        Expect.That(first.next is { count: 2, name: "second" } && ReferenceEquals(first.next.next, first), "assets that name each other are built once each");
        Expect.That(ReferenceEquals(Settings.Instance, first.next) && ReferenceEquals(holder.instanceAtEnable, first.next), "the assets are enabled before the scene's scripts");
        Expect.That(first.face is { name: "Sans" } && ReferenceEquals(first.face, first.next!.face), "a font the assets name is one object");
        var second = first.next!;
        Expect.That(first.countAtEnable == 1 && second.countAtEnable == 2, "each asset's fields are bound before its OnEnable");
        Expect.That(first.enables == 1 && second.enables == 1, $"each asset is enabled once: {first.enables} and {second.enables}");
        Expect.That(first.nextExistedAtEnable && second.nextExistedAtEnable,
            "every asset of the scene exists before the first one is enabled, so one enabled first sees the other");
        Expect.Equal(FontEngineError.Success, FontEngine.LoadFontFace(first.face!, 40), "a face loads from the font's range of the data file");
        Console.WriteLine("PASS: a player scene plan builds the script assets and fonts its scripts reference");
    }

    private static JsonObject Settings_(string name, int count, int next) => new()
    {
        ["type"] = "Script", ["script"] = "", ["class"] = "PlayerSceneAssetTests/Settings", ["assembly"] = typeof(PlayerSceneAssetTests).Assembly.GetName().Name,
        ["name"] = name, ["fields"] = new JsonObject
        {
            ["count"] = count.ToString(), ["next"] = new JsonObject { ["$asset"] = next }, ["face"] = new JsonObject { ["$asset"] = 2 },
        },
    };

    private static string ScenePlan(string fontFile, int fontLength) => new JsonObject
    {
        ["scene"] = "level0", ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(), ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(),
        ["differences"] = new JsonArray(),
        ["assets"] = new JsonArray
        {
            Settings_("first", 1, 1), Settings_("second", 2, 0),
            new JsonObject { ["type"] = "Font", ["name"] = "Sans", ["file"] = fontFile, ["offset"] = 2, ["length"] = fontLength },
        },
        ["objects"] = new JsonArray
        {
            new JsonObject
            {
                ["name"] = "A", ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = false,
                ["position"] = new JsonArray(0, 0, 0), ["rotation"] = new JsonArray(0, 0, 0, 1), ["scale"] = new JsonArray(1, 1, 1), ["rect"] = null,
                ["components"] = new JsonArray
                {
                    new JsonObject
                    {
                        ["type"] = "Script", ["class"] = "PlayerSceneAssetTests/Holder", ["assembly"] = typeof(PlayerSceneAssetTests).Assembly.GetName().Name,
                        ["enabled"] = true,
                        ["fields"] = new JsonObject { ["settings"] = new JsonObject { ["$asset"] = 0 }, ["again"] = new JsonObject { ["$asset"] = 0 } },
                    },
                },
            },
        },
    }.ToJsonString();
}
