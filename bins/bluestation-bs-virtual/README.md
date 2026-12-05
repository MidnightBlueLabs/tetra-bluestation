# Virtual base station

## Purpose

`bluestation-bs-virtual` is a base station stack without a radio. It presents a cell with a
fixed set of virtually registered subscribers to a Brew backend, such as a
[network core](../bluestation-network-core/README.md) or TetraPack, and behaves towards it
like a regular base station. It is a testing endpoint, for example to exercise a network
core without radios, and a basis for non-radio uses such as dispatcher desks.

It runs the Brew entity and the base station CMCE, ticked in real time at the TDMA timeslot
rate, so calls and SDS from the backend are taken up as in a real cell. There is no air
interface and no mobile stations; instead:

- The configured subscribers are registered and affiliated to their groups over Brew on
  every (re)connect, and deaffiliated and deregistered at shutdown.
- Stand-ins answer individual calls to the subscribers. With on/off hook signalling they
  ring at once and pick up after `incoming_private_call_pickup_delay`; with direct set-up
  they connect at once. All other signalling is discarded.
- Optionally, the voice of calls to the subscribers is decoded and played on a sound card
  (`[audio]`; off unless that section is present, as it is in the example config);
  otherwise it is discarded.
- It always runs in security class 1, so no air interface encryption applies.

## Basic usage

Start it with one TOML configuration file:

```sh
bluestation-bs-virtual /path/to/bs-virtual.toml
```

or from the source tree:

```sh
cargo run --release -p bluestation-bs-virtual -- example_configs/bs-virtual/bs-virtual.toml
```

It runs until Ctrl-C or SIGTERM, then deregisters the subscribers and closes its
connections. Log output goes to stdout (level `info`); set `debug_log` for a verbose log
file. Relative file paths in the config (`remote_servers_file` and `ca_cert`) resolve from
the directory of the config file. Subscribers that cannot be routed over Brew are logged
with a warning and not announced; on TetraPack only 7-digit ISSIs are announced.

`infra_helper` does not generate configs for it. Copy the
[example config](../../example_configs/bs-virtual/bs-virtual.toml) and set the `[brew]`
section to the credentials of a client the backend knows. For a network core that is a
`[[client]]` with `node_type = "BaseStation"` in its authorized clients file, as in the
[example](../../example_configs/network-core/authorized-clients.toml).
Using `remote_servers_file`, the `[brew]` and `[[netcom]]` sections can be taken from a
file `infra_helper` generated for a base station.

## Connectivity

All links are initiated by the virtual base station; it listens on nothing.

- **Brew (required, one):** the backend it announces its subscribers to and exchanges calls
  and SDS with. A network core takes HTTP Basic Auth (`use_digest_auth = false`, the
  default); TetraPack requires `use_digest_auth = true`. It reconnects after
  `reconnect_delay_secs`, announcing the subscribers again on every connect.
- **Netcom endpoints (optional, `[[netcom]]`):** typically a control service. Endpoints see
  the cell like that of a base station: the subscribers as its registered radios
  (`GetMsStates`), the calls taken up from the backend (`GetCallStates`, `CallState`
  telemetry) and the Brew link in connectivity reports. `ControlLst` suspends the Brew link.
  `SendSds` is refused, since there is no air interface to deliver it on. The virtual base
  station sends no queries, so `usage` has no effect.
- **Sound card (optional, `[audio]`):** voice playback through the system's audio output.
  Off unless the `[audio]` section is present (the example config has it). If the device
  cannot be opened, an error is logged and the voice is discarded.

## Configuration

An annotated example is in
[example_configs/bs-virtual/bs-virtual.toml](../../example_configs/bs-virtual/bs-virtual.toml).
Unknown fields are rejected. The file has its own compact format; there are no radio, cell
or security settings (the cell identity is fixed, and no SSI is local, so all traffic goes
through Brew). `[brew]` and `[[netcom]]` use the same format as in the
[base station config](../bluestation-bs/README.md#configuration).

### Top level

| Field | Default | Purpose |
| --- | --- | --- |
| `subscribers` | `[]` | Virtually registered ISSIs, each with the GSSIs it is attached to: `[[issi, [gssi, ...]], ...]`. SSIs are 1 to 16777215; an ISSI may appear once. |
| `incoming_private_call_pickup_delay` | `0` | Seconds (fractions allowed, 0–55) a subscriber rings before it picks up an individual call made with on/off hook signalling. Group calls are not affected. |
| `debug_log` | none | Also write a verbose log to this file. |
| `remote_servers_file` | none | File with the `[brew]` and `[[netcom]]` sections, relative to this config. `[[netcom]]` entries from both are combined; `[brew]` may be in only one. |

### `[audio]`

Optional table; voice playback is off unless it is present (an empty `[audio]` enables it on the
system default device). If the sound card cannot be opened, an error is logged and playback is
disabled. Voice is decoded with the external
[tetra-acelp](https://github.com/MidnightBlueLabs/tetra-acelp-rs) crate, and simultaneous
calls are mixed.

| Field | Default | Purpose |
| --- | --- | --- |
| `output_device` | system default | Case-insensitive part of the output device name. An unknown name logs the available devices. |

### `[brew]`

Required, here or in `remote_servers_file`.

| Field | Default | Purpose |
| --- | --- | --- |
| `host` | required | Server hostname or IP. |
| `port` | `443` | Server port. |
| `tls` | required | Use TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `tls = true`. |
| `username` | required | Non-empty string without `:`. |
| `password` | required | Password. |
| `use_digest_auth` | `false` | HTTP Digest instead of Basic auth. Only for TetraPack. |
| `reconnect_delay_secs` | `15` | Delay before reconnecting. |
| `jitter_initial_latency_frames` | `0` | Extra fixed start delay for inbound voice playout, on top of the adaptive jitter buffer. |
| `feature_sds_enabled` | `true` | Forward SDS between the subscribers and Brew. |
| `whitelisted_ssis` | none (all) | If set, only calls for these SSIs go over Brew. |

### `[[netcom]]`

One entry per endpoint, unique by host and port.

| Field | Default | Purpose |
| --- | --- | --- |
| `host`, `port` | required | Address of the endpoint. |
| `use_tls` | `false` | Connect with TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `use_tls = true`. |
| `username`, `password` | none | HTTP Basic Auth credentials; set both or neither. |
| `authorizations` | `[]` | What the endpoint may ask of the cell: `Telemetry`, `ControlLst`, and `CustomRequest` for a modified stack. |
| `usage` | `[]` | Accepted, but has no effect. |
