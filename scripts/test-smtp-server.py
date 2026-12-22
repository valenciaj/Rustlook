#!/usr/bin/env python3
"""Test SMTP server for Rustlook.

- 127.0.0.1:1587 with mandatory STARTTLS and 127.0.0.1:1465 with implicit TLS.
- User ana@example.com / secreto (AUTH PLAIN/LOGIN), or AUTH XOAUTH2 with the token
  "token-valido".
- Stores each received message as .eml in $RUSTLOOK_SMTP_DIR (default /tmp/rustlook-smtp).

Requires: pip install aiosmtpd. Certificate: Ubuntu's "snakeoil" (ssl-cert package).
"""
import asyncio, base64, os, ssl, time, uuid
from aiosmtpd.controller import Controller
from aiosmtpd.smtp import AuthResult, LoginPassword

OUT = os.environ.get("RUSTLOOK_SMTP_DIR", "/tmp/rustlook-smtp")
CERT = "/etc/ssl/certs/ssl-cert-snakeoil.pem"
KEY = "/etc/ssl/private/ssl-cert-snakeoil.key"
os.makedirs(OUT, exist_ok=True)


class Sink:
    async def handle_DATA(self, server, session, envelope):
        name = f"{time.time():.6f}-{uuid.uuid4().hex[:8]}.eml"
        rcpts = ",".join(envelope.rcpt_tos)
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(f"X-Envelope-From: {envelope.mail_from}\r\nX-Envelope-To: {rcpts}\r\n".encode())
            f.write(envelope.original_content)
        return "250 OK"

    async def auth_XOAUTH2(self, server, args):
        if len(args) > 1:
            blob = args[1]
        else:
            blob = (await server.challenge_auth("", encode_to_b64=False)).decode()
        try:
            data = base64.b64decode(blob)
        except ValueError:
            data = b""
        ok = data == b"user=ana@example.com\x01auth=Bearer token-valido\x01\x01"
        return AuthResult(success=ok, handled=False)


def auth(server, session, envelope, mechanism, data):
    ok = isinstance(data, LoginPassword) and data.login == b"ana@example.com" and data.password == b"secreto"
    return AuthResult(success=ok, handled=False)


def ctx():
    c = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
    c.load_cert_chain(CERT, KEY)
    return c


starttls = Controller(Sink(), hostname="127.0.0.1", port=1587, tls_context=ctx(),
                      require_starttls=True, authenticator=auth, auth_required=True)
implicit = Controller(Sink(), hostname="127.0.0.1", port=1465, ssl_context=ctx(),
                      authenticator=auth, auth_required=True, auth_require_tls=False)
starttls.start()
implicit.start()
print(f"Test SMTP on 127.0.0.1:1587 (STARTTLS) and 127.0.0.1:1465 (TLS); messages in {OUT}", flush=True)
try:
    asyncio.new_event_loop().run_forever()
except KeyboardInterrupt:
    pass
