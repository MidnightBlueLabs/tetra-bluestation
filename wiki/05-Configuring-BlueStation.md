# 5. Configuring BlueStation

`infra_helper` is the recommended way to configure BlueStation. From a few answers it creates
your private certificate authority (CA), a certificate for each server, a random password for
each link between nodes, and a **config folder per node** that is ready to run. This chapter
walks through it and then covers the manual edits you will want: SDR settings, remote hosts, and
a hosts file.

- [Overview](#overview)
- [Step 1: `infra_helper init`](#step-1-infra_helper-init)
- [Step 2: `infra_helper add bs`](#step-2-infra_helper-add-bs)
- [Step 3: `infra_helper generate-configs`](#step-3-infra_helper-generate-configs)
- [Step 4: add your radios (optional)](#step-4-add-your-radios-optional)
- [Editing the config files](#editing-the-config-files)
- [Remote hosts](#remote-hosts): [distribute](#distributing-the-node-folders) · [listen addresses](#let-the-servers-listen-on-the-network) · [hosts file](#making-hostnames-resolve-the-hosts-file) · [port forwarding](#port-forwarding)
- [Changing the network later](#changing-the-network-later)
- [Air interface encryption](#air-interface-encryption)
- [Without `infra_helper`](#without-infra_helper)

## Overview

```text
infra_helper init            →  CA, MCC/MNC, which services, their hostnames
infra_helper add bs          →  one base station: SDR, frequencies  (repeat per base station)
infra_helper generate-configs →  the config folder of every node
infra_helper add-ms          →  one subscriber record per radio (optional, needs a subscriber service)
```

Everything `infra_helper` knows is kept in **one file**, `secrets.toml`, in the infrastructure
directory (default `./my_infra`, or `-d <dir>`, or `$BLUESTATION_INFRA_DIR`). All node files can
be regenerated from it. It contains the CA key, all private keys and all passwords: **keep it
private and backed up, and keep it off the base station hosts**. The tool is offline: it never
starts or contacts a service. It needs `openssl` on the `PATH`.

It uses the `example_configs/` folder as the starting point of every config. Run it from the
repository root of a source checkout (which has `./example_configs`), or pass
`--example-config` with the folder from your prebuilt release. With the binaries linked into
`/usr/bin` ([Software installation](03-Software-installation.md)), for example:

```bash
mkdir -p ~/bluestation-infra && cd ~/bluestation-infra
infra_helper --help
```

Only `generate-configs` reads the examples, so with a prebuilt release run it as
`infra_helper generate-configs --example-config /opt/bluestation-bin/example_configs`.

## Step 1: `infra_helper init`

```bash
infra_helper init
```

It generates your CA and asks, in this order (defaults in brackets, press Enter to accept):

| Prompt | Answer |
| --- | --- |
| `Mobile Country Code (MCC) (0-1023) [204]` | Your MCC from [planning](01-Planning-your-network.md#determining-mcc-and-mnc). |
| `Mobile Network Code (MNC) (0-16383) [1337]` | Your MNC. |
| `Do you want a subscriber_service node?` | Yes if you want a list of allowed radios and/or radio authentication. |
| `Hostname or IP address clients use to reach ss01 [ss01.localhost]` | See [below](#choosing-hostnames). |
| `Do you want a base station to allow clients if it can't connect to subscriber-service?` | Yes keeps the cell usable when the subscriber service is down. |
| `Do you want the subscriber-service to allow unknown radios on the network?` | Yes: any radio may register unless disabled. No: only the radios you add. |
| `Do you want a network_core node?` | Yes for your own Brew backend. **No** if you use TetraPack or nothing. |
| `Do you want to use TetraPack instead?` | Only asked when you declined the core. Then asks for your TetraPack username and password. |
| `Do you want a control node?` | Yes for telemetry and the dashboard. |
| `Password for web user admin` | Password of the dashboard user `admin`. Leave **empty** to run control headless. |

Only the services you accept get a folder and credentials. You can add a declined one later with
`infra_helper add subscriber-service`, `add network-core` or `add control`. A hotspot can decline everything: you then get a stand-alone base station.

### Choosing hostnames

For each server you enter **the hostname or IP address clients use to reach it**. It is
written in the server's certificate and in every client's config, and clients check that it
matches. Pick one of the following options:

- (default) **A local DNS name**: `ss01.localhost`, which will by default point to the machine itself
- - Ideal for when you use a single host to run all BlueStation services
- - If you switch to multiple base stations and really don't want to re-configure the infra, it can [overridden using the `hosts` file](#remote-hosts). 
- A real DNS name: `nc01.example.org`, with a DNS A-record pointing to the right IP. 
- - Once again, if real DNS resolution is not feasible, you can [override the host/IP mapping using the `hosts` file](#remote-hosts). 
- An IP address: `192.168.1.10`, pointing to the right machine.

Note:
- There is exactly one name per server. 
- A changed name needs a new certificate: `infra_helper remove nc01`, then `add network-core`.

## Step 2: `infra_helper add bs`

Add one base station per cell; run it again for more.

```bash
infra_helper add bs
```

| Prompt | Answer |
| --- | --- |
| `SDR device arguments [automatic selection]` | Leave **empty** to use the first supported SDR it finds. Otherwise a SoapySDR string, for example `driver=lime,serial=123456789` or `driver=plutosdr,uri=ip:192.168.42.42`. Find it on the BS host with `SoapySDRUtil --find`; no SDR is needed while provisioning. |
| `Frequency band (100 MHz units, supported 0-8) [4]` | The band of your downlink frequency. |
| `Main carrier number (25 kHz steps, 0-3999) [1521]` | The carrier number. |
| `Carrier offset in Hz (0, 6250, -6250, 12500) [0]` | Usually 0. |
| `Duplex spacing index (0-7) [4]` | It prints the standard spacings for your band first. |
| `Custom duplex delta in Hz` | Leave empty unless your radios have a non-standard spacing programmed. |
| `Reverse operation (uplink above downlink)? [y/N]` | Normally no. |
| `Use these uplink and downlink frequencies? [Y/n]` | It prints both; answer no to re-enter. |

The default answers give a downlink of 438.025 MHz and an uplink of 433.025 MHz. These are
placeholders: [choose your own](01-Planning-your-network.md#determining-your-frequencies).
The first base station gets ID `bs01`, then `bs02` and so on. It automatically gets passwords for 
every service it needs to connect to. 

## Step 3: `infra_helper generate-configs`

```bash
infra_helper generate-configs        # prebuilt release: add --example-config /opt/bluestation-bin/example_configs
```

It writes one folder per node (bs, core, etc) into the infrastructure directory:

```text
my_infra/
  secrets.toml                    ← private; never copy it to a node
  bs01/
    bs.toml                       base station config (SDR, frequencies, MCC/MNC)
    remote-servers.toml           the servers it connects to, with credentials
    ca-cert.pem                   your CA certificate
    RUN.txt                       the start command
  ss01/   subscriber-service.toml, subscriber-service-{db,groups,keys}.toml,
          authorized-clients.toml, remote-servers.toml, ca-cert.pem, server.pem, server-key.pem, RUN.txt
  nc01/   network-core.toml, authorized-clients.toml, remote-servers.toml, ca-cert.pem, server.pem, server-key.pem, RUN.txt
  ctl01/  control.toml, authorized-clients.toml, ca-cert.pem, server.pem, server-key.pem,
          webserver-cert.pem, webserver-key.pem, RUN.txt
```

Only the nodes you defined get a folder. Run `generate-configs` again after **every** change
(`add`, `remove`, `add-ms`): it writes only what changed and lists the nodes to restart, for example:

```text
[+] Generated my_infra/bs03
[+] Updated my_infra/ctl01: authorized-clients.toml
[i] Restart these nodes to apply the changes: ctl01, nc01, ss01
```

Two kinds of files exist:

| Kind | Files | Behaviour |
| --- | --- | --- |
| **Owned by the helper** | `remote-servers.toml`, `authorized-clients.toml`, certificates and keys, `RUN.txt` | Regenerated whenever the content differs. **Do not edit.** |
| **Seeded, then yours** | `bs.toml`, `subscriber-service.toml`, `network-core.toml`, `control.toml`, the subscriber databases | Copied from the examples **only when missing**. Your edits are kept. |

`infra_helper show` lists the nodes and certificate expiry (never any secrets). Everything on the
generated links uses TLS and authentication; certificates are valid for 100 years (the dashboard
certificate for 825 days, renewed by `generate-configs`).

## Step 4: add your radios (optional)

With a subscriber service you can register the radios that may use the network:

```bash
infra_helper add-ms          # once per radio
infra_helper generate-configs
```

It asks for the **SSI** (the ISSI of the radio, 0–16777215), an optional TEI, whether the radio is
enabled, an optional 128-bit authentication key K (32 hex digits, must equal the key programmed
in the radio), and the allowed groups (`all`, a list such as `[91, 2000001]`, ranges such as
`[[100, 199]]`, or `[]`). Then restart the subscriber service. Once you have added a radio this way,
`subscriber-service-db.toml` is kept in sync with `secrets.toml`, so do not edit it by hand any more.
Group labels and per-group encryption (`subscriber-service-groups.toml`) are separate files that
you edit yourself.

## Editing the config files

After generating the configs, you can edit them with any editor. They are annotated; the field 
reference is in the READMEs:
[bluestation-bs](../bins/bluestation-bs/README.md),
[subscriber service](../bins/bluestation-subscriber-service/README.md),
[network core](../bins/bluestation-network-core/README.md) and
[control](../bins/bluestation-control/README.md). The examples are in
[`example_configs/`](../example_configs/). Unknown fields are rejected, and the
`config_version` must be the one the binary expects. Frequencies are in Hz, TOML is case-sensitive,
and relative file paths resolve from the folder of the config file.

The settings of `bs.toml` you will most likely look at:

| Section | Field | Why |
| --- | --- | --- |
| top | `node_id` | The name of this base station. |
| `[phy_io.soapysdr]` | `tx_freq`, `rx_freq` | Already set by the helper. Must equal the frequencies derived from `[cell_info]`, or the config is rejected. |
| `[phy_io.soapysdr]` | `device` | Pick one SDR if several are connected. |
| `[phy_io.soapysdr]` | `ppm_err` | Correct the frequency error of your SDR (Plutos typically need it). |
| `[phy_io.soapysdr]` | `rx_antenna`, `tx_antenna`, `rx_gain_*`, `tx_gain_*` | **Output power and receive sensitivity.** Check `SoapySDRUtil --probe`, and the [defaults per SDR](02-Hardware-selection.md#default-settings-per-sdr). Change gains in small steps while watching the spectrum. |
| `[cell_info]` | `location_area`, `colour_code` | Give neighbouring cells different values. |
| `[cell_info]` | `timezone` | e.g. `"Europe/Amsterdam"`: radios set their clock from the cell. |
| `[cell_info]` | `local_ssi_ranges` | SSIs that stay inside this cell (default 0–90). |
| `[security]` | `security_class` | `1` (default) or `3` with [encryption](#air-interface-encryption). |

The `[brew]` and `[[netcom]]` sections are in `remote-servers.toml`; the helper owns it.

## Remote hosts


When base stations or services run on **different machines**, three things are needed:
- copy the binaries and configs to the remote machine
- Make sure the servers (control, core, subscriber service) **listen** on a reachable address
- Make sure the remote machine can **resolve** the server names.

All connections are made by the base station (and by the subscriber service and network core
towards control). Servers need to be reachable; base stations need no open ports.

### Distributing the node folders

Run `infra_helper` on **one** machine, your administration machine, and copy each node's folder
to the host it will run on. Don't copy `secrets.toml` or other nodes' folders. Example: 

```bash
rsync -a my_infra/bs01/ pi@bs-host:/opt/bluestation/bs01/
rsync -a my_infra/nc01/ admin@core-host:/opt/bluestation/nc01/
rsync -a my_infra/ss01/ admin@core-host:/opt/bluestation/ss01/
rsync -a my_infra/ctl01/ admin@core-host:/opt/bluestation/ctl01/
```

Make your edits to seeded files (`bs.toml` etc.) **on the administration machine**, so the
helper keeps them, and copy again after every `generate-configs`. The folders contain private
keys and passwords: the helper makes them `700`/`600`, so the account that runs the node must own
them (`chown -R`), and transfer them over SSH only.

### Let the servers listen on the network

Out of the box, the generated servers accept connections on **`127.0.0.1` (loopback) only**, which
is right for one host and unreachable from another. For each server that has remote clients,
edit its seeded main config in the infrastructure directory and bind a reachable address, then
copy the folder again:

| Node | File | Setting | Default | For remote clients |
| --- | --- | --- | --- | --- |
| Subscriber service | `ss01/subscriber-service.toml` | `listen` | `127.0.0.1:9003` | `0.0.0.0:9003` |
| Network core | `nc01/network-core.toml` | `listen` | `127.0.0.1:9005` | `0.0.0.0:9005` |
| Control (nodes) | `ctl01/control.toml` | `listen` | `127.0.0.1:9002` | `0.0.0.0:9002` |
| Control (dashboard) | `ctl01/control.toml` | `[web] listen` | `127.0.0.1:8443` | `0.0.0.0:8443`, or leave and use an SSH tunnel |

`0.0.0.0` listens on all interfaces; use a specific IP address to limit this to one interface
(for example your VPN). TLS and passwords are on for every generated link, but fewer exposed
ports is still better: prefer a VPN, or firewall the ports to the base station addresses.
The ports stay as they were; the base station's `remote-servers.toml` already points at them.

The dashboard certificate belongs to the control hostname. If you tunnel instead of listening
on the network (`ssh -L 8443:127.0.0.1:8443 admin@core-host`), add the control hostname to
the hosts file of your own computer, pointing at `127.0.0.1`, and open
`https://<control hostname>:8443/`.

### Making hostnames resolve: the hosts file

Each client must resolve the server names you entered during `init`. If they are in public or
local DNS, nothing more is needed. Otherwise, add them to the **hosts file** of every machine
that connects:

```bash
sudo nano /etc/hosts
```

```text
192.168.1.10   nc01.example.lan ss01.example.lan ctl01.example.lan
```

| Machine | Needs to resolve |
| --- | --- |
| Base station host | The network core, subscriber service and control hostnames it uses |
| Network core host and subscriber service host | The control hostname |
| Your own computer | The control hostname, to open the dashboard (hosts file on Linux/macOS: `/etc/hosts`; Windows: `C:\Windows\System32\drivers\etc\hosts`) |

If you used IP addresses as hostnames, there is nothing to resolve. A hostname that does not
match the one in the certificate (for example an IP address when the name was entered) makes
the TLS connection fail, and the log of the client tells you so. Check from the base station host:

```bash
getent hosts nc01.example.lan          # resolves?
nc -vz nc01.example.lan 9005           # reachable? (package: netcat-openbsd)
```

### Port forwarding

Open the ports on the **server** hosts only, ideally restricted to the base station addresses. The default ports are given below. 

| Service | Port |
| --- | --- |
| Control (nodes) | 9002/tcp |
| Subscriber service | 9003/tcp |
| Network core | 9005/tcp |
| Control dashboard | 8443/tcp |

TetraPack needs only outgoing TCP port 443 from the base station.

## Changing the network later

| I want to… | Do this |
| --- | --- |
| Add a base station | `infra_helper add bs`, `generate-configs`, copy the new folder and the updated server folders, restart the listed nodes |
| Add or remove a server | `infra_helper add control` (etc.) or `remove <id>`, `generate-configs`. Every node linked to it is updated |
| Revoke a node's access | `infra_helper remove <id>`, `generate-configs`, restart the nodes listed |
| Replace TetraPack with your core | `infra_helper add network-core` and answer yes to replacing TetraPack |
| Change the MCC/MNC | Edit `[network]` in `secrets.toml`, then `generate-configs --overwrite` (replaces your edits of the main configs and revokes encryption approvals) |
| Regenerate main configs from the examples | `infra_helper generate-configs --overwrite` |
| Change the SDR or frequencies of a base station | Edit `bs.toml`, keeping `tx_freq`/`rx_freq` and `[cell_info]` consistent, or `remove` and re-add it |
| Create a credential by hand | `infra_helper generate-credential` (see its [README](../bins/infra_helper/README.md)) |

Other tasks can be achieved to regenerating the config files or editing the config files by hand. 

## Air interface encryption

Encryption (TEA1/2/3, security class 3) may only be used by licensed parties, and is only
possible with a network core (not TetraPack). If you are sure you want to and are allowed 
to use it, approve it for **all** base stations using the following command:

```bash
infra_helper approve-aie                 # asks for the algorithms; "none" revokes
infra_helper generate-configs
```

It shows a notice and asks you to type a confirmation phrase. The approval is tied to the node
ID, MCC, MNC and algorithms. It also sets `security_class = 3` and generates random Common
Cipher Keys: one for all base stations (`cck_id` and `cck` in `[cell_info]`) and one with the
next CCK-id for the subscriber service, which hands it out to the base stations. Radios need
matching keys. Details: the [infra_helper README](../bins/infra_helper/README.md).

## Without `infra_helper`

You can also configure a stand-alone base station by hand: copy
[`example_configs/bs/bs.toml`](../example_configs/bs/bs.toml), then set at least `tx_freq`,
`rx_freq`, `mcc`, `mnc` and the `[cell_info]` frequency parameters consistently, and remove or fill in
`[brew]` and `[[netcom]]`. To use TetraPack, set the `[brew]` section (`host = "core.tetrapack.online"`,
`tls = true`, `use_digest_auth = true`, with your credentials). The annotated example and the
[base station README](../bins/bluestation-bs/README.md) describe every field. Credentials for your own servers
are best made with `infra_helper generate-credential`.

Continue with [Running BlueStation](06-Running-BlueStation.md).
