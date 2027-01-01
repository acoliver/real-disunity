using Disunity.Hosting;
using UnityEngine;

internal static partial class ParticleDrawingTests
{
    [ManagedTest("ParticleDrawingTests.Sheets", Library = LibraryUse.Before, InFullRun = true, Order = 181)]
    public static void Sheets()
    {
        InWorlds([TextureSheetUvsUseParticleAgeAndGridRows, TextureSheetWrapsCyclesAndRows,
            TextureSheetSupportsFpsAndStartFrame, TextureSheetRandomStartIsStable,
            DisabledTextureSheetAndClone, TextureSheetModesKeepUnsupportedUvAndLogOnce]);
    }

    private static void TextureSheetUvsUseParticleAgeAndGridRows()
    {
        NewCamera();
        var particle = At(Vector3.zero);
        particle.startLifetime = 8f;
        particle.remainingLifetime = 6f;
        var system = With(particle);
        var sheet = ConfigureSheet(system);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));
        Frame();
        Expect.Sequence(Uv(2), Drawn(system).uv, "frame two of the non-square sheet");
    }

    private static void TextureSheetWrapsCyclesAndRows()
    {
        NewCamera();
        var particles = new[] { At(Vector3.zero), At(Vector3.zero), At(Vector3.zero), At(Vector3.zero) };
        for (var i = 0; i < particles.Length; i++) particles[i].startLifetime = 8f;
        particles[0].remainingLifetime = 8f;
        particles[1].remainingLifetime = 6f;
        particles[2].remainingLifetime = 4f;
        particles[3].remainingLifetime = 0.5f;
        var system = With(particles);
        var sheet = ConfigureSheet(system);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));
        Frame();
        Expect.Sequence([.. Uv(0), .. Uv(2), .. Uv(4), .. Uv(7)], Drawn(system).uv,
            "several ages include the first and last frames");

        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f);
        Frame();
        Expect.Sequence([.. Uv(0), .. Uv(0), .. Uv(0), .. Uv(0)], Drawn(system).uv, "position one wraps to frame zero");
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(-0.125f);
        Frame();
        Expect.Sequence([.. Uv(7), .. Uv(7), .. Uv(7), .. Uv(7)], Drawn(system).uv, "negative position wraps to last frame");
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(float.NaN);
        Frame();
        Expect.Sequence([.. Uv(0), .. Uv(0), .. Uv(0), .. Uv(0)], Drawn(system).uv, "non-finite position selects frame zero");

        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));
        sheet.cycleCount = 2;
        Frame();
        Expect.Sequence([.. Uv(0), .. Uv(4), .. Uv(0), .. Uv(7)], Drawn(system).uv, "cycles repeat the lifetime curve");

        sheet.animation = ParticleSystemAnimationType.SingleRow;
        sheet.rowIndex = 1;
        sheet.cycleCount = 1;
        Frame();
        Expect.Sequence([.. Uv(0, 1), .. Uv(1, 1), .. Uv(2, 1), .. Uv(3, 1)], Drawn(system).uv,
            "single row uses the selected row");
        sheet.rowIndex = 99;
        Frame();
        Expect.Sequence([.. Uv(0, 1), .. Uv(1, 1), .. Uv(2, 1), .. Uv(3, 1)], Drawn(system).uv,
            "an outside row clamps to the last row");
    }

    private static void TextureSheetSupportsFpsAndStartFrame()
    {
        NewCamera();
        var particle = At(Vector3.zero);
        particle.startLifetime = 8f;
        particle.remainingLifetime = 6f;
        var system = With(particle);
        var sheet = ConfigureSheet(system);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(0f);
        sheet.startFrame = new ParticleSystem.MinMaxCurve(0.5f);
        Frame();
        Expect.Sequence(Uv(4), Drawn(system).uv, "normalized start frame selects the midpoint");
        sheet.timeMode = ParticleSystemAnimationTimeMode.FPS;
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(0f);
        sheet.fps = 2f;
        sheet.startFrame = new ParticleSystem.MinMaxCurve(0f);
        Frame();
        Expect.Sequence(Uv(4), Drawn(system).uv, "FPS uses seconds lived and differs from Lifetime mode");
        sheet.fps = 5f;
        Frame();
        Expect.Sequence(Uv(2), Drawn(system).uv, "FPS wraps after the last frame");
    }

    private static void TextureSheetRandomStartIsStable()
    {
        NewCamera();
        var first = At(Vector3.zero);
        var second = At(Vector3.zero);
        first.randomSeed = 17;
        second.randomSeed = 91;
        var system = With(first, second);
        var sheet = ConfigureSheet(system);
        sheet.startFrame = new ParticleSystem.MinMaxCurve(0.1f, 0.7f);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(0f);
        Frame();
        var before = Drawn(system).uv;
        Expect.That(!before.Take(4).SequenceEqual(before.Skip(4)), "different particle seeds select different start frames");
        var roundTrip = new ParticleSystem.Particle[2];
        Expect.Equal(2, system.GetParticles(roundTrip), "both particles are copied out");
        system.SetParticles(roundTrip);
        Frame();
        Expect.Sequence(before, Drawn(system).uv, "a GetParticles and SetParticles round trip keeps frames");
    }

    private static void DisabledTextureSheetAndClone()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        var sheet = ConfigureSheet(system);
        sheet.enabled = false;
        Frame();
        var full = new[] { new Vector2(0f, 0f), new Vector2(0f, 1f), new Vector2(1f, 1f), new Vector2(1f, 0f) };
        Expect.Sequence(full, Drawn(system).uv, "a disabled module uses the full texture");
        sheet.enabled = true;
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(0.5f);
        var clone = UnityEngine.Object.Instantiate(system.gameObject).GetComponent<ParticleSystem>()!;
        clone.SetParticles([At(Vector3.zero)]);
        Frame();
        Expect.Sequence(Uv(4), Drawn(clone).uv, "a clone keeps the texture sheet settings");
    }

    private static void TextureSheetModesKeepUnsupportedUvAndLogOnce()
    {
        NewCamera();
        var first = At(Vector3.zero);
        var second = At(Vector3.zero);
        second.startLifetime = 8f;
        second.remainingLifetime = 4f;
        var system = With(first, second);
        var sheet = ConfigureSheet(system);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));
        Frame();
        var gridUvs = Drawn(system).uv;
        Expect.That(!gridUvs.Take(4).SequenceEqual(gridUvs.Skip(4)), "the grid draw contains particles on different frames");
        sheet.mode = ParticleSystemAnimationMode.Sprites;
        var spriteWarnings = FrameWarnings();
        Expect.Equal(1, spriteWarnings.Count(w => w.Contains("Sprites")), "sprite mode warning appears once across two frames");
        var full = new[] { new Vector2(0f, 0f), new Vector2(0f, 1f), new Vector2(1f, 1f), new Vector2(1f, 0f) };
        Expect.Sequence([.. full, .. full], Drawn(system).uv, "sprite mode uses the full texture");
        sheet.mode = ParticleSystemAnimationMode.Grid;
        sheet.timeMode = ParticleSystemAnimationTimeMode.Speed;
        var speedWarnings = FrameWarnings();
        Expect.Equal(1, speedWarnings.Count(w => w.Contains("Speed")), "speed mode warning appears once across two frames");
        Expect.Sequence([.. full, .. full], Drawn(system).uv, "speed mode uses the full texture");
    }

    private static ParticleSystem.TextureSheetAnimationModule ConfigureSheet(ParticleSystem system)
    {
        var sheet = system.textureSheetAnimation;
        sheet.enabled = true;
        sheet.mode = ParticleSystemAnimationMode.Grid;
        sheet.timeMode = ParticleSystemAnimationTimeMode.Lifetime;
        sheet.numTilesX = 4;
        sheet.numTilesY = 2;
        sheet.animation = ParticleSystemAnimationType.WholeSheet;
        sheet.cycleCount = 1;
        sheet.startFrame = new ParticleSystem.MinMaxCurve(0f);
        sheet.frameOverTime = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 1f));
        return sheet;
    }

    private static Vector2[] Uv(int frame, int rowOffset = 0)
    {
        var row = frame / 4 + rowOffset;
        var column = frame % 4;
        var left = column / 4f;
        var right = (column + 1) / 4f;
        var bottom = 1f - (row + 1) / 2f;
        var top = 1f - row / 2f;
        return [new Vector2(left, bottom), new Vector2(left, top), new Vector2(right, top), new Vector2(right, bottom)];
    }
}
