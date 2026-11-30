# Install tinyobserve on a Linux VM

This guide installs a release as a hardened systemd service, runs an OpenTelemetry Collector on the host that produces the logs (the source host), and checks that logs arrive. The collector sends logs to tinyobserve over a private tunnel. tinyobserve speaks plain HTTP, so bind the ingest listener to the tunnel address only. Keep the API listener on loopback and reach the UI through an SSH tunnel.

## Prerequisites

- A Linux VM (x86_64 or aarch64) with systemd, root access, `curl` and `sha256sum`. The manual install also needs `openssl`.
- A release version, for example `v0.1.0`. Set it once in your shell:

```sh
VERSION=v0.1.0
DEB_VERSION="${VERSION#v}"
```

- A private tunnel (WireGuard, Tailscale or similar) between the VM and each source host. The VM needs an address on the tunnel that the source hosts can reach. This guide calls it `TUNNEL_IP`. Set it once in your shell on the VM and on each source host:

```sh
TUNNEL_IP=<the VM's tunnel address>
```

- An OpenTelemetry Collector (`otelcol-contrib`) on each source host. It does not run on the VM.

## 1. Install the package

Use this path on Debian 11 or later, Ubuntu 22.04 or later, and Raspberry Pi OS bullseye or later. The package needs systemd 247 or later. On other hosts, follow section 2.

Release packages are named `tinyobserve_<version>-1_<arch>.deb`, where `<arch>` is `amd64` or `arm64`. The release also carries `SHA256SUMS`, which covers every asset.

```sh
ARCH="$(dpkg --print-architecture)"
DEB="tinyobserve_${DEB_VERSION}-1_${ARCH}.deb"
BASE="https://github.com/jdrouet/tinyobserve/releases/download/$VERSION"
cd "$(mktemp -d)"
curl -fsSLO "$BASE/$DEB"
curl -fsSLO "$BASE/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
sudo apt install "./$DEB"
```

`sha256sum` must print `<package>: OK`. Stop if it does not.

The package installs `/usr/bin/tinyobserve`, the systemd unit, and the example config as `/etc/tinyobserve/config.toml` (mode 0600, in a 0700 directory). It enables and starts the service. On the first install, it replaces the two placeholder tokens in the config with two different random 64-character hex tokens, so the service starts with private tokens.

Read the tokens. The first `tokens` line is the ingest token and the second is the API token:

```sh
TOKENS="$(sudo awk -F'"' '/^tokens = /{print $2}' /etc/tinyobserve/config.toml)"
INGEST_TOKEN="$(echo "$TOKENS" | sed -n 1p)"
API_TOKEN="$(echo "$TOKENS" | sed -n 2p)"
echo "ingest: $INGEST_TOKEN"
echo "api:    $API_TOKEN"
```

Keep both values. The collector needs the ingest token, and the UI and search API need the API token. To edit the config, run `sudo $EDITOR /etc/tinyobserve/config.toml`, then `sudo systemctl restart tinyobserve`. Continue with section 3.

The unit runs under a dynamic user and stores data in `/var/lib/private/tinyobserve`, also reachable as `/var/lib/tinyobserve`. It reads the config as a credential, so the root-owned file stays unreadable to other users.

## 2. Other Linux hosts: manual install

Use this path when no package fits your host. Skip it after section 1.

### Install the binary

Release assets are named `tinyobserve-<arch>-unknown-linux-musl`, where `<arch>` is the output of `uname -m`. The release also carries `SHA256SUMS`.

```sh
ASSET="tinyobserve-$(uname -m)-unknown-linux-musl"
BASE="https://github.com/jdrouet/tinyobserve/releases/download/$VERSION"
cd "$(mktemp -d)"
curl -fsSLO "$BASE/$ASSET"
curl -fsSLO "$BASE/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
sudo install -m0755 "$ASSET" /usr/bin/tinyobserve
```

`sha256sum` must print `<asset>: OK`. Stop if it does not.

### Write the config

The unit reads `/etc/tinyobserve/config.toml` as a root-owned file.

```sh
RAW="https://raw.githubusercontent.com/jdrouet/tinyobserve/$VERSION"
curl -fsSLO "$RAW/deploy/config.example.toml"
sudo install -d -m0700 /etc/tinyobserve
sudo install -m0600 config.example.toml /etc/tinyobserve/config.toml
INGEST_TOKEN="$(openssl rand -hex 32)"
API_TOKEN="$(openssl rand -hex 32)"
sudo sed -i \
  -e "s/replace-with-ingest-token/$INGEST_TOKEN/" \
  -e "s/replace-with-api-token/$API_TOKEN/" \
  /etc/tinyobserve/config.toml
echo "ingest: $INGEST_TOKEN"
echo "api:    $API_TOKEN"
```

