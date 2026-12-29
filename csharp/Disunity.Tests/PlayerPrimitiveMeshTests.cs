using System.Text.Json.Nodes;
using Disunity.Hosting;
using UnityEngine;

/// <summary>Built-in meshes a plan names by shape: a scene's filter, a prefab's filter and <c>GameObject.CreatePrimitive</c>
/// share one mesh with typed resource loads. Unsupported plan shapes fail the load.</summary>
internal static class PlayerPrimitiveMeshTests
{
    private static readonly PrimitiveType[] Shapes = [PrimitiveType.Quad, PrimitiveType.Cube, PrimitiveType.Sphere, PrimitiveType.Plane];

    private static SceneLoadOptions Options => new(typeof(PlayerPrimitiveMeshTests).Assembly, _ => []);

    [ManagedTest("PlayerPrimitiveMeshTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 286)]
    public static void Run()
    {
        PlanHarness.WithPlan(WritePlan, () =>
        {
            ScenePrefabAndCreatedObjectsShareTheMesh();
            AnUnknownShapeFailsTheLoad();
        });
        Console.WriteLine("PASS: a plan's built-in meshes are the shared CreatePrimitive meshes");
    }

    private static void ScenePrefabAndCreatedObjectsShareTheMesh()
    {
        var names = Shapes.Select(shape => shape.ToString()).ToArray();
        using var loaded = DisunityHost.LoadScene(Scene(names, template: false).ToJsonString(), Options);
        for (var i = 0; i < Shapes.Length; i++)
        {
            var shared = GameObject.CreatePrimitive(Shapes[i]).GetComponent<MeshFilter>()!.sharedMesh;
            Expect.That(shared is not null, $"{Shapes[i]}: CreatePrimitive has a mesh");
            Expect.That(ReferenceEquals(shared, loaded.Objects[i].GetComponent<MeshFilter>()!.sharedMesh), $"{Shapes[i]}: the scene's filter shares it");
            var name = names[i].ToLowerInvariant();
            var path = $"meshes/{name}";
            if (i == 0)
                Expect.That(ReferenceEquals(shared, Resources.Load<Mesh>(path)),
                    $"{Shapes[i]}: the cold named mesh is the CreatePrimitive mesh");
            var prefab = Resources.Load<GameObject>($"prefabs/{name}")!;
            Expect.That(ReferenceEquals(shared, prefab.GetComponent<MeshFilter>()!.sharedMesh), $"{Shapes[i]}: the prefab's filter shares it");
            var mesh = Resources.Load<Mesh>(path);
            Expect.That(ReferenceEquals(shared, mesh), $"{Shapes[i]}: the named mesh is shared");
            Expect.That(ReferenceEquals(mesh, Resources.Load<Mesh>(path)), $"{Shapes[i]}: a repeated load shares it");
            Expect.That(Resources.Load<Texture2D>(path) is null, $"{Shapes[i]}: the mesh is not a texture");
        }

        Expect.That(Resources.Load<Texture2D>("meshes/torus") is null, "the unsupported named mesh is not a texture");
        var unsupported = Expect.Catch<SceneLoadException>(() => Resources.Load<Mesh>("meshes/torus"),
            "the named unsupported mesh exists and is rejected during construction");
        var expected = "built-in mesh 'Torus' is not supported in a player plan";
        Expect.That(string.Equals(unsupported.Message, expected, StringComparison.Ordinal),
            $"expected '{expected}', got '{unsupported.Message}'");
    }

    private static void AnUnknownShapeFailsTheLoad()
    {
        foreach (var shape in new[] { "Torus", "3", "Capsule", "Cylinder", "cube", "10202", " Cube " })
        {
            var plan = Scene(["Cube", shape], template: false).ToJsonString();
            var failure = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(plan, Options),
                $"the plan rejects '{shape}' after a valid Cube");
            var expected = $"built-in mesh '{shape}' is not supported in a player plan";
            Expect.That(string.Equals(failure.Message, expected, StringComparison.Ordinal),
                $"expected '{expected}', got '{failure.Message}'");
        }

        var numeric = Scene(["Cube", "Quad"], template: false);
        numeric["assets"]![1]!["shape"] = 3;
        var malformed = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(numeric.ToJsonString(), Options),
            "a JSON number cannot stand for a shape name");
        Expect.That(malformed.InnerException is InvalidOperationException, "the shape field must be a JSON string");
    }

    private static JsonObject Shape(string name) => new() { ["type"] = "PrimitiveMesh", ["shape"] = name };

    private static JsonArray Floats(params float[] values) => new(values.Select(v => (JsonNode)JsonValue.Create(v)!).ToArray());

    private static JsonNode Filtered(string name, int mesh, bool template) => new JsonObject
    {
        ["name"] = name, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = template,
        ["position"] = Floats(0, 0, 0), ["rotation"] = Floats(0, 0, 0, 1), ["scale"] = Floats(1, 1, 1), ["rect"] = null,
        ["components"] = new JsonArray(new JsonObject { ["type"] = "MeshFilter", ["mesh"] = mesh }),
    };

    private static JsonObject Plan(JsonArray assets, JsonArray objects) => new()
    {
        ["scene"] = "level0", ["assets"] = assets, ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(),
        ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(), ["differences"] = new JsonArray(), ["objects"] = objects,
    };

    private static JsonObject Scene(string[] shapes, bool template) => Plan(
        new JsonArray(shapes.Select(shape => (JsonNode)Shape(shape)).ToArray()),
        new JsonArray(shapes.Select((shape, i) => Filtered(shape, i, template)).ToArray()));

    /// <summary>One prefab per shape. Its filter names the shape's asset, which follows the prefabs.</summary>
    private static string WritePlan(string directory)
    {
        var (entries, assets) = (new JsonArray(), new JsonArray());
        for (var i = 0; i < Shapes.Length; i++)
        {
            var name = Shapes[i].ToString();
            var prefab = Plan(new JsonArray(), new JsonArray(Filtered(name, Shapes.Length + i, template: true)));
            File.WriteAllText(Path.Combine(directory, $"{name}.json"), prefab.ToJsonString());
            entries.Add(new JsonObject { ["path"] = $"prefabs/{name.ToLowerInvariant()}", ["class"] = "GameObject", ["asset"] = i });
            assets.Add(new JsonObject { ["type"] = "Prefab", ["name"] = name, ["plan"] = $"{name}.json" });
        }
        foreach (var shape in Shapes)
        {
            var name = shape.ToString();
            entries.Add(new JsonObject { ["path"] = $"meshes/{name.ToLowerInvariant()}", ["class"] = "Mesh", ["asset"] = assets.Count });
            assets.Add(Shape(name));
        }
        entries.Add(new JsonObject { ["path"] = "meshes/torus", ["class"] = "Mesh", ["asset"] = assets.Count });
        assets.Add(Shape("Torus"));
        return PlanHarness.WriteJson(directory, entries, assets);
    }
}
