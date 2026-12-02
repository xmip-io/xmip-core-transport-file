//! This technology's declaration: the transport guide's "The declaration",
//! `module/core/capability/transport/doc/adding-a-transport.md`.

use xcore::settings::Settings;

/// Every setting a Location takes beyond its address, the directory: a
/// Receive Location's drop directory, a Send Location's directory it writes
/// each Message's file in. A Send Location's `name` names the file of a
/// Message carrying no `file.name`, the capability's pattern
/// (`transport::file_name::PATTERN`).
pub const SETTINGS: &Settings = &Settings {
    technology: env!("CARGO_PKG_NAME"),
    settings: &[transport::file_name::PATTERN],
};

/// `file://`, and a path entered with no scheme at all (RFC 8089).
pub const SCHEMES: &[&str] = &["file"];
