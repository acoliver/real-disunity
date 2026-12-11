using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

/// <summary>Checks managed input during 1/60 advances; only the second input moves its sprite.</summary>
public sealed class CadenceFixture(bool moveOnSecondInput) : MonoBehaviour
{
    private const int LoadingFrame = 1;
    private SpriteRenderer _sprite = null!;
    private int _updates;

    public static void Create(bool moveOnSecondInput)
    {
        var fixture = DisunityHost.AddComponent(new CadenceFixture(moveOnSecondInput));
        fixture._sprite = fixture.gameObject.AddComponent<SpriteRenderer>();
        fixture._sprite.sprite = DisunityHost.CreateSprite(
            7, 8, 8, new Rect(0, 0, 2, 4), new Vector2(0.5f, 0.5f), 2);
    }

    private void Update()
    {
        if (Time.Frame == LoadingFrame) return;
        _updates++;
        if (Input.mousePosition != new Vector3(10, 30, 0))
            throw new DisunityException(1, DisunityErrorReason.InvalidArgument,
                $"cadence fixture: managed Update did not observe scaled pointer input: {Input.mousePosition}");
        if (_updates == 1) return;
        if (!Input.GetMouseButtonDown(0))
            throw new DisunityException(1, DisunityErrorReason.InvalidArgument,
                "cadence fixture: second managed Update did not observe the second input");
        if (moveOnSecondInput) _sprite.transform.position = new Vector3(3, 0, 0);
    }
}
