//! Tor Control Panel core library.
//!
//! Pure logic ported from the Delphi sources in `source/` (see `rust/docs/ARCHITECTURE.md`
//! for the module ↔ Delphi mapping). No GUI and no async runtime here.

pub mod model;

pub mod consts;
pub mod format;
pub mod net;
pub mod validate;
pub mod bridge;
pub mod torrc;
pub mod paths;
pub mod crypto;

pub mod geoip;
pub mod consensus;
pub mod routers;
pub mod i18n;

pub mod settings;

pub mod apply;
pub mod templates;
