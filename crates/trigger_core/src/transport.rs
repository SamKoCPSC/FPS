/// Transport delivery guarantees independent of ENet, Steam Networking Sockets, or WebRTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryChannel {
    Unreliable,
    UnreliableOrdered,
    Reliable,
}

/// Pure-Rust transport boundary decoupling game protocol logic from Godot/ENet specifics.
pub trait NetTransport {
    fn send(&mut self, peer_id: i64, channel: DeliveryChannel, payload: &[u8]);
    fn disconnect_peer(&mut self, peer_id: i64);
}
