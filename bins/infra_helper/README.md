# Infrastructure helper

## Purpose

`infra_helper` is an offline, interactive provisioning tool for a BlueStation network. From
a few answers (which services, hostnames, MCC/MNC, radio settings) it creates a private
certificate authority (CA), a CA-signed certificate for every server, a random password
for every link between nodes, and a ready-to-run config folder per node. Use it for all
certificate and credential generation. It never starts or contacts a service.

It is a Rust workspace binary and needs OpenSSL 1.1.1+ on `PATH`. Everything it knows is
kept in one file, `secrets.toml`, from which all node files can be regenerated.

## Basic usage

```sh
cargo build --release -p infra_helper
export PATH="$PWD/target/release:$PATH"

infra_helper init       # generate the CA, choose services, and set MCC/MNC
infra_helper add bs     # select SDR and frequencies for one BS; repeat for each BS
infra_helper add control  # add a server later: subscriber-service, network-core or control
infra_helper remove bs02  # remove a node, its keys and credentials (asks first)
infra_helper approve-aie  # approve air interface encryption (TEA) for all BSs, also later ones
infra_helper add-ms     # enter one subscriber-service record; repeat for each radio
infra_helper show       # list nodes (never prints secrets)
infra_helper generate-configs  # create or update per-node configs from saved settings
```

Typical workflow:
- `infra_helper init` to initalize your infrastructure
- `infra_helper add bs` for each base station you want to add
- `infra_helper generate-configs` to generate the config files you can pass to the binaries

You can re-run `generate-configs` again after every later change; it writes only what changed and lists
the nodes to restart. Each node folder contains a `RUN.txt` with its start command.
`generate-configs` reads the examples in `./example_configs`, so run it from the repository
root or pass `--example-config` to take different config files as the basis. 

| Command | Purpose |
| --- | --- |
| `init` | Create the CA, choose the services (subscriber service, network core, control), set MCC/MNC. |
| `add bs\|subscriber-service\|network-core\|control` | Add one node, with credentials for every link it takes part in. |
| `remove <id>` | Delete a node, its keys, its links and its config folder (asks first). |
| `approve-aie [--aie-algs TEA1,TEA3]` | Approve or revoke air interface encryption for all base stations: sets security class 3 and generates the CCKs. |
| `add-ms` | Save one subscriber record for the subscriber service. |
| `generate-configs [--example-config DIR] [--overwrite]` | Write or update the node folders. |
| `show` | List nodes, certificate expiry and approvals, without secrets. |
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
| `-d <dir>` (global) | `$BLUESTATION_INFRA_DIR`, else `./my_infra` | Directory holding `secrets.toml`. Not used by `generate-credential`. |
| `generate-configs --example-config` | `./example_configs` | Directory with the per-service example config folders. |
| `generate-configs --overwrite` | off | Also replace existing main configs and databases by the examples. |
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
| `[network]` | `mcc` and `mnc`, asked by `init`. Editable; regenerate with `--overwrite`, which revokes encryption approvals. |
| `[nodes.<id>]` | Per node: `type`, `host` (must match what clients connect to), `cert`, `key`, `not_after`; for base stations `[radio]` (device, band, carrier, offset, duplex spacing, reverse operation) and `[aie]`; for control `web_admin_password_hash` and `[web_certificate]`. |
| `[[links]]` | Per link: `from`, `to`, `username`, `password`, `password_hash`, `authorizations`. Edit `authorizations` to restrict a client, then regenerate. |
| `[subscriber_service]` | `allow_when_unavailable` and `allow_unknown`, applied to the base station and subscriber service configs. |
| `[tetrapack]` | `username` and `password` of a TetraPack account, used instead of a network core. |
| `[[subscribers]]` | Records from `add-ms`: `ssi`, `tei`, `enabled`, `key_k`, `groups`. |
| `[aie]` | Infrastructure-wide approval of air interface encryption: `algs` and `approval`. |
| `[cck]` | Common Cipher Keys generated by `approve-aie`: `base_id` (the base stations' CCK-id; the subscriber service's is `base_id + 1`), `base_station_key` and `subscriber_service_key` (20 hex digits each). |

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
  | Subscriber service | `MsAuthQuery`, `GroupStoreQuery`, `CckQuery`, `SubscriberStoreQuery` |
  | Network core | `GroupCall`, `IndividualCall`, `Sds` |
  | Control | none (`[]`): control grants its peers nothing |

  Subscriber services and network cores also get `[]` at control. Edit a link's
  `authorizations` in `secrets.toml` to restrict it further, then run `generate-configs`.
- `init` asks for MCC (0–1023, default 204) and MNC (0–16383, default 1337),
  saved under `[network]` in `secrets.toml`. It then asks which services to create
  (subscriber service, network core and control) and for their hostnames or IP
  addresses. If you
  decline the network core, it offers TetraPack and asks for your username and
  password. It creates service certificates and credentials between services;
  it does not add a BS.
