using UnityEngine;

/// <summary>Where each emission shape puts particles and which way they go, and the sizes of a particle. A system
/// born here has start speed 1, so a particle's velocity is its direction.</summary>
internal static partial class ParticleSimulationTests
{
    private static void RunShapeTests()
    {
        Action[] sizes = [ASizeAndAColourAreSetApart, SizeOverLifetimeFollowsSeparateAxes];
        Action[] shapes =
        [
            EveryShapeSpreadsUnitDirections, ABoxAndARectangleEmitForwardFromInside, ASphereAndAHemisphereEmitOutward,
            ACircleEmitsOutwardInItsArc, AConeLeansWithTheDistanceFromItsCentre, AConeVolumeReachesPastItsBase,
            ADonutLeavesItsHoleEmpty, ABoxShellAndItsEdgesEmitFromTheSurface, ASingleSidedEdgeEmitsUp,
            TheRadiusThicknessEmitsFromTheRim, PointsSpreadEvenlyOverAreaAndVolume, ARadiusOfZeroGivesDirectionsOfTheShape,
            AShapeIsScaledRotatedAndMoved, ScaleLeavesTheDirection, AScaleOfZeroStaysFinite,
            AnUnsimulatedShapeEmitsForwardAndIsLoggedOnce, BoxThicknessIsLoggedOnce, AShapeThatIsOffEmitsAtTheOrigin,
            ShapesDrawFromTheSystemsGenerator,
        ];
        InWorlds(sizes);
        Console.WriteLine("PASS: a particle's size and colour are set apart and size over lifetime follows separate axes");
        InWorlds(shapes);
        Console.WriteLine("PASS: the emission shapes place particles and give their directions");
    }

    private static ParticleSystem Shaped(ParticleSystemShapeType type, Action<ParticleSystem.ShapeModule>? set = null)
    {
        var system = NewSystem(0f, 10f);
        var (main, shape) = (system.main, system.shape);
        main.startSpeed = 1f;
        shape.enabled = true;
        shape.shapeType = type;
        set?.Invoke(shape);
        return system;
    }

    private static ParticleSystem.Particle[] Born(ParticleSystemShapeType type, Action<ParticleSystem.ShapeModule>? set = null)
    {
        var system = Shaped(type, set);
        system.Emit(400);
        return Particles(system);
    }

    private static void ExpectEach(ParticleSystem.Particle[] particles, Func<Vector3, Vector3, bool> fits, string message)
    {
        Expect.Equal(400, particles.Length, $"{message}: the particles are born");
        foreach (var particle in particles)
        {
            var (point, direction) = (particle.position, particle.velocity);
            Expect.That(fits(point, direction), $"{message}: point ({point.x}, {point.y}, {point.z}), direction ({direction.x}, {direction.y}, {direction.z})");
        }
    }

    private static bool Close(Vector3 first, Vector3 second) => (first - second).magnitude < 1e-3f;

    private static bool IsUnit(Vector3 direction) => MathF.Abs(direction.magnitude - 1f) < 1e-4f;

    private static bool IsFinite(Vector3 value) => float.IsFinite(value.x) && float.IsFinite(value.y) && float.IsFinite(value.z);

    /// <summary>True when the direction runs from <paramref name="from"/> through the point. A point too near to
    /// tell takes any direction.</summary>
    private static bool Outward(Vector3 from, Vector3 point, Vector3 direction) =>
        (point - from).magnitude < 0.01f || Close((point - from).normalized, direction);

    /// <summary>The direction of a cone of <paramref name="angle"/> degrees at a point of its base.</summary>
    private static Vector3 Leaning(Vector3 point, float radius, float angle)
    {
        var lean = angle * Mathf.Deg2Rad * point.magnitude / radius;
        return point.normalized * MathF.Sin(lean) + Vector3.forward * MathF.Cos(lean);
    }

