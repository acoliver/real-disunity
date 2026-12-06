using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

internal static class ShadowGatherParity
{
    internal static void MatchManagedGather()
    {
        var parent = new GameObject("parent");
        parent.transform.localScale = new Vector3(2, 3, 0.5f);
        parent.transform.localRotation = Quaternion.Euler(23, 43, 11);
        var child = new GameObject("child");
        child.transform.SetParent(parent.transform, false);
        child.transform.localRotation = Quaternion.Euler(15, 5, 45);
        var cube = Cube();
        cube.transform.SetParent(child.transform, false);
        cube.transform.localPosition = new Vector3(1, -2, 3);
        cube.layer = 9;
        Fixtures();
        ExpectParity(3);
        parent.transform.localPosition = new Vector3(12, -4, 9);
        ExpectParity(3);
        parent.SetActive(false);
        ExpectParity(2);
    }

    private static void Fixtures()
    {
        var skin = new GameObject("skin").AddComponent<SkinnedMeshRenderer>();
        skin.sharedMesh = MeshWithBounds();
        skin.localBounds = new Bounds(new Vector3(2, 1, 0), new Vector3(1, 3, 2));
        skin.shadowCastingMode = ShadowCastingMode.Off;
        var sprite = new GameObject("sprite").AddComponent<SpriteRenderer>();
        sprite.sprite = DisunityHost.CreateSprite(7, 8, 8, new Rect(0, 0, 2, 4), new Vector2(0.25f, 0.75f), 2);
        sprite.shadowCastingMode = ShadowCastingMode.TwoSided;
        // ParticleSystemRenderer.bounds is empty even in mesh mode.
        var particles = new GameObject("particles").AddComponent<ParticleSystemRenderer>();
        particles.renderMode = ParticleSystemRenderMode.Mesh;
        particles.mesh = MeshWithBounds();
        Cube().GetComponent<MeshRenderer>()!.enabled = false;
        Object.DestroyImmediate(Cube().GetComponent<MeshRenderer>());
        Object.DestroyImmediate(Cube());
        var inactiveParent = new GameObject("inactive parent");
        Cube().transform.SetParent(inactiveParent.transform, false);
        inactiveParent.SetActive(false);
    }

    private static GameObject Cube() => GameObject.CreatePrimitive(PrimitiveType.Cube);

    private static Mesh MeshWithBounds() => new() { bounds = new Bounds(Vector3.one, new Vector3(2, 1, 3)) };

    private static void ExpectParity(int count)
    {
        var expected = DisunityHost.NativeComponentsOf<Renderer>()
            .Where(renderer => renderer && renderer.enabled && renderer.gameObject.activeInHierarchy)
            .Select(renderer => (Renderer: renderer, Bounds: renderer.bounds))
            .Where(value => value.Bounds.size != Vector3.zero).ToArray();
        var actual = ShadowCasterCache.Get();
        Expect.Equal(count, expected.Length, "managed reference caster count");
        Expect.Equal(expected.Length, actual.Length, "native caster count");
        for (var i = 0; i < count; i++) Match(expected[i], actual[i]);
    }

    private static void Match((Renderer Renderer, Bounds Bounds) expected, DisunityShadowCaster actual)
    {
        var (renderer, bounds) = expected;
        Expect.Equal(renderer.Handle, actual.renderer, "caster identity and order");
        Expect.Equal((uint)renderer.gameObject.layer, actual.layer, "caster layer and order");
        Expect.Equal((uint)renderer.shadowCastingMode, actual.casting_mode, "caster mode and order");
        Expect.Near(bounds.min.x, actual.min_x, "min x");
        Expect.Near(bounds.min.y, actual.min_y, "min y");
        Expect.Near(bounds.min.z, actual.min_z, "min z");
        Expect.Near(bounds.max.x, actual.max_x, "max x");
        Expect.Near(bounds.max.y, actual.max_y, "max y");
        Expect.Near(bounds.max.z, actual.max_z, "max z");
    }

#if DEBUG
    internal static void CountCrossings()
    {
        Cube();
        var one = CallsAfterFrameAdvance();
        for (var i = 1; i < 40; i++) Cube();
        var many = CallsAfterFrameAdvance();
        Console.WriteLine($"Shadow gather: {one} / {many} native calls measured for 1 / 40 renderers");
        Expect.Equal((1, 1), (one, many), "each gather crosses the ABI once, including when the roster grows");
    }

    private static int CallsAfterFrameAdvance()
    {
        DisunityHost.Step(0);
        var calls = 0;
        ShadowCasterCache.OnGatherNativeCall = () => calls++;
        try { _ = ShadowCasterCache.Get(); }
        finally { ShadowCasterCache.OnGatherNativeCall = null; }
        return calls;
    }
#endif
}
