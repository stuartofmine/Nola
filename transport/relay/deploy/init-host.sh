#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# One-time host hardening for each stateless relay VPS (BBR + nftables port 443 guardrails).
set -euo pipefail

cat <<'EOF' | sudo tee /etc/sysctl.d/99-nola-relay.conf >/dev/null
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
EOF
sudo sysctl --system

sudo nft add table inet nola_guard 2>/dev/null || true
sudo nft 'add chain inet nola_guard input { type filter hook input priority 0; policy accept; }' 2>/dev/null || true
sudo nft flush chain inet nola_guard input
sudo nft 'add rule inet nola_guard input tcp dport 443 ct state new meter per_ip_rate { ip saddr limit rate over 20/second burst 40 packets } drop'
sudo nft 'add rule inet nola_guard input tcp dport 443 ct count over 32 drop'

echo "Host BBR and nftables port-443 guardrails configured."
