# 6. Running BlueStation

With the [configs generated](05-Configuring-BlueStation.md), you start the services from
their node folders. This chapter covers first runs, what to expect, real-time priority, and
installing everything as system services that start at boot.

- [Basic runs](#basic-runs)
- [What to expect](#what-to-expect)
- [Real-time priority](#real-time-priority)
- [Installing as system services](#installing-as-system-services)
- [Logging](#logging)
- [Updating and restarting](#updating-and-restarting)
- [Other binaries](#other-binaries)
- [Troubleshooting](#troubleshooting)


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
3. connects to its servers and to Brew (if configured); with a subscriber service, it waits
   until it has retrieved the subscriber provisioning (and, in class 3, the CCKs),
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

**As a service** (see [Installing as a system service](#installing-as-system-services)), 
systemd can take care of this without needing this limits change.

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
```

The binaries must be on the `PATH` as `/usr/bin/bluestation-*`: symlinks to the unpacked release in
`/opt/bluestation-bin` or to a build in a folder the service user can read, as described in
[Downloading a prebuilt release](03-Software-installation.md#downloading-a-prebuilt-release) and
[Building from source](03-Software-installation.md#building-from-source). An update then only
needs a restart of the services.

The node folders hold private keys and passwords, which is why the service user must own
them (`infra_helper` creates them with mode `700`). Keep `secrets.toml` elsewhere.

On a Pluto, also install its udev rule (see [Software installation](03-Software-installation.md#plutosdr)).

### 2. Install the units with `infra_helper systemd install`

On each host, install a unit for every node it runs. The node folders must be in place (and
owned by the service user, see above); the command needs only those, not `secrets.toml`:

```bash
sudo infra_helper -d /opt/bluestation systemd install nc01
sudo infra_helper -d /opt/bluestation systemd install bs01
```

For each node it:

1. takes the unit template for the node's type from [`contrib/systemd/`](../contrib/systemd/)
   (in a source checkout, and in the release packages next to the binaries), and adapts it:
   `User=` the owner of the node folder, `WorkingDirectory=` the node folder and `ExecStart=`
   the binary with the node's config. It asks for the binary and offers the one on the `PATH`
   (for example `/usr/bin/bluestation-network-core`) or beside `infra_helper`;
2. writes it as `/etc/systemd/system/bluestation-<id>.service`, for example
   `bluestation-nc01.service`. If that unit exists and differs, it asks first, and stops the
   running service before overwriting it;
3. asks whether to start the service at boot, and whether to start it now;
4. prints the command to follow its output, for example `infra_helper systemd show nc01`.

Run it with `sudo`: the node folders are private to the service user, and the unit goes into
`/etc`. (Run by a user who can read the folder, it calls `sudo` itself for the changes in `/etc`
and `systemctl`.) Install the servers before the base station, or start the base station later
with `infra_helper systemd start`, which starts them in the right order (see [Manage](#4-manage)).

| Service | Template |
| --- | --- |
| Base station | [`bluestation-bs.service`](../contrib/systemd/bluestation-bs.service) |
| Subscriber service | [`bluestation-subscriber-service.service`](../contrib/systemd/bluestation-subscriber-service.service) |
| Network core | [`bluestation-network-core.service`](../contrib/systemd/bluestation-network-core.service) |
| Control service | [`bluestation-control.service`](../contrib/systemd/bluestation-control.service) |
| Virtual base station | [`bluestation-bs-virtual.service`](../contrib/systemd/bluestation-bs-virtual.service): not for `systemd install`, as it has a hand-made config; install it by hand as below |

Notes on the templates:

- The base station template runs with real-time scheduling (`CPUSchedulingPolicy=fifo`,
  priority 73, equivalent to `chrt -f 73`), so no `rtprio` limit is needed for the service
  user.
- The base station template has no `Restart=` line. Add `Restart=on-failure` and
  `RestartSec=5` to its `[Service]` section if it should come back after a crash. The server
  templates already restart on failure.
- If a server runs on the same host as the base station, add `Before=bluestation-bs01.service`
  (the base station's unit) to the `[Unit]` section of the server's unit, so it starts first.

To customize the units, copy the templates to a folder of your own, edit them, and pass it with
`--templates <folder>`; an update of the release overwrites the shipped ones. Edits to an
installed unit are kept until you run `systemd install` for it again and confirm overwriting it.

### 3. Or install a unit by hand

Each template starts with comments on installing and using it. Copy it to
`/etc/systemd/system/`, and adapt these lines in the `[Service]` section:

| Line | Set it to |
| --- | --- |
| `User=` and `Group=` | `bluestation` |
| `WorkingDirectory=` | The node folder, for example `/opt/bluestation/bs01`. All paths in the config are relative to it. |
| `ExecStart=` | The binary and config from the node's `RUN.txt`, for example `/usr/bin/bluestation-bs bs.toml`. The templates point at a source tree in `/home/user/tetra-bluestation` and a config in the home directory. |

```bash
sudo cp /opt/bluestation-bin/contrib/systemd/bluestation-bs.service /etc/systemd/system/
sudo nano /etc/systemd/system/bluestation-bs.service      # adapt the three lines above
sudo systemctl daemon-reload
sudo systemctl enable --now bluestation-bs
```

The examples below use the unit names of `infra_helper systemd`, such as `bluestation-bs01`; with
units installed by hand, use their names instead.

### 4. Manage

`infra_helper systemd` manages the units it installed on this host (it calls `sudo` itself):

```bash
infra_helper systemd list              # installed services: running, starting at boot, configuration
infra_helper systemd start             # start all installed services
infra_helper systemd restart           # restart all running services (after config changes)
infra_helper systemd stop              # stop all running services
infra_helper systemd restart bs01      # only one node: start, restart and stop take an ID
infra_helper systemd show bs01         # follow its output, until Ctrl+C
sudo infra_helper systemd uninstall bs01   # stop, disable and remove its unit (asks first)
```

Without an ID, `start` and `restart` go in dependency order: the control service first, one
second later the network core and the subscriber service, and one second after those the base
stations, so every node finds the servers it connects to. `stop` goes the other way round, base
stations first. `show` needs `sudo`, or membership of the `systemd-journal` or `adm` group, if
you don't see any output. The node folder stays after `uninstall`.

The same with `systemctl` and `journalctl` directly, for example for units installed by hand:

```bash
systemctl status bluestation-bs01                 # current state
sudo systemctl restart bluestation-bs01           # restart (after config changes)
sudo systemctl stop bluestation-bs01
sudo systemctl disable bluestation-bs01           # no longer start at boot
journalctl -u bluestation-bs01 --output=cat -f    # follow the log
journalctl -u bluestation-bs01 --output=cat --since "10 min ago"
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

- After **a config change**, restart the node (`infra_helper systemd restart <id>`). After
  `infra_helper generate-configs`, redistribute the modified configs and restart the nodes it
  lists, or all services of a host with `infra_helper systemd restart`.
- To **update the software**, see [Updating](03-Software-installation.md#updating): replace the
  binaries (and `example_configs/`), then restart the services with `infra_helper systemd restart`. Look at the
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
| The base station does not start transmitting | With a subscriber service it waits, retrying, until it has the subscriber provisioning: is the subscriber service running and reachable, and does it grant the base station `SubscriberProvisioningQuery` (and `CckQuery` in class 3)? |
| A radio does not register | See [the radio troubleshooting table](04-Configuring-your-mobile-radios.md#checking-registration-and-troubleshooting). |
| TLS errors or `certificate` messages in a client log | The hostname does not match the one in the server's certificate, the name does not resolve, or `ca-cert.pem` of the node is invalid. See [the hosts file](05-Configuring-BlueStation.md#making-hostnames-resolve-the-hosts-file). |
| Connection refused / timeout to a server | The server runs; its `listen` is not loopback only; the firewall; `nc -vz host port`. |
| Authentication refused (401) | The node folder is out of date: run `generate-configs`, copy the folders again, restart the nodes listed. |
| Dashboard does not open | Is `[web]` enabled (admin password given)? `[web] listen`; use `https://`; import `ca-cert.pem`. |
| Brew to TetraPack refuses to connect | Account credentials; `use_digest_auth = true`; the base station is in security class 1 (class 3 is refused). |
| Audio is choppy, calls fail intermittently | CPU load, real-time priority, USB cable or hub, an SD card that is too slow, verbose logging enabled. |

If you cannot solve it, ask in the community (see the [FAQ](20-Frequently-asked-questions.md)),
or open an [issue](https://github.com/MidnightBlueLabs/tetra-bluestation/issues) with the
version printed at start-up, your config (without passwords), and the log.
