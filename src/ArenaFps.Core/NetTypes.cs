using System;
using System.IO;
using System.Numerics;

namespace ArenaFps.Core;

[Flags]
public enum InputButtons : byte
{
    None = 0,
    Jump = 1 << 0,
    Fire = 1 << 1,
}

/// <summary>
/// Compact per-tick input command sent from client to server and buffered for prediction.
/// </summary>
public readonly record struct PlayerInputCmd(
    uint Tick,
    uint ClientViewTick,
    float MoveRight,
    float MoveForward,
    float Yaw,
    float Pitch,
    InputButtons Buttons)
{
    public const int WireSize = 25;
    private const InputButtons ValidButtonsMask = InputButtons.Jump | InputButtons.Fire;

    public bool HasButton(InputButtons button) => (Buttons & button) != 0;

    public byte[] ToBytes()
    {
        using var ms = new MemoryStream(WireSize);
        using var bw = new BinaryWriter(ms);
        bw.Write(Tick);
        bw.Write(ClientViewTick);
        bw.Write(MoveRight);
        bw.Write(MoveForward);
        bw.Write(Yaw);
        bw.Write(Pitch);
        bw.Write((byte)(Buttons & ValidButtonsMask));
        return ms.ToArray();
    }

    public static bool TryFromBytes(byte[]? data, out PlayerInputCmd cmd, SimConfig? config = null)
    {
        if (data == null || data.Length != WireSize)
        {
            cmd = default;
            return false;
        }

        using var ms = new MemoryStream(data, writable: false);
        using var br = new BinaryReader(ms);
        uint tick = br.ReadUInt32();
        uint viewTick = br.ReadUInt32();
        float moveRight = br.ReadSingle();
        float moveForward = br.ReadSingle();
        float yaw = br.ReadSingle();
        float pitch = br.ReadSingle();
        var buttons = (InputButtons)br.ReadByte() & ValidButtonsMask;

        if (!float.IsFinite(moveRight) || !float.IsFinite(moveForward) ||
            !float.IsFinite(yaw) || !float.IsFinite(pitch))
        {
            cmd = default;
            return false;
        }

        float maxPitch = (config ?? SimConfig.Default).MaxPitchRad;
        cmd = new PlayerInputCmd(
            tick,
            viewTick,
            Math.Clamp(moveRight, -1.0f, 1.0f),
            Math.Clamp(moveForward, -1.0f, 1.0f),
            yaw,
            Math.Clamp(pitch, -maxPitch, maxPitch),
            buttons);
        return true;
    }
}

/// <summary>
/// Authoritative per-player state broadcast in server snapshots.
/// </summary>
public readonly record struct PlayerSnapshot(
    long PeerId,
    uint ServerTick,
    uint LastProcessedInputTick,
    Vector3 Position,
    Vector3 Velocity,
    float Yaw,
    float Pitch,
    bool IsGrounded,
    int Health,
    bool IsAlive,
    int Kills,
    int Deaths)
{
    public const int WireSize = 62;

    public void WriteTo(BinaryWriter bw)
    {
        bw.Write(PeerId);
        bw.Write(ServerTick);
        bw.Write(LastProcessedInputTick);
        bw.Write(Position.X);
        bw.Write(Position.Y);
        bw.Write(Position.Z);
        bw.Write(Velocity.X);
        bw.Write(Velocity.Y);
        bw.Write(Velocity.Z);
        bw.Write(Yaw);
        bw.Write(Pitch);
        bw.Write(IsGrounded);
        bw.Write(Health);
        bw.Write(IsAlive);
        bw.Write(Kills);
        bw.Write(Deaths);
    }

    public static bool TryReadFrom(BinaryReader br, out PlayerSnapshot snapshot)
    {
        long peerId = br.ReadInt64();
        uint serverTick = br.ReadUInt32();
        uint lastAck = br.ReadUInt32();
        var pos = new Vector3(br.ReadSingle(), br.ReadSingle(), br.ReadSingle());
        var vel = new Vector3(br.ReadSingle(), br.ReadSingle(), br.ReadSingle());
        float yaw = br.ReadSingle();
        float pitch = br.ReadSingle();
        bool grounded = br.ReadBoolean();
        int health = br.ReadInt32();
        bool alive = br.ReadBoolean();
        int kills = br.ReadInt32();
        int deaths = br.ReadInt32();

        if (!IsFinite(pos) || !IsFinite(vel) || !float.IsFinite(yaw) || !float.IsFinite(pitch))
        {
            snapshot = default;
            return false;
        }

        snapshot = new PlayerSnapshot(
            peerId, serverTick, lastAck, pos, vel, yaw, pitch, grounded, health, alive, kills, deaths);
        return true;
    }

    private static bool IsFinite(Vector3 v) =>
        float.IsFinite(v.X) && float.IsFinite(v.Y) && float.IsFinite(v.Z);
}

public static class SnapshotCodec
{
    private const int HeaderSize = 6;

    public static byte[] EncodeWorldSnapshot(uint serverTick, PlayerSnapshot[] players)
    {
        if (players.Length > ushort.MaxValue)
        {
            throw new ArgumentOutOfRangeException(nameof(players), "Snapshot exceeds maximum player count.");
        }

        using var ms = new MemoryStream(HeaderSize + players.Length * PlayerSnapshot.WireSize);
        using var bw = new BinaryWriter(ms);
        bw.Write(serverTick);
        bw.Write((ushort)players.Length);
        for (int i = 0; i < players.Length; i++)
        {
            players[i].WriteTo(bw);
        }
        return ms.ToArray();
    }

    public static bool TryDecodeWorldSnapshot(byte[]? data, out uint serverTick, out PlayerSnapshot[] players)
    {
        if (data == null || data.Length < HeaderSize)
        {
            serverTick = 0;
            players = Array.Empty<PlayerSnapshot>();
            return false;
        }

        using var ms = new MemoryStream(data, writable: false);
        using var br = new BinaryReader(ms);
        serverTick = br.ReadUInt32();
        ushort count = br.ReadUInt16();

        long expectedBytes = HeaderSize + (long)count * PlayerSnapshot.WireSize;
        if (data.Length != expectedBytes)
        {
            serverTick = 0;
            players = Array.Empty<PlayerSnapshot>();
            return false;
        }

        players = new PlayerSnapshot[count];
        for (int i = 0; i < count; i++)
        {
            if (!PlayerSnapshot.TryReadFrom(br, out players[i]))
            {
                serverTick = 0;
                players = Array.Empty<PlayerSnapshot>();
                return false;
            }
        }

        return true;
    }
}