    private static void ASizeAndAColourAreSetApart()
    {
        var coloured = new ParticleSystem.Particle { startColor = Color.red };
        Expect.That(coloured.startSize3D == Vector3.one, $"setting only the colour leaves size 1, got {coloured.startSize3D}");
        var sized = new ParticleSystem.Particle { startSize = 3f };
        Expect.Equal(new Color32(255, 255, 255, 255), sized.startColor, "setting only the size leaves the colour white");
        var fresh = new ParticleSystem.Particle();
        Expect.That(fresh.startSize3D == Vector3.one, "a new particle reads size 1");
        Expect.Equal(new Color32(255, 255, 255, 255), fresh.startColor, "a new particle reads white");
    }

    private static void SizeOverLifetimeFollowsSeparateAxes()
    {
        var system = NewSystem(0f, 10f);
        var size = system.sizeOverLifetime;
        size.enabled = true;
        size.size = 2f;
        size.sizeY = 3f;
        size.sizeZ = 4f;
        var particle = new ParticleSystem.Particle { startSize3D = new Vector3(1f, 2f, 3f), randomSeed = 500 };
        var uniform = particle.GetCurrentSize3D(system);
        Expect.That(uniform == new Vector3(2f, 4f, 6f), $"one curve scales every axis, got {uniform}");
        size.separateAxes = true;
        var separate = particle.GetCurrentSize3D(system);
        Expect.That(separate == new Vector3(2f, 6f, 12f), $"separate axes take their own curves, got {separate}");

        size.size = new ParticleSystem.MinMaxCurve(0f, 1f);
        size.sizeY = new ParticleSystem.MinMaxCurve(0f, 2f);
        size.sizeZ = new ParticleSystem.MinMaxCurve(0f, 4f);
        particle.startSize = 1f;
        var mixed = particle.GetCurrentSize3D(system);
        Expect.That(mixed.x > 0.4f && mixed.x < 0.6f, $"the particle's factor picks between the constants, got {mixed.x}");
        Expect.Near(2f * mixed.x, mixed.y, "the y axis uses the factor of x");
        Expect.Near(4f * mixed.x, mixed.z, "the z axis uses the factor of x");
    }

    private static void EveryShapeSpreadsUnitDirections()
    {
        ParticleSystemShapeType[] types =
        [
            ParticleSystemShapeType.Box, ParticleSystemShapeType.Cone, ParticleSystemShapeType.Circle,
            ParticleSystemShapeType.Sphere, ParticleSystemShapeType.Rectangle, ParticleSystemShapeType.Hemisphere,
            ParticleSystemShapeType.ConeVolume, ParticleSystemShapeType.Donut, ParticleSystemShapeType.BoxShell,
            ParticleSystemShapeType.BoxEdge, ParticleSystemShapeType.SingleSidedEdge,
        ];
        foreach (var type in types)
        {
            var particles = Born(type);
            ExpectEach(particles, (_, direction) => IsUnit(direction), $"{type} directions have length 1");
            var places = particles.Select(p => (p.position.x, p.position.y, p.position.z)).Distinct().Count();
            Expect.That(places > 300, $"{type} points are not all in one place, got {places} places");
        }
    }

    private static void ABoxAndARectangleEmitForwardFromInside()
    {
        var box = Born(ParticleSystemShapeType.Box);
        ExpectEach(box, (p, d) => MathF.Max(MathF.Max(MathF.Abs(p.x), MathF.Abs(p.y)), MathF.Abs(p.z)) <= 0.5f &&
            Close(d, Vector3.forward), "a box emits forward from inside the unit cube");
        Expect.That(box.Min(p => p.position.z) < -0.4f && box.Max(p => p.position.z) > 0.4f, "a box fills its depth");
        var rectangle = Born(ParticleSystemShapeType.Rectangle);
        ExpectEach(rectangle, (p, d) => MathF.Abs(p.x) <= 0.5f && MathF.Abs(p.y) <= 0.5f && p.z == 0f &&
            Close(d, Vector3.forward), "a rectangle emits forward from the unit square");
        Expect.That(rectangle.Min(p => p.position.x) < -0.4f && rectangle.Max(p => p.position.y) > 0.4f, "a rectangle fills its square");
    }

