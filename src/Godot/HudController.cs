using System.Collections.Generic;
using Godot;

namespace ArenaFps.GodotGame;

/// <summary>
/// Programmatic Lobby + Competitive Arena HUD (crosshair, HP, speedometer, K/D, tick, killfeed).
/// </summary>
public partial class HudController : CanvasLayer
{
    private NetworkManager _net = null!;

    private Control _lobbyRoot = null!;
    private Label _statusLabel = null!;

    private Control _hudRoot = null!;
    private Label _hpLabel = null!;
    private Label _speedLabel = null!;
    private Label _scoreLabel = null!;
    private Label _netLabel = null!;
    private Label _killfeedLabel = null!;
    private Label _pauseHintLabel = null!;

    private readonly Queue<string> _killfeed = new();

    public override void _Ready()
    {
        _net = GetNode<NetworkManager>("../NetworkManager");
        BuildLobbyUi();
        BuildInGameHud();
        ShowLobby("Ready — Host a listen server or join an IP:Port");
    }

    public override void _UnhandledInput(InputEvent @event)
    {
        if (!_hudRoot.Visible) return;

        if (@event.IsActionPressed("ui_cancel"))
        {
            bool captured = Input.MouseMode == Input.MouseModeEnum.Captured;
            Input.MouseMode = captured ? Input.MouseModeEnum.Visible : Input.MouseModeEnum.Captured;
            _pauseHintLabel.Visible = captured;
        }
    }

    public void ShowLobby(string status)
    {
        _lobbyRoot.Visible = true;
        _hudRoot.Visible = false;
        _statusLabel.Text = status;
    }

    public void ShowInGameHud()
    {
        _lobbyRoot.Visible = false;
        _hudRoot.Visible = true;
        _pauseHintLabel.Visible = false;
    }

    public void UpdateStats(int hp, float horizSpeed, int kills, int deaths, uint serverTick, int playerCount)
    {
        _hpLabel.Text = $"HP  {hp}";
        _speedLabel.Text = $"{horizSpeed:F1} m/s";
        _scoreLabel.Text = $"K {kills} / D {deaths}";
        _netLabel.Text = $"TICK {serverTick}  |  PLAYERS {playerCount}  |  64 Hz";
    }

    public void AddKillfeedEntry(string text)
    {
        _killfeed.Enqueue(text);
        while (_killfeed.Count > 5)
        {
            _killfeed.Dequeue();
        }
        _killfeedLabel.Text = string.Join("\n", _killfeed);
    }

    public void ClearKillfeed()
    {
        _killfeed.Clear();
        if (_killfeedLabel != null)
        {
            _killfeedLabel.Text = string.Empty;
        }
    }

    private void BuildLobbyUi()
    {
        _lobbyRoot = new Control();
        _lobbyRoot.SetAnchorsPreset(Control.LayoutPreset.FullRect);
        AddChild(_lobbyRoot);

        var bg = new ColorRect { Color = new Color(0.06f, 0.08f, 0.12f, 0.88f) };
        bg.SetAnchorsPreset(Control.LayoutPreset.FullRect);
        _lobbyRoot.AddChild(bg);

        var center = new CenterContainer();
        center.SetAnchorsPreset(Control.LayoutPreset.FullRect);
        _lobbyRoot.AddChild(center);

        var panel = new PanelContainer { CustomMinimumSize = new Vector2(400, 0) };
        center.AddChild(panel);

        var margin = new MarginContainer();
        margin.AddThemeConstantOverride("margin_left", 24);
        margin.AddThemeConstantOverride("margin_right", 24);
        margin.AddThemeConstantOverride("margin_top", 24);
        margin.AddThemeConstantOverride("margin_bottom", 24);
        panel.AddChild(margin);

        var vbox = new VBoxContainer();
        vbox.AddThemeConstantOverride("separation", 12);
        margin.AddChild(vbox);

        var title = new Label
        {
            Text = "ARENA FPS — MULTIPLAYER SKELETON",
            HorizontalAlignment = HorizontalAlignment.Center,
        };
        title.AddThemeFontSizeOverride("font_size", 20);
        vbox.AddChild(title);

        var ipInput = new LineEdit { Text = "127.0.0.1", PlaceholderText = "Server IP" };
        var portInput = new LineEdit { Text = NetworkManager.DefaultPort.ToString(), PlaceholderText = "Port" };
        vbox.AddChild(ipInput);
        vbox.AddChild(portInput);

        bool TryReadPort(out int port)
        {
            if (int.TryParse(portInput.Text.Trim(), out port) && port is >= 1 and <= 65535)
            {
                return true;
            }
            _statusLabel.Text = "Enter a port number between 1 and 65535.";
            return false;
        }

        var hostBtn = new Button { Text = "Host & Play (Listen Server)" };
        hostBtn.Pressed += () =>
        {
            if (!TryReadPort(out int port)) return;
            if (_net.StartServer(port, dedicated: false) != Error.Ok)
            {
                _statusLabel.Text = $"Could not start server on port {port}. Close any app using that port or choose another.";
            }
        };
        vbox.AddChild(hostBtn);

        var joinBtn = new Button { Text = "Join Server" };
        joinBtn.Pressed += () =>
        {
            string ip = ipInput.Text.Trim();
            if (string.IsNullOrEmpty(ip))
            {
                _statusLabel.Text = "Enter a server IP address or hostname.";
                return;
            }
            if (!TryReadPort(out int port)) return;

            _statusLabel.Text = $"Connecting to {ip}:{port}...";
            if (_net.JoinServer(ip, port) != Error.Ok)
            {
                _statusLabel.Text = $"Could not connect to {ip}:{port}. Check the address and try again.";
            }
        };
        vbox.AddChild(joinBtn);

        var controlsHint = new Label
        {
            Text = "WASD: Move / Air-Strafe  |  SPACE: Jump / B-Hop  |  LMB: Railgun  |  ESC: Cursor",
            HorizontalAlignment = HorizontalAlignment.Center,
            AutowrapMode = TextServer.AutowrapMode.Word,
        };
        controlsHint.AddThemeFontSizeOverride("font_size", 12);
        vbox.AddChild(controlsHint);

        _statusLabel = new Label
        {
            HorizontalAlignment = HorizontalAlignment.Center,
            AutowrapMode = TextServer.AutowrapMode.Word,
        };
        vbox.AddChild(_statusLabel);
    }

