# 6. Running BlueStation

With the [configs generated](05-Configuring-BlueStation.md), you start the services from
their node folders. This chapter covers first runs, what to expect, real-time priority, and
installing everything as system services that start at boot.

- [Before you start](#before-you-start)
- [Basic runs](#basic-runs)
- [What to expect](#what-to-expect)
- [Real-time priority](#real-time-priority)
- [Installing as system services](#installing-as-system-services)
- [Logging](#logging)
- [Updating and restarting](#updating-and-restarting)
- [Other binaries](#other-binaries)
- [Troubleshooting](#troubleshooting)

## Before you start

- You are **allowed to transmit** on your frequencies. For a first test use a dummy load or
  a very low gain, with a radio next to it.
- `SoapySDRUtil --find` shows your SDR, as the user that will run the base station.
- The node folders are on the right hosts, owned by the right user (see
  [Remote hosts](05-Configuring-BlueStation.md#remote-hosts)).
- For several services on one machine, start the **servers first**, and the base station last.
  A base station waits at most two seconds for the subscriber service and Brew, then starts
  transmitting and keeps retrying the missing links, so the order is not critical, but a
  clean start-up is easier to read in the logs.

## Basic runs

Each node folder has a `RUN.txt` with the exact start command. Run it **from inside the node
folder** (paths in the config are relative). The programs run in the foreground, log to
standard output, and stop with <kbd>Ctrl</kbd>+<kbd>C</kbd> (or SIGTERM), after which they close
their connections cleanly.

Use one terminal, `tmux` or `screen` per service. With binaries on your `PATH`:

```bash
# Subscriber service (takes only its config; all paths resolve relative to it)
bluestation-subscriber-service ss01/subscriber-service.toml

# Network core
cd nc01 && bluestation-network-core network-core.toml

# Control service (headless or with the dashboard)
cd ctl01 && bluestation-control-service control.toml

# The base station, last
cd bs01 && bluestation-bs bs.toml
```

(If you did not put the binaries on your `PATH`, give their full path, for example
`~/tetra-bluestation/target/release/bluestation-bs bs.toml`.) For a base station
without `infra_helper`: `bluestation-bs /path/to/bs.toml`. From a source tree,
`cargo run --release -p bluestation-bs -- /path/to/bs.toml` also works.

The **dashboard** of the control service is on the URL printed in `ctl01/RUN.txt`, for example
`https://ctl01.localhost:8443/`. Log in as `admin` with the password you gave to `init`. Your
browser will warn about the certificate until you import `ca-cert.pem` into its trusted
authorities.

## What to expect

On a healthy start the base station:

1. prints its banner and version (include the version in bug reports),
2. loads its config and starts the SDR,
3. connects to its servers and to Brew (if configured),
4. starts transmitting, and shows radios registering and calls as they happen.

Check the transmission with a second receiver (an RTL-SDR and SDR++ on the downlink frequency
shows the TETRA carrier, and with the TETRA demodulator plugin you can see the decoded cell).
Then switch on a [programmed radio](04-Configuring-your-mobile-radios.md): it should show your
network, register, and in the dashboard appear in the list of radios.

If a **config is invalid** the program tells you what is wrong and exits: unknown fields, a
wrong `config_version`, or `tx_freq`/`rx_freq` that disagree with `[cell_info]`. Fix and run again.

## Real-time priority

The base station has to hit a strict timeslot timing. Running it with real-time scheduling
reduces jitter and is recommended, especially on a Raspberry Pi.

**Manually**, with `chrt` (needs privileges or an `rtprio` limit):

```bash
cd bs01
chrt -f 73 bluestation-bs bs.toml
```

To let a normal user use real-time priority, add this line to `/etc/security/limits.conf`
(replace `users` with a group the user is in), then log out and in again:

```text
@users           -       rtprio          99
```

**As a service**, systemd does it for you (`CPUSchedulingPolicy=fifo`, see below), so no limits
change is needed.

Also: keep the CPU frequency governor on `performance` if you see underruns on a Pi,
and log to a fast disk or not at all.

## Installing as system services

Use systemd to start the services at boot and restart them if they fail. Do this on each host
for the nodes it runs.

### 1. A dedicated user and a place for the node folders

```bash
sudo useradd --system --create-home --home-dir /opt/bluestation --shell /usr/sbin/nologin bluestation
sudo usermod -aG plugdev bluestation          # USB access to the SDR (base station host)
sudo mkdir -p /opt/bluestation
# copy the node folders (see "Distributing the node folders"), then:
sudo chown -R bluestation:bluestation /opt/bluestation
sudo install -m 0755 bluestation-* infra_helper /usr/local/bin/   # the binaries
```

The node folders hold private keys and passwords, which is why the service user must own
them (`infra_helper` creates them with mode `700`). Keep `secrets.toml` elsewhere.

On a Pluto, also install its udev rule (see [Software installation](03-Software-installation.md#plutosdr)).

### 2. The base station unit

Create `/etc/systemd/system/bluestation-bs.service`:

```ini
[Unit]
Description=TETRA BlueStation base station
After=network-online.target
Wants=network-online.target

[Service]
User=bluestation
Group=bluestation
Type=simple
WorkingDirectory=/opt/bluestation/bs01
ExecStart=/usr/local/bin/bluestation-bs bs.toml
CPUSchedulingPolicy=fifo
CPUSchedulingPriority=73
KillSignal=SIGINT
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

Adapt `WorkingDirectory` to your node folder (`bs01`, `bs02`, ...) and `ExecStart` to where
the binary is. The repository contains sample units for all services in
[`contrib/systemd/`](../contrib/systemd/); they assume a source tree in
`/home/user/tetra-bluestation` and a config path you must adapt (`User`, `Group`,
`WorkingDirectory`, `ExecStart`). The units here use the node folders as the working directory
instead.

### 3. The server units

Same pattern; **the working directory is the node's folder** and the command is the one in `RUN.txt`.
For a server on the same host as the base station, also add `Before=bluestation-bs.service`
to its `[Unit]`, so it starts first.

`/etc/systemd/system/bluestation-subscriber-service.service`:

```ini
[Unit]
Description=TETRA BlueStation subscriber service
After=network-online.target
Wants=network-online.target

[Service]
User=bluestation
Group=bluestation
WorkingDirectory=/opt/bluestation/ss01
ExecStart=/usr/local/bin/bluestation-subscriber-service subscriber-service.toml
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

`/etc/systemd/system/bluestation-network-core.service`:

```ini
[Unit]
Description=TETRA BlueStation network core
After=network-online.target
Wants=network-online.target

[Service]
User=bluestation
Group=bluestation
WorkingDirectory=/opt/bluestation/nc01
ExecStart=/usr/local/bin/bluestation-network-core network-core.toml
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

`/etc/systemd/system/bluestation-control.service`:

```ini
[Unit]
Description=TETRA BlueStation control service
After=network-online.target
Wants=network-online.target

[Service]
User=bluestation
Group=bluestation
WorkingDirectory=/opt/bluestation/ctl01
ExecStart=/usr/local/bin/bluestation-control-service control.toml
KillSignal=SIGINT
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

### 4. Enable and start

On the host(s), enable the units for the nodes it runs, for example:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now bluestation-control bluestation-subscriber-service bluestation-network-core
sudo systemctl enable --now bluestation-bs
```

### 5. Manage

```bash
systemctl status bluestation-bs                   # current state
sudo systemctl restart bluestation-bs             # restart (after config changes)
sudo systemctl stop bluestation-bs
sudo systemctl disable bluestation-bs             # no longer start at boot
journalctl -u bluestation-bs --output=cat -f      # follow the log
journalctl -u bluestation-bs --output=cat --since "10 min ago"
```

The base station retries links to servers that are down, so you can restart a server without
restarting the base station. Check `systemctl status` after changing `listen`
addresses or firewall rules.

## Logging

- **Standard output** (and with systemd, the journal) carries the normal log at `info` level.
  The base station hides some continuous lower-layer messages. The control service honours
  `RUST_LOG` (default `info`), as does the network core.
- **Base station verbose log:** uncomment `debug_log = "./verbose_log.txt"` in `bs.toml` and
  restart. It is **large** and adds CPU load, so use it for debugging only, and attach
  the relevant part to bug reports.
- To filter a foreground run: `bluestation-bs bs.toml | grep -v "phy\|common\|lmac"`.
- Sample capture files (`dl_tx_file`, `ul_rx_file`) are for debugging, and also very large.
- The journal can fill a small SD card. Limit it with `SystemMaxUse=` in
  `/etc/systemd/journald.conf`.

## Updating and restarting

- After **a config change**, restart the node. After `infra_helper generate-configs`, restart
  the nodes it lists.
- To **update the software**, see [Updating](03-Software-installation.md#updating): replace the
  binaries (and `example_configs/`), then `sudo systemctl restart` the units. Look at the
  `config_version` of the new examples if a service refuses to start after an update.
- Before changing anything on a working network, **back up** `secrets.toml`.

## Other binaries

| Binary | Use |
| --- | --- |
| [`bluestation-bs-virtual`](../bins/bluestation-bs-virtual/README.md) | A base station without a radio, with fixed virtual subscribers, for testing a network core or for audio playback. Needs a hand-made config (`infra_helper` does not generate one); sample unit: `contrib/systemd/bluestation-bs-virtual.service`. |
| [`bluestation-mon`](../bins/bluestation-mon/README.md) | Passive monitor of one downlink/uplink carrier pair. Work in progress and not included in releases. |

## Troubleshooting

| Symptom | Things to check |
| --- | --- |
| `bluestation-bs` exits at startup with a config error | Read the message: `config_version`, unknown fields, frequencies that do not match `[cell_info]`. |
| No SDR found | `SoapySDRUtil --find` as the same user; udev rules and groups (`plugdev`); the driver module is in `SoapySDRUtil --info`; for several SDRs set `device`; use Raspberry Pi OS Lite (no desktop) with SX/µCell. |
| The SDR is found but the cell is not visible on the receiver | Frequencies and gains; antenna ports (`tx_antenna`); a TX antenna or dummy load connected; SDR timestamping firmware (Pluto). |
| A radio does not register | See [the radio troubleshooting table](04-Configuring-your-mobile-radios.md#checking-registration-and-troubleshooting). |
| TLS errors or `certificate` messages in a client log | The hostname does not match the one in the server's certificate, the name does not resolve, or `ca-cert.pem` of the node is outdated. See [the hosts file](05-Configuring-BlueStation.md#making-hostnames-resolve-the-hosts-file). |
| Connection refused / timeout to a server | The server runs; its `listen` is not loopback only; the firewall; `nc -vz host port`. |
| Authentication refused (401) | The node folder is out of date: run `generate-configs`, copy the folders again, restart the nodes listed. |
| Dashboard does not open | Is `[web]` enabled (admin password given)? `[web] listen`; use `https://`; import `ca-cert.pem`. |
| Brew to TetraPack refuses to connect | Account credentials; `use_digest_auth = true`; the base station is in security class 1 (class 3 is refused). |
| Audio is choppy, calls fail intermittently | CPU load, real-time priority, USB cable or hub, an SD card that is too slow, verbose logging enabled. |

If you cannot solve it, ask in the community (see the [FAQ](20-Frequently-asked-questions.md)),
or open an [issue](https://github.com/MidnightBlueLabs/tetra-bluestation/issues) with the
version printed at start-up, your config (without passwords), and the log.
