using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

public sealed class PlayerPointerFixture : MonoBehaviour
{
    [RuntimeInitializeOnLoadMethod]
    private static void Install() => DisunityHost.CreateGameObject().AddComponent<PlayerPointerFixture>();

    private void Update()
    {
        var mouse = Input.mousePosition;
        // Play numbers advances from zero; the first managed Update sees frameCount == 1.
        Console.WriteLine(FormattableString.Invariant(
            $"[player-pointer] {Time.frameCount - 1} {mouse.x} {mouse.y} {mouse.z} {Input.GetMouseButtonDown(0)} {Input.GetMouseButtonUp(0)}"));
    }
}