    private void BuildInGameHud()
    {
        _hudRoot = new Control { MouseFilter = Control.MouseFilterEnum.Ignore };
        _hudRoot.SetAnchorsPreset(Control.LayoutPreset.FullRect);
        AddChild(_hudRoot);

        var crosshair = new ColorRect
        {
            Color = new Color(0.2f, 1.0f, 0.7f, 0.9f),
            CustomMinimumSize = new Vector2(4, 4),
            Size = new Vector2(4, 4),
            MouseFilter = Control.MouseFilterEnum.Ignore,
        };
        crosshair.SetAnchorsPreset(Control.LayoutPreset.Center);
        crosshair.OffsetLeft = -2;
        crosshair.OffsetTop = -2;
        crosshair.OffsetRight = 2;
        crosshair.OffsetBottom = 2;
        _hudRoot.AddChild(crosshair);

        _netLabel = AddHudLabel(Control.LayoutPreset.TopLeft, new Vector2(16, 12), 14);
        _killfeedLabel = AddHudLabel(Control.LayoutPreset.TopRight, new Vector2(-520, 12), 14, 504, HorizontalAlignment.Right);
        _hpLabel = AddHudLabel(Control.LayoutPreset.BottomLeft, new Vector2(24, -56), 28);
        _speedLabel = AddHudLabel(Control.LayoutPreset.CenterBottom, new Vector2(-80, -56), 22, 160, HorizontalAlignment.Center);
        _scoreLabel = AddHudLabel(Control.LayoutPreset.BottomRight, new Vector2(-180, -56), 22, 156, HorizontalAlignment.Right);
        _pauseHintLabel = AddHudLabel(Control.LayoutPreset.CenterTop, new Vector2(-180, 48), 16, 360, HorizontalAlignment.Center);
        _pauseHintLabel.Text = "Cursor unlocked — press ESC to resume aiming";
        _pauseHintLabel.Visible = false;
    }

    private Label AddHudLabel(
        Control.LayoutPreset preset,
        Vector2 offset,
        int fontSize,
        float minWidth = 0,
        HorizontalAlignment align = HorizontalAlignment.Left)
    {
        var label = new Label
        {
            MouseFilter = Control.MouseFilterEnum.Ignore,
            HorizontalAlignment = align,
            CustomMinimumSize = new Vector2(minWidth, 0),
        };
        label.SetAnchorsPreset(preset);
        label.OffsetLeft = offset.X;
        label.OffsetTop = offset.Y;
        if (minWidth > 0)
        {
            label.OffsetRight = offset.X + minWidth;
        }
        label.AddThemeFontSizeOverride("font_size", fontSize);
        _hudRoot.AddChild(label);
        return label;
    }
}
