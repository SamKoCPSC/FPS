using System;
using Godot;

namespace ArenaFps.GodotGame;

/// <summary>
/// Manages ENetMultiplayerPeer lifecycle for Listen Server, Dedicated Server (--headless / --server),
/// and Client connections.
/// </summary>
public partial class NetworkManager : Node
{
    public const int DefaultPort = 7777;
    public const int MaxPlayers = 16;

    [Signal]
    public delegate void SessionStartedEventHandler(bool isServer, bool isDedicated);

    [Signal]
    public delegate void SessionEndedEventHandler(string reason);

    [Signal]
    public delegate void SessionClosedEventHandler();

    [Signal]
    public delegate void PeerJoinedEventHandler(long peerId);

    [Signal]
    public delegate void PeerLeftEventHandler(long peerId);

    public bool IsDedicatedServer { get; private set; }

    public override void _Ready()
    {
        Multiplayer.PeerConnected += OnPeerConnected;
        Multiplayer.PeerDisconnected += OnPeerDisconnected;
        Multiplayer.ConnectedToServer += OnConnectedToServer;
        Multiplayer.ConnectionFailed += OnConnectionFailed;
        Multiplayer.ServerDisconnected += OnServerDisconnected;

        // Auto-start dedicated server when launched with --headless or --server
        bool headless = DisplayServer.GetName().Equals("headless", StringComparison.OrdinalIgnoreCase);
        bool serverFlag = false;
        int port = DefaultPort;

        foreach (string[] argGroup in new[] { OS.GetCmdlineArgs(), OS.GetCmdlineUserArgs() })
        {
            foreach (string arg in argGroup)
            {
                if (arg == "--server") serverFlag = true;
                if (arg.StartsWith("--port=", StringComparison.OrdinalIgnoreCase))
                {
                    if (int.TryParse(arg.AsSpan("--port=".Length), out int parsedPort) &&
                        parsedPort is >= 1 and <= 65535)
                    {
                        port = parsedPort;
                    }
                    else
                    {
                        GD.PushWarning($"[Net] Invalid --port argument '{arg}'; using default port {DefaultPort}.");
                    }
                }
            }
        }

        if (headless || serverFlag)
        {
            GD.Print($"[Net] Auto-starting dedicated server on port {port}...");
            CallDeferred(MethodName.StartServer, port, true);
        }
    }

    public Error StartServer(int port = DefaultPort, bool dedicated = false)
    {
        CloseSession();
        IsDedicatedServer = dedicated;

        var peer = new ENetMultiplayerPeer();
        Error err = peer.CreateServer(port, MaxPlayers);
        if (err != Error.Ok)
        {
            GD.PushError($"[Net] Failed to start server on port {port}: {err}");
            return err;
        }

        Multiplayer.MultiplayerPeer = peer;
        GD.Print($"[Net] Server listening on UDP port {port} (dedicated={dedicated})");
        EmitSignal(SignalName.SessionStarted, true, dedicated);
        return Error.Ok;
    }

    public Error JoinServer(string address, int port = DefaultPort)
    {
        CloseSession();
        IsDedicatedServer = false;

        var peer = new ENetMultiplayerPeer();
        Error err = peer.CreateClient(address, port);
        if (err != Error.Ok)
        {
            GD.PushError($"[Net] Failed to connect to {address}:{port}: {err}");
            return err;
        }

        Multiplayer.MultiplayerPeer = peer;
        GD.Print($"[Net] Connecting to {address}:{port}...");
        return Error.Ok;
    }

    public void CloseSession()
    {
        bool hadPeer = Multiplayer.MultiplayerPeer is ENetMultiplayerPeer;
        if (Multiplayer.MultiplayerPeer != null)
        {
            Multiplayer.MultiplayerPeer.Close();
            Multiplayer.MultiplayerPeer = null;
        }
        IsDedicatedServer = false;
        if (hadPeer)
        {
            EmitSignal(SignalName.SessionClosed);
        }
    }

    private void OnPeerConnected(long id)
    {
        GD.Print($"[Net] Peer connected: {id}");
        EmitSignal(SignalName.PeerJoined, id);
    }

    private void OnPeerDisconnected(long id)
    {
        GD.Print($"[Net] Peer disconnected: {id}");
        EmitSignal(SignalName.PeerLeft, id);
    }

    private void OnConnectedToServer()
    {
        GD.Print($"[Net] Connected to server as peer {Multiplayer.GetUniqueId()}");
        EmitSignal(SignalName.SessionStarted, false, false);
    }

    private void OnConnectionFailed()
    {
        GD.Print("[Net] Connection failed.");
        CloseSession();
        EmitSignal(SignalName.SessionEnded, "Could not reach the server. Check the IP, port, and that the host is running.");
    }

    private void OnServerDisconnected()
    {
        GD.Print("[Net] Disconnected from server.");
        CloseSession();
        EmitSignal(SignalName.SessionEnded, "Disconnected from the server. Rejoin or host a new session.");
    }
}
