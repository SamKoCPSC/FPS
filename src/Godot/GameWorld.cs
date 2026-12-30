using System;
using System.Collections.Generic;
using ArenaFps.Core;
using Godot;
using NumVec3 = System.Numerics.Vector3;

namespace ArenaFps.GodotGame;

/// <summary>
/// Authoritative 64 Hz simulation manager:
/// - Server: processes queued client inputs, runs PMove + lag-compensated hitscan, broadcasts snapshots.
/// - Client: samples local input, runs prediction, sends input packets, applies snapshots & interpolates remote peers.
/// </summary>
public partial class GameWorld : Node3D
{
    [Export]
    public PackedScene PlayerScene { get; set; } = null!;

    private NetworkManager _net = null!;
    private HudController _hud = null!;
    private Node3D _playersRoot = null!;
    private Node3D _fxRoot = null!;
    private readonly List<Vector3> _spawnPoints = new();

    private readonly Dictionary<long, PlayerController> _players = new();
    private readonly Dictionary<long, Queue<PlayerInputCmd>> _serverInputQueues = new();
    private readonly LagCompensationHistory _lagComp = new(SimConfig.Default);
    private readonly List<(PlayerController Shooter, PlayerInputCmd Cmd)> _pendingShots = new();
    private readonly HashSet<long> _presentPeers = new();
    private readonly List<long> _stalePeers = new();

    private PlayerSnapshot? _pendingLocalSnapshot;
    private uint _serverTick;
    private uint _clientTick;
    private uint _latestReceivedServerTick;
    private double _remoteRenderTick;
    private int _spawnCursor;
    private bool _sessionRunning;
    private bool _isServer;

    public override void _Ready()
    {
        _net = GetNode<NetworkManager>("../NetworkManager");
        _hud = GetNode<HudController>("../HudController");
        _playersRoot = GetNode<Node3D>("Players");
        _fxRoot = GetNode<Node3D>("Fx");

        var spawnsNode = GetNodeOrNull<Node3D>("Arena/SpawnPoints");
        if (spawnsNode != null)
        {
            foreach (Node child in spawnsNode.GetChildren())
            {
                if (child is Node3D marker)
                {
                    _spawnPoints.Add(marker.GlobalPosition);
                }
            }
        }

        if (_spawnPoints.Count == 0)
        {
            _spawnPoints.Add(new Vector3(0, 1.5f, 0));
        }

        _net.SessionStarted += OnSessionStarted;
        _net.SessionClosed += OnSessionClosed;
        _net.SessionEnded += OnSessionEnded;
        _net.PeerJoined += OnPeerJoined;
        _net.PeerLeft += OnPeerLeft;
    }

    public override void _Process(double delta)
    {
        if (!_sessionRunning || _isServer)
        {
            return;
        }

        // Advance smooth remote render clock behind latest server tick
        double targetRenderTick = Math.Max(0.0, _latestReceivedServerTick - SimConfig.Default.InterpDelayTicks);
        if (_remoteRenderTick < targetRenderTick - 4.0 || _remoteRenderTick > targetRenderTick + 4.0)
        {
            _remoteRenderTick = targetRenderTick;
        }
        else
        {
            _remoteRenderTick += delta * SimConfig.Default.TickRate;
            // Gently pull toward target render tick to absorb jitter
            _remoteRenderTick += (targetRenderTick - _remoteRenderTick) * Math.Min(1.0, delta * 5.0);
        }

        foreach (var player in _players.Values)
        {
            player.UpdateRemoteInterpolation(_remoteRenderTick);
        }
    }

    public override void _PhysicsProcess(double delta)
    {
        if (!_sessionRunning ||
            Multiplayer.MultiplayerPeer?.GetConnectionStatus() != MultiplayerPeer.ConnectionStatus.Connected)
        {
            return;
        }

        float dt = SimConfig.Default.TickDelta;

        if (_isServer)
        {
            StepServerTick(dt);
        }
        else
        {
            StepClientTick(dt);
        }

        UpdateLocalHud();
    }

