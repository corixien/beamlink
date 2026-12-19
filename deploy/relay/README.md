# Eigenes Relay für BeamLink

Die öffentlichen n0-Relays drosseln auf etwa 1 Mbit/s. Wenn PC und Handy keinen direkten Weg finden (z. B. beide hinter Mobilfunk-CGNAT), läuft alles über das Relay. Deshalb betreiben wir ein eigenes `iroh-relay` auf einer kostenlosen VM.

## 1. VM anlegen (Oracle Cloud „Always Free“)

1. Konto unter cloud.oracle.com anlegen (Free Tier; die Karte dient nur zur Prüfung).
2. *Compute → Instances → Create instance*:
   - Image: **Ubuntu 24.04**
   - Shape: **VM.Standard.A1.Flex** (ARM, Always Free), z. B. 1 OCPU / 6 GB
   - Öffentliche IPv4-Adresse zuweisen, SSH-Schlüssel hinterlegen
3. *Networking → Virtual Cloud Networks → (dein VCN) → Security Lists → Default*: eingehende Regeln hinzufügen:
   - TCP 80 (Let's-Encrypt-Prüfung), Quelle `0.0.0.0/0`
   - TCP 443 (Relay), Quelle `0.0.0.0/0`
   - UDP 7842 (QUIC-Adresserkennung), Quelle `0.0.0.0/0`

## 2. Relay einrichten

```powershell
scp deploy/relay/setup-relay.sh ubuntu@<IP>:
ssh ubuntu@<IP> "sudo bash setup-relay.sh"
```

Das Skript baut `iroh-relay` 1.7.0, holt ein Zertifikat für `<IP-mit-Bindestrichen>.sslip.io`, lässt nur Clients mit Token zu und gibt am Ende URL und Token aus.

## 3. BeamLink darauf zeigen lassen

URL und Token **nur lokal** setzen (nie committen):

```powershell
$env:BEAMLINK_RELAY_URL = "https://<IP-mit-Bindestrichen>.sslip.io/"
$env:BEAMLINK_RELAY_TOKEN = "<Token>"
```

- CLI (`beamlink-bench`) liest die Variablen zur Laufzeit.
- App (Desktop und Android) backt sie beim Build ein (`option_env!`), also danach neu bauen.
- Ohne die Variablen nutzt BeamLink wieder die n0-Relays.