- Each `add bs` invocation adds exactly one base station and prompts for its SDR
  and frequency settings, then creates its credentials for the configured services. Existing nodes, keys and
  passwords are preserved. IDs run from `bs01` to `bs99`, using the first free ID.
- `add subscriber-service`, `add network-core` and `add control` add a server declined
  during `init`, with the same prompts, and create credentials for every existing node
  that connects to it. One server of each type is supported. Adding a network core to a
  network that uses TetraPack asks whether to replace TetraPack.
- `remove <id>` asks for confirmation (default no), then deletes the node, its keys,
  every link to or from it and its config folder. Removing the subscriber service also
  drops its `[subscriber_service]` settings; saved subscriber records are kept.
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

When subscriber service is selected, `init` also asks whether base stations should
allow clients when the subscriber service is unavailable, and whether the service
should allow unknown radios. Both default to yes. The answers are saved under
`[subscriber_service]` in `secrets.toml` as `allow_when_unavailable` and
`allow_unknown`. Generation applies them to every BS's
`[cell_info].allow_subscriber_service_unavailable` and the subscriber service's
`allow_unknown`, respectively. The outage option permits class 1 registration
when the initial authorization query is unavailable or times out; explicit
refusals and authentication failures still reject the radio, and class 3 still
requires authentication. Older stores without these settings retain the example
configuration values.

## Base station radio settings

`add bs` asks for a SoapySDR device selection string, for example
`driver=lime,serial=123456789` or `driver=plutosdr,uri=ip:192.168.42.42`.
Leave it blank to select the first supported device automatically when the BS
starts. Run `SoapySDRUtil --find` on the BS host to find device arguments; the
provisioning helper does not need connected SDR hardware.

Next it asks for the frequency band (100 MHz units), carrier number (25 kHz
steps), carrier offset in Hz, duplex spacing index, optional custom duplex delta
in Hz, and reverse operation. Available standard duplex spacings are displayed
for the selected band. Custom spacing requires matching programming in the radios.
The accepted offsets are 0, +6250, -6250 and +12500 Hz. Band and carrier ranges
follow the current stack's supported limits (0–8 and 0–3999).

The helper shows the resulting uplink and downlink frequencies and asks you to
confirm them. Answer no to re-enter frequency settings while keeping the SDR
selection. The BS is saved only after confirmation. Defaults are band 4, carrier
1521, offset 0, duplex index 4 and normal operation: downlink 438025000 Hz, uplink
433025000 Hz. Selections are stored under
`[nodes.<id>.radio]` in `secrets.toml`. `generate-configs` writes matching
`[cell_info]` frequency parameters and `[phy_io.soapysdr]` TX/RX frequencies,
including the selected device. Other SDR options such as antennas and gains
remain configurable in the examples or generated file.

## Air interface encryption

