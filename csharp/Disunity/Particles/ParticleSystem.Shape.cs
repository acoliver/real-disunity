namespace UnityEngine;

/// <summary>
/// Where the shape module puts a birth and which way it leaves. These definitions are the engine's choice and have not
/// been checked against the original game. Each is in the shape's own space, before its scale, rotation and position:
/// <list type="bullet">
/// <item>box: a point in the unit cube centred on the origin, along +z;</item>
/// <item>rectangle: a point in the unit square of the xy plane, along +z;</item>
/// <item>sphere: a point in the ball of the radius, out from the centre through the point;</item>
/// <item>hemisphere: the half of the sphere with z of 0 or more;</item>
/// <item>circle: a point in the disc of the radius in the xy plane, within arc degrees from +x towards +y, outward in
/// the plane;</item>
/// <item>cone: a point in the circle's disc and arc, its base, leaning outward from +z by the angle times the point's
/// distance from the centre over the radius;</item>
/// <item>cone volume: a base point and direction of the cone, moved along the direction by 0 to the length;</item>
/// <item>donut: a point in the round tube of the donut radius around the ring of the radius, within the arc, out from
/// the ring through the point;</item>
/// <item>box shell: a point on the surface of the unit cube, along +z;</item>
/// <item>box edge: a point on the 12 edges of the unit cube, along +z;</item>
/// <item>single-sided edge: a point on the x axis from -radius to +radius, along +y.</item>
/// </list>
/// The radius thickness is the part of the radius that emits, from the rim inward: 1 is the whole disc or ball and 0
/// the rim or surface. A donut applies it to its tube. Points are spread evenly over length, area or volume, and a
/// donut's evenly over its arc and its tube's cross-section. A direction comes from the random numbers that place the
/// point, so it is defined also at the centre and at a radius of 0.
/// </summary>
public sealed partial class ParticleSystem
{
    private bool _shapeLogged;
    private bool _thicknessLogged;

    /// <summary>A birth's place and its direction of length 1.</summary>
    private readonly record struct ShapePoint(Vector3 Point, Vector3 Direction);

    /// <summary>A birth relative to the system: the shape's point and direction, scaled, turned and moved by the
    /// shape's settings. Scale leaves the direction. A shape that is off gives the origin and +z.</summary>
    private ShapePoint FromShape()
    {
        var settings = shape;
        if (!settings.enabled) return new(Vector3.zero, Vector3.forward);
        var own = InShape(settings);
        var turn = Quaternion.Euler(settings.rotation);
        return new(turn * Vector3.Scale(own.Point, settings.scale) + settings.position, turn * own.Direction);
    }

    private ShapePoint InShape(ShapeModule settings) => settings.shapeType switch
    {
        ParticleSystemShapeType.Box => Box(),
        ParticleSystemShapeType.Rectangle => Rectangle(),
        ParticleSystemShapeType.Sphere => Ball(settings, OnSphere()),
        ParticleSystemShapeType.Hemisphere => Hemisphere(settings),
        ParticleSystemShapeType.Circle => Circle(settings),
        ParticleSystemShapeType.Cone => Cone(settings),
        ParticleSystemShapeType.ConeVolume => ConeVolume(settings),
        ParticleSystemShapeType.Donut => Donut(settings),
        ParticleSystemShapeType.BoxShell => BoxShell(settings),
        ParticleSystemShapeType.BoxEdge => BoxEdge(settings),
        ParticleSystemShapeType.SingleSidedEdge => SingleSidedEdge(settings),
        var type => Unsimulated(type),
    };

    private ShapePoint Box() => new(InCube(), Vector3.forward);

    private ShapePoint Rectangle() => new(new Vector3(Centred(), Centred(), 0f), Vector3.forward);

    private ShapePoint Ball(ShapeModule settings, Vector3 outward) =>
        new(outward * (settings.radius * Reach(settings.radiusThickness, 3f)), outward);

