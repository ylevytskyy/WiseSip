# 0001 — The core is written in Rust

WiseSip's core (SIP, SDP, RTP/RTCP, ICE, transport) is Rust, because its parsers read untrusted network input and memory safety there outweighs the cost of FFI shims to the platform media APIs (VideoToolbox, MediaCodec, Media Foundation). C++23 lost: direct access to the platform APIs and the existing SipSdk C++ toolchain did not outweigh memory safety by discipline alone.
