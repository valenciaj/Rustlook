#!/usr/bin/env bash
# Starts a test MinIO (S3) on http://127.0.0.1:9100 with the private bucket "correo"
# (access key: rustlook, secret key: secreto123). Requires `minio` in the PATH, or Docker.
# Usage:
#   scripts/test-s3-server.sh
#   RUSTLOOK_TEST_S3=http://127.0.0.1:9100 cargo test --workspace
set -euo pipefail
DIR=${RUSTLOOK_MINIO_DIR:-/tmp/rustlook-minio}
IMAGE=${RUSTLOOK_MINIO_IMAGE:-minio/minio:RELEASE.2025-04-22T22-12-26Z}
rm -rf "$DIR"
# With MinIO's file system storage, a folder is a bucket.
mkdir -p "$DIR/data/correo"
export MINIO_ROOT_USER=rustlook MINIO_ROOT_PASSWORD=secreto123
if command -v minio >/dev/null; then
  nohup minio server --quiet --address 127.0.0.1:9100 "$DIR/data" </dev/null >"$DIR/minio.log" 2>&1 &
else
  docker run -d --rm -p 127.0.0.1:9100:9000 -v "$DIR/data:/data" \
    -e MINIO_ROOT_USER -e MINIO_ROOT_PASSWORD "$IMAGE" server /data
fi
for _ in $(seq 60); do
  curl -sf -o /dev/null http://127.0.0.1:9100/minio/health/live && ok=1 && break
  sleep 0.5
done
[ "${ok:-}" ] || { echo "MinIO did not start"; cat "$DIR/minio.log" 2>/dev/null; exit 1; }
echo "Test MinIO on http://127.0.0.1:9100 (bucket correo)"
