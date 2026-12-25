//! Sans-IO STUN (RFC 8489): messages, and the request that asks a server for our public address.
//!
//! No sockets and no clock: datagrams and arrival times in, datagrams to send and answers out.
#![forbid(unsafe_code)]

pub mod binding;
pub mod stun;

pub use binding::{Binding, BindingError, Step, Timing};
pub use stun::{Builder, Class, IntegrityError, Message, StunError, TransactionId, long_term_key};
