//! Connects games over the internet or a local network.
//!
//! One player is the [`Host`], and the others connect to it as a [`Guest`]. Between them,
//! there are two ways to send something:
//!
//! - *Messages* arrive for certain, and in order. They can be large.
//! - *Datagrams* arrive at once or not at all, at most once, and in any order. They are for
//!   what will soon be outdated, such as where everyone is.
//!
//! Everything goes through a [`Transport`], which usually is [`Udp`]. For tests, there is a
//! [`SimulatedNetwork`] that is as slow and unreliable as one likes. Nothing here looks at
//! the clock: the caller says what time it is, so tests give the same result on every run.
//!
//! [`wire`] turns values into bytes and back.
//!
//! # Security
//!
//! Whatever arrives may have been made by an attacker. A host does not remember anything
//! about a guest, nor does it send more than it received, until the guest has shown that it
//! really is at its address. After that, packets need a secret number that only the two of
//! them know. They are not encrypted, however: whoever is between them can read and change
//! everything. So do not send passwords.

mod connection;
mod endpoint;
mod search;
mod simulated;
mod transport;
pub mod wire;

pub use connection::{MAX_DATAGRAM, MAX_MESSAGE};
pub use endpoint::{Guest, GuestEvent, GuestId, Host, HostConfig, HostEvent, LeaveReason};
pub use search::{Found, Search};
pub use simulated::{Conditions, SimulatedNetwork, SimulatedSocket};
pub use transport::{Transport, Udp, own_address, resolve};
