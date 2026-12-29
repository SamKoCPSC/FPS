namespace ArenaFps.Core;

/// <summary>
/// Shared deterministic simulation, movement, weapon, and netcode constants.
/// Used identically by both the authoritative server and client-side prediction.
/// </summary>
public sealed record SimConfig
{
    public static readonly SimConfig Default = new();

    // Simulation tick
    public int TickRate { get; init; } = 64;
    public float TickDelta => 1.0f / TickRate;

    // Quake / Arena pmove parameters (units in meters / seconds)
    public float MaxGroundSpeed { get; init; } = 9.0f;
    public float GroundAccelerate { get; init; } = 12.0f;
    public float GroundFriction { get; init; } = 6.0f;
    public float StopSpeed { get; init; } = 2.5f;

    // Air-strafing parameters (Quake-style low wishspeed cap + high air accel)
    public float AirAccelerate { get; init; } = 35.0f;
    public float AirSpeedCap { get; init; } = 1.25f;

    public float Gravity { get; init; } = 20.0f;
    public float JumpVelocity { get; init; } = 8.2f;
    public float MaxPitchRad { get; init; } = 1.54f; // ~88.2 degrees

    // Player capsule dimensions (feet at Position.Y)
    public float PlayerRadius { get; init; } = 0.4f;
    public float PlayerHeight { get; init; } = 1.8f;
    public float EyeHeight { get; init; } = 1.55f;
    public float HeadshotHeightThreshold { get; init; } = 1.35f;

    // Weapon / combat (hitscan railgun)
    public int MaxHealth { get; init; } = 100;
    public int BodyDamage { get; init; } = 45;
    public int HeadDamage { get; init; } = 100;
    public float MaxShotDistance { get; init; } = 150.0f;
    public int FireCooldownTicks { get; init; } = 28; // ~0.44s at 64 Hz
    public int RespawnDelayTicks { get; init; } = 128; // 2.0s at 64 Hz

    // Netcode parameters
    public int InterpDelayTicks { get; init; } = 6; // ~94ms buffer at 64 Hz
    public int MaxRewindTicks { get; init; } = 16; // 250ms max lag-comp rewind
    public float ReconcileErrorThreshold { get; init; } = 0.05f; // 5 cm tolerance
    public float ReconcileVelocityThreshold { get; init; } = 0.25f; // m/s tolerance
    public int MaxInputHistory { get; init; } = 128;
}
