using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

/// <summary>
/// <see cref="DisunityHost.ShadowSources"/> must build exactly what the old LINQ and GetComponent build, in the
/// same order, for every renderer kind and every destroyed state; and it must find a MeshRenderer's MeshFilter
/// without entering the general GetComponent path, which profile 001573 shows as about 300 of the 538 Gather samples.
/// </summary>
internal static class ShadowSourceParity
{
    internal static void MatchOldBuild()
    {
        Cube("with filter");
        CubeNoFilter("no filter");
        var brokenFilter = Cube("filter destroyed");
        Object.DestroyImmediate(brokenFilter.GetComponent<MeshFilter>()!);
        var hiddenCube = Cube("renderer hidden");
        hiddenCube.GetComponent<MeshRenderer>()!.Life = ComponentLife.Hidden;
        var skin = new GameObject("skinned").AddComponent<SkinnedMeshRenderer>();
        skin.sharedMesh = new Mesh { bounds = new Bounds(Vector3.one, new Vector3(2, 1, 3)) };
        skin.localBounds = new Bounds(new Vector3(2, 1, 0), new Vector3(1, 3, 2));
        var sprite = new GameObject("sprite").AddComponent<SpriteRenderer>();
        sprite.sprite = DisunityHost.CreateSprite(7, 8, 8, new Rect(0, 0, 2, 4), new Vector2(0.25f, 0.75f), 2);
        var particles = new GameObject("particles").AddComponent<ParticleSystemRenderer>();
        particles.renderMode = ParticleSystemRenderMode.Mesh;
        particles.mesh = new Mesh { bounds = new Bounds(Vector3.one, Vector3.one) };
        Cube("marked destroyed", markDestroyed: true);
        Match();
        Cube("later cube");
        Match();
    }

    private static GameObject Cube(string name, bool markDestroyed = false)
    {
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.name = name;
        if (markDestroyed) cube.MarkDestroyed();
        return cube;
    }

    private static GameObject CubeNoFilter(string name)
    {
        var owner = new GameObject(name);
        owner.AddComponent<MeshRenderer>();
        return owner;
    }

    // The reference is the build the profile measured: LINQ over the renderer kind, GetComponent per MeshRenderer.
    private static DisunityShadowSource[] Reference() => DisunityHost.NativeComponentsOf<Renderer>()
        .Where(value => !value.gameObject.IsMarkedDestroyed && value.Life < ComponentLife.Hidden)
        .Select(renderer =>
        {
            var source = new DisunityShadowSource { renderer = renderer.Handle };
            switch (renderer)
            {
                case MeshRenderer mesh:
                    source.filter = mesh.GetComponent<MeshFilter>()?.Handle ?? 0;
                    break;
                case SkinnedMeshRenderer skin:
                    source.skin_mesh = skin.sharedMesh?.ShadowMeshId ?? 0;
                    if (skin.ShadowBoundsOverride is { } bounds)
                    {
                        source.has_skin_bounds = 1;
                        (source.center_x, source.center_y, source.center_z) = (bounds.center.x, bounds.center.y, bounds.center.z);
                        (source.extent_x, source.extent_y, source.extent_z) = (bounds.extents.x, bounds.extents.y, bounds.extents.z);
                    }
                    break;
                case SpriteRenderer sprite:
                    source.sprite_mode = sprite.ShadowMode;
                    break;
            }
            return source;
        }).ToArray();

    private static void Match()
    {
        var expected = Reference();
        var actual = DisunityHost.ShadowSources();
        Expect.Equal(expected.Length, actual.Length, "shadow source count");
        for (var i = 0; i < expected.Length; i++) MatchField(expected[i], actual[i], i);
    }

    private static void MatchField(DisunityShadowSource expected, DisunityShadowSource actual, int index)
    {
        var name = $"source {index}";
        Expect.Equal(expected.renderer, actual.renderer, name + " renderer");
        Expect.Equal(expected.filter, actual.filter, name + " filter");
        Expect.Equal(expected.skin_mesh, actual.skin_mesh, name + " skin mesh");
        Expect.Equal(expected.has_skin_bounds, actual.has_skin_bounds, name + " skin bounds flag");
        Expect.Equal(expected.sprite_mode, actual.sprite_mode, name + " sprite mode");
        Expect.Near(expected.center_x, actual.center_x, name + " center x");
        Expect.Near(expected.center_y, actual.center_y, name + " center y");
        Expect.Near(expected.center_z, actual.center_z, name + " center z");
        Expect.Near(expected.extent_x, actual.extent_x, name + " extent x");
        Expect.Near(expected.extent_y, actual.extent_y, name + " extent y");
        Expect.Near(expected.extent_z, actual.extent_z, name + " extent z");
    }

#if DEBUG
    internal static void CountGetComponentCalls()
    {
        for (var i = 0; i < 4; i++) Cube($"counted cube {i}");
        var before = ComponentQueries.FirstLookups;
        _ = DisunityHost.ShadowSources();
        Expect.Equal(0, ComponentQueries.FirstLookups - before, "GetComponent lookups while the shadow sources are built");
    }
#endif
}