using UnityEngine;

namespace PortableFixture;

/// <summary>Polls the public mouse edge and resolves a ray against one authored synthetic cell.</summary>
public sealed class WorldPickFixture : MonoBehaviour
{
    public static bool SawMouseDown { get; private set; }
    private static readonly int AuthoredCellId = 731;
    private readonly Camera _camera;
    private readonly Plane _ground = new(Vector3.forward, Vector3.zero);
    public int PickedCellId { get; private set; }

    public WorldPickFixture()
    {
        _camera = new GameObject("world-pick-camera").AddComponent<Camera>();
        _camera.transform.position = new Vector3(0, 0, -10);
    }

    public void Update()
    {
        SawMouseDown = Input.GetMouseButtonDown(0);
        if (!SawMouseDown)
            throw new InvalidOperationException("world-pick fixture: InputMembers returned a false mouse-down edge");
        var ray = _camera.ScreenPointToRay(Input.mousePosition);
        var distance = 0f;
        if (!_ground.Raycast(ray, ref distance)) return;
        var hit = ray.GetPoint(distance);
        if (hit.x >= -1 && hit.x <= 1 && hit.y >= -1 && hit.y <= 1)
            PickedCellId = AuthoredCellId;
    }
}
