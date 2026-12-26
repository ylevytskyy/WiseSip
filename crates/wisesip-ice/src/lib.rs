//! Sans-IO ICE (RFC 8445), the STUN it runs on (RFC 8489) and TURN (RFC 8656): messages, the request
//! that asks a server for our public address, the client of a relay, its messages on a stream, and the
//! agent that finds a way to the far end.
//!
//! No sockets and no clock: datagrams or bytes and arrival times in, datagrams to send and answers out.
#![forbid(unsafe_code)]

pub mod agent;
pub mod binding;
pub mod framing;
pub mod stun;
pub mod turn;

pub use agent::{
    Agent, Candidate, Config, Credentials, Kind, Pair, Remote, Role, State, Step as AgentStep,
};
pub use binding::{Binding, BindingError, Step, Timing};
pub use framing::{Framer, NotTurn, framed};
pub use stun::{Builder, Class, IntegrityError, Message, StunError, TransactionId, long_term_key};
pub use turn::{Allocation, Received, Turn, TurnConfig, TurnError, TurnState, TurnStep};
