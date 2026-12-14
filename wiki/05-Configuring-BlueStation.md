# 5. Configuring BlueStation

`infra_helper` is the recommended way to configure BlueStation. From a few answers it creates
your private certificate authority (CA), a certificate for each server, a random password for
each link between nodes, and a **config folder per node** that is ready to run. This chapter
walks through it and then covers the manual edits you will want: SDR settings, remote hosts, and
a hosts file.

- [Overview](#overview)
- [Step 1: `infra_helper init`](#step-1-infra_helper-init)
- [Step 2: `infra_helper network`](#step-2-infra_helper-network)
- [Step 3: `infra_helper add bs`](#step-3-infra_helper-add-bs)
- [Step 4: `infra_helper generate-configs`](#step-4-infra_helper-generate-configs)
- [Step 5: add your radios (optional)](#step-5-add-your-radios-optional)
- [Editing the config files](#editing-the-config-files)
- [Remote hosts](#remote-hosts): [distribute](#distributing-the-node-folders) · [listen addresses](#let-the-servers-listen-on-the-network) · [hosts file](#making-hostnames-resolve-the-hosts-file) · [port forwarding](#port-forwarding)
- [Changing the network later](#changing-the-network-later)
- [Air interface encryption](#air-interface-encryption)
- [Without `infra_helper`](#without-infra_helper)

## Overview

```text
infra_helper init            →  CA, which services, their hostnames
infra_helper network         →  MCC/MNC and the frequency plan shared by all base stations
infra_helper add bs          →  one base station: SDR, main carrier  (repeat per base station)
infra_helper generate-configs →  the config folder of every node
infra_helper systemd install →  on each host: a node folder as a systemd service (see chapter 6)
infra_helper systemd restart →  restart the services of a host in dependency order
control service dashboard    →  radios, profiles and keys (optional, needs a subscriber service)
```

Everything `infra_helper` knows is kept in **one file**, `secrets.toml`, in the infrastructure
directory (default `./my_infra`, or `-d <dir>`, or `$BLUESTATION_INFRA_DIR`). All node files can
be regenerated from it. It contains the CA key, all private keys and all passwords: **keep it
private and backed up, and keep it off the base station hosts**. The tool is offline: it never
contacts a service; only `systemd` installs, starts and stops services, on the host it runs on. It needs `openssl` on the `PATH`.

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

On a sufficiently large interactive terminal, a five-second monochrome logo animation
plays before the CA is created. It is skipped for redirected output, unsupported
terminals, and terminals too small for the artwork.

It generates your CA and asks, in this order (defaults in brackets, press Enter to accept):

| Prompt | Answer |
| --- | --- |
| `Do you want a subscriber_service node?` | Yes if you want a list of allowed radios, per-group rules, radio authentication and/or encryption. |
| `Will all base stations run on the same device as ss01? [Y/n]` | Yes: it only listens on loopback (`127.0.0.1`). **No** if any base station runs on another machine: it then listens on `0.0.0.0`, reachable from any network device. See [below](#let-the-servers-listen-on-the-network). |
| `Hostname or IP address clients use to reach ss01 [ss01.localhost]` | See [below](#choosing-hostnames). |
| `Admit radios without an MS record?` | Yes: any radio may register unless you disable its MS record. No: only the radios you add in the dashboard. |
| `Which groups may they use? [all]` | Only asked after yes: `all`, or GSSIs and ranges such as `91, 2000000-2000099`. |
| `Should GSSIs without an explicitly defined talkgroup profile be usable (default talkgroup profile)?` | Yes lets every GSSI be used without creating a talkgroup profile for it first. No: only GSSIs with their own talkgroup profile. |
| `Encryption of these groups: none, TEA1, TEA2 or TEA3 [none]` | Only asked after yes. Calls to an encrypted group are rejected (never run in clear) by cells that can't provide its algorithm. |
| `Do you want a network_core node?` | Yes for your own Brew backend. **No** if you use TetraPack or nothing. |
| `Do you want to use TetraPack instead?` | Only asked when you declined the core. Then asks for your TetraPack username and password. |
| `Do you want a control node?` | Yes for telemetry and the dashboard. |
| `Will all base stations run on the same device as …?` and `Hostname or IP address …` | Asked again for the network core and control, as for the subscriber service. |
| `Password for web user admin` | Password of the dashboard user `admin`. Leave **empty** to run control headless. |

The subscriber service answers only seed its database when it is first created (see
[Step 5](#step-5-add-your-radios-optional)). Only the services you accept get a folder and credentials. You can add a declined one later with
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
- A changed name needs a new certificate: `infra_helper rename nc01 <new name>` issues it, then
  `generate-configs` updates nc01 and every node that connects to it (see
  [Changing the network later](#changing-the-network-later)).

## Step 2: `infra_helper network`

Set the network identity and the frequency plan that all your base stations share. Run it
after `init` and before adding any node: `add` refuses to run without it.

```bash
infra_helper network
```

| Prompt | Answer |
| --- | --- |
| `Mobile Country Code (MCC) (0-1023) [204]` | Your MCC from [planning](01-Planning-your-network.md#determining-mcc-and-mnc). |
| `Mobile Network Code (MNC) (0-16383) [1337]` | Your MNC. |
| `Frequency band (100 MHz units, supported 0-8) [4]` | The band of your downlink frequencies. |
| `Carrier offset in Hz (0, 6250, -6250, 12500) [0]` | Usually 0. |
| `Duplex spacing index (0-7) [4]` | It prints the standard spacings for your band first. |
| `Custom duplex delta in Hz (requires matching radio programming) [standard table]` | Leave empty unless your radios have a non-standard spacing programmed. |
| `Reverse operation (uplink above downlink)? [y/N]` | Normally no. |

See [Determining your frequencies](01-Planning-your-network.md#determining-your-frequencies)
for what these mean. You can run `infra_helper network` again at any time: it offers your
saved settings as defaults and shows the resulting frequencies of every existing base station
for confirmation. It only saves the settings in `secrets.toml`; run
[`generate-configs`](#step-4-infra_helper-generate-configs) afterwards to apply them to the
existing `bs.toml` files. Changing the MCC or MNC revokes an
[encryption approval](#air-interface-encryption); run `approve-aie` again.

## Step 3: `infra_helper add bs`

Add one base station per cell; run it again for more.

```bash
infra_helper add bs
```

| Prompt | Answer |
| --- | --- |
| `SDR device arguments [automatic selection]` | Leave **empty** to use the first supported SDR it finds. Otherwise a SoapySDR string, for example `driver=lime,serial=123456789` or `driver=plutosdr,uri=ip:192.168.42.42`. Find it on the BS host with `SoapySDRUtil --find`; no SDR is needed while provisioning. |
| `Main carrier number (25 kHz steps, 0-3999) [1521]` | The carrier of this base station. Give each base station its own carrier. |
| `Use these downlink and uplink frequencies? [Y/n]` | It first shows how both follow from the carrier and the network settings. Answer no to choose another carrier, or to stop. |

For example, with the defaults:

```text
    Downlink = band x 100 MHz + carrier x 25 kHz + carrier offset
             = 4 x 100000000 + 1521 x 25000 + 0 = 438025000 Hz (438.025 MHz)
    Uplink   = downlink - duplex spacing (duplex spacing index 4 of band 4: 5000000 Hz; uplink below downlink)
             = 438025000 - 5000000 = 433025000 Hz (433.025 MHz)
```

These defaults are placeholders: [choose your own](01-Planning-your-network.md#determining-your-frequencies).
If the band, carrier offset, duplex spacing or reverse operation is wrong, stop and run
[`infra_helper network`](#step-2-infra_helper-network) again, then `add bs`.
The first base station gets ID `bs01`, then `bs02` and so on. It automatically gets passwords for 
every service it needs to connect to. 

## Step 4: `infra_helper generate-configs`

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
  ss01/   subscriber-service.toml (with your answers as [bootstrap]), authorized-clients.toml,
          remote-servers.toml, ca-cert.pem, server.pem, server-key.pem, RUN.txt
          (subscriber-service.sqlite is created by the service on its first start)
  nc01/   network-core.toml, authorized-clients.toml, remote-servers.toml, ca-cert.pem, server.pem, server-key.pem, RUN.txt
  ctl01/  control.toml, authorized-clients.toml, ca-cert.pem, server.pem, server-key.pem,
          webserver-cert.pem, webserver-key.pem, RUN.txt
```

Only the nodes you defined get a folder. Run `generate-configs` again after **every** change
(`network`, `add`, `remove`, `rename`, `approve-aie`): it writes only what changed and lists the nodes to restart, for example:

```text
[+] Generated my_infra/bs03
[+] Updated my_infra/ctl01: authorized-clients.toml
[i] Restart these nodes to apply the changes: ctl01, nc01, ss01
```

Three kinds of files exist:

| Kind | Files | Behaviour |
| --- | --- | --- |
| **Owned by the helper** | `remote-servers.toml`, `authorized-clients.toml`, certificates and keys, `RUN.txt` | Regenerated whenever the content differs. **Do not edit.** |
| **Seeded, then yours** | `bs.toml`, `subscriber-service.toml`, `network-core.toml`, `control.toml` | Copied from the examples when missing. When an existing one differs (your edits, or changed settings such as after `infra_helper network`), it lists them and asks `Overwrite them, discarding their local edits? [y/N]`. Yes regenerates them and **replaces your edits**; no (the default) keeps them all. |
| **Owned by the services** | `subscriber-service.sqlite`, the control service's database | Never touched by the helper. |

`infra_helper show` lists the nodes and certificate expiry (never any secrets). Everything on the
generated links uses TLS and authentication; certificates are valid for 100 years (the dashboard
certificate for 825 days, renewed by `generate-configs`).

## Step 5: add your radios (optional)

With a subscriber service, the radios that may use the network are managed in the **control
service dashboard**, on its *Subscribers and groups* page. On its first start the subscriber
service creates its database, `ss01/subscriber-service.sqlite`, from the answers you gave to
`init` (the `[bootstrap]` section of `subscriber-service.toml`, ignored once the database
exists). From then on, change everything in the dashboard. The page always shows the
**provisioning status** at the top (the subscriber service it is managed at, and the version each
base station applied); below it, the items are grouped in tabs:

| Tab | Item | What it holds |
| --- | --- | --- |
| Talkgroups | **Default talkgroup profile** | Optional; applies to every GSSI without a profile of its own. |
| Talkgroups | **Talkgroup profiles** | One per GSSI: a label, its air interface encryption (AIE: clear or an approved algorithm), whether its calls are end-to-end encrypted, and whether it is enabled. Until encryption is approved (`approve-aie`), AIE shows as "clear" and can't be set. |
| Radios | **MS profiles** | A label and a set of groups: `all`, or GSSIs and ranges such as `100, 200-210`. One of them can be the profile of unknown radios (radios without an MS record); without it, those are refused. |
| Radios | **MSes** | One per radio: the ISSI, an optional label and TEI, whether it is enabled, the AIE algorithm the radio supports (clear, or the one algorithm it has; "clear" until encryption is approved), at least one MS profile (only profiles whose groups are clear or use the radio's algorithm), and optionally the authentication key K (128 bits: 32 hex digits, must equal the key programmed in the radio). Keys can be set or wiped, never read back. |
| Security | **Air interface encryption** | The approved algorithms (TEA1, TEA2, TEA3), with the talkgroups requiring and the radios supporting each. The Security tab only appears once encryption is approved (`approve-aie`). |
| Security | **CCKs** | The Common Cipher Keys for encryption, by ID only. *Generate new CCK* makes a new one; base stations use the newest when they start. |

A radio may use a group if the GSSI is in one of its MS profiles **and** has a talkgroup
profile (its own or the default one). Changes reach the base stations right away and apply from
the radio's next registration or group attachment. Without a subscriber service, every radio
may use every group, in clear. Details: the
[subscriber service README](../bins/bluestation-subscriber-service/README.md).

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
  ([answer no](#let-the-servers-listen-on-the-network) when the helper asks whether all base
  stations run on the same device)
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

Make your edits to seeded files (`bs.toml` etc.) **on the administration machine**, and copy
again after every `generate-configs`. When `generate-configs` asks to overwrite edited files,
answer no to keep your edits, or yes and make them again. The folders contain private
keys and passwords: the helper makes them `700`/`600`, so the account that runs the node must own
them (`chown -R`), and transfer them over SSH only.

On each host, `sudo infra_helper -d /opt/bluestation systemd install <id>` then installs a copied
folder as a systemd service; it needs only the folder, not `secrets.toml`. See
[Installing as system services](06-Running-BlueStation.md#installing-as-system-services).

### Let the servers listen on the network

When you add a server (`init` or `infra_helper add …`), the helper asks
`Will all base stations run on the same device as <id>?`. The answer sets the address the
generated server accepts connections on:

| Answer | `listen` | Reachable from |
| --- | --- | --- |
| Yes (default) | `127.0.0.1:<port>` (loopback) | Only this machine. Right for one host. |
| No | `0.0.0.0:<port>` (all interfaces) | **Any network device.** The helper tells you so, and repeats it in the node's `RUN.txt`. |

The ports are subscriber service `9003`, network core `9005` and control `9002`. Answer no for
every server with clients on other machines. Base stations aren't the only clients: the
subscriber service and network core connect to control, so answer no for control too when they
run on another machine.

To change it afterwards, edit the seeded main config in the infrastructure directory, then copy
the folder again:

| Node | File | Setting | Local only | For remote clients |
| --- | --- | --- | --- | --- |
| Subscriber service | `ss01/subscriber-service.toml` | `listen` | `127.0.0.1:9003` | `0.0.0.0:9003` |
| Network core | `nc01/network-core.toml` | `listen` | `127.0.0.1:9005` | `0.0.0.0:9005` |
| Control (nodes) | `ctl01/control.toml` | `listen` | `127.0.0.1:9002` | `0.0.0.0:9002` |
| Control (dashboard) | `ctl01/control.toml` | `[web] listen` | `127.0.0.1:8443` | `0.0.0.0:8443`, or leave and use an SSH tunnel |

The question doesn't change the dashboard: its `[web] listen` stays `127.0.0.1:8443` unless you
edit it.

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
| Add radios, change their groups or the admission of unknown radios | The control service dashboard ([Step 5](#step-5-add-your-radios-optional)). The `[bootstrap]` answers only apply to a new database |
| Add a base station | `infra_helper add bs`, `generate-configs`, copy the new folder and the updated server folders, restart the listed nodes |
| Add or remove a server | `infra_helper add control` (etc.) or `remove <id>`, `generate-configs`. Every node linked to it is updated |
| Move a server to another hostname or IP address | `infra_helper rename <id> <new host>` (for example `rename nc01 192.168.1.20`; not for base stations). It issues new certificates (also for the control dashboard). Then `generate-configs`, copy the server's folder and those of the nodes it lists, and restart them. Make the new name resolve from every client; for the dashboard, open the new URL in its `RUN.txt` |
| Revoke a node's access | `infra_helper remove <id>`, `generate-configs`, restart the nodes listed |
| Replace TetraPack with your core | `infra_helper add network-core` and answer yes to replacing TetraPack |
| Change the MCC/MNC or the frequency plan (band, offset, duplex spacing, reverse operation) | `infra_helper network`, then `generate-configs` and confirm overwriting the listed `bs.toml` files (this replaces your edits of them); restart the listed base stations. A changed MCC/MNC revokes encryption approvals: run `approve-aie` again |
| Regenerate main configs from the examples | `infra_helper generate-configs` and confirm overwriting the files it lists |
| Change the SDR or carrier of a base station | Edit `bs.toml`, keeping `tx_freq`/`rx_freq` and `[cell_info]` consistent, or `remove` and re-add it |
| Run a node as a systemd service, or update its unit after moving its folder or binary | On its host: `sudo infra_helper -d <folder of the node folders> systemd install <id>` (see [Running BlueStation](06-Running-BlueStation.md#installing-as-system-services)) |
| Restart the nodes after copying updated folders | On each host: `infra_helper systemd restart` (all running services, in dependency order) or `infra_helper systemd restart <id>` |
| See which nodes a host runs as services, and how | On that host: `infra_helper systemd list` |
| Stop running a node as a service | On its host: `sudo infra_helper systemd uninstall <id>` |
| Create a credential by hand | `infra_helper generate-credential` (see its [README](../bins/infra_helper/README.md)) |

Other tasks can be achieved to regenerating the config files or editing the config files by hand. 

## Air interface encryption

Encryption (TEA1/2/3, security class 3) may only be used by licensed parties, and is only
possible with a subscriber service and a network core (not TetraPack). If you are sure you want to and are allowed 
to use it, approve it for **all** base stations using the following command:

```bash
infra_helper approve-aie                 # asks for the algorithms; "none" revokes
infra_helper generate-configs            # confirm overwriting the configs it lists
```

It shows a notice and asks you to type a confirmation phrase. The approval is tied to the node
ID, MCC, MNC and algorithms. `approve-aie` only records it in `secrets.toml` and doesn't touch
the generated configs: `generate-configs` writes it into the `bs.toml` files with
`security_class = 3` (or removes it and sets class 1 after `none`) and updates the subscriber
service's `aie_enabled_algs`, after you confirm overwriting them. Restart the nodes it lists. Class 3 needs a subscriber
service: it generates the Common Cipher Keys (CCKs), which the base stations retrieve when they
start; radios receive the CCK over the air when they register, sealed with their DCK (from authentication).
Which groups are encrypted, and with which algorithm, is set in their talkgroup profiles
([Step 5](#step-5-add-your-radios-optional)). Details: the
[infra_helper README](../bins/infra_helper/README.md).

## Without `infra_helper`

You can also configure a stand-alone base station by hand: copy
[`example_configs/bs/bs.toml`](../example_configs/bs/bs.toml), then set at least `tx_freq`,
`rx_freq`, `mcc`, `mnc` and the `[cell_info]` frequency parameters consistently, and remove or fill in
`[brew]` and `[[netcom]]`. To use TetraPack, set the `[brew]` section (`host = "core.tetrapack.online"`,
`tls = true`, `use_digest_auth = true`, with your credentials). The annotated example and the
[base station README](../bins/bluestation-bs/README.md) describe every field. Credentials for your own servers
are best made with `infra_helper generate-credential`.

Continue with [Running BlueStation](06-Running-BlueStation.md).