Keep both values. The collector needs the ingest token, and the UI and search API need the API token. The two tokens must differ, and tinyobserve refuses to start otherwise.

### Install and start the unit

```sh
curl -fsSLO "$RAW/deploy/tinyobserve.service"
sudo install -m0644 tinyobserve.service /etc/systemd/system/tinyobserve.service
sudo systemctl daemon-reload
sudo systemctl enable --now tinyobserve
```

The unit runs under a dynamic user and stores data in `/var/lib/tinyobserve` (`StateDirectory`). Its config is passed as a credential, so the root-owned file stays unreadable to other users.

## 3. Bind ingest to the tunnel

The default `ingest.listen` is `127.0.0.1:4318`. That is loopback, so a collector on another host cannot reach it. Edit `/etc/tinyobserve/config.toml` and set the ingest address to the VM's tunnel address:

```sh
sudo sed -i "/^\[ingest\]/,/^\[/ s|^listen = .*|listen = \"$TUNNEL_IP:4318\"|" /etc/tinyobserve/config.toml
sudo systemctl restart tinyobserve
```

Bind to the tunnel address only. Never use `0.0.0.0` or a public interface: tinyobserve speaks plain HTTP and checks only a bearer token, with no TLS. Leave `api.listen` on `127.0.0.1:8080` and reach the UI through an SSH tunnel (section 6). The package starts the service on loopback first, so the restart is required.

## 4. Verify

```sh
systemctl status tinyobserve
sudo journalctl -u tinyobserve --no-pager | grep listening
```

The journal shows `listening on <TUNNEL_IP>:4318` (your tunnel address) and `api listening on 127.0.0.1:8080`.

Send a request without a token. The expected status is 401:

```sh
curl -s -o /dev/null -w '%{http_code}\n' -X POST "http://$TUNNEL_IP:4318/v1/logs"
```

Send one empty but valid OTLP request with the ingest token. The expected status is 200:

```sh
printf '\x0a\x04\x12\x02\x12\x00' > rec.bin
curl -s -o /dev/null -w '%{http_code}\n' \
  -H "Authorization: Bearer $INGEST_TOKEN" \
  -H 'Content-Type: application/x-protobuf' \
  --data-binary @rec.bin "http://$TUNNEL_IP:4318/v1/logs"
```

This stores one empty record with the time it was received, so the search in section 7 returns it if you run that search within the hour.

Check the restart policy. Kill the process and wait about 5 seconds:

```sh
sudo systemctl kill -s KILL tinyobserve
sleep 6
systemctl is-active tinyobserve
```

The output is `active`. Reboot the VM once and run `systemctl is-active tinyobserve` again. The service must come back without a manual step.

The two curl checks also work from a source host, and that proves the tunnel path. Run them there with the same `TUNNEL_IP`.

## 5. Configure the collector on the source host

Run every command and use every config in this section on the source host, not on the VM. Check the tunnel path first. The expected status is 401:

```sh
curl -s -o /dev/null -w '%{http_code}\n' -X POST "http://$TUNNEL_IP:4318/v1/logs"
```

Any other result means the tunnel, the firewall or `ingest.listen` is wrong. Fix that before you go on.

Create the queue directory and make it writable by the collector user. The user name depends on how you installed the collector. `otelcol-contrib` is the name used by the distribution packages.

```sh
sudo install -d -o otelcol-contrib -g otelcol-contrib -m0750 /var/lib/otelcol-contrib/queue
```

Copy the ingest token from the VM to the collector service on the source host, for example with `sudo systemctl edit otelcol-contrib`:

```ini
[Service]
Environment=TINYOBSERVE_INGEST_TOKEN=<the ingest token>
```

The exporter below uses `<TUNNEL_IP>` as the VM's tunnel address. Replace it with the real address in the file.

Use this collector config. If the collector already has receivers, keep them and list them under `service.pipelines.logs.receivers`. The `otlp` receiver here is only an example.

```yaml
extensions:
  file_storage:
    directory: /var/lib/otelcol-contrib/queue

receivers:
  otlp:
    protocols:
      grpc:
        endpoint: 127.0.0.1:4317

processors:
  batch:
    send_batch_size: 1024
    send_batch_max_size: 2048

exporters:
  otlphttp:
    endpoint: http://<TUNNEL_IP>:4318
    encoding: proto
    headers:
      Authorization: "Bearer ${env:TINYOBSERVE_INGEST_TOKEN}"
    sending_queue:
      enabled: true
      storage: file_storage
    retry_on_failure:
      enabled: true

service:
  extensions: [file_storage]
  pipelines:
    logs:
      receivers: [otlp]
      processors: [batch]
      exporters: [otlphttp]
```

