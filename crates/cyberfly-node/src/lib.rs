pub mod common;
#[cfg(not(target_arch = "wasm32"))]
pub mod crawl_worker;
#[cfg(not(target_arch = "wasm32"))]
pub mod discovery;
pub mod inference;
#[cfg(not(target_arch = "wasm32"))]
pub mod iroh_telemetry;
pub mod log_buffer;
#[cfg(not(target_arch = "wasm32"))]
pub mod node;
#[cfg(not(target_arch = "wasm32"))]
pub mod resilience;
#[cfg(not(target_arch = "wasm32"))]
pub mod storage;
#[cfg(not(target_arch = "wasm32"))]
pub mod sync;
#[cfg(target_arch = "wasm32")]
pub mod wasm_node;

pub use log_buffer::{add_log_entry, clear_logs, get_logs, init_logging};
#[cfg(not(target_arch = "wasm32"))]
pub use node::CyberflyNode;
#[cfg(target_arch = "wasm32")]
pub use wasm_node::CyberflyNode;
