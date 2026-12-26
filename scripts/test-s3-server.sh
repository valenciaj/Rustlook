#!/usr/bin/env bash
# Starts a test MinIO (S3) on http://127.0.0.1:9100 with the private buckets "correo" and "nuevo"
# (access key: rustlook, secret key: secreto123). Requires `minio` in the PATH;
# for example: conda install -c conda-forge minio-server
# Usage:
#   scripts/test-s3-server.sh
#   RUSTLOOK_TEST_S3=http://127.0.0.1:9100 cargo test --workspace
set -euo pipefail
DIR=${RUSTLOOK_MINIO_DIR:-/tmp/rustlook-minio}
rm -rf "$DIR"
# With MinIO's file system storage, a folder is a bucket.
mkdir -p "$DIR/data/correo" "$DIR/data/nuevo"
export MINIO_ROOT_USER=rustlook MINIO_ROOT_PASSWORD=secreto123
nohup minio server --quiet --address 127.0.0.1:9100 "$DIR/data" </dev/null >"$DIR/minio.log" 2>&1 &
for _ in $(seq 60); do
  curl -sf -o /dev/null http://127.0.0.1:9100/minio/health/live && ok=1 && break
  sleep 0.5
done
[ "${ok:-}" ] || { echo "MinIO did not start"; cat "$DIR/minio.log" 2>/dev/null; exit 1; }
echo "Test MinIO on http://127.0.0.1:9100 (buckets correo and nuevo)"