    private void OnSessionStarted(bool isServer, bool isDedicated)
    {
        ClearWorld();
        _isServer = isServer;
        _sessionRunning = true;
        _serverTick = 0;
        _clientTick = 0;
        _latestReceivedServerTick = 0;
        _remoteRenderTick = 0;

        if (isServer && !isDedicated)
        {
            // Listen-server host spawns as peer 1
            SpawnPlayer(1, NextSpawnPoint());
        }

        if (!isDedicated)
        {
            _hud.ShowInGameHud();
            Input.MouseMode = Input.MouseModeEnum.Captured;
        }
    }

    private void OnSessionClosed()
    {
        _sessionRunning = false;
        ClearWorld();
    }

    private void OnSessionEnded(string reason)
    {
        _sessionRunning = false;
        ClearWorld();
        Input.MouseMode = Input.MouseModeEnum.Visible;
        _hud.ShowLobby(reason);
    }

    private void OnPeerJoined(long peerId)
    {
        if (!_isServer) return;
        SpawnPlayer(peerId, NextSpawnPoint());
        Rpc(MethodName.BroadcastKillfeedRpc, $"Peer {peerId} joined the arena");
    }

    private void OnPeerLeft(long peerId)
    {
        if (!_isServer) return;
        DespawnPlayer(peerId);
        Rpc(MethodName.DespawnPlayerRpc, peerId);
        Rpc(MethodName.BroadcastKillfeedRpc, $"Peer {peerId} left");
    }

    private void StepServerTick(float dt)
    {
        _serverTick++;

        // If listen server, sample host's local input directly while alive
        if (!_net.IsDedicatedServer && _players.TryGetValue(1, out var hostPlayer) && hostPlayer.IsAlive)
        {
            var hostInput = hostPlayer.SampleLocalInput(_serverTick, _serverTick);
            EnqueueServerInput(1, hostInput);
        }

        // 1. Advance movement/respawns for all players and collect shots fired this tick
        _pendingShots.Clear();
        foreach (var (peerId, player) in _players)
        {
            if (player.FireCooldownTicks > 0) player.FireCooldownTicks--;

            if (!player.IsAlive)
            {
                _serverInputQueues.Remove(peerId);
                player.RespawnTicks--;
                if (player.RespawnTicks <= 0)
                {
                    RespawnPlayer(player);
                }
                continue;
            }

            PlayerInputCmd cmd = DequeueLatestOrIdle(peerId, player);
            player.SimulateMovementTick(cmd, dt);
            player.LastProcessedInputTick = cmd.Tick;

            if (cmd.HasButton(InputButtons.Fire) && player.FireCooldownTicks <= 0)
            {
                player.FireCooldownTicks = SimConfig.Default.FireCooldownTicks;
                _pendingShots.Add((player, cmd));
            }
        }

        // 2. Record authoritative pre-damage poses so host shots & mutual same-tick shots are order-independent
        var poses = new CapsulePose[_players.Count];
        int pIdx = 0;
        foreach (var player in _players.Values)
        {
            poses[pIdx++] = new CapsulePose(
                player.PeerId,
                player.GlobalPosition.ToNumerics(),
                SimConfig.Default.PlayerRadius,
                SimConfig.Default.PlayerHeight,
                player.IsAlive);
        }
        _lagComp.RecordTick(_serverTick, poses);

        // 3. Resolve all shots fired this tick against recorded poses
        for (int i = 0; i < _pendingShots.Count; i++)
        {
            var (shooter, cmd) = _pendingShots[i];
            HandleServerShot(shooter, cmd);
        }

        // 4. Broadcast post-combat authoritative world snapshot to all remote clients
        var snapshots = new PlayerSnapshot[_players.Count];
        int sIdx = 0;
        foreach (var player in _players.Values)
        {
            snapshots[sIdx++] = new PlayerSnapshot(
                player.PeerId,
                _serverTick,
                player.LastProcessedInputTick,
                player.GlobalPosition.ToNumerics(),
                player.Velocity.ToNumerics(),
                player.Yaw,
                player.Pitch,
                player.IsOnFloor(),
                player.Health,
                player.IsAlive,
                player.Kills,
                player.Deaths);
        }

        Rpc(MethodName.ReceiveWorldSnapshotRpc, SnapshotCodec.EncodeWorldSnapshot(_serverTick, snapshots));
    }

