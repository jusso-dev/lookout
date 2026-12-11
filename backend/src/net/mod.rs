//! Outbound networking: the SSRF guard and the single client constructor.

pub mod client;
pub mod ssrf;

pub use client::{ClientOptions, GuardedClient};
pub use ssrf::{Blocked, SsrfPolicy};
