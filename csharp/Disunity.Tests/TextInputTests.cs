using Disunity.Hosting;
using UnityEngine;

/// <summary>Window text reaches scripts through the native input queue: <see cref="Input.inputString"/> holds the
/// text committed in the frame a script reads it, and <see cref="Input.compositionString"/> the IME text being
/// composed. A save-name field needs both; until now neither carried anything.</summary>
internal static class TextInputTests
{
    private sealed class Reader : MonoBehaviour
    {
        public readonly List<(string Text, string Composition)> Frames = new();
        private void Update() => Frames.Add((Input.inputString, Input.compositionString));
    }

    [ManagedTest("TextInputTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 271)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var reader = DisunityHost.CreateGameObject().AddComponent<Reader>();
            DisunityHost.Step(0.01f);
            reader.Frames.Clear();

            DisunityHost.PushText(0.011, "Rö");
            DisunityHost.PushText(0.012, "ma");
            DisunityHost.Step(0.01f);
            DisunityHost.Step(0.01f);
            Expect.Equal(("Röma", ""), reader.Frames[0], "commits of one frame read as one string in that frame");
            Expect.Equal(("", ""), reader.Frames[1], "and nothing the frame after");

            DisunityHost.PushPreedit(0.031, "ローマ", (0, 9));
            DisunityHost.Step(0.01f);
            Expect.Equal(("", "ローマ"), reader.Frames[2], "the IME text being composed is the composition string");

            DisunityHost.PushPreedit(0.041, "ロ", null);
            DisunityHost.PushText(0.042, "ローマ");
            DisunityHost.Step(0.01f);
            Expect.Equal(("ローマ", ""), reader.Frames[3], "a commit ends the composition");

            var tooLong = new string('a', 65537);
            Expect.Throws<DisunityException>(() => DisunityHost.PushText(0.051, tooLong), "a commit over 64 KiB is refused");
            Console.WriteLine("PASS: committed window text and IME composition reach Input");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