    private void StepClientTick(float dt)
    {
        long localId = Multiplayer.GetUniqueId();
        if (!_players.TryGetValue(localId, out var localPlayer))
        {
            return;
        }

        if (_pendingLocalSnapshot is PlayerSnapshot localSnap)
        {
            _pendingLocalSnapshot = null;
            localPlayer.ApplyServerReconciliation(localSnap, dt);
        }

        if (!localPlayer.IsAlive)
        {
            return;
        }

        _clientTick++;
        uint viewTick = (uint)Math.Max(0, Math.Round(_remoteRenderTick));
        var cmd = localPlayer.SampleLocalInput(_clientTick, viewTick);

        // Local client-side prediction
        localPlayer.SimulateMovementTick(cmd, dt);
        localPlayer.Prediction.Record(cmd, localPlayer.GlobalPosition.ToNumerics(), localPlayer.Velocity.ToNumerics());

        // Send compact input command to server (peer 1)
        RpcId(1, MethodName.SubmitClientInputRpc, cmd.ToBytes());
    }

    private void HandleServerShot(PlayerController shooter, PlayerInputCmd cmd)
    {
        Vector3 eyeOrigin = shooter.GetEyePosition();
        NumVec3 lookDirNum = PMove.ComputeLookDirection(shooter.Yaw, shooter.Pitch);
        Vector3 lookDir = lookDirNum.ToGodot();
        Vector3 rayEnd = eyeOrigin + lookDir * SimConfig.Default.MaxShotDistance;

        // First clip shot against static world geometry (layer 1)
        var spaceState = GetWorld3D().DirectSpaceState;
        var query = PhysicsRayQueryParameters3D.Create(eyeOrigin, rayEnd, 1u);
        var worldHit = spaceState.IntersectRay(query);

        float maxPlayerDist = SimConfig.Default.MaxShotDistance;
        Vector3 finalHitPoint = rayEnd;
        if (worldHit.Count > 0)
        {
            Vector3 wallPoint = (Vector3)worldHit["position"];
            maxPlayerDist = eyeOrigin.DistanceTo(wallPoint);
            finalHitPoint = wallPoint;
        }

        // Rewind enemy hitboxes to shooter's view tick (clamped to MaxRewindTicks)
        uint rewindTick = shooter.PeerId == 1 ? _serverTick : cmd.ClientViewTick;
        bool hitPlayer = _lagComp.RewindAndRaycast(
            rewindTick,
            shooter.PeerId,
            eyeOrigin.ToNumerics(),
            lookDirNum,
            maxPlayerDist,
            out LagCompHit hit);

        bool confirmedHit = false;
        if (hitPlayer && _players.TryGetValue(hit.HitPeerId, out var victim) && victim.IsAlive)
        {
            confirmedHit = true;
            finalHitPoint = hit.HitPoint.ToGodot();
            int damage = hit.IsHeadshot ? SimConfig.Default.HeadDamage : SimConfig.Default.BodyDamage;
            victim.Health = Math.Max(0, victim.Health - damage);

            if (victim.Health <= 0)
            {
                victim.Velocity = Vector3.Zero;
                victim.SetAliveState(false);
                victim.RespawnTicks = SimConfig.Default.RespawnDelayTicks;
                _serverInputQueues.Remove(victim.PeerId);
                victim.Deaths++;
                shooter.Kills++;

                string tag = hit.IsHeadshot ? " [HEADSHOT]" : "";
                Rpc(MethodName.BroadcastKillfeedRpc, $"Peer {shooter.PeerId} fragged Peer {victim.PeerId}{tag}");
            }
        }

        Rpc(MethodName.BroadcastShotFxRpc, eyeOrigin, finalHitPoint, confirmedHit);
    }

