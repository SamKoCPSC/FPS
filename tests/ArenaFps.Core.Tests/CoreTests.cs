using System;
using System.Numerics;
using ArenaFps.Core;

namespace ArenaFps.Core.Tests;

internal static class Program
{
    private static int _passed;
    private static int _failed;

    private static int Main()
    {
        Run("PMove_GroundAccelerationAndFriction", TestGroundAccelerationAndFriction);
        Run("PMove_AirStrafingGainsSpeedAboveGroundCap", TestAirStrafingGainsSpeed);
        Run("PMove_BunnyHopPreservesHorizontalSpeed", TestBunnyHopPreservesSpeed);
        Run("PMove_BunnyHopOnJumpPadPreservesHigherLaunchVelocity", TestBunnyHopPreservesJumpPadLaunch);
        Run("NetTypes_InputAndSnapshotBinaryRoundTrip", TestBinaryRoundTrip);
        Run("NetTypes_RejectsTruncatedNonFiniteAndClampsPitch", TestPacketValidationEdgeCases);
        Run("ClientPrediction_ReconcilesOnPositionAndVelocityDivergence", TestClientPredictionReconcile);
        Run("SnapshotInterpolator_LerpsPositionWrapsYawAndSnapsRespawn", TestSnapshotInterpolation);
        Run("SnapshotInterpolator_RejectsOutOfOrderAndClampsBounds", TestSnapshotInterpolatorBounds);
        Run("LagComp_RewindsTargetDetectsBodyVsHeadAndFiltersDeadSelf", TestLagCompensationRewind);
        Run("LagComp_ClampsRewindWindowOccludesWallsAndSelectsClosest", TestLagCompClampingOcclusionClosest);
        Run("LagComp_RingBufferWraparoundAndClear", TestLagCompWraparoundAndClear);

        Console.WriteLine($"\nSummary: {_passed} passed, {_failed} failed.");
        return _failed == 0 ? 0 : 1;
    }

