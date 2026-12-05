using UnityEngine;

namespace PortableFixture;

/// <summary>Fails at the managed Input boundary until a native pointer observation is published.</summary>
public sealed class PointerFixture : MonoBehaviour
{
    public static bool SawPointer { get; private set; }

    public void Update()
    {
        SawPointer = Input.mousePosition != Vector3.zero;
        if (!SawPointer)
            throw new InvalidOperationException("pointer fixture: InputMembers returned zero mousePosition");
    }
}