    private void RespawnPlayer(PlayerController player)
    {
        _serverInputQueues.Remove(player.PeerId);
        player.GlobalPosition = NextSpawnPoint();
        player.Velocity = Vector3.Zero;
        player.Health = SimConfig.Default.MaxHealth;
        player.SetAliveState(true);
    }

    [Rpc(MultiplayerApi.RpcMode.AnyPeer, CallLocal = false, TransferMode = MultiplayerPeer.TransferModeEnum.UnreliableOrdered)]
    private void SubmitClientInputRpc(byte[] payload)
    {
        if (!_isServer) return;

        long senderId = Multiplayer.GetRemoteSenderId();
        if (!_players.TryGetValue(senderId, out var player) || !player.IsAlive)
        {
            return;
        }

        if (!PlayerInputCmd.TryFromBytes(payload, out var cmd, SimConfig.Default))
        {
            return;
        }

        EnqueueServerInput(senderId, cmd);
    }

    [Rpc(MultiplayerApi.RpcMode.Authority, CallLocal = false, TransferMode = MultiplayerPeer.TransferModeEnum.UnreliableOrdered)]
    private void ReceiveWorldSnapshotRpc(byte[] payload)
    {
        if (_isServer) return;

        if (!SnapshotCodec.TryDecodeWorldSnapshot(payload, out uint serverTick, out var snapshots) ||
            serverTick <= _latestReceivedServerTick)
        {
            return;
        }

        _latestReceivedServerTick = serverTick;
        long localId = Multiplayer.GetUniqueId();
        _presentPeers.Clear();

        for (int i = 0; i < snapshots.Length; i++)
        {
            var snap = snapshots[i];
            _presentPeers.Add(snap.PeerId);

            if (!_players.TryGetValue(snap.PeerId, out var player))
            {
                player = SpawnPlayer(snap.PeerId, snap.Position.ToGodot());
            }

            if (snap.PeerId == localId)
            {
                // Defer reconciliation to _PhysicsProcess so MoveAndSlide() uses the fixed 64 Hz physics delta.
                _pendingLocalSnapshot = snap;
            }
            else
            {
                player.ApplyRemoteSnapshot(snap);
            }
        }

        // Prune peers absent from the authoritative roster to prevent cross-channel ENet ghost peers.
        _stalePeers.Clear();
        foreach (long peerId in _players.Keys)
        {
            if (!_presentPeers.Contains(peerId))
            {
                _stalePeers.Add(peerId);
            }
        }
        for (int i = 0; i < _stalePeers.Count; i++)
        {
            DespawnPlayer(_stalePeers[i]);
        }
    }

    [Rpc(MultiplayerApi.RpcMode.Authority, CallLocal = false, TransferMode = MultiplayerPeer.TransferModeEnum.Reliable)]
    private void DespawnPlayerRpc(long peerId)
    {
        DespawnPlayer(peerId);
    }

