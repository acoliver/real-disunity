using UnityEngine;

/// <summary>What a clone of the particle components owns and what it shares with its source.</summary>
internal static partial class ParticleSystemTests
{
    private sealed class CurveHolder : MonoBehaviour
    {
        public AnimationCurve? held;
    }

    private static void ClonesOwnTheirValues()
    {
        CloneCopiesStoredCurves();
        CloneCopiesStoredGradients();
        CloneCopiesBursts();
        CloneRemapsTheCustomSpace();
        CloneKeepsTheRendererLists();
        CloneKeepsAScriptCurveRotationOrder();
    }

    private static ParticleSystem CloneOf(ParticleSystem system) =>
        UnityEngine.Object.Instantiate(system.gameObject).GetComponent<ParticleSystem>()!;

    private static AnimationCurve StoredCurve(float value)
    {
        var curve = AnimationCurve.Linear(0f, value, 1f, value + 1f);
        curve.preWrapMode = WrapMode.Loop;
        curve.postWrapMode = WrapMode.PingPong;
        curve.rotationOrder = 3;
        return curve;
    }

    /// <summary>A constant that also holds all three curves, which a later mode change reveals.</summary>
    private static ParticleSystem.MinMaxCurve CurvesBehindAConstant() => new(2f)
    {
        curve = StoredCurve(1f),
        curveMin = StoredCurve(3f),
        curveMax = StoredCurve(5f),
    };

    private static AnimationCurve[] Stored(ParticleSystem.MinMaxCurve value)
    {
        value.mode = ParticleSystemCurveMode.Curve;
        var single = value.curve!;
        value.mode = ParticleSystemCurveMode.TwoCurves;
        return [single, value.curveMin!, value.curveMax!];
    }

    private static void ExpectOwnCurves(ParticleSystem.MinMaxCurve source, ParticleSystem.MinMaxCurve copy, string what)
    {
        var (from, to) = (Stored(source), Stored(copy));
        string[] names = ["curve", "curveMin", "curveMax"];
        for (var i = 0; i < names.Length; i++)
        {
            var name = $"{what} {names[i]}";
            Expect.That(!ReferenceEquals(from[i], to[i]), $"the clone's {name} is its own object");
            Expect.That(from[i].Equals(to[i]), $"the clone's {name} has the keys and wrap modes");
            Expect.Equal(3, to[i].rotationOrder, $"the clone's {name} has the rotation order");
            to[i].AddKey(new Keyframe(0.5f, 40f));
            Expect.Equal(2, from[i].length, $"a key added to the clone's {name} stays out of the source");
        }
    }

    private static void CloneCopiesStoredCurves()
    {
        var system = NewSystem();
        var main = system.main;
        main.startSpeed = CurvesBehindAConstant();
        var copy = CloneOf(system);
        Expect.Equal(ParticleSystemCurveMode.Constant, copy.main.startSpeed.mode, "the clone keeps the curve mode");
        ExpectOwnCurves(system.main.startSpeed, copy.main.startSpeed, "startSpeed");
    }

    private static Gradient StoredGradient(Color color)
    {
        var gradient = new Gradient { mode = GradientMode.Fixed, colorSpace = ColorSpace.Linear };
        gradient.SetKeys([new GradientColorKey(color, 0f), new GradientColorKey(Color.white, 1f)],
            [new GradientAlphaKey(0.5f, 0f), new GradientAlphaKey(1f, 1f)]);
        return gradient;
    }

    private static Gradient[] Stored(ParticleSystem.MinMaxGradient value)
    {
        value.mode = ParticleSystemGradientMode.Gradient;
        var single = value.gradient!;
        value.mode = ParticleSystemGradientMode.TwoGradients;
        return [single, value.gradientMin!, value.gradientMax!];
    }

