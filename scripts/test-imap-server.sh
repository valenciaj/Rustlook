#!/usr/bin/env bash
# Starts a test Dovecot on 127.0.0.1 (IMAPS 1993, IMAP+STARTTLS 1143)
# with users ana@, luis@, marta@ and nora@example.com (password: secreto), and XOAUTH2 with the
# token "token-valido" (fake introspection on 127.0.0.1:1980, scripts/test-oauth-introspect.py).
# Requires: sudo apt install dovecot-imapd ssl-cert
# Usage:
#   scripts/test-imap-server.sh
#   RUSTLOOK_TEST_IMAP=127.0.0.1:1993 RUSTLOOK_TEST_IMAP_STARTTLS=127.0.0.1:1143 cargo test --workspace
set -euo pipefail
DIR=${RUSTLOOK_DOVECOT_DIR:-/tmp/rustlook-dovecot}
mkdir -p "$DIR/mail"
cat > "$DIR/dovecot.conf" <<CONF
protocols = imap
listen = 127.0.0.1
base_dir = $DIR/run
log_path = $DIR/dovecot.log
ssl = yes
ssl_cert = </etc/ssl/certs/ssl-cert-snakeoil.pem
ssl_key = </etc/ssl/private/ssl-cert-snakeoil.key
disable_plaintext_auth = yes
auth_mechanisms = plain login xoauth2
first_valid_uid = 1
passdb {
  driver = passwd-file
  args = scheme=PLAIN username_format=%u $DIR/users
}
passdb {
  driver = oauth2
  mechanisms = xoauth2
  args = $DIR/oauth2.conf
}
userdb {
  driver = static
  args = uid=dovenull gid=dovenull home=$DIR/mail/%u
}
mail_location = maildir:~/Maildir
namespace inbox {
  inbox = yes
  separator = /
  mailbox Sent {
    special_use = \Sent
    auto = create
  }
  mailbox Trash {
    special_use = \Trash
    auto = create
  }
  mailbox Drafts {
    special_use = \Drafts
    auto = create
  }
  mailbox Archive {
    special_use = \Archive
    auto = create
  }
  mailbox Junk {
    special_use = \Junk
    auto = create
  }
}
service imap-login {
  inet_listener imap {
    port = 1143
  }
  inet_listener imaps {
    port = 1993
  }
}
CONF
cat > "$DIR/oauth2.conf" <<CONF
introspection_mode = post
introspection_url = http://127.0.0.1:1980/introspect
username_attribute = email
active_attribute = active
active_value = true
CONF
# luis: separate mailbox for tests that must not mix with ana's (spam); marta: folders;
# nora: the REST API.
printf '%s\n' 'ana@example.com:{PLAIN}secreto' 'luis@example.com:{PLAIN}secreto' \
  'marta@example.com:{PLAIN}secreto' 'nora@example.com:{PLAIN}secreto' > "$DIR/users"
nohup python3 "$(dirname "$0")/test-oauth-introspect.py" >/dev/null 2>&1 &
chmod 755 "$DIR"
sudo chown -R dovenull:dovenull "$DIR/mail"
sudo dovecot -c "$DIR/dovecot.conf"
echo "Test Dovecot on 127.0.0.1:1993 (TLS) and 127.0.0.1:1143 (STARTTLS)"