    [Rpc(MultiplayerApi.RpcMode.Authority, CallLocal = true, TransferMode = MultiplayerPeer.TransferModeEnum.Reliable)]
    private void BroadcastShotFxRpc(Vector3 start, Vector3 end, bool hitPlayer)
    {
        if (_net.IsDedicatedServer) return;

        Vector3 delta = end - start;
        float length = delta.Length();
        if (!float.IsFinite(length) || length < 0.05f) return;

        var beam = new MeshInstance3D
        {
            Mesh = new BoxMesh { Size = new Vector3(0.035f, 0.035f, length) },
            MaterialOverride = new StandardMaterial3D
            {
                ShadingMode = BaseMaterial3D.ShadingModeEnum.Unshaded,
                AlbedoColor = hitPlayer ? new Color(1.0f, 0.25f, 0.35f) : new Color(0.25f, 0.85f, 1.0f),
            },
        };

        _fxRoot.AddChild(beam);
        beam.GlobalPosition = start + delta * 0.5f;
        Vector3 dir = delta / length;
        Vector3 up = MathF.Abs(dir.Dot(Vector3.Up)) > 0.99f ? Vector3.Right : Vector3.Up;
        beam.LookAt(end, up);

        var timer = GetTree().CreateTimer(0.12);
        timer.Timeout += () =>
        {
            if (IsInstanceValid(beam)) beam.QueueFree();
        };
    }

    [Rpc(MultiplayerApi.RpcMode.Authority, CallLocal = true, TransferMode = MultiplayerPeer.TransferModeEnum.Reliable)]
    private void BroadcastKillfeedRpc(string message)
    {
        if (_net.IsDedicatedServer) return;
        _hud.AddKillfeedEntry(message);
    }

    private void EnqueueServerInput(long peerId, PlayerInputCmd cmd)
    {
        if (!_serverInputQueues.TryGetValue(peerId, out var queue))
        {
            queue = new Queue<PlayerInputCmd>();
            _serverInputQueues[peerId] = queue;
        }

        queue.Enqueue(cmd);
        while (queue.Count > 8)
        {
            queue.Dequeue();
        }
    }

    private PlayerInputCmd DequeueLatestOrIdle(long peerId, PlayerController player)
    {
        if (_serverInputQueues.TryGetValue(peerId, out var queue) && queue.Count > 0)
        {
            return queue.Dequeue();
        }

        return new PlayerInputCmd(
            player.LastProcessedInputTick,
            _serverTick,
            0.0f,
            0.0f,
            player.Yaw,
            player.Pitch,
            InputButtons.None);
    }

    private PlayerController SpawnPlayer(long peerId, Vector3 spawnPos)
    {
        if (_players.TryGetValue(peerId, out var existing))
        {
            return existing;
        }

        var player = PlayerScene.Instantiate<PlayerController>();
        bool isLocal = !_net.IsDedicatedServer && peerId == Multiplayer.GetUniqueId();
        player.Configure(peerId, isLocal, _isServer);
        _playersRoot.AddChild(player);
        player.GlobalPosition = spawnPos;
        _players[peerId] = player;
        return player;
    }

    private void DespawnPlayer(long peerId)
    {
        if (_players.Remove(peerId, out var player))
        {
            if (player.IsLocalPlayer) _pendingLocalSnapshot = null;
            player.QueueFree();
        }
        _serverInputQueues.Remove(peerId);
    }

    private void ClearWorld()
    {
        foreach (var player in _players.Values)
        {
            player.QueueFree();
        }
        _players.Clear();
        _serverInputQueues.Clear();
        _pendingShots.Clear();
        _pendingLocalSnapshot = null;
        _lagComp.Clear();
        _hud.ClearKillfeed();
    }

    private Vector3 NextSpawnPoint()
    {
        Vector3 pt = _spawnPoints[_spawnCursor % _spawnPoints.Count];
        _spawnCursor++;
        return pt;
    }

    private void UpdateLocalHud()
    {
        if (_net.IsDedicatedServer) return;
        long localId = Multiplayer.GetUniqueId();
        if (!_players.TryGetValue(localId, out var local)) return;

        float horizSpeed = PMove.HorizontalSpeed(local.Velocity.ToNumerics());
        uint tick = _isServer ? _serverTick : _latestReceivedServerTick;
        _hud.UpdateStats(local.Health, horizSpeed, local.Kills, local.Deaths, tick, _players.Count);
    }
}
