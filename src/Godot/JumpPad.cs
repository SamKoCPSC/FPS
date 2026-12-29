using Godot;

namespace ArenaFps.GodotGame;

/// <summary>
/// Arena jump pad that launches any PlayerController entering its trigger volume.
/// </summary>
public partial class JumpPad : Area3D
{
    [Export]
    public float LaunchSpeed { get; set; } = 16.0f;

    public override void _Ready()
    {
        BodyEntered += OnBodyEntered;
    }

    private void OnBodyEntered(Node3D body)
    {
        if (body is PlayerController player)
        {
            player.ApplyJumpPad(LaunchSpeed);
        }
    }
}