    private static void ASphereAndAHemisphereEmitOutward()
    {
        var sphere = Born(ParticleSystemShapeType.Sphere, shape => shape.radius = 2f);
        ExpectEach(sphere, (p, d) => p.magnitude <= 2.001f && Outward(Vector3.zero, p, d), "a sphere emits outward from its ball");
        Expect.That(sphere.Any(p => p.position.z < -0.5f) && sphere.Any(p => p.position.z > 0.5f), "a sphere fills both halves");
        var hemisphere = Born(ParticleSystemShapeType.Hemisphere, shape => shape.radius = 2f);
        ExpectEach(hemisphere, (p, d) => p.magnitude <= 2.001f && p.z >= 0f && Outward(Vector3.zero, p, d),
            "a hemisphere emits outward from the half with z of 0 or more");
        Expect.That(hemisphere.Any(p => p.position.z > 1f), "a hemisphere reaches along z");
    }

    private static void ACircleEmitsOutwardInItsArc()
    {
        var circle = Born(ParticleSystemShapeType.Circle, shape => shape.radius = 2f);
        ExpectEach(circle, (p, d) => p.magnitude <= 2.001f && p.z == 0f && MathF.Abs(d.z) < 1e-4f && Outward(Vector3.zero, p, d),
            "a circle emits outward in its plane");
        Expect.That(circle.Any(p => p.position.x < -0.5f) && circle.Any(p => p.position.y < -0.5f), "a whole circle goes all round");
        var quarter = Born(ParticleSystemShapeType.Circle, shape => shape.arc = 90f);
        ExpectEach(quarter, (p, d) => p.x >= 0f && p.y >= 0f && d.x >= 0f && d.y >= 0f, "an arc of 90 is the quarter from +x to +y");
        var angles = quarter.Select(p => MathF.Atan2(p.velocity.y, p.velocity.x) * Mathf.Rad2Deg).ToArray();
        Expect.That(angles.Min() < 10f && angles.Max() > 80f, $"an arc of 90 is filled, got {angles.Min()} to {angles.Max()}");
    }

    private static void AConeLeansWithTheDistanceFromItsCentre()
    {
        var cone = Born(ParticleSystemShapeType.Cone, shape =>
        {
            shape.radius = 2f;
            shape.angle = 30f;
        });
        ExpectEach(cone, (p, d) => p.magnitude <= 2.001f && p.z == 0f && Close(d, Leaning(p, 2f, 30f)),
            "a cone's direction leans by its angle times the distance over the radius");
        var quarter = Born(ParticleSystemShapeType.Cone, shape => shape.arc = 90f);
        ExpectEach(quarter, (p, _) => p.x >= 0f && p.y >= 0f, "a cone's base keeps to its arc");
    }

    private static void AConeVolumeReachesPastItsBase()
    {
        var particles = Born(ParticleSystemShapeType.ConeVolume, shape =>
        {
            shape.radius = 1f;
            shape.angle = 25f;
            shape.length = 5f;
        });
        ExpectEach(particles, (p, d) =>
        {
            var along = p.z / d.z;
            var start = p - d * along;
            return along >= 0f && along <= 5.001f && start.magnitude <= 1.001f && Close(d, Leaning(start, 1f, 25f));
        }, "a cone volume point lies along its base point's direction");
        var far = particles.Max(p => p.position.z);
        Expect.That(far > 3f, $"a cone volume reaches past its base, got {far}");
    }

    private static Vector3 RingPoint(Vector3 point, float radius) => new Vector3(point.x, point.y, 0f).normalized * radius;

