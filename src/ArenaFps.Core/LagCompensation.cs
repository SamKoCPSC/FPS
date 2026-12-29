using System;
using System.Numerics;

namespace ArenaFps.Core;

public readonly record struct CapsulePose(
    long PeerId,
    Vector3 FeetPosition,
    float Radius,
    float Height,
    bool IsAlive);

public readonly record struct LagCompHit(
    long HitPeerId,
    float Distance,
    Vector3 HitPoint,
    bool IsHeadshot);

/// <summary>
/// Server-side ring buffer of historical player capsule poses for lag-compensated hitscan validation.
/// </summary>
public sealed class LagCompensationHistory
{
    private readonly struct FrameRecord
    {
        public uint Tick { get; init; }
        public CapsulePose[] Poses { get; init; }
    }

    private readonly FrameRecord[] _ring;
    private readonly SimConfig _config;
    private int _writeIndex;
    private int _count;
    private uint _latestTick;

    public LagCompensationHistory(SimConfig? config = null, int capacity = 64)
    {
        _config = config ?? SimConfig.Default;
        _ring = new FrameRecord[Math.Max(capacity, _config.MaxRewindTicks + 4)];
    }

    public void RecordTick(uint serverTick, CapsulePose[] poses)
    {
        _ring[_writeIndex] = new FrameRecord { Tick = serverTick, Poses = poses };
        _writeIndex = (_writeIndex + 1) % _ring.Length;
        if (_count < _ring.Length) _count++;
        _latestTick = serverTick;
    }

    public void Clear()
    {
        Array.Clear(_ring);
        _writeIndex = 0;
        _count = 0;
        _latestTick = 0;
    }

    public bool TryGetPosesAtTick(uint requestedTick, out CapsulePose[] poses)
    {
        if (_count == 0)
        {
            poses = Array.Empty<CapsulePose>();
            return false;
        }

        // Clamp rewind to MaxRewindTicks so high-ping clients cannot rewind arbitrarily far.
        uint minAllowed = _latestTick > (uint)_config.MaxRewindTicks
            ? _latestTick - (uint)_config.MaxRewindTicks
            : 0;
        uint clampedTick = Math.Clamp(requestedTick, minAllowed, _latestTick);

        int bestIdx = (_writeIndex - 1 + _ring.Length) % _ring.Length;
        uint bestDiff = uint.MaxValue;
        for (int i = 0; i < _count; i++)
        {
            int idx = (_writeIndex - 1 - i + _ring.Length) % _ring.Length;
            uint t = _ring[idx].Tick;
            uint diff = t >= clampedTick ? t - clampedTick : clampedTick - t;
            if (diff < bestDiff)
            {
                bestDiff = diff;
                bestIdx = idx;
                if (diff == 0) break;
            }
        }

        poses = _ring[bestIdx].Poses;
        return true;
    }

    /// <summary>
    /// Rewinds player hitboxes to requestedTick (clamped) and tests a hitscan ray against all
    /// alive opponents up to maxDistance (which should already be clipped by static world geometry).
    /// </summary>
    public bool RewindAndRaycast(
        uint requestedTick,
        long shooterPeerId,
        Vector3 rayOrigin,
        Vector3 rayDir,
        float maxDistance,
        out LagCompHit hit)
    {
        hit = default;
        if (!TryGetPosesAtTick(requestedTick, out var poses))
        {
            return false;
        }

        Vector3 dir = Vector3.Normalize(rayDir);
        float closestDist = maxDistance;
        bool found = false;

        for (int i = 0; i < poses.Length; i++)
        {
            var pose = poses[i];
            if (!pose.IsAlive || pose.PeerId == shooterPeerId)
            {
                continue;
            }

            if (IntersectRayVerticalCapsule(
                    rayOrigin,
                    dir,
                    pose.FeetPosition,
                    pose.Radius,
                    pose.Height,
                    closestDist,
                    out float hitDist))
            {
                closestDist = hitDist;
                Vector3 hitPoint = rayOrigin + dir * hitDist;
                bool isHeadshot = (hitPoint.Y - pose.FeetPosition.Y) >= _config.HeadshotHeightThreshold;
                hit = new LagCompHit(pose.PeerId, hitDist, hitPoint, isHeadshot);
                found = true;
            }
        }

        return found;
    }

    /// <summary>
    /// Analytic intersection between a ray and a vertical capsule whose bottom touches feetPos.Y
    /// and top touches feetPos.Y + height.
    /// </summary>
    public static bool IntersectRayVerticalCapsule(
        Vector3 origin,
        Vector3 dir,
        Vector3 feetPos,
        float radius,
        float height,
        float maxDist,
        out float hitDist)
    {
        float bottomSphereY = feetPos.Y + radius;
        float topSphereY = feetPos.Y + MathF.Max(height - radius, radius);
        float best = maxDist;
        bool hit = false;

        // 1. Infinite cylinder along Y centered at (feetPos.X, *, feetPos.Z)
        float ox = origin.X - feetPos.X;
        float oz = origin.Z - feetPos.Z;
        float a = dir.X * dir.X + dir.Z * dir.Z;
        float b = 2.0f * (ox * dir.X + oz * dir.Z);
        float c = ox * ox + oz * oz - radius * radius;

        if (a > 1e-8f)
        {
            float disc = b * b - 4.0f * a * c;
            if (disc >= 0.0f)
            {
                float sqrtD = MathF.Sqrt(disc);
                float t = (-b - sqrtD) / (2.0f * a);
                if (t < 0.0f) t = (-b + sqrtD) / (2.0f * a);

                if (t >= 0.0f && t < best)
                {
                    float y = origin.Y + dir.Y * t;
                    if (y >= bottomSphereY && y <= topSphereY)
                    {
                        best = t;
                        hit = true;
                    }
                }
            }
        }

        // 2. Top and bottom hemispherical caps
        if (IntersectRaySphere(origin, dir, new Vector3(feetPos.X, topSphereY, feetPos.Z), radius, best, out float tTop))
        {
            best = tTop;
            hit = true;
        }

        if (IntersectRaySphere(origin, dir, new Vector3(feetPos.X, bottomSphereY, feetPos.Z), radius, best, out float tBot))
        {
            best = tBot;
            hit = true;
        }

        hitDist = best;
        return hit;
    }

    private static bool IntersectRaySphere(
        Vector3 origin,
        Vector3 dir,
        Vector3 center,
        float radius,
        float maxDist,
        out float hitDist)
    {
        Vector3 oc = origin - center;
        float b = Vector3.Dot(oc, dir);
        float c = Vector3.Dot(oc, oc) - radius * radius;
        float disc = b * b - c;
        if (disc < 0.0f)
        {
            hitDist = 0.0f;
            return false;
        }

        float sqrtD = MathF.Sqrt(disc);
        float t = -b - sqrtD;
        if (t < 0.0f) t = -b + sqrtD;
        if (t >= 0.0f && t < maxDist)
        {
            hitDist = t;
            return true;
        }

        hitDist = 0.0f;
        return false;
    }
}
