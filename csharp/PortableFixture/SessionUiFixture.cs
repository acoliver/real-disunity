using Disunity.Hosting;
using UnityEngine;
using UnityEngine.UI;

namespace PortableFixture;

/// <summary>A screen overlay with one UGUI Text label and a clickable button region: the button
/// label and the status label share a canvas, and a MonoBehaviour on the button's object changes
/// the status label's text to "Clicked" on a left press and release that both land inside the
/// button's rect. The button's label stays "Press" so the session can address it by that text,
/// and the status label starts as "Waiting". No uGUI Button component exists in the engine yet,
/// so the press is observed through Input on the button's own Update.</summary>
public sealed class SessionUiFixture : MonoBehaviour
{
    private RectTransform _button = null!;
    private Text _status = null!;
    private bool _pressedInside;

    private void Update()
    {
        if (Input.GetMouseButtonDown(0) && InsideButton())
            _pressedInside = true;
        if (Input.GetMouseButtonUp(0) && _pressedInside && InsideButton())
            _status.text = "Clicked";
    }

    private bool InsideButton()
    {
        var position = Input.mousePosition;
        if (position.x < 0 || position.x > Screen.width || position.y < 0 || position.y > Screen.height)
            return false;
        if (_button.rect.width <= 0 || _button.rect.height <= 0)
            return false;
        return MathF.Abs(position.x - Screen.width / 2f) < _button.rect.width / 2f
            && MathF.Abs(position.y - Screen.height / 2f) < _button.rect.height / 2f;
    }

    internal static void Create()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(0, 0, -10);
        var canvas = DisunityHost.CreateGameObject();
        var root = canvas.AddComponent<RectTransform>();
        canvas.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
        var font = DisunityHost.RegisterFont(SyntheticFont.Bytes());

        var status = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        status.SetParent(root, false);
        status.sizeDelta = new Vector2(200, 50);
        status.anchoredPosition = new Vector2(0, 100);
        var statusText = DisunityHost.CreateText(status.gameObject, font);
        statusText.text = "Waiting";
        statusText.fontSize = 32;

        var button = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        button.SetParent(root, false);
        button.anchorMin = button.anchorMax = new Vector2(0.5f, 0.5f);
        button.sizeDelta = new Vector2(150, 45);
        var buttonText = DisunityHost.CreateText(button.gameObject, font);
        buttonText.text = "Press";
        buttonText.fontSize = 32;

        var fixture = button.gameObject.AddComponent<SessionUiFixture>();
        fixture._button = button;
        fixture._status = statusText;
    }
}