    private static void ADonutLeavesItsHoleEmpty()
    {
        var donut = Born(ParticleSystemShapeType.Donut, shape =>
        {
            shape.radius = 2f;
            shape.donutRadius = 0.5f;
        });
        ExpectEach(donut, (p, d) => (p - RingPoint(p, 2f)).magnitude <= 0.501f && Outward(RingPoint(p, 2f), p, d),
            "a donut emits out of its tube");
        ExpectEach(donut, (p, _) => MathF.Sqrt(p.x * p.x + p.y * p.y) >= 1.499f, "a donut leaves its hole empty");
        Expect.That(donut.Any(p => p.position.z > 0.3f) && donut.Any(p => p.position.z < -0.3f), "a donut fills its tube");
        var rim = Born(ParticleSystemShapeType.Donut, shape =>
        {
            shape.radius = 2f;
            shape.donutRadius = 0.5f;
            shape.radiusThickness = 0f;
            shape.arc = 90f;
        });
        ExpectEach(rim, (p, _) => MathF.Abs((p - RingPoint(p, 2f)).magnitude - 0.5f) < 1e-3f && p.x >= -1e-4f && p.y >= -1e-4f,
            "a donut without thickness emits from its tube's surface, within its arc");
    }

    /// <summary>How many of the point's coordinates are at half a unit from the centre.</summary>
    private static int Sides(Vector3 point) =>
        new[] { point.x, point.y, point.z }.Count(value => MathF.Abs(MathF.Abs(value) - 0.5f) < 1e-4f);

    private static bool InCube(Vector3 point) =>
        MathF.Abs(point.x) <= 0.5001f && MathF.Abs(point.y) <= 0.5001f && MathF.Abs(point.z) <= 0.5001f;

    private static void ABoxShellAndItsEdgesEmitFromTheSurface()
    {
        var shell = Born(ParticleSystemShapeType.BoxShell);
        ExpectEach(shell, (p, d) => InCube(p) && Sides(p) >= 1 && Close(d, Vector3.forward), "a box shell emits forward from the surface");
        foreach (var axis in new[] { 0, 1, 2 })
        {
            Expect.That(shell.Any(p => p.position[axis] == -0.5f) && shell.Any(p => p.position[axis] == 0.5f), $"a box shell has both faces of axis {axis}");
        }
        var edges = Born(ParticleSystemShapeType.BoxEdge);
        ExpectEach(edges, (p, d) => InCube(p) && Sides(p) >= 2 && Close(d, Vector3.forward), "box edge points have two coordinates at half a unit");
        var places = edges.Where(p => Sides(p.position) == 2).Select(EdgeOf).Distinct().Count();
        Expect.Equal(12, places, "a box's twelve edges all emit");
    }

    private static (int, float, float, float) EdgeOf(ParticleSystem.Particle particle)
    {
        var point = particle.position;
        var axis = MathF.Abs(point.x) < 0.4999f ? 0 : MathF.Abs(point.y) < 0.4999f ? 1 : 2;
        point[axis] = 0f;
        return (axis, point.x, point.y, point.z);
    }

    private static void ASingleSidedEdgeEmitsUp()
    {
        var edge = Born(ParticleSystemShapeType.SingleSidedEdge, shape => shape.radius = 2f);
        ExpectEach(edge, (p, d) => MathF.Abs(p.x) <= 2f && p.y == 0f && p.z == 0f && Close(d, Vector3.up),
            "a single-sided edge emits up from the x axis");
        Expect.That(edge.Min(p => p.position.x) < -1.5f && edge.Max(p => p.position.x) > 1.5f, "a single-sided edge runs from -radius to radius");
    }

