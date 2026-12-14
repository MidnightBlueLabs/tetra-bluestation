# Base station

## Purpose

`bluestation-bs` is the active BlueStation base station. It runs the full TETRA stack (PHY,
lower and upper MAC, LLC, MLE, MM, CMCE, SNDCP) and transmits and receives a TETRA carrier
through an SDR, so that mobile stations can register, attach to groups and make calls. It
can be linked to other services: a subscriber service for authentication and subscriber and
group data, a control service for telemetry and commands, and a Brew backend (a
BlueStation [network core](../bluestation-network-core/README.md) or TetraPack/BrandMeister)
to carry calls and SDS beyond the cell.

The stack is alpha: parts of the protocol are not implemented, and the SNDCP entity is a
placeholder. **It transmits RF signals, check your license and local legal aspects.** Edit 
the frequencies, MCC and MNC of the example before running it, and stay within the limits 
of your licence and jurisdiction.

## DTMF signalling

Individual calls support DTMF signalling locally and over Brew; group DTMF is
not supported. Supporting BlueStation peers preserve start/end indications and
failure results automatically. Legacy Brew peers carry digits only, so held-key
timing and failure results are lost. Long digit lists may take several seconds
to deliver.

## Basic usage

Start it with one TOML configuration file:

```sh
bluestation-bs /path/to/bs.toml
```

or from the source tree:

```sh
cargo run --release -p bluestation-bs -- /path/to/bs.toml
```

It needs a SoapySDR-supported transceiver. The stack runs until Ctrl-C or SIGTERM, then
closes its Brew and Netcom connections. Log output goes to stdout (level `info`); set
`debug_log` for a verbose log file. Relative file paths in the config (`remote_servers_file`
and `ca_cert`) resolve from the directory of the config file.

At startup the base station connects to its Netcom endpoints and Brew server. With a
subscriber service, it does not start transmitting until it has retrieved the subscriber
provisioning (and, in class 3, the CCKs) from it, however long that takes. It waits at most
2 seconds for Brew, which keeps retrying, with local services in the meantime.

**Air interface encryption.** TEA encryption (security class 3) needs a one-time approval by
the operator, which is stored in the config:

```sh
bluestation-bs --approve-aie /path/to/bs.toml [--aie-algs TEA1,TEA3]
```

This shows the notice, asks for confirmation, and writes `node_id`,
`security.aie_enabled_algs` and `security.aie_approval` into the file; the base station is
not started. Then set `security_class = 3`. Class 3 also needs a subscriber service, which
provides the CCK. (`infra_helper approve-aie` followed by `generate-configs` does all of this for an infrastructure.) Changing `node_id`, `net_info.mcc`,
`net_info.mnc` or `aie_enabled_algs` revokes the approval. The TEA algorithms are compiled
in by default (cargo feature `aie-all`; `aie-tea1`, `aie-tea2` and `aie-tea3` select
individual ones).

