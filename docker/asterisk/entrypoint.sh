#!/bin/bash
set -e

KEY_DIR="/etc/asterisk/keys"
mkdir -p "$KEY_DIR" /var/run/asterisk /var/log/asterisk /var/spool/asterisk /var/lib/asterisk

# 1. Generate self-signed TLS/DTLS certificate if missing
if [ ! -f "$KEY_DIR/asterisk.pem" ]; then
    echo "==> Generating self-signed TLS/DTLS certificate for WebRTC & WSS..."
    openssl req -new -newkey rsa:2048 -days 3650 -nodes -x509 \
        -subj "/CN=wisesip-asterisk/O=WiseSip/C=US" \
        -keyout "$KEY_DIR/asterisk.key" \
        -out "$KEY_DIR/asterisk.crt" 2>/dev/null
    cat "$KEY_DIR/asterisk.crt" "$KEY_DIR/asterisk.key" > "$KEY_DIR/asterisk.pem"
fi

# 1b. Test CA and a server certificate for localhost, 127.0.0.1, 10.0.2.2 (the host as an Android emulator sees it)
# and wisesip-asterisk (the PBX as a container on its network sees it)
# on the mounted, git-ignored tls dir. ca.pem is what clients trust; nothing here is ever committed.
TLS_DIR="/etc/asterisk/tls"
mkdir -p "$TLS_DIR"
issue_server_cert() {
    printf 'subjectAltName=DNS:localhost,DNS:wisesip-asterisk,IP:127.0.0.1,IP:10.0.2.2\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' > "$TLS_DIR/server.ext"
    openssl x509 -req -in "$TLS_DIR/server.csr" -CA "$TLS_DIR/ca.pem" -CAkey "$TLS_DIR/ca.key" \
        -CAcreateserial -days 825 -extfile "$TLS_DIR/server.ext" -out "$TLS_DIR/server.crt" 2>/dev/null
    cat "$TLS_DIR/server.crt" "$TLS_DIR/server.key" > "$TLS_DIR/server.pem"
}
if [ ! -f "$TLS_DIR/ca.pem" ] || [ ! -f "$TLS_DIR/server.pem" ] || [ ! -f "$TLS_DIR/server.key" ]; then
    echo "==> Generating test CA and server certificate for SIP over TLS..."
    rm -f "$TLS_DIR"/*
    openssl req -x509 -new -newkey rsa:2048 -nodes -days 3650 \
        -subj "/CN=WiseSip Test CA/O=WiseSip" \
        -addext "basicConstraints=critical,CA:TRUE" \
        -addext "keyUsage=critical,keyCertSign,cRLSign" \
        -keyout "$TLS_DIR/ca.key" -out "$TLS_DIR/ca.pem" 2>/dev/null
    openssl req -new -newkey rsa:2048 -nodes \
        -subj "/CN=localhost/O=WiseSip" \
        -keyout "$TLS_DIR/server.key" -out "$TLS_DIR/server.csr" 2>/dev/null
    issue_server_cert
fi
# A server certificate from before one of these was named is reissued from the same CA and key, so clients that
# already trust ca.pem keep working.
if [ -f "$TLS_DIR/ca.key" ] && ! openssl x509 -in "$TLS_DIR/server.crt" -noout -ext subjectAltName 2>/dev/null | grep -q 'DNS:wisesip-asterisk'; then
    echo "==> Reissuing the server certificate for DNS:wisesip-asterisk..."
    openssl req -new -key "$TLS_DIR/server.key" -subj "/CN=localhost/O=WiseSip" -out "$TLS_DIR/server.csr" 2>/dev/null
    issue_server_cert
fi
# Only Asterisk's own certificate and key are handed to the asterisk user; the rest (ca.key above all) keeps the
# owner it was created with (root, which on a Linux host is the owner of the bind-mounted files), and no key
# is readable by others. server.pem holds the private key as well.
chmod 755 "$TLS_DIR"
chmod 644 "$TLS_DIR/ca.pem" "$TLS_DIR/server.crt" 2>/dev/null || true
chmod 640 "$TLS_DIR/server.pem"
chmod 600 "$TLS_DIR"/*.key
chown asterisk:asterisk "$TLS_DIR/server.key" "$TLS_DIR/server.pem"

# 2. Inject EXTERNAL_IP if provided (for NAT traversal to physical devices / LAN clients)
if [ -n "$EXTERNAL_IP" ] && [ "$EXTERNAL_IP" != "127.0.0.1" ]; then
    echo "==> Configuring external NAT IP: $EXTERNAL_IP"
    sed -i "s/;EXTERNAL_IP_PLACEHOLDER_UDP/external_media_address=$EXTERNAL_IP\nexternal_signaling_address=$EXTERNAL_IP/" /etc/asterisk/pjsip.conf
    sed -i "s/;EXTERNAL_IP_PLACEHOLDER_TCP/external_media_address=$EXTERNAL_IP\nexternal_signaling_address=$EXTERNAL_IP/" /etc/asterisk/pjsip.conf
    # media_address belongs to the endpoint only: the aor section shares the [NNNN] name, and an
    # aor carrying it fails to load (REGISTER then answers 404). Insert after the first match.
    # The gate accounts of scripts/verify-sdks.sh (1011 to 1073, and 1101 to 1104 of scripts/verify-multi-account.sh, 1111 to 1144 of the SDK stages, 1151 to 1154 and 1161 to 1164 of the device gates, 1171 to 1174 of the macOS demo gate, 1201 to 1204 of the messaging gate, 1211 to 1214 of the Messenger app gate, 1221 to 1224 of the Expo Messenger gate, 1231 to 1234 of the SRTP gate, 1243 of the SDKs' SRTP gate; not 1081 to 1084, 1241 and 1242, which call from the PBX's own
    # network, see 2b) need it as 1001 to 1005 do:
    # without it the PBX offers its container address and no media reaches the host.
    for ext in 1001 1003 1004 1005 \
        1011 1013 1021 1023 1031 1033 1035 1037 1041 1043 1045 1047 \
        1051 1053 1061 1063 1071 1073 1101 1102 1103 1104 \
        1111 1112 1113 1114 1121 1122 1123 1124 1131 1132 1133 1134 1141 1142 1143 1144 1151 1152 1153 1154 1161 1162 1163 1164 1171 1172 1173 1174 1201 1202 1203 1204 1211 1212 1213 1214 1221 1222 1223 1224 1231 1232 1233 1234 1243; do
        awk -v hdr="[$ext]" -v ip="$EXTERNAL_IP" \
            '{ print } $0 == hdr && !done { print "media_address=" ip; done = 1 }' \
            /etc/asterisk/pjsip.conf > /tmp/pjsip.conf.new
        cat /tmp/pjsip.conf.new > /etc/asterisk/pjsip.conf
    done
fi

# 2b. The container's own Docker networks are local (B28): a phone on them (scripts/conformance-in-network.sh)
# gets the PBX's address there in the SDP, not EXTERNAL_IP, so its media does not leave the network. Asterisk
# masks the address with the prefix. Added once, so a restart of the same container does not repeat it.
for net in $(ip -o -f inet addr show | awk '$2 != "lo" { print $4 }'); do
    grep -qxF "local_net=$net" /etc/asterisk/pjsip.conf \
        || sed -i "s|^local_net=127.0.0.1/32\$|&\nlocal_net=$net|" /etc/asterisk/pjsip.conf
done

# 3. Ensure permissions for asterisk user
# /etc/asterisk/tls is a bind mount of host files: pruned here, handled above.
find /etc/asterisk -path "$TLS_DIR" -prune -o -exec chown asterisk:asterisk {} +
chown -R asterisk:asterisk /var/run/asterisk /var/log/asterisk /var/spool/asterisk /var/lib/asterisk

echo "==> Starting Asterisk PBX..."
exec asterisk -U asterisk -G asterisk -f -vvv