    private ShapePoint Hemisphere(ShapeModule settings)
    {
        var outward = OnSphere();
        outward.z = Math.Abs(outward.z);
        return Ball(settings, outward);
    }

    private ShapePoint Circle(ShapeModule settings)
    {
        var outward = Around(settings.arc);
        return new(outward * (settings.radius * Reach(settings.radiusThickness, 2f)), outward);
    }

    private ShapePoint Cone(ShapeModule settings)
    {
        var outward = Around(settings.arc);
        var reach = Reach(settings.radiusThickness, 2f);
        var lean = settings.angle * reach * Mathf.Deg2Rad;
        return new(outward * (settings.radius * reach), outward * MathF.Sin(lean) + Vector3.forward * MathF.Cos(lean));
    }

    private ShapePoint ConeVolume(ShapeModule settings)
    {
        var start = Cone(settings);
        return start with { Point = start.Point + start.Direction * (settings.length * _random.Value()) };
    }

    private ShapePoint Donut(ShapeModule settings)
    {
        var ring = Around(settings.arc);
        var section = Around(360f);
        var outward = ring * section.x + Vector3.forward * section.y;
        var fromRing = settings.donutRadius * Reach(settings.radiusThickness, 2f);
        return new(ring * settings.radius + outward * fromRing, outward);
    }

    private ShapePoint BoxShell(ShapeModule settings)
    {
        LogBoxThickness(settings);
        var point = InCube();
        point[Axis()] = Face();
        return new(point, Vector3.forward);
    }

    private ShapePoint BoxEdge(ShapeModule settings)
    {
        LogBoxThickness(settings);
        var along = Axis();
        var point = new Vector3(Face(), Face(), Face());
        point[along] = Centred();
        return new(point, Vector3.forward);
    }

    private ShapePoint SingleSidedEdge(ShapeModule settings) =>
        new(Vector3.right * (Centred() * 2f * settings.radius), Vector3.up);

    private ShapePoint Unsimulated(ParticleSystemShapeType type)
    {
        if (!_shapeLogged)
        {
            _shapeLogged = true;
            Debug.LogWarning($"ParticleSystem '{name}': shape type {type} is not simulated", this);
        }
        return new(Vector3.zero, Vector3.forward);
    }

    private void LogBoxThickness(ShapeModule settings)
    {
        if (_thicknessLogged || settings.boxThickness == Vector3.zero) return;
        _thicknessLogged = true;
        Debug.LogWarning($"ParticleSystem '{name}': box thickness is not simulated", this);
    }

    /// <summary>A number from -0.5 up to 0.5.</summary>
    private float Centred() => _random.Value() - 0.5f;

    private Vector3 InCube() => new(Centred(), Centred(), Centred());

    /// <summary>One of the axes 0, 1 and 2.</summary>
    private int Axis() => (int)(_random.Value() * 3f);

    /// <summary>The place of one of a unit cube's two faces across an axis.</summary>
    private float Face() => _random.Value() < 0.5f ? -0.5f : 0.5f;

    /// <summary>A unit vector of the xy plane, within <paramref name="arc"/> degrees from +x towards +y.</summary>
    private Vector3 Around(float arc)
    {
        var angle = _random.Value() * arc * Mathf.Deg2Rad;
        return new(MathF.Cos(angle), MathF.Sin(angle), 0f);
    }

    /// <summary>A unit vector spread evenly over the sphere.</summary>
    private Vector3 OnSphere()
    {
        var z = _random.Value() * 2f - 1f;
        return Around(360f) * MathF.Sqrt(1f - z * z) + Vector3.forward * z;
    }

    /// <summary>A distance from the centre, in radii, that spreads points evenly over the outer
    /// <paramref name="thickness"/> of a disc, with 2 <paramref name="dimensions"/>, or a ball, with 3.</summary>
    private float Reach(float thickness, float dimensions)
    {
        var inner = MathF.Pow(1f - Mathf.Clamp01(thickness), dimensions);
        return MathF.Pow(Mathf.Lerp(inner, 1f, _random.Value()), 1f / dimensions);
    }
}
