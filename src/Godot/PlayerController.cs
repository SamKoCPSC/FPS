using ArenaFps.Core;
using Godot;
using NumVec3 = System.Numerics.Vector3;

namespace ArenaFps.GodotGame;

/// <summary>
/// Represents a player in the arena.
/// - On the server: simulated authoritatively from client input commands.
/// - On the owning client: runs client-side prediction and reconciles against server snapshots.
/// - On remote clients: smoothly interpolated from the SnapshotInterpolator buffer.
/// </summary>
public partial class PlayerController : CharacterBody3D
{
    [Export]
    public float MouseSensitivity { get; set; } = 0.0022f;

    public long PeerId { get; private set; }
    public bool IsLocalPlayer { get; private set; }
    public bool IsServerInstance { get; private set; }

    public float Yaw { get; set; }
    public float Pitch { get; set; }
    public int Health { get; set; } = SimConfig.Default.MaxHealth;
    public bool IsAlive { get; set; } = true;
    public int Kills { get; set; }
    public int Deaths { get; set; }

    // Server-only timers
    public int FireCooldownTicks { get; set; }
    public int RespawnTicks { get; set; }
    public uint LastProcessedInputTick { get; set; }

    // Client-side prediction & remote interpolation
    public ClientPredictionBuffer Prediction { get; } = new(SimConfig.Default);
    public SnapshotInterpolator Interpolator { get; } = new();

    private Node3D _head = null!;
    private MeshInstance3D _bodyMesh = null!;
    private MeshInstance3D _visorMesh = null!;
    private CollisionShape3D _collisionShape = null!;

    public void Configure(long peerId, bool isLocal, bool isServer)
    {
        PeerId = peerId;
        IsLocalPlayer = isLocal;
        IsServerInstance = isServer;
        Name = $"Player_{peerId}";
    }

    public override void _Ready()
    {
        _head = GetNode<Node3D>("Head");
        _bodyMesh = GetNode<MeshInstance3D>("BodyMesh");
        _visorMesh = GetNode<MeshInstance3D>("Head/VisorMesh");
        _collisionShape = GetNode<CollisionShape3D>("CollisionShape3D");

        GetNode<Camera3D>("Head/Camera3D").Current = IsLocalPlayer;

        // Hide own body/visor in 1st-person view
        _bodyMesh.Visible = !IsLocalPlayer;
        _visorMesh.Visible = !IsLocalPlayer;

        // Give each peer a distinct tint (integer modulo avoids float32 precision loss on large ENet IDs)
        float hue = ((ulong)PeerId % 360UL * 97UL % 360UL) / 360.0f;
        var mat = new StandardMaterial3D
        {
            AlbedoColor = Color.FromHsv(hue, 0.72f, 0.88f),
            Roughness = 0.45f,
        };
        _bodyMesh.MaterialOverride = mat;
    }

    public override void _UnhandledInput(InputEvent @event)
    {
        if (!IsLocalPlayer || Input.MouseMode != Input.MouseModeEnum.Captured)
        {
            return;
        }

        if (@event is InputEventMouseMotion motion)
        {
            Yaw -= motion.Relative.X * MouseSensitivity;
            Pitch = Mathf.Clamp(
                Pitch - motion.Relative.Y * MouseSensitivity,
                -SimConfig.Default.MaxPitchRad,
                SimConfig.Default.MaxPitchRad);
            ApplyLookAngles();
        }
    }

    public PlayerInputCmd SampleLocalInput(uint clientTick, uint clientViewTick)
    {
        float right = Input.GetAxis("move_left", "move_right");
        float forward = Input.GetAxis("move_back", "move_forward");

        InputButtons buttons = InputButtons.None;
        if (Input.IsActionPressed("jump")) buttons |= InputButtons.Jump;
        if (Input.MouseMode == Input.MouseModeEnum.Captured && Input.IsActionPressed("fire"))
        {
            buttons |= InputButtons.Fire;
        }

        return new PlayerInputCmd(
            Tick: clientTick,
            ClientViewTick: clientViewTick,
            MoveRight: right,
            MoveForward: forward,
            Yaw: Yaw,
            Pitch: Pitch,
            Buttons: buttons);
    }

