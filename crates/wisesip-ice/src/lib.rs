//! Sans-IO ICE (RFC 8445) and the STUN it runs on (RFC 8489): messages, the request that asks a
//! server for our public address, and the agent that finds a way to the far end.
//!
//! No sockets and no clock: datagrams and arrival times in, datagrams to send and answers out.
#![forbid(unsafe_code)]

pub mod agent;
pub mod binding;
pub mod stun;

pub use agent::{
    Agent, Candidate, Config, Credentials, Kind, Pair, Remote, Role, State, Step as AgentStep,
};
pub use binding::{Binding, BindingError, Step, Timing};
pub use stun::{Builder, Class, IntegrityError, Message, StunError, TransactionId, long_term_key};
