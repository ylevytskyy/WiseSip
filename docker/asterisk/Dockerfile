FROM alpine:latest

RUN apk add --no-cache \
    asterisk \
    asterisk-srtp \
    asterisk-opus \
    asterisk-sounds-en \
    asterisk-sounds-moh \
    openssl \
    tcpdump \
    curl \
    bash

RUN mkdir -p /etc/asterisk /var/log/asterisk /var/spool/asterisk /var/run/asterisk /var/lib/asterisk \
    && chown -R asterisk:asterisk /etc/asterisk /var/log/asterisk /var/spool/asterisk /var/run/asterisk /var/lib/asterisk

COPY config/ /etc/asterisk/
COPY entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh

EXPOSE 5070/udp 5070/tcp 10100-10199/udp

ENTRYPOINT ["/entrypoint.sh"]