**Generating a config.** `infra_helper` is the recommended way to set up a base station
that is part of a network. `infra_helper network` sets the MCC/MNC, band, offset and duplex
settings shared by all base stations;
`infra_helper add bs` asks for the SDR and carrier and shows how the frequencies are derived;
`generate-configs` writes the node folder
(e.g. `bs01/`) with `bs.toml`, `remote-servers.toml` (the `[brew]` and `[[netcom]]` links to
the network's services, with credentials and CA), the CA certificate and a `RUN.txt`.
`infra_helper approve-aie` approves encryption for all base stations at once. The
`bs.toml` itself is only seeded from the example; later runs ask before overwriting it. See the
[infra_helper README](../infra_helper/README.md). A stand-alone base station can start from
the [example config](../../example_configs/bs/bs.toml).

## Connectivity

All links are initiated by the base station; it listens on nothing. Each is optional.

- **Subscriber service** (`[[netcom]]`, `usage = ["SubscriberService"]`): authenticates
  radios and provides the subscriber provisioning (which radios may register, which groups
  they may use and which groups require encryption) and the Common Cipher Keys. The base
  station only starts its radio once it has retrieved the provisioning and, in class 3, the
  CCKs; it retries for as long as the service can't be reached. It then follows the
  changes the service pushes. The service must grant this base station `MsAuthQuery` and
  `SubscriberProvisioningQuery`, and `CckQuery` in class 3. When the service can't be
  reached later, class 1 registrations of radios the provisioning admits and that have no
  key are accepted; class 3 always requires authentication. Without a subscriber service,
  every radio may register and use every group, all in clear, and class 3 is not
  available. See the [subscriber service README](../bluestation-subscriber-service/README.md).
- **Control service** (`[[netcom]]`, `authorizations`): the base station reports telemetry
  (`Telemetry`) and accepts commands the endpoint is granted: sending an SDS
  (`ControlSendSds`) and forcing LST mode (`ControlLst`).
- **Brew** (`[brew]`, at most one): bridges calls, traffic and SDS to a Brew backend.
  Either a BlueStation network core (HTTP Basic Auth, `use_digest_auth = false`) or
  TetraPack/BrandMeister (`core.tetrapack.online`, which requires `use_digest_auth = true`).
  TetraPack is refused in security class 3.
- **SDR:** the radio itself, through SoapySDR.

## Configuration

An annotated example is in
[example_configs/bs/bs.toml](../../example_configs/bs/bs.toml). The current
`config_version` is `"0.7"`; any other is rejected, and so are unknown fields. The
`[brew]` and `[[netcom]]` sections may be kept in a separate `remote_servers_file`
instead; `[[netcom]]` entries from both are combined, `[brew]` may be in only one.
Frequencies are in Hz.

### Top level

| Field | Default | Purpose |
| --- | --- | --- |
| `config_version` | required | Must be `"0.7"`. |
| `stack_mode` | required | `"Bs"` for this binary. |
| `node_id` | none | Name of this base station (1–64 characters: letters, digits, `-`, `_`). Required for encryption, as the approval applies to it. |
| `debug_log` | none | Also write a verbose log to this file; grows quickly. |
| `remote_servers_file` | none | File with the `[brew]` and `[[netcom]]` sections, relative to this config. |

### `[phy_io]` and `[phy_io.soapysdr]`

| Field | Default | Purpose |
| --- | --- | --- |
| `phy_io.backend` | required | `"SoapySdr"` (the only backend the binary runs). |
| `phy_io.dl_tx_file`, `ul_rx_file` | none | Debugging: record the generated downlink / received uplink samples to a file. |
| `phy_io.ul_input_file`, `dl_input_file` | none | Testing: read the uplink from a file instead of the radio / transmit a file instead of the stack's downlink. |
| `soapysdr.tx_freq` | required | Downlink (transmit) frequency. |
| `soapysdr.rx_freq` | required | Uplink (receive) frequency. |
| `soapysdr.ppm_err` | `0.0` | Frequency error correction in ppm. |
| `soapysdr.device` | first supported device | SoapySDR device argument string, e.g. `"driver=lime,serial=123"`. |
| `soapysdr.sample_rate` | device default | RX/TX sample rate. |
| `soapysdr.rx_channel`, `tx_channel` | device default | Channel numbers. |
| `soapysdr.rx_antenna`, `tx_antenna` | device default | Antenna ports. |
| `soapysdr.rx_gain_<name>`, `tx_gain_<name>` | device default | Gain stage by name (case-insensitive), e.g. `tx_gain_pad = 50.0`. See `SoapySDRUtil --probe`. |

`tx_freq` and `rx_freq` must equal the DL and UL frequencies derived from `[cell_info]`,
otherwise the config is rejected.

### `[net_info]`

| Field | Default | Purpose |
| --- | --- | --- |
| `mcc` | required | Mobile country code. Part of the encryption approval. |
| `mnc` | required | Mobile network code. Part of the encryption approval. |

### `[cell_info]`

Required: the carrier and the location area.

| Field | Default | Purpose |
| --- | --- | --- |
| `freq_band` | required | Frequency band number (e.g. 4 for 400 MHz). |
| `main_carrier` | required | Carrier number (25 kHz steps from the band's base). |
| `freq_offset` | required | Offset from the carrier: `0`, `6250`, `-6250` or `12500` Hz. |
| `duplex_spacing` | required | Index in the duplex spacing table of the band. |
| `reverse_operation` | required | `false`: uplink below downlink; `true`: above. |
| `custom_duplex_spacing` | none | Duplex spacing in Hz for a non-standard table in the radios. |
| `location_area` | required | Location area identifier. |

Optional cell parameters (many are broadcast only and not acted on yet):

| Field | Default | Purpose |
| --- | --- | --- |
| `colour_code` | `0` | Colour code 0–63, distinguishes adjacent cells on a frequency. |
| `local_ssi_ranges` | `[[0, 90]]` | SSI ranges `[first, last]` (inclusive) kept inside the cell: no Brew traffic for them, and Brew traffic for them is dropped. Overrides Brew settings. |
| `timezone` | none | IANA timezone; enables time broadcast to the MSs. |
| `late_entry_supported` | `false` | Allow late entry into ongoing group calls. |
| `neighbor_cell_broadcast` | `0` | Neighbour cell broadcast setting (2 bits). |
| `subscriber_class` | `65535` | Subscriber classes allowed on the cell (bitmap). |
| `priority_cell`, `no_minimum_mode`, `migration` | `false` | Service flags broadcast in SYSINFO. |
| `system_wide_services` | `false` | If false, radios operate in fallback mode (ignored when Brew is enabled). |
| `voice_service` | `true` | Advertise voice service. |
| `circuit_mode_data_service`, `sndcp_service`, `advanced_link` | `false` | Advertise the service. |
| `system_code` | `3` | System code 0–15 (3 is ETSI EN 300 392-2 V3.1.1). |
| `sharing_mode`, `ts_reserved_frames` | `0` | Control channel sharing and reserved frames. |
| `u_plane_dtx`, `frame_18_ext` | `false` | DTX on the user plane; frame 18 extension. |
| `ms_txpwr_max_cell` | `4` (30 dBm) | Maximum MS transmit power, 0–7. |

### `[security]`

| Field | Default | Purpose |
| --- | --- | --- |
| `security_class` | `1` | `1`: authentication only. `3`: air interface encryption (needs `node_id`, the approval, a subscriber service and a compiled-in algorithm). Class 2 is unsupported. |
| `aie_enabled_algs` | `["TEA1", "TEA3"]` | Algorithms radios may use in class 3 (`TEA1`–`TEA3`). Changing it revokes the approval. |
| `aie_approval` | none | Written by `--approve-aie`; do not edit. |

### `[brew]`

| Field | Default | Purpose |
| --- | --- | --- |
| `host` | required | Server hostname or IP. |
| `port` | `443` | Server port. |
| `tls` | required | Use TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `tls = true`. |
| `username` | required | Basic/Digest username, a non-empty string without `:` (for TetraPack the SSID). |
| `password` | required | Password. |
| `use_digest_auth` | `false` | HTTP Digest instead of Basic auth. Only for TetraPack. |
| `reconnect_delay_secs` | `15` | Delay before reconnecting. |
| `jitter_initial_latency_frames` | `0` | Extra fixed start delay for inbound voice playout, on top of the adaptive jitter buffer. |
| `feature_sds_enabled` | `true` | Forward SDS between local radios and Brew. |
| `whitelisted_ssis` | none (all) | If set, only calls for these SSIs go over Brew. SDS is not limited by it. |

### `[[netcom]]`

One entry per endpoint, unique by host and port.

| Field | Default | Purpose |
| --- | --- | --- |
| `host`, `port` | required | Address of the endpoint. |
| `use_tls` | `false` | Connect with TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `use_tls = true`. |
| `username`, `password` | none | HTTP Basic Auth credentials; set both or neither. |
| `usage` | `[]` | What the base station uses the endpoint for: `SubscriberService` (authentication, the subscriber provisioning and the CCKs). |
| `authorizations` | `[]` | What the endpoint may ask of the base station: `Telemetry`, `ControlSendSds`, `ControlLst`, and `CustomRequest` for a modified stack. |
