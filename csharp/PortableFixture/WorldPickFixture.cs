using UnityEngine;
using Disunity.Hosting;

namespace PortableFixture;

/// <summary>Polls the public mouse edge and resolves a ray against one authored synthetic cell.</summary>
public sealed class WorldPickFixture : MonoBehaviour
{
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
        if (Time.Frame == 1 || !Input.GetMouseButtonDown(0)) return;
        var ray = _camera.ScreenPointToRay(Input.mousePosition);
        var distance = 0f;
        if (!_ground.Raycast(ray, ref distance)) return;
        var hit = ray.GetPoint(distance);
        if (hit.x >= -1 && hit.x <= 1 && hit.y >= -1 && hit.y <= 1)
            PickedCellId = AuthoredCellId;
        if (PickedCellId != AuthoredCellId)
            throw new DisunityException(1, DisunityErrorReason.InvalidArgument, $"world-pick fixture: expected authored cell {AuthoredCellId}, got {PickedCellId}");
    }
}
