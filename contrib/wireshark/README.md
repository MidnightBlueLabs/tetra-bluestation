# BlueStation Wireshark dissector

`bluestation_type1.lua` dissects the decoded Type-1 blocks that `bluestation-mon` writes to a
pcap (`--capture session.pcap` or `[capture] out`). It was contributed by GhostBassist in
[MidnightBlueLabs/tetra-bluestation#75](https://github.com/MidnightBlueLabs/tetra-bluestation/pull/75).

Install it by copying the script into your personal or global Wireshark plugins directory
(for example `~/.local/lib/wireshark/plugins/`) and restarting Wireshark. Then open the pcap:

```sh
wireshark session.pcap
tshark -r session.pcap
```

## Capture format

Each decoded block is one packet: a synthetic Ethernet/IPv4/UDP frame from `127.0.0.2:62069` to
`127.0.0.1:42069`, carrying a `TBSW` datagram. The dissector registers on UDP port 42069 and
heuristically on the `TBSW` magic. Packet timestamps are the wall-clock time the slot was
processed; the TDMA time is in the datagram.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | Magic `TBSW` |
| 4 | 1 | Version (1) |
| 5 | 1 | Direction: 0 = downlink, 1 = uplink |
| 6 | 1 | Logical channel |
| 7 | 1 | Block: 0 = both, 1 = block 1, 2 = block 2, 255 = undefined |
| 8 | 1 | CRC pass: 0 = fail, 1 = pass (also 1 for AACH, which has no CRC) |
| 9 | 1 | Reserved (0) |
| 10 | 2 | Hyperframe, big endian |
| 12 | 3 | Multiframe, frame, timeslot |
| 15 | 4 | Scrambling code, big endian |
| 19 | 2 | Number of bits, big endian |
| 21 | n | Type-1 bits, one ASCII `0`/`1` character per bit |

Logical channel values: 1 = AACH, 2 = BSCH, 3 = BNCH, 4 = SCH/HD, 5 = SCH/F, 6 = STCH,
7 = SCH/HU, 8 = TCH/S, 9 = TCH/24, 10 = TCH/48, 11 = TCH/72, 12 = BLCH, 13 = CLCH.

## Useful display filters

- Uplink only: `bluestation.type1.direction == 1`
- Failed CRC: `bluestation.type1.crc_pass == 0`
- SCH/HU: `bluestation.type1.logical_channel == 7`
- Hide AACH and BNCH: `bluestation.type1.logical_channel != 1 && bluestation.type1.logical_channel != 3`

## Notes

- The script decodes AACH `ACCESS-ASSIGN`, BSCH `MAC-SYNC`/`D-MLE-SYNC`, BNCH
  `MAC-SYSINFO`/`D-MLE-SYSINFO`, and the SCH/STCH MAC headers. Unencrypted TM-SDUs are further
  decoded through LLC and MLE into MM and CMCE PDUs, including `D-NWRK-BROADCAST`.
- Payloads of blocks that failed their CRC are not summarized in the packet list.
- The monitor's TDMA time currently counts from downlink acquisition rather than following the
  network numbering in MAC-SYNC, so frame-dependent decoding (frame 18 AACH) may be mislabelled.
