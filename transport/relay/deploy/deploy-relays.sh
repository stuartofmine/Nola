#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Sync identical relay configuration to r1, r2, r3 over the private Tailnet.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOSTS="${NOLA_RELAY_SSH_HOSTS:-relay-r1 relay-r2 relay-r3}"

for host in ${HOSTS}; do
  echo "==> Deploying RFC-002 relay config to ${host}"
  rsync -avz --exclude='.env' "${SCRIPT_DIR}/" "${host}:/opt/nola-relay/"
  ssh "${host}" "cd /opt/nola-relay && docker compose pull && docker compose up -d --remove-orphans"
done
