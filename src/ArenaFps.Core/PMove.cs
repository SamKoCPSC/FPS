using System;
using System.Numerics;

namespace ArenaFps.Core;

/// <summary>
/// Deterministic Quake / Source-style arena movement velocity solver.
/// Coordinate system matches Godot 3D (right-handed, Y-up, -Z forward at yaw = 0).
/// </summary>
public static class PMove
{
    /// <summary>
    /// Computes normalized horizontal wish direction from WASD input and player yaw.
    /// </summary>
    public static Vector3 ComputeWishDirection(float moveRight, float moveForward, float yaw)
    {
        float sinY = MathF.Sin(yaw);
        float cosY = MathF.Cos(yaw);

        // Godot forward (-Z rotated by yaw around +Y) and right (+X rotated by yaw around +Y)
        var forward = new Vector3(-sinY, 0.0f, -cosY);
        var right = new Vector3(cosY, 0.0f, -sinY);

        Vector3 wish = right * moveRight + forward * moveForward;
        float lenSq = wish.LengthSquared();
        return lenSq > 1e-6f ? wish / MathF.Sqrt(lenSq) : Vector3.Zero;
    }

    /// <summary>
    /// Computes unit 3D view ray direction from yaw (around +Y) and pitch (around local +X).
    /// </summary>
    public static Vector3 ComputeLookDirection(float yaw, float pitch)
    {
        float cosP = MathF.Cos(pitch);
        float sinP = MathF.Sin(pitch);
        float sinY = MathF.Sin(yaw);
        float cosY = MathF.Cos(yaw);

        var dir = new Vector3(-sinY * cosP, sinP, -cosY * cosP);
        return Vector3.Normalize(dir);
    }

    /// <summary>
    /// Advances player velocity by one fixed simulation tick.
    /// The caller then passes the resulting velocity into physics collision resolution (e.g., MoveAndSlide).
    /// </summary>
    public static Vector3 StepVelocity(
        Vector3 velocity,
        bool isGrounded,
        PlayerInputCmd input,
        float dt,
        SimConfig config)
    {
        Vector3 wishDir = ComputeWishDirection(input.MoveRight, input.MoveForward, input.Yaw);

        if (isGrounded && !input.HasButton(InputButtons.Jump))
        {
            velocity = ApplyFriction(velocity, dt, config);
            velocity = Accelerate(velocity, wishDir, config.MaxGroundSpeed, config.GroundAccelerate, dt);
            if (velocity.Y < 0.0f)
            {
                velocity.Y = 0.0f;
            }
            return velocity;
        }

        // Quake-style bunny-hop: jumping on the contact tick skips ground friction,
        // preserving horizontal speed while launching upward.
        velocity.Y = isGrounded
            ? MathF.Max(velocity.Y, config.JumpVelocity)
            : velocity.Y - config.Gravity * dt;
        return Accelerate(velocity, wishDir, config.AirSpeedCap, config.AirAccelerate, dt);
    }

    public static Vector3 ApplyFriction(Vector3 velocity, float dt, SimConfig config)
    {
        float speed = HorizontalSpeed(velocity);
        if (speed < 1e-5f)
        {
            return new Vector3(0.0f, velocity.Y, 0.0f);
        }

        float control = speed < config.StopSpeed ? config.StopSpeed : speed;
        float drop = control * config.GroundFriction * dt;
        float newSpeed = MathF.Max(speed - drop, 0.0f);
        float scale = newSpeed / speed;

        return new Vector3(velocity.X * scale, velocity.Y, velocity.Z * scale);
    }

    /// <summary>
    /// Classic Quake/Source dot-product acceleration.
    /// In the air, capping wishSpeed to a low value (AirSpeedCap) while projecting onto wishDir
    /// allows players to gain speed by smoothly curving their aim perpendicular to velocity (air-strafing).
    /// </summary>
    public static Vector3 Accelerate(
        Vector3 velocity,
        Vector3 wishDir,
        float wishSpeed,
        float accel,
        float dt)
    {
        if (wishDir == Vector3.Zero)
        {
            return velocity;
        }

        float currentSpeed = velocity.X * wishDir.X + velocity.Z * wishDir.Z;
        float addSpeed = wishSpeed - currentSpeed;
        if (addSpeed <= 0.0f)
        {
            return velocity;
        }

        float accelSpeed = accel * dt * wishSpeed;
        if (accelSpeed > addSpeed)
        {
            accelSpeed = addSpeed;
        }

        return new Vector3(
            velocity.X + accelSpeed * wishDir.X,
            velocity.Y,
            velocity.Z + accelSpeed * wishDir.Z);
    }

    public static float HorizontalSpeed(Vector3 velocity) =>
        MathF.Sqrt(velocity.X * velocity.X + velocity.Z * velocity.Z);
}