    private static void CloneCopiesStoredGradients()
    {
        var system = NewSystem();
        var main = system.main;
        main.startColor = new ParticleSystem.MinMaxGradient(Color.green)
        {
            gradient = StoredGradient(Color.red),
            gradientMin = StoredGradient(Color.blue),
            gradientMax = StoredGradient(Color.black),
        };
        var copy = CloneOf(system);
        Expect.Equal(ParticleSystemGradientMode.Color, copy.main.startColor.mode, "the clone keeps the gradient mode");
        var (from, to) = (Stored(system.main.startColor), Stored(copy.main.startColor));
        string[] names = ["gradient", "gradientMin", "gradientMax"];
        for (var i = 0; i < names.Length; i++)
        {
            Expect.That(!ReferenceEquals(from[i], to[i]), $"the clone's {names[i]} is its own object");
            Expect.That(from[i].Equals(to[i]), $"the clone's {names[i]} has the keys and modes");
            var kept = from[i].colorKeys[0].color;
            to[i].colorKeys = [new GradientColorKey(Color.yellow, 0f), new GradientColorKey(Color.white, 1f)];
            Expect.That(from[i].colorKeys[0].color == kept, $"keys set on the clone's {names[i]} stay out of the source");
        }
    }

    private static void CloneCopiesBursts()
    {
        var system = NewSystem();
        var emission = system.emission;
        emission.bursts = [new ParticleSystem.Burst(1.5f, CurvesBehindAConstant(), 2, 0.25f, 0.5f)];
        var copy = CloneOf(system);
        var (from, to) = (system.emission.bursts, copy.emission.bursts);
        Expect.That(!ReferenceEquals(from, to), "the clone's burst array is its own");
        Expect.That(to.Length == 1 && to[0].time == 1.5f && to[0].cycleCount == 2 && to[0].repeatInterval == 0.25f
            && to[0].probability == 0.5f, "the clone keeps the burst values");
        ExpectOwnCurves(from[0].count, to[0].count, "burst count");
    }

    private static void CloneRemapsTheCustomSpace()
    {
        var system = NewSystem();
        var inside = new GameObject("space inside").transform;
        inside.SetParent(system.transform, false);
        var main = system.main;
        main.customSimulationSpace = inside;
        var copy = CloneOf(system);
        Expect.That(ReferenceEquals(copy.main.customSimulationSpace, copy.transform.GetChild(0)),
            "a custom space on a child points at the clone's child");
        main.customSimulationSpace = system.transform;
        copy = CloneOf(system);
        Expect.That(ReferenceEquals(copy.main.customSimulationSpace, copy.transform), "a custom space on itself points at the clone");
        var outside = new GameObject("space outside").transform;
        main.customSimulationSpace = outside;
        Expect.That(ReferenceEquals(CloneOf(system).main.customSimulationSpace, outside),
            "a custom space outside the hierarchy is unchanged");
    }

    private static void CloneKeepsTheRendererLists()
    {
        var system = NewSystem();
        var renderer = system.GetComponent<ParticleSystemRenderer>()!;
        var (first, last) = (new Mesh(), new Mesh());
        renderer.meshes = [first, null, last];
        renderer.meshWeights = [0.5f, 0.25f, 0.25f];
        renderer.vertexStreams = [0, 3, 4];
        var copy = CloneOf(system).GetComponent<ParticleSystemRenderer>()!;
        Expect.Equal(3, copy.meshes.Length, "the clone's mesh list keeps its null slot");
        Expect.That(ReferenceEquals(copy.meshes[0], first) && copy.meshes[1] is null && ReferenceEquals(copy.meshes[2], last),
            "the clone shares the meshes in their slots");
        Expect.Sequence(new[] { 0.5f, 0.25f, 0.25f }, copy.meshWeights, "the clone keeps the mesh weights");
        Expect.Sequence(new byte[] { 0, 3, 4 }, copy.vertexStreams, "the clone keeps the vertex streams");
    }

    private static void CloneKeepsAScriptCurveRotationOrder()
    {
        var holder = new GameObject("holder").AddComponent<CurveHolder>();
        holder.held = StoredCurve(1f);
        var copy = UnityEngine.Object.Instantiate(holder);
        Expect.Equal(3, copy.held!.rotationOrder, "a cloned script field curve keeps the rotation order");
    }
}
