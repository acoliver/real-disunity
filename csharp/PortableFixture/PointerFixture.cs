using UnityEngine;
using Disunity.Hosting;

namespace PortableFixture;

/// <summary>Fails at the managed Input boundary until a native pointer observation is published.</summary>
public sealed class PointerFixture : MonoBehaviour
{
    public void Update()
    {
        if (Time.Frame == 1) return;
        var frame = Time.Frame - 2;
        if (frame == 0)
        {
            if (Input.mousePosition != new Vector3(20, 54, 0))
                throw new DisunityException(1, DisunityErrorReason.InvalidArgument, $"pointer fixture: expected scaled Y-flipped position (20,54), got {Input.mousePosition}");
            if (!Input.GetMouseButton(0) || !Input.GetMouseButtonDown(0))
                throw new DisunityException(1, DisunityErrorReason.InvalidArgument, "pointer fixture: expected left button down and held");
            if (Input.mouseScrollDelta != new Vector2(1.5f, -2f))
                throw new DisunityException(1, DisunityErrorReason.InvalidArgument, $"pointer fixture: expected signed line wheel, got {Input.mouseScrollDelta}");
        }
        else if (frame == 1)
        {
            if (!Input.GetMouseButton(0) || Input.GetMouseButtonDown(0) || Input.GetMouseButtonUp(0))
                throw new DisunityException(1, DisunityErrorReason.InvalidArgument, "pointer fixture: held button edge state was incorrect");
            if (Input.mouseScrollDelta != Vector2.zero)
                throw new DisunityException(1, DisunityErrorReason.InvalidArgument, "pointer fixture: wheel did not reset on the next update");
        }
        else if (frame == 2 && (!Input.GetMouseButtonUp(0) || Input.GetMouseButton(0)))
        {
            throw new DisunityException(1, DisunityErrorReason.InvalidArgument, "pointer fixture: expected left button up on its own update");
        }
    }
}
