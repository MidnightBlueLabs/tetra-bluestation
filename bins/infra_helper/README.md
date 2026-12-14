# Infrastructure helper

## Purpose

`infra_helper` is an offline, interactive provisioning tool for a BlueStation network. From
a few answers (which services, hostnames, MCC/MNC, frequency plan, radio settings) it creates a private
certificate authority (CA), a CA-signed certificate for every server, a random password
for every link between nodes, and a ready-to-run config folder per node. Use it for all
certificate and credential generation. It never contacts a service; only `systemd`
installs, starts and stops services, on the local host.

It is a Rust workspace binary and needs OpenSSL 1.1.1+ on `PATH`. Everything it knows is
kept in one file, `secrets.toml`, from which all node files can be regenerated.

## Basic usage

```sh
cargo build --release -p infra_helper
export PATH="$PWD/target/release:$PATH"

infra_helper init       # generate the CA and choose services
infra_helper network    # set MCC/MNC and the frequency plan shared by all BSs
infra_helper add bs     # select SDR and main carrier for one BS; repeat for each BS
infra_helper add control  # add a server later: subscriber-service, network-core or control
infra_helper remove bs02  # remove a node, its keys and credentials (asks first)
infra_helper rename nc01 core.example.lan  # change a server's hostname or IP address
infra_helper approve-aie  # approve air interface encryption (TEA) for all BSs, also later ones
infra_helper show       # list nodes (never prints secrets)
infra_helper generate-configs  # create or update per-node configs from saved settings
infra_helper systemd install nc01  # install a node folder as the systemd service bluestation-nc01
infra_helper systemd list     # services of this host: running, starting at boot, configuration
infra_helper systemd restart  # restart the running services of this host, in dependency order
```

Typical workflow (in this order):
- `infra_helper init` to initalize your infrastructure
- `infra_helper network` to set the network identity (MCC/MNC) and frequency plan
- `infra_helper add bs` for each base station you want to add
- `infra_helper generate-configs` to generate the config files you can pass to the binaries
- manage radios (MSes), MS and talkgroup profiles and CCKs in the control service dashboard

On a sufficiently large interactive terminal, `init` plays a five-second monochrome
logo animation before creating the CA. It skips the animation for redirected output,
unsupported terminals, and terminals too small for the artwork.

You can re-run `generate-configs` again after every later change; it writes only what changed and lists
the nodes to restart. Before it overwrites an existing main config (such as `bs.toml`), it lists
those files and asks for confirmation. Each node folder contains a `RUN.txt` with its start command.
`generate-configs` reads the examples in `./example_configs`, so run it from the repository
root or pass `--example-config` to take different config files as the basis. 