    private static void TheRadiusThicknessEmitsFromTheRim()
    {
        ParticleSystemShapeType[] types =
            [ParticleSystemShapeType.Circle, ParticleSystemShapeType.Sphere, ParticleSystemShapeType.Hemisphere, ParticleSystemShapeType.Cone];
        foreach (var type in types)
        {
            var rim = Born(type, shape =>
            {
                shape.radius = 2f;
                shape.radiusThickness = 0f;
            });
            ExpectEach(rim, (p, _) => MathF.Abs(p.magnitude - 2f) < 1e-3f, $"{type} without thickness emits from the rim");
            var half = Born(type, shape =>
            {
                shape.radius = 2f;
                shape.radiusThickness = 0.5f;
            });
            ExpectEach(half, (p, _) => p.magnitude >= 0.999f && p.magnitude <= 2.001f, $"{type} of thickness 0.5 emits from the outer half");
            Expect.That(half.Any(p => p.position.magnitude < 1.4f), $"{type} of thickness 0.5 reaches inward");
        }
    }

    private static void PointsSpreadEvenlyOverAreaAndVolume()
    {
        var disc = Born(ParticleSystemShapeType.Circle).Count(p => p.position.magnitude < 0.5f);
        Expect.That(disc > 60 && disc < 140, $"a quarter of a disc's points lie within half its radius, got {disc} of 400");
        var ball = Born(ParticleSystemShapeType.Sphere).Count(p => p.position.magnitude < 0.5f);
        Expect.That(ball > 20 && ball < 85, $"an eighth of a ball's points lie within half its radius, got {ball} of 400");
    }

    private static void ARadiusOfZeroGivesDirectionsOfTheShape()
    {
        var shapes = new (ParticleSystemShapeType Type, Func<Vector3, bool> Fits)[]
        {
            (ParticleSystemShapeType.Sphere, _ => true),
            (ParticleSystemShapeType.Hemisphere, d => d.z >= 0f),
            (ParticleSystemShapeType.Circle, d => MathF.Abs(d.z) < 1e-4f),
            (ParticleSystemShapeType.Cone, d => d.z >= MathF.Cos(25.01f * Mathf.Deg2Rad)),
        };
        foreach (var (type, fits) in shapes)
        {
            var particles = Born(type, shape => shape.radius = 0f);
            ExpectEach(particles, (p, d) => p.magnitude == 0f && IsUnit(d) && fits(d), $"{type} of radius 0 has directions of the shape");
            var directions = particles.Select(p => (p.velocity.x, p.velocity.y, p.velocity.z)).Distinct().Count();
            Expect.That(directions > 300, $"{type} of radius 0 has random directions, got {directions}");
        }
    }

    private static void AShapeIsScaledRotatedAndMoved()
    {
        var particles = Born(ParticleSystemShapeType.Box, shape =>
        {
            shape.scale = new Vector3(2f, 4f, 6f);
            shape.rotation = new Vector3(0f, 90f, 0f);
            shape.position = new Vector3(10f, 0f, 0f);
        });
        ExpectEach(particles, (p, d) => MathF.Abs(p.x - 10f) <= 3.001f && MathF.Abs(p.y) <= 2.001f && MathF.Abs(p.z) <= 1.001f &&
            Close(d, Vector3.right), "a box is scaled, then turned about y, then moved");
        Expect.That(particles.Any(p => MathF.Abs(p.position.x - 10f) > 2f), "the scaled depth lies along x after the turn");
        Expect.That(particles.Any(p => MathF.Abs(p.position.y) > 1.5f), "the scaled height is filled");
    }

    private static void ScaleLeavesTheDirection()
    {
        var particles = Born(ParticleSystemShapeType.Circle, shape =>
        {
            shape.scale = new Vector3(3f, 1f, 1f);
            shape.position = new Vector3(0f, 0f, 5f);
        });
        ExpectEach(particles, (p, d) => p.z == 5f && Outward(Vector3.zero, new Vector3(p.x / 3f, p.y, 0f), d),
            "scale stretches the point and leaves the direction");
        Expect.That(particles.Any(p => MathF.Abs(p.position.x) > 2f), "the circle is stretched along x");
    }

