//! Tor Control Panel runtime: everything that talks to processes or the network.
//! Built on tokio; the GUI owns a runtime and drives these APIs through channels.

use std::sync::Arc;

/// Called after an event is queued; GUI callers typically request a repaint.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub mod control;
pub mod exit_proxy;
pub mod net;
pub mod process;
pub mod scanner;