| Command | Purpose |
| --- | --- |
| `init` | Create the CA and choose the services (subscriber service, network core, control). |
| `network` | Set or change MCC/MNC and the frequency plan of all base stations in `secrets.toml`. Run it before `add`; run `generate-configs` afterwards. |
| `add bs\|subscriber-service\|network-core\|control` | Add one node, with credentials for every link it takes part in. Needs `network` first. |
| `remove <id>` | Delete a node, its keys, its links and its config folder (asks first). |
| `rename <id> [host]` | Change the hostname or IP address clients use to reach a server (not a base station) and issue its certificates for it; asks for the host when not given. Run `generate-configs` afterwards. |
| `approve-aie [--aie-algs TEA1,TEA3]` | Approve or revoke air interface encryption for all base stations in `secrets.toml`; `generate-configs` then sets security class 3, or back to 1. |
| `generate-configs [--example-config DIR]` | Write or update the node folders; asks before overwriting existing main configs. |
| `show` | List nodes, certificate expiry and approvals, without secrets. |
| `systemd install <id> [--templates DIR]` | Install the node folder `<id>` as the systemd service `bluestation-<id>` on this host, and optionally enable and start it. See [Run nodes as systemd services](#run-nodes-as-systemd-services). |
| `systemd start\|restart\|stop [id]` | Start, restart or stop one node's service, or by default all installed (`start`) or running (`restart`, `stop`) ones of this host, in dependency order. |
| `systemd list` | List the services installed on this host: whether they run and start at boot, their user, folder and command. |
| `systemd show <id>` | Follow a node's service output until <kbd>Ctrl</kbd>+<kbd>C</kbd>. |
| `systemd uninstall <id>` | Stop and disable a node's service and remove its unit (asks first); the node folder is kept. |
| `generate-credential [--format line\|client]` | Print a salted Argon2 credential; needs no infrastructure directory. |

## Connectivity

The helper itself has no network connections. It sets up the links between the nodes,
with TLS and authentication enabled on every one:

| Node | Connects to |
| --- | --- |
| Base station (`bs01`...) | Subscriber service (Netcom), network core (Brew, Basic Auth) or TetraPack instead (Brew, Digest Auth), control (Netcom). |
| Subscriber service (`ss01`) | Control (Netcom). |
| Network core (`nc01`) | Control (Netcom). |
| Control (`ctl01`) | Nothing: it only accepts connections. |

Each link has a username (the client's node id), a random password and the
authorizations its server grants (see [What is generated](#what-is-generated)). Only
defined nodes get folders and links, and one server of each type is supported. Default
ports are control 9002, subscriber service 9003 and network core 9005.

## Configuration

Options:

| Option | Default | Purpose |
| --- | --- | --- |
| `-d <dir>` (global) | `$BLUESTATION_INFRA_DIR`, else `./my_infra` | Directory holding `secrets.toml`, or for `systemd install` the node folders. Not used by `generate-credential`. |
| `generate-configs --example-config` | `./example_configs` | Directory with the per-service example config folders. |
| `systemd install --templates` | `./contrib/systemd`, else `contrib/systemd` beside `infra_helper` | Directory with the systemd unit templates. |
| `approve-aie --aie-algs` | as approved before, else asked | Algorithms to approve, e.g. `TEA1,TEA3`. |

The helper is driven by prompts, not by a config file. Its state is `secrets.toml`
(mode 600, in a directory of mode 700, ignored by Git). Keep it private: it contains the
CA key, all service private keys and all passwords. It is written atomically under a lock
file (`.infra-helper.lock`); remove a stale one only if no helper is running. Edit it
only for the fields marked as editable; the rest is managed by the commands.

| Key | Purpose |
| --- | --- |
| `version` | Schema version, currently `1`. |
| `[ca]` | `cert` and `key` of the private CA, created by `init`. Never exported. |
| `[network]` | Set by `network`: `mcc`, `mnc`, `freq_band`, `freq_offset`, `duplex_spacing`, optional `custom_duplex_spacing` and `reverse_operation`. Change them with `network`, not by hand. |
| `[nodes.<id>]` | Per node: `type`, `host` (must match what clients connect to), `cert`, `key`, `not_after`; for base stations `[radio]` (`device`, `main_carrier`) and `[aie]`; for control `web_admin_password_hash` and `[web_certificate]`. |
| `[[links]]` | Per link: `from`, `to`, `username`, `password`, `password_hash`, `authorizations`. Edit `authorizations` to restrict a client, then regenerate. |
| `[subscriber_service]` | Admission policy for a new subscriber service database (see [Subscriber service](#subscriber-service)): optional `unknown_ms_groups` (`"all"` or GSSIs and ranges such as `"91, 2000000-2000099"`) and optional `default_tg_profile` (`label`, optional `aie_alg` `"Tea1"`, `"Tea2"` or `"Tea3"`). Editable; regenerate the subscriber service config with `generate-configs` and confirm overwriting it. |
| `[tetrapack]` | `username` and `password` of a TetraPack account, used instead of a network core. |
| `[aie]` | Infrastructure-wide approval of air interface encryption: `algs` and `approval`. |

The sections below describe what is generated and each command in detail.

## What is generated

| Node | Id | Gets |
| --- | --- | --- |
| Base station | `bs01`, `bs02`, ... | A password per service it connects to. |
| Subscriber service | `ss01` | Key and CA-signed certificate, plus a password towards control. |
| Network core | `nc01` | Key and CA-signed certificate, plus a password towards control. |
| Control | `ctl01` | Key and CA-signed certificate, plus a web dashboard certificate if web access is enabled. |

- CA and server certificates are ECDSA P-384 (SHA-384), valid for 100 years (36,500 days).
  Each server's name or IP address (asked per server) must match the `host` clients
  use. This validity applies to newly generated certificates; existing certificates
  keep their original expiry.
- Each generated service-link password is 32 random hex characters, stored in `links` as
  `from`, `to`, `username` (the client's node id) and `password`, with its salted Argon2
  `password_hash` for the server. The hash is made once, so regenerated files stay
  identical. Each link also stores the `authorizations` the server grants the client,
  limited to what the client's role needs:

  | Server | Authorizations granted to a base station |
  | --- | --- |
  | Subscriber service | `MsAuthQuery`, `SubscriberProvisioningQuery`, `CckQuery` |
  | Network core | `GroupCall`, `IndividualCall`, `Sds` |
  | Control | none (`[]`): control grants its peers nothing |

  Subscriber services and network cores also get `[]` at control. Edit a link's
  `authorizations` in `secrets.toml` to restrict it further, then run `generate-configs`.
  In the other direction, each client's `remote-servers.toml` entry states what it grants
  the server it connects to, which is fixed:

  | Client | Grants control | Grants the subscriber service |
  | --- | --- | --- |
  | Base station | `Telemetry`, `ControlSendSds`, `ControlLst` | nothing; `usage = ["SubscriberService"]` uses it for MS authentication, the subscriber provisioning and the CCKs |
  | Subscriber service | `Telemetry`, `SubscriberProvisioningQuery`, `SubscriberProvisioningManage`, so the dashboard can show and edit the subscriber provisioning and the CCKs (never their keys) | |
  | Network core | `Telemetry` | |
- `init` asks which services to create (subscriber service, network core and control),
  whether all base stations will run on the same device as each of them (see
  [Listen addresses](#listen-addresses)), and for their hostnames or IP addresses.
  If you decline the network core, it offers
  TetraPack and asks for your username and password. It creates service certificates
  and credentials between services; it does not add a BS.
- `network` asks for the settings shared by all base stations (see
  [Network settings](#network-settings)). Run it after `init` and before any `add`.
- Each `add bs` invocation adds exactly one base station and prompts for its SDR
  and main carrier, then creates its credentials for the configured services. Existing nodes, keys and
  passwords are preserved. IDs run from `bs01` to `bs99`, using the first free ID.
- `add subscriber-service`, `add network-core` and `add control` add a server declined
  during `init`, with the same prompts, and create credentials for every existing node
  that connects to it. One server of each type is supported. Adding a network core to a
  network that uses TetraPack asks whether to replace TetraPack.
- `remove <id>` asks for confirmation (default no), then deletes the node, its keys,
  every link to or from it and its config folder. Removing the subscriber service also
  drops its `[subscriber_service]` settings. Its database is in its config folder, so it
  is deleted too.
- `rename <id> [host]` changes the hostname or IP address of a subscriber service,
  network core or control node (base stations have none: no node connects to them).
  Without `host` it asks, offering the current one (Enter keeps it and changes
  nothing). It issues a new private key and server certificate for the new host, and
  for control also a new web dashboard certificate, and saves them in `secrets.toml`.
  Links, passwords and the node's other settings are kept. `generate-configs` then
  exports the new certificate and key, rewrites the `remote-servers.toml` of every node
  that connects to it (and control's `RUN.txt` with the new dashboard URL), and lists
  the nodes to restart. The main configs stay unchanged, except when the host changes
  between IPv4 and IPv6: `generate-configs` then offers to overwrite its main config to
  update `listen`. The new host must resolve from every client.
- Certificate revocation is not supported. To revoke client access, `remove` the node
  (or its link in `secrets.toml`), run `generate-configs` and restart the services it
  reports.

TetraPack credentials are saved in `[tetrapack]` in `secrets.toml` and applied to
all generated base stations. When selected, each BS gets a `[brew]` section in its
`remote-servers.toml` with
`host = "core.tetrapack.online"`, `port = 443`, `tls = true`, and
`use_digest_auth = true`. TetraPack uses the system certificate trust store;
the private `ca-cert.pem` remains for connections to your own services. A local network
core uses Basic authentication (`use_digest_auth = false`). Declining both
backends leaves the generated BS config without a Brew section.

When control is selected, `init` asks for a password for the web user `admin`.
Any non-empty password is accepted, with no minimum length or complexity rules.
Only its Argon2 hash is saved in `secrets.toml`. `generate-configs` uses it to
enable `[web]` in `ctl01/control.toml`, listening on `127.0.0.1:8443` by default
(or the web listen address in your example config). Leave the password empty to
keep web access disabled, even if the example config includes a `[web]` section.

The dashboard is served over HTTPS. With a password set, `init` also issues a
dashboard certificate for the control host, signed by the CA, and saves it under
`[nodes.ctl01.web_certificate]`. `generate-configs` exports it as
`webserver-cert.pem` and `webserver-key.pem`, and sets `[web] cert` and `key` to
them. Browsers do not trust the private CA: import `ca-cert.pem` into the
browser's (or operating system's) trusted authorities, then open the URL given in
`ctl01/RUN.txt`. Because Apple platforms reject server certificates valid for
more than 825 days, this certificate is valid for 825 days rather than 100 years.
`generate-configs` issues a missing one (for stores created before HTTPS support)
and renews one with less than 30 days left, saving it to `secrets.toml` and exporting
it; then restart control.

## Listen addresses

When a subscriber service, network core or control node is added (`init` or `add`),
the helper asks `Will all base stations run on the same device as <id>? [Y/n]`:

| Answer | Saved in `secrets.toml` | Generated `listen` |
| --- | --- | --- |
| Yes (the default) | nothing | `127.0.0.1:<port>` (`[::1]:<port>` for an IPv6 host): loopback only |
| No, at least some run on another device | `listen_all_interfaces = true` on the node | `0.0.0.0:<port>` (`[::]:<port>` for an IPv6 host): all interfaces |

After a no, the helper reports that the service is configured to be reachable from
any network device; its `RUN.txt` repeats this, and `show` marks the node with
`(listens on all interfaces)`. Restrict access with a firewall or VPN where possible.
The subscriber service and network core also connect to control: when they run on
another device than control, answer no for control too.
The answer only affects the node's own `listen`, not the control web dashboard's
`[web] listen`. It is written into the main config, which `generate-configs` creates
once; to change it later, edit `listen` in the main config (or `listen_all_interfaces`
in `secrets.toml`, then regenerate and confirm overwriting the main config).

## Subscriber service

The subscriber service keeps the subscriber provisioning (radios with their
authentication keys, MS profiles with their allowed groups, talkgroup profiles) and
the Common Cipher Keys in its own SQLite database, `subscriber-service.sqlite` in its
node folder. It creates the database on its first start; the helper never creates,
reads or changes it. Manage radios, profiles and CCKs in the control service
dashboard.

When the subscriber service is added (`init` or `add subscriber-service`), the
helper asks for the admission policy the new database starts with:

- `Admit radios without an MS record?` (default no). If yes,
  `Which groups may they use?`: `all` (the default) or comma-separated GSSIs and
  inclusive ranges, such as `91, 2000000-2000099`. The service then creates the MS
  profile "Default" with these groups for radios without an MS record. If no, only
  radios with an MS record may register.
- `Should GSSIs without an explicitly defined talkgroup profile be usable (default talkgroup profile)?`
  (default no). A GSSI can only be used if it has a talkgroup profile, created in the
  dashboard, or if a default talkgroup profile applies. Without one, even radios
  admitted to `all` groups can use no group until you create talkgroup profiles. If
  yes, and air interface encryption is approved (`approve-aie`), choose its encryption:
  `none` (the default) or one of the approved algorithms; without an approval it is
  clear. Its label is "Default".

The answers are saved under `[subscriber_service]` in `secrets.toml`, and
`generate-configs` writes them as the `[bootstrap]` section of
`ss01/subscriber-service.toml`:

```toml
[bootstrap]
unknown_ms_groups = [91, [2000000, 2000099]]
default_tg_profile = { label = "Default", aie_alg = "Tea2" }
```

The section is left out when both answers are no. The service applies it only when
it creates a new database; once the database exists, change these settings in the
dashboard. Like the other main configs, `subscriber-service.toml` is created once;
`generate-configs` regenerates it from `secrets.toml` only when you confirm overwriting it.

## Network settings

`infra_helper network` asks for the settings all base stations share, and saves them under
`[network]` in `secrets.toml`:

| Prompt | Range | Default |
| --- | --- | --- |
| Mobile Country Code (MCC) | 0–1023 | 204 |
| Mobile Network Code (MNC) | 0–16383 | 1337 |
| Frequency band (100 MHz units) | 0–8 | 4 |
| Carrier offset in Hz | 0, 6250, -6250, 12500 | 0 |
| Duplex spacing index | 0–7, the standard spacings of the band are listed | 4 (2 if the band has no index 4) |
| Custom duplex delta in Hz | blank for the standard table; requires matching radio programming | standard table |
| Reverse operation (uplink above downlink) | yes/no | no |

Band and carrier ranges follow the current stack's supported limits. Run it again at any
time to change the settings: it then offers the saved values as defaults, shows the
resulting frequencies of every existing base station and asks you to confirm them. Settings
that give an invalid frequency for an existing base station are asked again. It only
changes `secrets.toml`, never a config: run `generate-configs` afterwards, which lists the
existing `bs.toml` files that would change and asks before overwriting them (see
[Generate node configurations](#generate-node-configurations)). Approvals of air interface
encryption are bound to the MCC and MNC, so changing either revokes them; the helper then
asks you to run `approve-aie` again.

## Base station radio settings

`add bs` asks for a SoapySDR device selection string, for example
`driver=lime,serial=123456789` or `driver=plutosdr,uri=ip:192.168.42.42`.
Leave it blank to select the first supported device automatically when the BS
starts. Run `SoapySDRUtil --find` on the BS host to find device arguments; the
provisioning helper does not need connected SDR hardware.

Next it asks for the main carrier number (25 kHz steps, 0–3999, default 1521) and shows
how the downlink and uplink frequencies follow from it and the network settings, for
example with the defaults:

```text
    Downlink = band x 100 MHz + carrier x 25 kHz + carrier offset
             = 4 x 100000000 + 1521 x 25000 + 0 = 438025000 Hz (438.025 MHz)
    Uplink   = downlink - duplex spacing (duplex spacing index 4 of band 4: 5000000 Hz; uplink below downlink)
             = 438025000 - 5000000 = 433025000 Hz (433.025 MHz)
```

Confirm the frequencies to save the BS. Answer no to choose another carrier while keeping
the SDR selection, or to stop without adding the BS. If the band, carrier offset, duplex
spacing or reverse operation is wrong, run `infra_helper network` again and then
`add bs`. The selection is stored under `[nodes.<id>.radio]` in `secrets.toml`.
`generate-configs` writes matching `[cell_info]` frequency parameters and
`[phy_io.soapysdr]` TX/RX frequencies, including the selected device. Other SDR
options such as antennas and gains remain configurable in the examples or generated file.

## Air interface encryption

Air interface encryption (TEA1, TEA2, TEA3) may only be used by licensed parties,
so a base station uses it only with an explicit approval in its config.
`infra_helper approve-aie [--aie-algs TEA1,TEA3]` approves it for all base stations
of the infrastructure at once. It asks which algorithms to enable every time it runs:
`none` (the default) or a list of TEA1, TEA2 and TEA3. For a list it shows the notice
and asks you to type the confirmation phrase; `none` revokes the approval. It only
changes `secrets.toml` and never touches the generated configs: run `generate-configs`
afterwards, as the helper reminds you, and confirm overwriting the `bs.toml` and
`subscriber-service.toml` files it lists. The regenerated BS configs get the approval
and `security_class = 3`, or no approval and `security_class = 1` after `none`.
Security class 3 needs a subscriber service, which provides the CCKs (see
[Common Cipher Keys](#common-cipher-keys)); the helper warns when there is none.
(A class 3 base station refuses to connect to TetraPack.) The approval
is stored under `[aie]` in `secrets.toml` and, per base station, under
`[nodes.<id>.aie]`. `add bs` does not ask about encryption: it only reports which
algorithms the new base station gets, those of the approval for all base stations as
long as it is still valid, or none.
`generate-configs` writes the approval, with `node_id`, into new or overwritten
BS configs (with `security_class = 3`).

The approved algorithms also go into the subscriber service config as
`aie_enabled_algs`: the algorithms talkgroups may require. Without an approval it is
`[]`, which disables encryption: the control dashboard then shows talkgroup encryption
as "clear" and the subscriber service refuses air interface and end-to-end encryption
for talkgroups. `generate-configs` writes this list, and takes a default talkgroup
encryption it no longer allows out of the `[bootstrap]` (the service would refuse to
start otherwise). Restart the subscriber service afterwards.

The approval is a hash over the notice and the node ID, MCC, MNC and enabled
algorithms (for the infrastructure-wide one, over `*` as node ID), so it survives
updates and moving the config to another machine, but changing any of these (for
example with `infra_helper network`) revokes it. A revoked approval is not carried forward. `show` lists approvals, and
`generate-configs` warns about revoked ones; approve again with `approve-aie`. A
standalone BS is approved with `bluestation-bs --approve-aie bs.toml` instead.

### Common Cipher Keys

Class 3 needs a Common Cipher Key (CCK). The helper does not generate or store CCKs:
the subscriber service generates one with a random CCK-id when it creates its
database, and hands the CCKs out to the base stations (`CckQuery`), which use the
newest one from their start. The control service dashboard lists the CCK-ids (never
the keys) and can generate a new CCK.

## Generate node configurations

Run `infra_helper generate-configs` after `init`, `network`, `add`, `remove`, `rename` and
`approve-aie`. It uses the network settings saved by `network` (MCC of 10 bits, MNC of
14 bits, frequency plan), without prompting, and fails when they are missing. It modifies
`secrets.toml` only to issue or renew the web dashboard certificate. To change the network
identity or frequency plan, run `infra_helper network` again, then `generate-configs`.

The helper reads the per-service folders in `./example_configs`. Run it from the
repository root, or specify `--example-config /path/to/example_configs`. It copies
the TOML files for each node's service, preserving comments and unrelated defaults,
and fills the network identity and connections for the nodes in `secrets.toml`.
For example:

```text
my_infra/
  secrets.toml
  bs01/
    bs.toml
    remote-servers.toml
    ca-cert.pem
    RUN.txt
  ss01/
    subscriber-service.toml
    subscriber-service.sqlite   (created by the service on its first start)
    authorized-clients.toml
    remote-servers.toml
    ca-cert.pem
    server.pem
    server-key.pem
    RUN.txt
  nc01/
    network-core.toml
    authorized-clients.toml
    remote-servers.toml
    ca-cert.pem
    server.pem
    server-key.pem
    RUN.txt
  ctl01/
    control.toml
    authorized-clients.toml
    ca-cert.pem
    server.pem
    server-key.pem
    webserver-cert.pem
    webserver-key.pem
    RUN.txt
```

Only defined nodes get folders. Base stations connect to the defined subscriber
service, network core and control; subscriber service and network core also
connect to control. TLS and authentication are enabled for every generated link.

Each node's links are kept in two files, referenced from its main config:

- `remote-servers.toml` (`remote_servers_file`): the servers the node connects to,
  as `[[netcom]]` sections and, for base stations, `[brew]`, in the format of the
  node's main config. Control connects to nothing and has none.
- `authorized-clients.toml` (`authorized_clients_file`): the nodes allowed to connect
  to a server, in the `[[client]]` format shared by all servers, with each client's
  `username`, `password_hash`, `label`, `node_type` and `authorizations`.

Connections to local services use `ca_cert = "./ca-cert.pem"`, resolved relative to the
file that holds it. CA files use PEM format and can contain multiple certificates.
The helper exports the CA as `ca-cert.pem`; servers also receive their PEM server
certificate and private key. The CA private key stays in `secrets.toml`; each server
folder receives only that server's private key.

Service ports come from the examples (control 9002, subscriber service 9003,
network core 9005). Each server's `listen` address follows the answer to
[Will all base stations run on the same device](#listen-addresses).
Hostnames come from `secrets.toml` and must resolve from each client.
Use the command in `RUN.txt`. The subscriber service takes only its main config;
`database` references its SQLite database. All its file paths (including TLS, clients
and remote servers files) resolve relative to that config, so it can be started from
any working directory. Run the other services from their node folders for their
remaining relative file paths.
SDR antenna/gain and other unprompted settings remain example defaults for you to
review. Radios, their authentication keys, profiles and CCKs are managed in the
control service dashboard.

### Updating an existing deployment

`generate-configs` can be run at any time. It writes only files whose content would
change, and reports what it created and updated, followed by the nodes to restart:

```text
[+] Generated my_infra/bs03
[+] Updated my_infra/ctl01: authorized-clients.toml
[+] Updated my_infra/nc01: authorized-clients.toml
[+] Updated my_infra/ss01: authorized-clients.toml
[i] Restart these nodes to apply the changes: ctl01, nc01, ss01
```

Files fall into two groups:

| Group | Files | When written |
| --- | --- | --- |
| Generated from `secrets.toml` | `remote-servers.toml`, `authorized-clients.toml`, certificates and keys, `RUN.txt` | Whenever their content differs. Do not edit them: change `secrets.toml` or use the helper instead. |
| Copied from the examples | `bs.toml`, `subscriber-service.toml` (with `[bootstrap]`), `network-core.toml`, `control.toml` | When missing, or when it differs and you confirm overwriting it. |
| Created by the services | `subscriber-service.sqlite`, the control service's SQLite database | Never: the helper does not touch them. |

So adding a base station creates its folder and updates the authorized clients of the
servers it connects to; adding a server later (for example `add control`) also updates
the `remote-servers.toml` of every node that connects to it; removing a node updates
the nodes it was linked with. A second run without changes writes nothing.

An existing main config differs from what would be generated after a change of the
settings it contains (for example with `network`), after a change of the examples, or
because you edited it. `generate-configs` then lists these files and asks:

```text
[i] These existing configs differ from what the examples and secrets.toml give:
      my_infra/bs01/bs.toml
[?] Overwrite them, discarding their local edits? [y/N]:
```

Answer yes to regenerate them from the examples and `secrets.toml`, replacing your edits
(make them again afterwards), or no (the default, also without input) to keep them all
unchanged; the other files are written either way.

Other files, such as the services' SQLite databases, are always kept. Files are
written atomically one at a time; a filesystem error can leave a partially updated set,
which the next run completes. On Unix, node folders have mode 700 and exported files
mode 600.

## Run nodes as systemd services

`infra_helper systemd <action>` runs the nodes of the host it runs on as systemd services, one
unit `bluestation-<id>` per node, so several base stations can run on one host. Changes to
`/etc` and `systemctl` run through `sudo` unless the helper runs as root.

| Action | What it does |
| --- | --- |
| `install <id> [--templates DIR]` | Install the node folder as a service; see below. |
| `start [id]` | Start the node's service, or all installed ones. |
| `restart [id]` | Restart the node's service, or all running ones. |
| `stop [id]` | Stop the node's service, or all running ones. |
| `list` | For every installed service, in start order: its node type, whether it runs (and since when) and starts at boot, and the `User=`, `WorkingDirectory=` and `ExecStart=` of its unit. Warns when a unit file changed without `systemctl daemon-reload`. |
| `show <id>` | Follow the service output (`journalctl -u bluestation-<id> --output=cat -f`) until <kbd>Ctrl</kbd>+<kbd>C</kbd>. Without root, membership of the `systemd-journal` or `adm` group may be needed to see it. |
| `uninstall <id>` | Asks, then stops and disables the service and removes its unit. The node folder is kept. |

Without an ID, `start` and `restart` go in dependency order: control (`ctl01`) first, one second
later the network core and subscriber service (`nc01`, `ss01`), and one second after those the
base stations (`bs01`...), so each node finds the servers it connects to running. `stop` goes in
reverse order, base stations first. These actions only see the units with a node ID as name,
as `install` creates them; a unit installed by hand under another name, such as
`bluestation-bs.service`, is left alone.

### Install

On the host that runs a node, with its folder in the `-d` directory (it needs only the node
folder, not `secrets.toml`):

```sh
sudo infra_helper -d /opt/bluestation systemd install nc01
```

It takes the unit template for the node's type from `contrib/systemd/` (in a source checkout and
in release packages; edit a copy and pass `--templates DIR` to customize them) and writes
`/etc/systemd/system/bluestation-nc01.service` with:

- `User=` the owner of the node folder (it asks before running as root), and no `Group=`, so
  the user keeps its supplementary groups such as `plugdev`;
- `WorkingDirectory=` the node folder, and `ExecStart=` the binary with the node's main config;
  it asks for the binary, offering the one on `PATH` or beside `infra_helper`.

When the unit exists and differs, it asks before overwriting it (default no), and stops the
running service first. It then asks whether to start the service at boot and to start it now,
and prints the command to follow its output. Run it with `sudo` when the node folder is private
to another user (as in the wiki's layout). Run it again after moving the folder or the binary.

## Generate individual credentials

Credential generation is provided by this helper; the service binaries require
a configuration file and no longer accept `--generate-credential`.

```sh
infra_helper generate-credential                  # username:<Argon2 hash>
infra_helper generate-credential --format client  # authorized clients [[client]] TOML
```

Both commands prompt for a username and password on stderr and write only the
credential to stdout, so it can be redirected into a credential file. Input is
visible while typing. Use the line format for control dashboard users (`[web] users`).
The client format prints an entry for a server's authorized clients file with
`node_type = "BaseStation"` and `authorizations = []`; set both for the server, as
shown in the examples for
[control](../../example_configs/control/authorized-clients.toml),
[the subscriber service](../../example_configs/subscriber-service/authorized-clients.toml)
and [the network core](../../example_configs/network-core/authorized-clients.toml). These
commands do not need OpenSSL or an initialized infrastructure directory.

The store uses `secrets.toml`. Updates are atomic and refuse concurrent writers. The lock is removed on normal completion, errors,
panic unwinding, Ctrl-C (SIGINT), SIGTERM and SIGHUP. Signal exits use status 130;
an in-progress save finishes before the lock is released. Forced termination
(such as SIGKILL), an abort or power loss cannot run cleanup; remove a stale
`.infra-helper.lock` only after checking that no helper is still running.
On Unix, the infrastructure directory has mode 700 and `secrets.toml` mode 600.