The exporter appends `/v1/logs` to the endpoint. tinyobserve accepts only `application/x-protobuf` with a bearer token, so `encoding: proto` is required.

tinyobserve answers 413 in these cases:

- The request holds more than 50,000 records.
- The body is over 4 MiB, or over 8 MiB once decoded.
- The records, once expanded in memory, exceed a 16 MiB budget. Each record counts the resource and scope data it shares with its batch, so this can happen below 8 MiB decoded when large resource attributes repeat across many records.
- The request holds more than 200,000 nested protobuf messages (resources, groups of records, records, attributes and their values, including array and key-value list values).

The collector does not retry a batch rejected with 413, so those logs are lost. Keep `send_batch_max_size` modest to stay under these limits. At 2048 records, a batch stays under the 8 MiB decoded limit while records average under 4 KiB. Lower the value if your records are larger, or carry large resource attributes or many attributes.

Restart the collector and confirm it runs:

```sh
sudo systemctl restart otelcol-contrib
systemctl is-active otelcol-contrib
```

### Collector already on the tinyobserve host

If a collector already runs on the VM with its OTLP/HTTP receiver on port 4318, tinyobserve fails to start with `cannot listen on ingest.listen 127.0.0.1:4318: Address in use (os error 98)`. Move the collector to the source host, as in this guide. Binding `ingest.listen` to the tunnel address avoids the clash only if the receiver is bound to a different address. A receiver on `0.0.0.0:4318` still conflicts.

## 6. Open the UI through an SSH tunnel

From your workstation:

```sh
ssh -N -L 8080:127.0.0.1:8080 user@vm
```

Browse `http://127.0.0.1:8080/` and sign in with the API token.

## 7. Check timonier's real logs

Send timonier's real logs through the collector on timonier's host for a few minutes. Then run the search and journal checks on the VM to confirm every record is stored with its attributes. The API stays on loopback, so they must run on the VM.

Query the search API with the API token. The two timestamps are required, in nanoseconds since the Unix epoch. This example covers the last hour:

```sh
NOW="$(date +%s)"
curl -s -X POST http://127.0.0.1:8080/api/logs/search \
  -H "Authorization: Bearer $API_TOKEN" \
  -H 'Content-Type: application/json' \
  -d "{\"start_unix_nano\": \"$(( (NOW - 3600) * 1000000000 ))\", \"end_unix_nano\": \"$(( NOW * 1000000000 ))\", \"limit\": 5}"
```

The response is JSON with `logs` and `next_cursor`. Check that records appear and that each record has the `attributes` and `resource_attributes` you expect. Optional request fields are `service`, `min_severity` (`trace`, `debug`, `info`, `warn`, `error`, `fatal`), `attributes` (an object), `text` and `cursor`.

Check the service log for storage errors:

```sh
sudo journalctl -u tinyobserve --no-pager | grep -E 'write failed|accept failed|connection failed'
```

The command prints nothing when all is well.

Check that the collector exports without failures. Run this on the source host, where the collector runs. The failure counter must be 0:

```sh
curl -s http://127.0.0.1:8888/metrics | grep send_failed_log_records
```

## 8. Change the config or the memory limit

Edit `/etc/tinyobserve/config.toml`, then restart:

```sh
sudo systemctl restart tinyobserve
```

The unit sets `MemoryMax=256M`. This value is a starting point and has not been load tested. To change it:

```sh
sudo systemctl edit tinyobserve
```

Add:

```ini
[Service]
MemoryMax=512M
```

Then run `sudo systemctl restart tinyobserve`.

## 9. Upgrade

Download a newer `.deb` as in section 1 and install it:

```sh
sudo apt install "./$DEB"
```

The upgrade keeps your config and restarts the service. dpkg asks what to do if you and the package both changed the config. Config changes in the package do not reach a config that you edited.

## 10. Remove

```sh
sudo apt remove tinyobserve
```

This stops and disables the service. It keeps the config and the data. To delete `/etc/tinyobserve` and the data as well, run `sudo apt purge tinyobserve`.

For a manual install, run `sudo systemctl disable --now tinyobserve`, then delete `/usr/bin/tinyobserve`, `/etc/systemd/system/tinyobserve.service`, `/etc/tinyobserve` and `/var/lib/private/tinyobserve`.
