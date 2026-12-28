//! Sans-IO SIP message parser and serializer (RFC 3261 syntax, RFC 4475 torture tests).
//!
//! No I/O and no async runtime: bytes in, typed message out, and back.

pub mod call;
pub mod cancel;
pub mod dialog;
pub mod digest;
pub mod envelope;
pub mod framing;
pub mod invite_client;
pub mod message;
pub mod pager;
pub mod parse;
pub mod registration;
pub mod serialize;
pub mod server_tx;
pub mod session_timer;
pub mod timers;
pub mod transaction;
pub mod transaction_layer;

pub use message::{
    Address, Body, CSeq, Challenge, HeaderError, Headers, Method, ParseError, Request, Response,
    SipMessage, Uri, Via, uri_host,
};
pub use parse::parse;