    private static void AScaleOfZeroStaysFinite()
    {
        var flat = Born(ParticleSystemShapeType.Box, shape => shape.scale = new Vector3(2f, 0f, 0f));
        ExpectEach(flat, (p, d) => IsFinite(p) && MathF.Abs(p.x) <= 1f && p.y == 0f && p.z == 0f && Close(d, Vector3.forward),
            "a box flat on two axes emits forward from a line");
        var none = Born(ParticleSystemShapeType.Sphere, shape => shape.scale = Vector3.zero);
        ExpectEach(none, (p, d) => p.magnitude == 0f && IsUnit(d), "a sphere of scale 0 keeps its directions");
    }

    private static void AnUnsimulatedShapeEmitsForwardAndIsLoggedOnce()
    {
        var system = Shaped(ParticleSystemShapeType.Mesh, shape =>
        {
            shape.position = new Vector3(1f, 2f, 3f);
            shape.rotation = new Vector3(0f, 90f, 0f);
        });
        var warnings = AnimationTests.Warnings(() =>
        {
            system.Emit(200);
            system.Emit(200);
        });
        ExpectEach(Particles(system), (p, d) => Close(p, new Vector3(1f, 2f, 3f)) && Close(d, Vector3.right),
            "an unsimulated shape emits at its position along its forward axis");
        Expect.Equal(1, warnings.Count(w => w.Contains("shape type Mesh")), "an unsimulated shape is logged once with its type");
    }

    private static void BoxThicknessIsLoggedOnce()
    {
        foreach (var type in new[] { ParticleSystemShapeType.BoxShell, ParticleSystemShapeType.BoxEdge })
        {
            var thick = Shaped(type, shape => shape.boxThickness = new Vector3(0.2f, 0f, 0f));
            var warnings = AnimationTests.Warnings(() =>
            {
                thick.Emit(3);
                thick.Emit(3);
            });
            Expect.Equal(1, warnings.Count(w => w.Contains("box thickness")), $"{type} with a box thickness logs it once");
            var thin = Shaped(type);
            var quiet = AnimationTests.Warnings(() => thin.Emit(3));
            Expect.Equal(0, quiet.Count, $"{type} without a box thickness logs nothing");
        }
        var box = Shaped(ParticleSystemShapeType.Box, shape => shape.boxThickness = Vector3.one);
        var none = AnimationTests.Warnings(() => box.Emit(3));
        Expect.Equal(0, none.Count, "a box logs no box thickness");
    }

    private static void AShapeThatIsOffEmitsAtTheOrigin()
    {
        var particles = Born(ParticleSystemShapeType.Sphere, shape =>
        {
            shape.position = new Vector3(1f, 2f, 3f);
            shape.rotation = new Vector3(0f, 90f, 0f);
            shape.enabled = false;
        });
        ExpectEach(particles, (p, d) => p.magnitude == 0f && Close(d, Vector3.forward), "a shape that is off emits forward at the origin");
    }

    private static void ShapesDrawFromTheSystemsGenerator()
    {
        UnityEngine.Random.InitState(42);
        float[] expected = [UnityEngine.Random.value, UnityEngine.Random.value];
        UnityEngine.Random.InitState(42);
        var first = PlacesAndDirections(Born(ParticleSystemShapeType.ConeVolume));
        float[] actual = [UnityEngine.Random.value, UnityEngine.Random.value];
        Expect.Sequence(expected, actual, "a shape leaves the UnityEngine.Random sequence");
        Expect.Sequence(first, PlacesAndDirections(Born(ParticleSystemShapeType.ConeVolume)), "equal seeds give equal shape points");
    }

    private static (float, float, float, float, float, float)[] PlacesAndDirections(ParticleSystem.Particle[] particles) => particles
        .Select(p => (p.position.x, p.position.y, p.position.z, p.velocity.x, p.velocity.y, p.velocity.z))
        .ToArray();
}
