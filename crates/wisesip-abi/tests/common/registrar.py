import os, re, socket, ssl, sys, threading

ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(sys.argv[1], sys.argv[2])
listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(("127.0.0.1", 0))
listener.listen(8)
lock = threading.Lock()
print(listener.getsockname()[1], flush=True)


def answer(request):
    out = ["SIP/2.0 200 OK"]
    for line in request.split("\r\n")[1:]:
        name = line.split(":")[0].lower()
        if name in ("via", "from", "call-id", "cseq", "contact"):
            out.append(line)
        elif name == "to":
            out.append(line if "tag=" in line else line + ";tag=registrar")
    out += ["Expires: 300", "Content-Length: 0", "", ""]
    return "\r\n".join(out).encode()


def invite(request, sdp):
    contact = re.search(r"(?im)^contact:.*?<([^>]+)>", request).group(1)
    head = [
        f"INVITE {contact} SIP/2.0",
        f"Via: SIP/2.0/TLS 127.0.0.1:{listener.getsockname()[1]};branch=z9hG4bK-caller",
        "Max-Forwards: 70",
        "From: <sip:1002@127.0.0.1>;tag=caller",
        "To: <sip:1001@127.0.0.1>",
        "Call-ID: from-the-registrar",
        "CSeq: 1 INVITE",
        f"Contact: <sip:1002@127.0.0.1:{listener.getsockname()[1]};transport=tls>",
        "Content-Type: application/sdp",
        f"Content-Length: {len(sdp)}",
    ]
    return "\r\n".join(head).encode() + b"\r\n\r\n" + sdp


def forward(conn, port):
    server = socket.create_connection(("127.0.0.1", port))

    def back():
        try:
            while data := server.recv(4096):
                conn.sendall(data)
        except OSError:
            pass  # The phone has gone.

    threading.Thread(target=back, daemon=True).start()
    while data := conn.recv(4096):
        server.sendall(data)
    server.close()


def serve(raw):
    try:
        conn = ctx.wrap_socket(raw, server_side=True)
    except Exception:
        raw.close()
        return
    pending = b""
    try:
        if os.path.exists("forward"):
            with open("forward") as port:
                return forward(conn, int(port.read()))
        while True:
            data = conn.recv(4096)
            if not data:
                return
            pending += data
            while b"\r\n\r\n" in pending:
                head, rest = pending.split(b"\r\n\r\n", 1)
                text = head.decode(errors="replace")
                length = 0
                for line in text.split("\r\n"):
                    if line.lower().startswith("content-length:"):
                        length = int(line.split(":")[1])
                if len(rest) < length:
                    break
                pending = rest[length:]
                # One write for each message, so that a reader sees whole ones.
                with lock, open("requests.log", "ab") as log:
                    log.write(head + b"\r\n\r\n" + rest[:length] + b"\0")
                if not text.startswith(("ACK ", "SIP/2.0 ")):
                    conn.sendall(answer(text))
                # The offer of a call to the phone, made once it has registered.
                if text.startswith("REGISTER ") and os.path.exists("offer.sdp"):
                    with open("offer.sdp", "rb") as offer:
                        conn.sendall(invite(text, offer.read()))
                    os.remove("offer.sdp")
    except Exception:
        pass
    finally:
        conn.close()


while True:
    raw, _ = listener.accept()
    threading.Thread(target=serve, args=(raw,), daemon=True).start()
