#!/usr/bin/env bash
# Arranca un Radicale de pruebas (CalDAV/CardDAV) en http://127.0.0.1:5232
# con los usuarios ana y luis (clave: secreto). Requiere: pip install radicale
# Uso:
#   scripts/test-dav-server.sh
#   RUSTLOOK_TEST_DAV=http://127.0.0.1:5232 cargo test --workspace
set -euo pipefail
DIR=${RUSTLOOK_RADICALE_DIR:-/tmp/rustlook-radicale}
rm -rf "$DIR"
mkdir -p "$DIR/collections"
printf 'ana:secreto\nluis:secreto\n' > "$DIR/users"
cat > "$DIR/config" <<CONF
[server]
hosts = 127.0.0.1:5232
[auth]
type = htpasswd
htpasswd_filename = $DIR/users
htpasswd_encryption = plain
[storage]
filesystem_folder = $DIR/collections
[logging]
level = warning
CONF
nohup python3 -m radicale --config "$DIR/config" </dev/null >"$DIR/radicale.log" 2>&1 &
for _ in $(seq 20); do
  curl -s -o /dev/null http://127.0.0.1:5232/ && break
  sleep 0.5
done
echo "Radicale de pruebas en http://127.0.0.1:5232 (ana y luis, clave secreto)"
