`bluestation-mon` passively receives one DL/UL carrier pair through a single wideband SDR.
It uses its own [monitor TOML](../../example_configs/mon/mon.toml). Set the DL/UL frequencies,
MCC, MNC and colour code of the observed cell; base-station SYSINFO carrier fields are not needed.
The sample rate and usable RX bandwidth must span both carriers. Connect the antenna to the
configured RX port. Reception is timed from the downlink, so UL capture requires DL synchronization
even when downlink decoding is disabled.

```sh
cargo run --release -p bluestation-mon -- example_configs/mon/mon.toml --capture session.pcap
```

Log output identifies the direction, time, logical channel, block size and CRC result of each
decoded block. With `--capture` (or `[capture] out`), every decoded Type-1 block is also written
to a Wireshark pcap, one packet per block, carrying its direction, TDMA time, logical channel,
block number, CRC result and scrambling code. Open it with the Lua dissector and instructions in
[contrib/wireshark](../../contrib/wireshark/README.md). Only decoded directions are recorded.
Failed-CRC control blocks are retained for diagnosis. The file is flushed after every timeslot.
The pcap holds decoded bits only: demodulated bursts are not stored and cannot be re-decoded later.

Slot timestamps currently count from DL acquisition, rather than following network frame
numbering in MAC-SYNC. Frame-dependent channel labels (such as BNCH) and schedule warnings
are therefore provisional until upper-MAC synchronization is added.

Receive overflows produce rate-limited warnings and trigger resynchronization; incomplete
sample blocks are discarded. Short read timeouts are retried. If the SDR supplies no samples
for five seconds, monitoring stops with a timeout error. Other fatal receive errors include
the driver error code and message. Ctrl+C is checked during reception, including while waiting
for downlink synchronization, and flushes the pcap before exiting. Reads use a 100 ms
timeout; shutdown responsiveness depends on the SDR driver honoring that timeout.

This milestone stops at PHY/LMAC. There is no upper-MAC signalling, allocation tracking,
decryption, call reconstruction or audio output. Without allocation tracking, normal bursts
are decoded as signalling; traffic-channel classification and stolen-block interpretation are
incomplete, so uplink traffic bursts appear in the pcap as SCH/F blocks with failed CRCs.