Air interface encryption (TEA1, TEA2, TEA3) may only be used by licensed parties,
so a base station uses it only with an explicit approval in its config.
`infra_helper approve-aie [--aie-algs TEA1,TEA3]` approves it for all base stations
of the infrastructure at once. It asks which algorithms to enable every time it runs:
`none` (the default) or a list of TEA1, TEA2 and TEA3. For a list it shows the notice
and asks you to type the confirmation phrase; `none` revokes the approval, removing
`aie_approval` from the existing `bs.toml` files and from `secrets.toml`. Approving
also sets `security_class = 3` in the existing configs and provides them with CCKs (see
[Common Cipher Keys](#common-cipher-keys)), and `none` sets it back to 1.
(A class 3 base station refuses to connect to TetraPack.) The approval
is stored under `[aie]` in `secrets.toml` and, per base station, under
`[nodes.<id>.aie]`. `add bs` does not ask about encryption: it only reports which
algorithms the new base station gets, those of the approval for all base stations as
long as it is still valid, or none.
`generate-configs` writes the approval, with `node_id`, into new or overwritten
BS configs (with `security_class = 3`), and `approve-aie` also updates existing
`bs.toml` files in place.

### Common Cipher Keys

Class 3 needs a Common Cipher Key (CCK). When `approve-aie` enables encryption and no
CCKs exist yet, it generates them and saves them under `[cck]` in `secrets.toml`:

- a random CCK-id `BASE_ID` (1–65534);
- a random CCK with CCK-id `BASE_ID`, written into every base station config as
  `[cell_info] cck_id` and `cck`;
- a second random CCK with CCK-id `BASE_ID + 1`, written into the subscriber service's
  `subscriber-service-keys.toml`, which hands it out to the base stations (`CckQuery`).
  A base station that retrieves it uses it instead of its configured CCK.

Like the approval, `approve-aie` writes them into the existing `bs.toml` and
`subscriber-service-keys.toml` files, and `generate-configs` into new or overwritten
BS configs. While CCKs exist, `subscriber-service-keys.toml` is generated from
`secrets.toml` and kept up to date, replacing manual edits. Approving again (for
example with other algorithms) keeps the CCKs. Revoking with `none` removes them from
`secrets.toml`, from the existing BS configs and from the subscriber service's key
database, which is left empty and is then yours to edit; approving later generates new
ones. `show` lists the CCK-ids, never the keys. Program the radios with matching keys.

The approval is a hash over the notice and the node ID, MCC, MNC and enabled
algorithms (for the infrastructure-wide one, over `*` as node ID), so it survives
updates and moving the config to another machine, but changing any of these revokes
it. A revoked approval is not carried forward. `show` lists approvals, and
`generate-configs` warns about revoked ones; approve again with `approve-aie`. A
standalone BS is approved with `bluestation-bs --approve-aie bs.toml` instead.

## Add mobile stations

`infra_helper add-ms` requires a configured subscriber-service node and asks for
every field of one subscriber record:

- SSI: decimal, 0–16777215; an existing SSI is rejected without replacing it.
- TEI: optional terminal equipment identity, in decimal or `0x` hexadecimal.
- Enabled: whether the subscriber may use the network, default yes.
- Authentication key K: optional, exactly 32 hex digits, matching the radio's
  programmed key. Leave blank for a subscriber without a provisioned key.
- Allowed groups: `all` (the default), individual GSSIs such as `[91, 2000001]`,
  inclusive ranges such as `[[100, 199]]`, or a mixture such as `[91, [100, 199]]`.
  Use `[]` to allow no groups.

Invalid values are prompted again. Ending input before completing the prompts
leaves the store unchanged. Entries are saved in `secrets.toml`; keys are never
included in `show` output. Input is visible while typing.

Run `generate-configs` to export the saved records into
`ss01/subscriber-service-db.toml`, then restart the subscriber service to load them.
Once mobile stations have been added, this file is kept up to date from
`secrets.toml`, replacing manual edits. Without any, it is created once without
records, keeping the example's format comments, and is then yours to edit.
Group labels/encryption settings belong to the separate group database and are not
changed by `add-ms`; shared CCKs come from `approve-aie` (see
[Common Cipher Keys](#common-cipher-keys)).

## Generate node configurations

Run `infra_helper generate-configs` after `init`, `add`, `remove` and `add-ms`. It uses
the MCC (10 bits) and MNC (14 bits) saved by `init`, without prompting. It modifies
`secrets.toml` only to issue or renew the web dashboard certificate. To change the
network identity, edit `[network]` in `secrets.toml` and regenerate
with `--overwrite`. This revokes approvals of air interface encryption, which then
need `approve-aie` again.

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
    subscriber-service-db.toml
    subscriber-service-groups.toml
    subscriber-service-keys.toml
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
network core 9005). Listeners bind all interfaces so other nodes can reach them.
Hostnames come from `secrets.toml` and must resolve from each client.
Use the command in `RUN.txt`. The subscriber service takes only its main config;
`database`, `groups`, and `keys` reference the three database files. All its file
paths (including TLS, clients and remote servers files) resolve relative to that
config, so it can be started from any working directory. Run the other services from
their node folders for their remaining relative file paths.
SDR antenna/gain, group definitions and other unprompted settings remain example
defaults for you to review. Subscriber records come from `add-ms` when any have
been saved; otherwise the subscriber database starts without records. The CCK
database example is empty; `approve-aie` provisions the shared cipher keys, and
`add-ms` individual authentication keys.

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
| Generated from `secrets.toml` | `remote-servers.toml`, `authorized-clients.toml`, certificates and keys, `RUN.txt`, `subscriber-service-db.toml` once subscribers were added, and `subscriber-service-keys.toml` while encryption CCKs exist | Whenever their content differs. Do not edit them: change `secrets.toml` or use the helper instead. |
| Copied from the examples | `bs.toml`, `subscriber-service.toml`, `network-core.toml`, `control.toml`, the subscriber service databases | Only when missing. Your edits are kept. |

So adding a base station creates its folder and updates the authorized clients of the
servers it connects to; adding a server later (for example `add control`) also updates
the `remote-servers.toml` of every node that connects to it; removing a node updates
the nodes it was linked with. A second run without changes writes nothing.

To regenerate the main configs and databases from the examples as well, replacing
your edits to them, run:

```sh
infra_helper generate-configs --overwrite
```

Other files, such as the control service's SQLite database, are always kept. Files are
written atomically one at a time; a filesystem error can leave a partially updated set,
which the next run completes. On Unix, node folders have mode 700 and exported files
mode 600.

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
