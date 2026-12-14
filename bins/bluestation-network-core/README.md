# Network core

## Purpose

The network core is a non-interactive switching core for BlueStation base stations. Base
stations connect to it with their regular `[brew]` client instead of TetraPack. The core
tracks which ISSIs are registered at which base station and which groups they are
affiliated to, and routes between the connected base stations:

- **Group calls**: sent to every other base station with members affiliated to the group.
  The first talker holds the floor; late entry applies on affiliation.
- **Individual calls**: call control, voice and DTMF are relayed between the calling and
  the called base station.
- **SDS**: forwarded to the base station of the destination ISSI, with the delivery report
  relayed back, or fanned out to the members of a group.


## Basic usage 
Start it with one TOML configuration file; all output goes to the log (`RUST_LOG`
selects the level, default `info`):

```sh
bluestation-network-core /path/to/network-core.toml
```

`-b <file>` / `--clients <file>` overrides `authorized_clients_file`; unlike the paths in
the config file, it is relative to the working directory.

**Generating a config.** `infra_helper` is the recommended way to set up a network with a
core. `infra_helper init` offers to create a network core, and `infra_helper add
network-core` adds one later. `generate-configs` then writes the node's folder (`nc01/`)
with `network-core.toml`, `authorized-clients.toml` (one entry per base station, with the
authorizations the helper grants), `remote-servers.toml` (the link to the control service),
the TLS certificate and key, and a `RUN.txt` with the start command. It also fills in the
matching `[brew]` section for every base station, so credentials and TLS settings agree
on both ends. See the [infra_helper README](../infra_helper/README.md) for what is
regenerated and what is only seeded. Without the helper, copy the
[example config](../../example_configs/network-core/network-core.toml) and
[example clients file](../../example_configs/network-core/authorized-clients.toml) and
create client entries with `infra_helper generate-credential --format client`.

## Connectivity

**Served: base stations (Brew).** The core listens on `listen` for base stations. Their
`[brew]` section must point at it with `use_digest_auth = false` (the default). The core
only supports HTTP Basic Auth, checked against the Argon2 `password_hash` of the matching
`[[client]]` in the authorized clients file, and does not support the Digest Auth used by
TetraPack. Enable TLS (`cert` and `key`), otherwise passwords are sent in the clear. Each
client's `authorizations` limit what that base station may use the core for. A base
station that sends nothing for `idle_timeout_secs` is dropped (base stations ping every
10 s).

**Connected: Netcom endpoints.** The core optionally connects out to the `[[netcom]]`
endpoints it is configured with, typically the control service. Such an endpoint can query
the core's capabilities and connectivity and subscribe to its `SystemState` and
connectivity telemetry if the core grants it `authorizations = ["Telemetry"]`. The core
sends no queries, so `usage` has no effect. A modified core that answers custom requests
also needs `"CustomRequest"` granted.

The core has no other links: it does not connect to TetraPack or other Brew servers, and
needs no subscriber service.

## DTMF

Individual-call DTMF uses the existing Brew connection. Supporting BlueStation
base stations automatically negotiate a private extension preserving start/end
indications and failure results; legacy peers continue using ASCII digits.
No additional service or configuration is required.

## Configuration

An annotated example is in
[example_configs/network-core/network-core.toml](../../example_configs/network-core/network-core.toml),
with the clients file in
[authorized-clients.toml](../../example_configs/network-core/authorized-clients.toml).

Unknown fields are rejected. Relative file paths (`authorized_clients_file`,
`remote_servers_file`, `cert`, `key` and Netcom `ca_cert`) resolve from the directory of
the config file, absolute paths are kept.

### Main config

| Field | Default | Purpose |
| --- | --- | --- |
| `listen` | `"127.0.0.1:9005"` | Address (`host:port`) on which base stations connect. Use `0.0.0.0:<port>` to accept remote base stations. |
| `authorized_clients_file` | required | Base stations that may connect; must contain at least one client (see below). |
| `remote_servers_file` | none | Separate file with further `[[netcom]]` sections, appended to those in the main config. Must not contain `[brew]`. `infra_helper` keeps its generated links here. |
| `cert`, `key` | none | PEM server certificate chain and private key. Both or neither; setting them serves TLS (`wss`), otherwise plain TCP. Base stations set `[brew] tls = true` and, for a private CA, `ca_cert`. |
| `[timers]` | see below | Optional table; every value is in seconds and at least 1. |
| `[[netcom]]` | none | Netcom endpoints to connect to (see below). |

### `[timers]`

| Field | Default | Purpose |
| --- | --- | --- |
| `idle_timeout_secs` | `45` | Drop a base station that sends nothing, not even a heartbeat, for this long. |
| `group_tx_timeout_secs` | `10` | End a group transmission when its talker sends nothing for this long. |
| `setup_timeout_secs` | `60` | Release an individual call that is not through-connected within this time. |
| `sds_timeout_secs` | `30` | Fail an SDS whose payload (after its SHORT_TRANSFER header) or delivery report does not arrive in time; the sender gets a "delivery failed" report. |

### `[[netcom]]`

Same format as the `[[netcom]]` entries of a base station. Endpoints must be unique by
host and port.

| Field | Default | Purpose |
| --- | --- | --- |
| `host`, `port` | required | Address of the endpoint. |
| `use_tls` | `false` | Connect with TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `use_tls = true`. |
| `username`, `password` | none | HTTP Basic Auth credentials at the endpoint; set both or neither. |
| `authorizations` | `[]` | What the endpoint may ask of this core: `Telemetry` and, for a modified core, `CustomRequest`. |
| `usage` | `[]` | Ignored (logged as a warning): the core queries nothing. |

### Authorized clients file

A list of `[[client]]` entries, the format shared by all servers.

| Field | Default | Purpose |
| --- | --- | --- |
| `username` | required | Basic Auth username, equal to the base station's `[brew] username`. Non-empty, without `:`, unique. A number is accepted. |
| `password_hash` | required | Salted Argon2 hash (`$argon2id$...`) of the base station's `[brew] password`. |
| `label` | the username | Name used in logs and reports. |
| `node_type` | required | Must be `"BaseStation"`; other node types are rejected. |
| `authorizations` | required | Subset of `["GroupCall", "IndividualCall", "Sds"]`. Traffic types not listed are refused with a Brew `RESTRICTED` error. |
