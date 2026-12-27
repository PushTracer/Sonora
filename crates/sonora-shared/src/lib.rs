pub mod auth;
pub mod error;
pub mod media;
pub mod player;
pub mod theme;
pub mod update;

use std::sync::atomic::{AtomicU64, Ordering};

static NET_RX_BYTES: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn record_net_rx_bytes(bytes: u64) {
    NET_RX_BYTES.fetch_add(bytes, Ordering::Relaxed);
}

#[inline]
pub fn total_net_rx_bytes() -> u64 {
    NET_RX_BYTES.load(Ordering::Relaxed)
}

pub use auth::*;
pub use error::SonoraError;
pub use media::*;
pub use player::*;
pub use theme::*;
pub use update::*;
