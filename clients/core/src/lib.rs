//! Shared core of the Windolive Windows and Linux clients.
//!
//! Everything here is OS-neutral and runs on any machine: the wire protocol,
//! the session, the command grammar and event planning, the safety and
//! privacy rules, and fake OS backends. The `windolive-windows` and
//! `windolive-linux` crates add the real capture, accessibility and input
//! backends behind the traits in [`backend`].

pub mod aside;
pub mod backend;
pub mod consent;
pub mod disclosure;
pub mod door;
pub mod fakes;
pub mod lane;
pub mod lines;
pub mod marks;
pub mod media;
pub mod owner;
pub mod page;
pub mod plan;
pub mod privacy;
pub use windolive_protocol as protocol;
pub mod runner;
pub mod safety;
pub mod session;
pub mod transport;

pub use session::{Client, ClientConfig};
