using Disunity.Hosting;
using UnityEngine;

/// <summary>The frame's keyboard events reach a script-side text field through <see cref="Event.PopEvent"/> and
/// <see cref="Event.GetEventCount"/>: one KeyDown per key that went down, one KeyDown character event per UTF-16
/// char of <see cref="Input.inputString"/>, then one KeyUp per key released, each carrying the frame's held
/// modifiers. The queue is rebuilt each frame from that frame's input.</summary>
internal static class KeyEventQueueTests
{
    private readonly record struct Sample(EventType Type, KeyCode Key, char Character, EventModifiers Modifiers);

    private sealed class Drain : MonoBehaviour
    {
        public readonly List<Sample> Popped = new();
        public int Count;
        public bool Returned;
        private void Update()
        {
            Popped.Clear();
            Count = Event.GetEventCount();
            var next = new Event();
            while (Event.PopEvent(next)) Popped.Add(new Sample(next.type, next.keyCode, next.character, next.modifiers));
            Returned = Popped.Count != 0;
        }
    }

    private sealed class TextField : MonoBehaviour
    {
        public string Text = "";
        private void Update()
        {
            var next = new Event();
            while (Event.PopEvent(next))
            {
                if (next.type != EventType.KeyDown) continue;
                if (next.keyCode == KeyCode.Backspace)
                {
                    if (Text.Length != 0) Text = Text[..^1];
                }
                else if (next.character != '\0') Text += next.character;
            }
        }
    }

    [ManagedTest("KeyEventQueueTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 272)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var drain = PressAndText();
            QuietFrameAndRelease(drain);
            CommittedTextBecomesCharacterEvents(drain);
            EmptyQueueLeavesEventAlone();
            TypedNameSurvivesBackspace(drain);
            Expect.That(Event.current is null, "Event.current stays null with no OnGUI pass");
            Console.WriteLine("PASS: the frame's keyboard events reach PopEvent and GetEventCount");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static Drain PressAndText()
    {
        DisunityHost.PushKey(0.001, KeyCode.LeftShift, true);
        DisunityHost.Step(0.01f);
        var drain = NewComponent<Drain>();
        DisunityHost.PushKey(0.011, KeyCode.A, true);
        DisunityHost.PushText(0.012, "a");
        DisunityHost.Step(0.01f);
        Expect.Equal(2, drain.Count, "GetEventCount before draining");
        Expect.Sequence(new[]
        {
            new Sample(EventType.KeyDown, KeyCode.A, '\0', EventModifiers.Shift),
            new Sample(EventType.KeyDown, KeyCode.None, 'a', EventModifiers.Shift),
        }, drain.Popped, "press, then character, both Shift");
        Expect.That(drain.Returned, "PopEvent returns true while the queue holds events");
        return drain;
    }

    private static void QuietFrameAndRelease(Drain drain)
    {
        DisunityHost.Step(0.01f);
        Expect.Equal(0, drain.Count, "a frame with no input has no events");
        Expect.That(!drain.Returned, "PopEvent on an empty queue returns false");
        DisunityHost.PushKey(0.031, KeyCode.A, false);
        DisunityHost.Step(0.01f);
        Expect.Sequence(new[] { new Sample(EventType.KeyUp, KeyCode.A, '\0', EventModifiers.Shift) },
            drain.Popped, "one KeyUp A while Shift remains held");
        DisunityHost.PushKey(0.041, KeyCode.LeftShift, false);
        DisunityHost.Step(0.01f);
    }

    private static void CommittedTextBecomesCharacterEvents(Drain drain)
    {
        DisunityHost.PushText(0.051, "Röma");
        DisunityHost.Step(0.01f);
        Expect.Sequence(new[]
        {
            new Sample(EventType.KeyDown, KeyCode.None, 'R', EventModifiers.None),
            new Sample(EventType.KeyDown, KeyCode.None, 'ö', EventModifiers.None),
            new Sample(EventType.KeyDown, KeyCode.None, 'm', EventModifiers.None),
            new Sample(EventType.KeyDown, KeyCode.None, 'a', EventModifiers.None),
        }, drain.Popped, "each UTF-16 char of the commit in order");
    }

    private static void EmptyQueueLeavesEventAlone()
    {
        var untouched = new Event { type = EventType.MouseUp, character = 'q', keyCode = KeyCode.Q };
        Expect.That(!Event.PopEvent(untouched), "PopEvent on an empty queue returns false");
        Expect.That(untouched.type == EventType.MouseUp && untouched.character == 'q' && untouched.keyCode == KeyCode.Q,
            "PopEvent leaves its argument untouched");
        Expect.Equal(0, Event.GetEventCount(), "no events this frame");
    }

    private static void TypedNameSurvivesBackspace(Drain drain)
    {
        drain.enabled = false;
        var field = NewComponent<TextField>();
        var time = 0.061f;
        TypeText(field, "Rome", ref time);
        DisunityHost.PushKey(time, KeyCode.Backspace, true);
        DisunityHost.PushKey(time + 0.001, KeyCode.Backspace, false);
        DisunityHost.Step(0.01f);
        time += 0.01f;
        TypeText(field, "a", ref time);
        Expect.Equal("Roma", field.Text, "typed name after backspace");
    }

    private static void TypeText(TextField field, string text, ref float time)
    {
        foreach (var character in text)
        {
            DisunityHost.PushText(time, character.ToString());
            DisunityHost.Step(0.01f);
            time += 0.01f;
        }
    }

    private static T NewComponent<T>() where T : MonoBehaviour, new() => DisunityHost.AddComponent(new T());
}
