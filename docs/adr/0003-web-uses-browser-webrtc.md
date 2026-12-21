# 0003 — On the Web, the browser's WebRTC carries media

On the Web, the Core runs as wasm and owns SIP over WebSocket (RFC 7118), SDP and call logic, while the browser's RTCPeerConnection carries media (ICE, DTLS-SRTP, codecs). This is the one exception to ADR 0002, forced by the browser, which gives pages no raw UDP. A WiseSip media gateway over WebTransport lost, because every web call would depend on our server and gain latency.
