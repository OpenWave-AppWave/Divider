//! The Divider wire protocol (ADR-003): length-prefixed binary frames on one
//! byte stream, with JSON-RPC 2.0 for control.

pub mod changes;
pub mod frame;
pub mod fs;
pub mod history;
pub mod hosts;
pub mod lsp;
pub mod media;
pub mod ports;
pub mod rpc;
pub mod skill;
pub mod stream;
pub mod task;
pub mod vault;
pub mod version;

pub use frame::{CHUNK, Frame, FrameError, HEADER_LEN, MAX_PAYLOAD, Priority, SendQueue};
pub use rpc::{MIN_PROTOCOL, Message, PROTOCOL_VERSION, RpcError};
pub use version::VERSION;