    /// <summary>
    /// Executes one deterministic movement + collision step using the shared PMove solver.
    /// Called identically on the server and during client-side prediction / replay.
    /// </summary>
    public void SimulateMovementTick(PlayerInputCmd input, float dt, bool? groundedOverride = null)
    {
        if (!IsAlive)
        {
            Velocity = Vector3.Zero;
            return;
        }

        Yaw = input.Yaw;
        Pitch = Mathf.Clamp(input.Pitch, -SimConfig.Default.MaxPitchRad, SimConfig.Default.MaxPitchRad);
        ApplyLookAngles();

        NumVec3 nextVel = PMove.StepVelocity(
            Velocity.ToNumerics(),
            groundedOverride ?? IsOnFloor(),
            input,
            dt,
            SimConfig.Default);

        Velocity = nextVel.ToGodot();
        MoveAndSlide();
    }

    public void ApplyJumpPad(float launchSpeed)
    {
        if (!IsAlive) return;
        if (Velocity.Y < launchSpeed)
        {
            Velocity = new Vector3(Velocity.X, launchSpeed, Velocity.Z);
        }
    }

    /// <summary>
    /// Must be called inside _PhysicsProcess so MoveAndSlide() replays use the fixed 64 Hz physics delta.
    /// </summary>
    public void ApplyServerReconciliation(PlayerSnapshot snapshot, float dt)
    {
        bool wasAlive = IsAlive;
        bool diedSinceLastSnapshot = snapshot.Deaths != Deaths;
        Health = snapshot.Health;
        Kills = snapshot.Kills;
        Deaths = snapshot.Deaths;
        SetAliveState(snapshot.IsAlive);

        if (!IsAlive)
        {
            GlobalPosition = snapshot.Position.ToGodot();
            Velocity = Vector3.Zero;
            Prediction.Clear();
            return;
        }

        if (!wasAlive || diedSinceLastSnapshot)
        {
            GlobalPosition = snapshot.Position.ToGodot();
            Velocity = snapshot.Velocity.ToGodot();
            Prediction.Clear();
            return;
        }

        // Listen-server host is already authoritative; no replay needed
        if (IsServerInstance)
        {
            return;
        }

        if (Prediction.Reconcile(
                snapshot.LastProcessedInputTick,
                snapshot.Position,
                snapshot.Velocity,
                out var replayInputs))
        {
            float savedYaw = Yaw;
            float savedPitch = Pitch;

            GlobalPosition = snapshot.Position.ToGodot();
            Velocity = snapshot.Velocity.ToGodot();

            for (int i = 0; i < replayInputs.Count; i++)
            {
                var cmd = replayInputs[i];
                SimulateMovementTick(cmd, dt, groundedOverride: i == 0 ? snapshot.IsGrounded : null);
                Prediction.UpdateFrame(cmd.Tick, GlobalPosition.ToNumerics(), Velocity.ToNumerics());
            }

            Yaw = savedYaw;
            Pitch = savedPitch;
            ApplyLookAngles();
        }
    }

    public void ApplyRemoteSnapshot(PlayerSnapshot snapshot)
    {
        Health = snapshot.Health;
        Kills = snapshot.Kills;
        Deaths = snapshot.Deaths;
        if (Interpolator.Count == 0)
        {
            SetAliveState(snapshot.IsAlive);
        }
        Interpolator.Push(snapshot);
    }

    public void UpdateRemoteInterpolation(double renderTick)
    {
        if (IsLocalPlayer || IsServerInstance)
        {
            return;
        }

        if (Interpolator.TrySample(renderTick, out InterpolatedPose pose))
        {
            SetAliveState(pose.IsAlive);
            if (!pose.IsAlive)
            {
                return;
            }

            GlobalPosition = pose.Position.ToGodot();
            Velocity = pose.Velocity.ToGodot();
            Yaw = pose.Yaw;
            Pitch = pose.Pitch;
            ApplyLookAngles();
        }
    }

    public void SetAliveState(bool alive)
    {
        IsAlive = alive;
        _collisionShape.Disabled = !alive;
        if (!IsLocalPlayer)
        {
            _bodyMesh.Visible = alive;
            _visorMesh.Visible = alive;
        }
    }

    public Vector3 GetEyePosition() => GlobalPosition + new Vector3(0.0f, SimConfig.Default.EyeHeight, 0.0f);

    public void ApplyLookAngles()
    {
        Rotation = new Vector3(0.0f, Yaw, 0.0f);
        if (_head != null)
        {
            _head.Rotation = new Vector3(Pitch, 0.0f, 0.0f);
        }
    }
}