    private static void Run(string name, Action test)
    {
        try
        {
            test();
            _passed++;
            Console.WriteLine($"[PASS] {name}");
        }
        catch (Exception ex)
        {
            _failed++;
            Console.WriteLine($"[FAIL] {name}: {ex.Message}");
        }
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static void TestGroundAccelerationAndFriction()
    {
        var cfg = SimConfig.Default;
        Vector3 vel = Vector3.Zero;

        // Accelerate forward (-Z) for 1 second (64 ticks)
        var forwardCmd = new PlayerInputCmd(1, 0, 0, 1, 0, 0, InputButtons.None);
        for (int i = 0; i < 64; i++)
        {
            vel = PMove.StepVelocity(vel, true, forwardCmd, cfg.TickDelta, cfg);
        }

        float topSpeed = PMove.HorizontalSpeed(vel);
        Assert(topSpeed > cfg.MaxGroundSpeed * 0.98f && topSpeed <= cfg.MaxGroundSpeed + 0.01f,
            $"Expected speed near {cfg.MaxGroundSpeed}, got {topSpeed}");
        Assert(vel.Z < -cfg.MaxGroundSpeed * 0.98f, $"Expected movement along -Z, got {vel}");

        // Release keys and verify friction stops player
        var idleCmd = new PlayerInputCmd(2, 0, 0, 0, 0, 0, InputButtons.None);
        for (int i = 0; i < 64; i++)
        {
            vel = PMove.StepVelocity(vel, true, idleCmd, cfg.TickDelta, cfg);
        }

        Assert(PMove.HorizontalSpeed(vel) < 0.01f, $"Expected player to stop, speed={PMove.HorizontalSpeed(vel)}");
    }

    private static void TestAirStrafingGainsSpeed()
    {
        var cfg = SimConfig.Default;
        Vector3 vel = new(0, cfg.JumpVelocity, -cfg.MaxGroundSpeed);
        float yaw = 0.0f;

        // Hold strafe-right (+1) while smoothly turning right (negative yaw in Godot)
        for (int i = 0; i < 40; i++)
        {
            yaw -= 0.03f;
            var cmd = new PlayerInputCmd((uint)(i + 1), 0, 1.0f, 0.0f, yaw, 0.0f, InputButtons.None);
            vel = PMove.StepVelocity(vel, false, cmd, cfg.TickDelta, cfg);
        }

        float finalHoriz = PMove.HorizontalSpeed(vel);
        Assert(finalHoriz > cfg.MaxGroundSpeed + 0.5f,
            $"Expected air-strafe speed gain above {cfg.MaxGroundSpeed}, got {finalHoriz:F2}");
    }

    private static void TestBunnyHopPreservesSpeed()
    {
        var cfg = SimConfig.Default;
        Vector3 vel = new(0, 0, -12.0f);
        var jumpCmd = new PlayerInputCmd(1, 0, 0, 0, 0, 0, InputButtons.Jump);
        Vector3 next = PMove.StepVelocity(vel, true, jumpCmd, cfg.TickDelta, cfg);

        Assert(MathF.Abs(next.Y - cfg.JumpVelocity) < 1e-4f, $"Expected JumpVelocity {cfg.JumpVelocity}, got {next.Y}");
        Assert(MathF.Abs(PMove.HorizontalSpeed(next) - 12.0f) < 1e-4f,
            $"Expected bunny-hop to preserve 12.0 m/s, got {PMove.HorizontalSpeed(next)}");
    }

    private static void TestBunnyHopPreservesJumpPadLaunch()
    {
        var cfg = SimConfig.Default;
        Vector3 vel = new(0, 16.0f, -9.0f);
        var jumpCmd = new PlayerInputCmd(1, 0, 0, 0, 0, 0, InputButtons.Jump);
        Vector3 next = PMove.StepVelocity(vel, true, jumpCmd, cfg.TickDelta, cfg);

        Assert(MathF.Abs(next.Y - 16.0f) < 1e-4f,
            $"Expected bunny-hop on jump pad to keep 16.0 m/s launch, got {next.Y}");
    }

    private static void TestBinaryRoundTrip()
    {
        var cmd = new PlayerInputCmd(42, 36, -0.5f, 1.0f, 1.23f, -0.45f, InputButtons.Jump | InputButtons.Fire);
        Assert(PlayerInputCmd.TryFromBytes(cmd.ToBytes(), out var decodedCmd), "Valid input packet failed to decode");
        Assert(decodedCmd == cmd, $"PlayerInputCmd round-trip mismatch: {decodedCmd} vs {cmd}");

        var snaps = new[]
        {
            new PlayerSnapshot(1, 100, 99, new Vector3(1, 2, 3), new Vector3(4, 5, 6), 0.5f, -0.2f, true, 100, true, 3, 1),
            new PlayerSnapshot(2, 100, 95, new Vector3(-7, 0, 8), new Vector3(0, -2, 1), -1.1f, 0.3f, false, 55, true, 1, 2),
        };
        byte[] bytes = SnapshotCodec.EncodeWorldSnapshot(100, snaps);
        Assert(SnapshotCodec.TryDecodeWorldSnapshot(bytes, out uint tick, out var decodedSnaps),
            "Valid world snapshot failed to decode");
        Assert(tick == 100 && decodedSnaps.Length == 2, "Snapshot header mismatch");
        Assert(decodedSnaps[0] == snaps[0] && decodedSnaps[1] == snaps[1], "Snapshot payload mismatch");
    }

    private static void TestPacketValidationEdgeCases()
    {
        // Truncated, oversized, and null input packets
        Assert(!PlayerInputCmd.TryFromBytes(null, out _), "Null input should fail");
        Assert(!PlayerInputCmd.TryFromBytes(new byte[10], out _), "Truncated input should fail");
        Assert(!PlayerInputCmd.TryFromBytes(new byte[PlayerInputCmd.WireSize + 1], out _), "Oversized input should fail");

        // Non-finite floats in input packet
        var nanCmd = new PlayerInputCmd(1, 0, float.NaN, 0, 0, 0, InputButtons.None);
        Assert(!PlayerInputCmd.TryFromBytes(nanCmd.ToBytes(), out _), "NaN MoveRight should fail");

        var infYawCmd = new PlayerInputCmd(1, 0, 0, 0, float.PositiveInfinity, 0, InputButtons.None);
        Assert(!PlayerInputCmd.TryFromBytes(infYawCmd.ToBytes(), out _), "Infinity Yaw should fail");

        // Out-of-range pitch and movement axes are clamped, unknown button bits are masked
        var extremeCmd = new PlayerInputCmd(5, 4, 3.0f, -2.5f, 0.5f, 4.0f, (InputButtons)0xFF);
        Assert(PlayerInputCmd.TryFromBytes(extremeCmd.ToBytes(), out var clamped), "Extreme finite cmd should decode clamped");
        Assert(clamped.MoveRight == 1.0f && clamped.MoveForward == -1.0f, "Movement axes not clamped to [-1, 1]");
        Assert(MathF.Abs(clamped.Pitch - SimConfig.Default.MaxPitchRad) < 1e-5f, $"Pitch not clamped: {clamped.Pitch}");
        Assert(clamped.Buttons == (InputButtons.Jump | InputButtons.Fire), $"Invalid button bits not masked: {clamped.Buttons}");

        // Truncated, lying-count, and NaN world snapshots
        Assert(!SnapshotCodec.TryDecodeWorldSnapshot(null, out _, out _), "Null snapshot should fail");
        Assert(!SnapshotCodec.TryDecodeWorldSnapshot(new byte[4], out _, out _), "Short snapshot header should fail");

        // Header claims 100 players with 0 payload bytes
        byte[] lyingHeader = new byte[] { 1, 0, 0, 0, 100, 0 };
        Assert(!SnapshotCodec.TryDecodeWorldSnapshot(lyingHeader, out _, out _), "Mismatched player count should fail");

        var nanSnap = new[]
        {
            new PlayerSnapshot(1, 10, 9, new Vector3(float.NaN, 0, 0), Vector3.Zero, 0, 0, true, 100, true, 0, 0),
        };
        byte[] nanBytes = SnapshotCodec.EncodeWorldSnapshot(10, nanSnap);
        Assert(!SnapshotCodec.TryDecodeWorldSnapshot(nanBytes, out _, out _), "NaN snapshot should fail");
    }

    private static void TestClientPredictionReconcile()
    {
        var buffer = new ClientPredictionBuffer(SimConfig.Default);
        for (uint t = 1; t <= 6; t++)
        {
            var cmd = new PlayerInputCmd(t, 0, 0, 1, 0, 0, InputButtons.None);
            buffer.Record(cmd, new Vector3(0, 0, -t), new Vector3(0, 0, -9));
        }

        // Within position & velocity thresholds -> no correction needed, drops ticks 1..2
        bool corrected = buffer.Reconcile(2, new Vector3(0, 0, -2.01f), new Vector3(0, 0, -9.1f), out var replay);
        Assert(!corrected && replay.Count == 0, "Should not reconcile within position and velocity thresholds");
        Assert(buffer.PendingCount == 4, $"Expected 4 pending inputs, got {buffer.PendingCount}");

        // Position matches exactly, but velocity diverges (e.g. jump pad impulse) -> must reconcile
        corrected = buffer.Reconcile(3, new Vector3(0, 0, -3.0f), new Vector3(0, 16.0f, -9.0f), out replay);
        Assert(corrected, "Expected reconciliation on velocity-only divergence");
        Assert(replay.Count == 3 && replay[0].Tick == 4 && replay[2].Tick == 6,
            $"Expected replay of ticks [4..6], got count={replay.Count}");

        // Divergent position at tick 4 -> requires replay of ticks 5 and 6
        corrected = buffer.Reconcile(4, new Vector3(0, 0, -3.5f), new Vector3(0, 0, -9), out replay);
        Assert(corrected, "Expected reconciliation when position error exceeds threshold");
        Assert(replay.Count == 2 && replay[0].Tick == 5 && replay[1].Tick == 6,
            $"Expected replay of ticks [5, 6], got count={replay.Count}");
    }

    private static void TestSnapshotInterpolation()
    {
        var interp = new SnapshotInterpolator();
        interp.Push(new PlayerSnapshot(2, 10, 10, new Vector3(0, 0, 0), Vector3.Zero, 3.0f, 0.0f, true, 100, true, 0, 0));
        interp.Push(new PlayerSnapshot(2, 20, 20, new Vector3(10, 0, 0), Vector3.Zero, -3.0f, 0.2f, true, 100, true, 0, 0));

        Assert(interp.TrySample(15.0, out var pose), "Expected valid interpolated sample");
        Assert(pose.IsAlive, "Expected interpolated pose to be alive");
        Assert(MathF.Abs(pose.Position.X - 5.0f) < 1e-4f, $"Expected X=5, got {pose.Position.X}");
        // Shortest-arc lerp between +3.0 and -3.0 rad passes through PI (~3.14159), not 0
        Assert(MathF.Abs(MathF.Abs(pose.Yaw) - MathF.PI) < 0.05f, $"Expected yaw near PI, got {pose.Yaw}");

        // Death at tick 25, respawn across map at tick 30 -> must stay dead before respawn and snap at spawn (no streak)
        interp.Push(new PlayerSnapshot(2, 25, 25, new Vector3(10, 0, 0), Vector3.Zero, 0, 0, true, 0, false, 0, 1));
        interp.Push(new PlayerSnapshot(2, 29, 25, new Vector3(10, 0, 0), Vector3.Zero, 0, 0, true, 0, false, 0, 1));
        interp.Push(new PlayerSnapshot(2, 30, 30, new Vector3(-18, 0.5f, -18), Vector3.Zero, 1.0f, 0, true, 100, true, 0, 1));

        Assert(interp.TrySample(27.0, out var deadPose) && !deadPose.IsAlive, "Expected dead pose at tick 27");
        Assert(interp.TrySample(29.5, out var respawnPose), "Expected sample across respawn tick");
        Assert(respawnPose.IsAlive, "Expected alive pose on respawn snap");
        Assert(Vector3.Distance(respawnPose.Position, new Vector3(-18, 0.5f, -18)) < 1e-4f,
            $"Expected direct snap to spawn point without streaking, got {respawnPose.Position}");
    }

    private static void TestSnapshotInterpolatorBounds()
    {
        var interp = new SnapshotInterpolator();
        Assert(!interp.TrySample(0, out _), "Empty interpolator should return false");

        interp.Push(new PlayerSnapshot(2, 10, 10, new Vector3(1, 0, 0), Vector3.Zero, 0, 0, true, 100, true, 0, 0));
        interp.Push(new PlayerSnapshot(2, 10, 10, new Vector3(99, 0, 0), Vector3.Zero, 0, 0, true, 100, true, 0, 0)); // duplicate
        interp.Push(new PlayerSnapshot(2, 5, 5, new Vector3(88, 0, 0), Vector3.Zero, 0, 0, true, 100, true, 0, 0));   // out-of-order
        interp.Push(new PlayerSnapshot(2, 20, 20, new Vector3(5, 0, 0), Vector3.Zero, 0, 0, true, 100, true, 0, 0));

        Assert(interp.Count == 2, $"Duplicate and out-of-order snapshots should be ignored, count={interp.Count}");
        Assert(interp.TrySample(2.0, out var low) && MathF.Abs(low.Position.X - 1.0f) < 1e-4f, "Should clamp below first tick");
        Assert(interp.TrySample(50.0, out var high) && MathF.Abs(high.Position.X - 5.0f) < 1e-4f, "Should clamp above last tick");
    }

    private static void TestLagCompensationRewind()
    {
        var cfg = SimConfig.Default;
        var history = new LagCompensationHistory(cfg);

        for (uint t = 10; t <= 20; t++)
        {
            history.RecordTick(t, new[]
            {
                new CapsulePose(1, new Vector3(0, 0, 10), cfg.PlayerRadius, cfg.PlayerHeight, true),
                new CapsulePose(2, new Vector3(t - 10, 0, 0), cfg.PlayerRadius, cfg.PlayerHeight, true),
                new CapsulePose(3, new Vector3(4, 0, 5), cfg.PlayerRadius, cfg.PlayerHeight, false), // dead blocker in front
            });
        }

        // At server tick 20, victim 2 is at X=10, but shooter saw victim 2 at tick 14 (X=4).
        // Dead peer 3 sits closer at (4, 0, 5) and must be ignored.
        Vector3 headOrigin = new(4.0f, 1.55f, 10.0f);
        Vector3 dir = new(0.0f, 0.0f, -1.0f);

        bool headHit = history.RewindAndRaycast(14, shooterPeerId: 1, headOrigin, dir, 50.0f, out var headResult);
        Assert(headHit && headResult.HitPeerId == 2 && headResult.IsHeadshot,
            "Expected lag-compensated headshot on peer 2 ignoring dead peer 3");

        // Body shot at Y=0.9m (< HeadshotHeightThreshold 1.35m) must register as non-headshot
        Vector3 bodyOrigin = new(4.0f, 0.9f, 10.0f);
        bool bodyHit = history.RewindAndRaycast(14, shooterPeerId: 1, bodyOrigin, dir, 50.0f, out var bodyResult);
        Assert(bodyHit && bodyResult.HitPeerId == 2 && !bodyResult.IsHeadshot,
            "Expected body shot at Y=0.9m to set IsHeadshot=false");

        // Shooter must never hit themselves even when firing from inside own capsule
        bool selfHit = history.RewindAndRaycast(20, shooterPeerId: 1, new Vector3(0, 1.0f, 10), dir, 50.0f, out _);
        Assert(!selfHit, "Shooter should never hit own capsule");
    }

    private static void TestLagCompClampingOcclusionClosest()
    {
        var cfg = SimConfig.Default;
        var history = new LagCompensationHistory(cfg);

        for (uint t = 1; t <= 40; t++)
        {
            history.RecordTick(t, new[]
            {
                new CapsulePose(2, new Vector3(t == 1 ? 0.0f : 50.0f, 0, 0), cfg.PlayerRadius, cfg.PlayerHeight, true),
                new CapsulePose(3, new Vector3(50.0f, 0, -5.0f), cfg.PlayerRadius, cfg.PlayerHeight, true), // behind peer 2
            });
        }

        // Requesting tick 1 when latest is 40 must be clamped to 40 - MaxRewindTicks (24), where victim is at X=50
        bool hitOld = history.RewindAndRaycast(1, 1, new Vector3(0, 1, 10), new Vector3(0, 0, -1), 50.0f, out _);
        Assert(!hitOld, "Rewind beyond MaxRewindTicks should be clamped and miss");

        // Victim at X=50, Z=0 is at distance ~9.6 from (50, 1, 10); wall at distance 5 must occlude shot
        bool hitThroughWall = history.RewindAndRaycast(40, 1, new Vector3(50, 1, 10), new Vector3(0, 0, -1), 5.0f, out _);
        Assert(!hitThroughWall, "Shot occluded by wall should miss");

        // Aligned targets (peer 2 at Z=0, peer 3 at Z=-5) -> closest target (peer 2) must win
        bool hitClosest = history.RewindAndRaycast(40, 1, new Vector3(50, 1, 10), new Vector3(0, 0, -1), 50.0f, out var closest);
        Assert(hitClosest && closest.HitPeerId == 2, $"Expected closest target peer 2, got {closest.HitPeerId}");
    }

    private static void TestLagCompWraparoundAndClear()
    {
        var cfg = SimConfig.Default;
        var history = new LagCompensationHistory(cfg, capacity: 24);

        for (uint t = 1; t <= 100; t++)
        {
            history.RecordTick(t, new[]
            {
                new CapsulePose(2, new Vector3(t, 0, 0), cfg.PlayerRadius, cfg.PlayerHeight, true),
            });
        }

        // Tick 90 is within MaxRewindTicks (16) of tick 100 after multiple ring-buffer wraparounds
        bool hit = history.RewindAndRaycast(90, 1, new Vector3(90, 1.0f, 10), new Vector3(0, 0, -1), 30.0f, out var result);
        Assert(hit && result.HitPeerId == 2, "Expected ring-buffer lookup to succeed after wraparound");

        history.Clear();
        Assert(!history.TryGetPosesAtTick(100, out _), "Cleared history should return false");
    }
}
