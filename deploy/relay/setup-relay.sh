#!/usr/bin/env bash
# Richtet ein eigenes iroh-relay für BeamLink auf einer frischen Ubuntu-VM ein
# (getestet für Oracle Cloud "Always Free", Ubuntu 24.04, ARM oder x86).
#
# Aufruf auf der VM:  sudo bash setup-relay.sh
#
# Ergebnis: systemd-Dienst "iroh-relay" mit Let's-Encrypt-Zertifikat für
# <öffentliche-IP>.sslip.io, Zugang nur mit Token. Am Ende werden URL und Token
# ausgegeben; die kommen in BEAMLINK_RELAY_URL / BEAMLINK_RELAY_TOKEN (nie ins Repo).
set -euo pipefail

RELAY_VERSION="1.7.0"
CONF_DIR=/etc/iroh-relay
DATA_DIR=/var/lib/iroh-relay

if [[ $EUID -ne 0 ]]; then
  echo "Bitte mit sudo ausführen." >&2
  exit 1
fi

PUBLIC_IP="${PUBLIC_IP:-$(curl -4 -fsS https://ifconfig.me || curl -4 -fsS https://api.ipify.org)}"
HOSTNAME_RELAY="${RELAY_HOSTNAME:-${PUBLIC_IP//./-}.sslip.io}"
echo "Öffentliche IP: $PUBLIC_IP"
echo "Relay-Hostname: $HOSTNAME_RELAY"

echo "== Pakete =="
apt-get update -y
apt-get install -y build-essential pkg-config curl iptables-persistent

echo "== Rust und iroh-relay $RELAY_VERSION bauen (dauert einige Minuten) =="
if ! command -v cargo >/dev/null 2>&1 && [[ ! -x /root/.cargo/bin/cargo ]]; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
/root/.cargo/bin/cargo install "iroh-relay@$RELAY_VERSION" --features server --locked
install -m 0755 /root/.cargo/bin/iroh-relay /usr/local/bin/iroh-relay

echo "== Dienstkonto und Konfiguration =="
id iroh-relay >/dev/null 2>&1 || useradd --system --home "$DATA_DIR" --shell /usr/sbin/nologin iroh-relay
install -d -o iroh-relay -g iroh-relay -m 0750 "$DATA_DIR" "$DATA_DIR/certs"
install -d -m 0755 "$CONF_DIR"

if [[ -f "$CONF_DIR/token" ]]; then
  TOKEN="$(cat "$CONF_DIR/token")"
else
  TOKEN="$(head -c 32 /dev/urandom | base64 | tr -d '=+/\n' | cut -c1-40)"
  umask 077
  printf '%s' "$TOKEN" > "$CONF_DIR/token"
fi

umask 027
cat > "$CONF_DIR/iroh-relay.toml" <<EOF
# BeamLink-Relay (von deploy/relay/setup-relay.sh erzeugt)
enable_relay = true
http_bind_addr = "[::]:80"
enable_quic_addr_discovery = true
enable_metrics = false
relay_urls = ["https://$HOSTNAME_RELAY/"]

[tls]
https_bind_addr = "[::]:443"
quic_bind_addr = "[::]:7842"
hostname = ["$HOSTNAME_RELAY"]
cert_mode = "LetsEncrypt"
cert_dir = "$DATA_DIR/certs"
prod_tls = true

[access]
shared_token = ["$TOKEN"]
EOF
chown root:iroh-relay "$CONF_DIR/iroh-relay.toml"
chmod 0640 "$CONF_DIR/iroh-relay.toml"

cat > /etc/systemd/system/iroh-relay.service <<EOF
[Unit]
Description=iroh-relay für BeamLink
After=network-online.target
Wants=network-online.target

[Service]
User=iroh-relay
Group=iroh-relay
WorkingDirectory=$DATA_DIR
ExecStart=/usr/local/bin/iroh-relay --config-path $CONF_DIR/iroh-relay.toml
Restart=always
RestartSec=5
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$DATA_DIR
PrivateTmp=true
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF

echo "== Firewall der VM öffnen (80/443 TCP, 7842 UDP) =="
# Oracles Ubuntu-Images haben eine REJECT-Regel in der INPUT-Kette; davor einfügen.
open_port() {
  local tool=$1; shift
  "$tool" -C INPUT "$@" -j ACCEPT 2>/dev/null && return 0
  local reject
  reject=$("$tool" -L INPUT --line-numbers -n | awk '$2=="REJECT"{print $1; exit}')
  if [[ -n "$reject" ]]; then
    "$tool" -I INPUT "$reject" "$@" -j ACCEPT
  else
    "$tool" -A INPUT "$@" -j ACCEPT
  fi
}
for tool in iptables ip6tables; do
  open_port "$tool" -p tcp --dport 80
  open_port "$tool" -p tcp --dport 443
  open_port "$tool" -p udp --dport 7842
done
netfilter-persistent save

systemctl daemon-reload
systemctl enable --now iroh-relay
sleep 3
systemctl --no-pager --lines=15 status iroh-relay || true

cat <<EOF

=====================================================================
Fertig. Für BeamLink (lokal setzen, NICHT committen):

  BEAMLINK_RELAY_URL=https://$HOSTNAME_RELAY/
  BEAMLINK_RELAY_TOKEN=$TOKEN

Nicht vergessen: In der Oracle-Konsole (VCN > Security List) müssen
eingehend TCP 80, TCP 443 und UDP 7842 erlaubt sein.
Test: curl -I https://$HOSTNAME_RELAY/   (sollte antworten)
=====================================================================
EOF
