//! Clean-room, single-binary Rust blind E2EE WebSocket relay implementing the
//! Doriterm public wire contract (`docs/transport.md` v1.13).

pub mod relay;
pub mod tunnel;
pub mod wire;

pub use relay::{RelayConfig, RelayServer};
