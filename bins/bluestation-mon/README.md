# Monitor

## Purpose

`bluestation-mon` is a passive TETRA monitor. It receives the downlink and uplink carriers
of one cell through a single wideband SDR, decodes them with the PHY and lower MAC, logs
every decoded block and can write the Type-1 blocks to a Wireshark pcap. It never
transmits.

> **Work in progress.** The monitor is not fully functional. It stops at PHY/LMAC: there is
> no upper-MAC signalling, allocation tracking, decryption, call reconstruction or audio
> output. Without allocation tracking, normal bursts are decoded as signalling, traffic
> channel classification and stolen-block interpretation are incomplete, and uplink traffic
> bursts show up in the pcap as SCH/F blocks with failed CRCs. Slot timestamps count from
> downlink acquisition instead of following network frame numbering in MAC-SYNC, so
> frame-dependent channel labels (such as BNCH) and schedule warnings are provisional.


## Basic usage

Start it with one TOML configuration file:

```sh
bluestation-mon /path/to/mon.toml [--capture session.pcap]
```

or from the source tree:

```sh
cargo run --release -p bluestation-mon -- example_configs/mon/mon.toml --capture session.pcap
```

It needs a SoapySDR-supported receiver whose sample rate and usable RX bandwidth span both
carriers, with the antenna on the configured RX port. Reception is timed from the
downlink, so capturing the uplink requires downlink synchronization even when downlink
decoding is disabled.

- Log output (stdout, level `info`) gives the direction, time, logical channel, block size
  and CRC result of each decoded block.
- `--capture <file>` (or `[capture] out`) writes a Wireshark pcap, overriding the config
  value. Each packet is one decoded Type-1 block with its direction, TDMA time, logical
  channel, block number, CRC result and scrambling code. Open it with the dissector in
  [contrib/wireshark](../../contrib/wireshark/README.md). Only decoded directions are
  recorded, failed-CRC control blocks are kept for diagnosis and the file is flushed after
  every timeslot. The pcap holds decoded bits only: demodulated bursts are not stored and
  cannot be re-decoded later.
- Receive overflows give rate-limited warnings and trigger resynchronization; incomplete
  sample blocks are discarded. If the SDR delivers no samples for five seconds, monitoring
  stops with a timeout error. Ctrl+C is honoured during reception, also while waiting for
  downlink synchronization, and flushes the pcap before exiting. Reads use a 100 ms
  timeout, so shutdown responsiveness depends on the driver honouring it.

`infra_helper` does not generate monitor configs; copy the
[example config](../../example_configs/mon/mon.toml) and edit it.

## Configuration

An annotated example is in
[example_configs/mon/mon.toml](../../example_configs/mon/mon.toml). Unknown fields are
rejected. The file has its own compact format, which is not the base station's.
Base-station SYSINFO carrier fields are not needed.

### Top level

| Field | Default | Purpose |
| --- | --- | --- |
| `debug_log` | none | Also write a verbose log to this file. |

### `[sdr]` (required)

| Field | Default | Purpose |
| --- | --- | --- |
| `dl_freq` | required | Downlink carrier frequency in Hz; finite and positive. |
| `ul_freq` | required | Uplink carrier frequency in Hz; finite and positive. |
| `ppm_err` | `0.0` | Frequency error correction in ppm; must be greater than -1000000. |
| `device` | first supported device | SoapySDR device argument string, e.g. `"driver=uhd"`. |
| `sample_rate` | device's monitor default | Wideband RX sample rate in Hz. At least 72000 and a multiple of 2000. Must cover both carriers plus filter roll-off. |
| `rx_antenna` | device default | RX antenna port to use. |
| `rx_channel` | device default | RX channel index. |
| `rx_gains` | `{}` | Device-specific gain stages by name (case-insensitive), e.g. `{ pga = 50.0 }` for a USRP; values must be finite. |

### `[cell]` (required)

The identity of the observed cell. MCC, MNC and colour code derive the scrambling code
used to decode.

| Field | Default | Purpose |
| --- | --- | --- |
| `mcc` | required | Mobile country code, 0–1023. |
| `mnc` | required | Mobile network code, 0–16383. |
| `colour_code` | `0` | Colour code, 0–63. |

### `[capture]`

| Field | Default | Purpose |
| --- | --- | --- |
| `out` | none | Write decoded Type-1 blocks to this pcap file. Overridden by `--capture`. |

### `[decode]`

| Field | Default | Purpose |
| --- | --- | --- |
| `downlink` | `true` | Decode the downlink (infrastructure to radio). |
| `uplink` | `true` | Decode the uplink (radio to infrastructure). |
