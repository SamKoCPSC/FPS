using System;
using System.Collections.Generic;
using System.Numerics;

namespace ArenaFps.Core;

public readonly record struct InterpolatedPose(
    Vector3 Position,
    Vector3 Velocity,
    float Yaw,
    float Pitch,
    bool IsAlive);

/// <summary>
/// Smooths remote entity movement by interpolating between authoritative server snapshots
/// at a fixed render delay (e.g., InterpDelayTicks behind the latest server tick).
/// </summary>
public sealed class SnapshotInterpolator
{
    private readonly List<PlayerSnapshot> _buffer = new();
    private readonly int _maxSamples;

    public SnapshotInterpolator(int maxSamples = 32)
    {
        _maxSamples = maxSamples;
    }

    public int Count => _buffer.Count;

    public void Push(PlayerSnapshot snapshot)
    {
        if (_buffer.Count > 0 && snapshot.ServerTick <= _buffer[^1].ServerTick)
        {
            // Ignore out-of-order or duplicate snapshots
            return;
        }

        _buffer.Add(snapshot);
        while (_buffer.Count > _maxSamples)
        {
            _buffer.RemoveAt(0);
        }
    }

    public void Clear() => _buffer.Clear();

    public bool TrySample(double renderTick, out InterpolatedPose pose)
    {
        if (_buffer.Count == 0)
        {
            pose = default;
            return false;
        }

        if (_buffer.Count == 1 || renderTick <= _buffer[0].ServerTick)
        {
            var s = _buffer[0];
            pose = new InterpolatedPose(s.Position, s.Velocity, s.Yaw, s.Pitch, s.IsAlive);
            return true;
        }

        for (int i = 0; i < _buffer.Count - 1; i++)
        {
            var a = _buffer[i];
            var b = _buffer[i + 1];
            if (renderTick < b.ServerTick)
            {
                if (!a.IsAlive && b.IsAlive)
                {
                    // Snap directly to spawn pose instead of streaking from death location to spawn.
                    pose = new InterpolatedPose(b.Position, b.Velocity, b.Yaw, b.Pitch, true);
                    return true;
                }

                float t = (float)((renderTick - a.ServerTick) / (b.ServerTick - a.ServerTick));
                pose = new InterpolatedPose(
                    Vector3.Lerp(a.Position, b.Position, t),
                    Vector3.Lerp(a.Velocity, b.Velocity, t),
                    LerpAngle(a.Yaw, b.Yaw, t),
                    a.Pitch + (b.Pitch - a.Pitch) * t,
                    a.IsAlive);
                return true;
            }
        }

        var last = _buffer[^1];
        pose = new InterpolatedPose(last.Position, last.Velocity, last.Yaw, last.Pitch, last.IsAlive);
        return true;
    }

    public static float LerpAngle(float from, float to, float t)
    {
        float diff = (to - from) % (2.0f * MathF.PI);
        if (diff > MathF.PI) diff -= 2.0f * MathF.PI;
        if (diff < -MathF.PI) diff += 2.0f * MathF.PI;
        return from + diff * t;
    }
}
