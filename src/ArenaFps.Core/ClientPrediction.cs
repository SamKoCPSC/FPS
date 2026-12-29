using System.Collections.Generic;
using System.Numerics;

namespace ArenaFps.Core;

public readonly record struct PredictedFrame(
    PlayerInputCmd Input,
    Vector3 Position,
    Vector3 Velocity);

/// <summary>
/// Manages local client input history and server reconciliation checks.
/// </summary>
public sealed class ClientPredictionBuffer
{
    private readonly List<PredictedFrame> _history = new();
    private readonly SimConfig _config;

    public ClientPredictionBuffer(SimConfig? config = null)
    {
        _config = config ?? SimConfig.Default;
    }

    public int PendingCount => _history.Count;

    public void Record(PlayerInputCmd input, Vector3 predictedPosition, Vector3 predictedVelocity)
    {
        _history.Add(new PredictedFrame(input, predictedPosition, predictedVelocity));
        while (_history.Count > _config.MaxInputHistory)
        {
            _history.RemoveAt(0);
        }
    }

    public void Clear() => _history.Clear();

    /// <summary>
    /// Compares an authoritative server snapshot against the predicted state at ackedTick.
    /// Drops all acknowledged frames. Returns true if the client must snap to serverPos/serverVel
    /// and replay the returned unacknowledged inputs.
    /// </summary>
    public bool Reconcile(
        uint ackedTick,
        Vector3 serverPos,
        Vector3 serverVel,
        out List<PlayerInputCmd> unackedInputs)
    {
        unackedInputs = new List<PlayerInputCmd>();

        int ackIndex = -1;
        for (int i = 0; i < _history.Count; i++)
        {
            if (_history[i].Input.Tick == ackedTick)
            {
                ackIndex = i;
                break;
            }
        }

        bool needsCorrection;
        if (ackIndex >= 0)
        {
            float posError = Vector3.Distance(_history[ackIndex].Position, serverPos);
            float velError = Vector3.Distance(_history[ackIndex].Velocity, serverVel);
            needsCorrection = posError > _config.ReconcileErrorThreshold
                || velError > _config.ReconcileVelocityThreshold;
            _history.RemoveRange(0, ackIndex + 1);
        }
        else
        {
            _history.RemoveAll(f => f.Input.Tick <= ackedTick);
            // No matching predicted frame (e.g. server ran an idle tick after history pruned it); snap to server state.
            needsCorrection = true;
        }

        if (needsCorrection)
        {
            for (int i = 0; i < _history.Count; i++)
            {
                unackedInputs.Add(_history[i].Input);
            }
        }

        return needsCorrection;
    }

    /// <summary>
    /// Updates the stored predicted position/velocity for an unacknowledged input after replay.
    /// </summary>
    public void UpdateFrame(uint tick, Vector3 position, Vector3 velocity)
    {
        for (int i = 0; i < _history.Count; i++)
        {
            if (_history[i].Input.Tick == tick)
            {
                _history[i] = new PredictedFrame(_history[i].Input, position, velocity);
                return;
            }
        }
    }
}
