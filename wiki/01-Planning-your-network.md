# 1. Planning your base station and infrastructure

Decide a handful of things before you install anything. Most of them end up as answers to
the prompts of `infra_helper`, and some (hostnames, MCC/MNC) are annoying to change later.

> ⚠️ **BlueStation transmits radio signals.** You are responsible for having the right to
> use the frequencies, power and network codes you choose. Read [Legal and regulatory
> considerations](#legal-and-regulatory-considerations) below before you transmit anything.

- [What you can build](#what-bluestation-offers)
- [Frequencies](#determining-your-frequencies)
- [MCC and MNC](#determining-mcc-and-mnc)
- [TetraPack or your own network core](#tetrapack-or-your-own-network-core)
- [Optional services](#optional-services-subscriber-service-and-control-panel)
- [One host or several](#one-host-or-remote-hosts)
- [Numbering plan](#numbering-plan-issi-and-gssi)
- [Planning worksheet](#planning-worksheet)
- [Legal considerations](#legal-and-regulatory-considerations)

## What BlueStation offers

BlueStation consists of a base station stack and optional infrastructure services. Each runs
as its own program, and each is documented in its README. Determine how you want to run
your base station and/or supporting infrastructure. 

Typical setups:

| Setup | Components | Use it for |
| --- | --- | --- |
| **Hotspot** | `bluestation-bs` only, optionally with TetraPack | One cell at home, a few radios, optional connection to the wider TetraPack network. |
| **Private network, one host** | BS + subscriber service + control + optional network core, all on one machine | Lab, club, or a first multi-service setup. |
| **Multi-site network** | One BS per site; servers on a central host | Several cells that share calls and SDS, managed from one dashboard. |
| **Test bench** | `bluestation-bs-virtual` + optional control, network core | Trying out a core or dispatcher setup without a radio. |

## Determining your frequencies

A TETRA cell uses a **downlink** carrier (the base station transmits, radios receive) and an
**uplink** carrier (radios transmit, the base station receives). TETRA describes the
pair with the band, a carrier number and a duplex spacing, as in the ETSI standard
(ETSI TS 100 392-15):

```text
downlink = band × 100 MHz  +  carrier × 25 kHz  +  carrier offset
uplink   = downlink − duplex spacing           (or + spacing with reverse operation)
```

| Parameter | Values | Notes |
| --- | --- | --- |
| Band | 0–8 | In 100 MHz units. `4` is the 400 MHz band, which is where nearly all use takes place. |
| Carrier | 0–3999 | 25 kHz steps from the band's base. |
| Carrier offset | `0`, `6250`, `-6250`, `12500` Hz | Usually `0`. |
| Duplex spacing index | 0–7 | Index into the standard duplex table of the band (shown below). Radios use the same table. |
| Custom duplex spacing | Hz | Only if you programmed a non-standard spacing in your radios. |
| Reverse operation | yes/no | `no`: uplink below downlink. `yes`: uplink above. |

Standard duplex spacings in the 400 MHz band (band 4):

| Index | Spacing |
| --- | --- |
| 0 | 10 MHz |
| 1 | 7 MHz |
| 3 | 8 MHz |
| 4 | 5 MHz |
| 5 | 9.5 MHz |

All base stations of a network share the band, carrier offset, duplex spacing and reverse
operation, set with `infra_helper network`, which prints the table for the band you pick.
Each base station has its own carrier, asked by `infra_helper add bs`, which shows how the
resulting frequencies are derived for confirmation.

**Worked example** (the default of the examples): band 4, carrier 1521, offset 0, duplex
index 4:

```text
downlink = 400 000 000 + 1521 × 25 000 + 0 = 438 025 000 Hz
uplink   = 438 025 000 − 5 000 000         = 433 025 000 Hz
```

To go the other way, from a downlink frequency to a carrier number:
`carrier = (downlink − band × 100 MHz − offset) / 25 kHz`. Convenient calculators are
available, for example [this one by BU2HB](https://bluestation.russel053.com).

Things to check when choosing frequencies:

1. **You may use them.** See [Legal considerations](#legal-and-regulatory-considerations).
   Amateur operators: stay inside an amateur allocation that permits this kind of emission
   and bandwidth. A TETRA carrier is 25 kHz wide. Also, you may not be allowed to leave 
   the base station without direct supervision. 
2. **They are free.** Listen on both the downlink and the uplink frequency with a receiver
   (an RTL-SDR with [SDR++](https://www.sdrpp.org/) is enough) over a longer period, and
   look for repeaters, beacons and other users.  
3. **Your hardware reaches them.** Your SDR must tune to both frequencies (see
   [Hardware selection](02-Hardware-selection.md)) and so must your radios. Many radios are
   locked to a frequency range in their programming (see
   [Configuring your mobile radios](04-Configuring-your-mobile-radios.md)).
4. **The duplex spacing is supported by your radios.** Stick to a standard spacing index
   unless you can program the radios with a custom spacing.
5. **Different base stations use different carriers.** Make sure your base stations use
   carriers, and different location areas and colour codes (`[cell_info]` in `bs.toml`).
   If not, interference may occur. 


## Determining MCC and MNC

A TETRA network is identified by a **Mobile Country Code (MCC)** and a **Mobile Network
Code (MNC)**. The base station broadcasts both, and radios only register on networks in
their network list, so the radios must be programmed with the same pair.

| Field | Range | Default of `infra_helper` |
| --- | --- | --- |
| MCC | 0–1023 | 204 (the Netherlands) |
| MNC | 0–16383 | 1337 |

These defaults are placeholders from the example configs. **Do not assume you may use
them**: network codes are generally assigned by national authorities. 


## TetraPack or your own network core

Inter-base station routing of calls and SDS is only possible if a **Brew backend** is
configured. 

There are two choices, and a network uses one or the other:

| | TetraPack | Your own network core |
| --- | --- | --- |
| What it is | A hosted, community-run TETRA network and bridge (Brew), at `core.tetrapack.online` | The [`bluestation-network-core`](../bins/bluestation-network-core/README.md) service that you run yourself |
| Reach | The TetraPack network and connected BrandMeister network | Only the base stations you connect to it|
| Needs | An account (username and password) from TetraPack. See the [TetraPack documentation](https://wiki.tetrapack.online/). | Your own host, reachable by all your base stations |
| Air interface encryption | No encryption | Supported |
| Multiple base stations | Each one connects separately | The core routes between them |

You can also run a **stand-alone cell** with neither: the base station then works without a
Brew section, and radios only talk to each other through that one base station.

## Optional services: subscriber service and control panel

### Subscriber service

Add the subscriber service when you want to **control which radios may use the cell**, or
keep subscriber data in one place for several base stations. It decides which radios may
register, which groups they may use and which groups must be encrypted, holds the radios'
authentication keys, and generates the Common Cipher Keys that encryption (class 3) needs.
You manage all of this in the control service dashboard. Without a subscriber service, every
radio may register and use every group, all in clear, and encryption is not possible.

When you set it up, `infra_helper` asks for the starting admission policy: whether radios
without an MS record (unknown radios) are admitted and to which groups, and whether groups
without a talkgroup profile of their own may be used (a default talkgroup profile), with or
without encryption. A group can only be used if it has a talkgroup profile, its own or the
default one. See the [subscriber service README](../bins/bluestation-subscriber-service/README.md).

### Control service and web dashboard

The control service is the operator's view of the network. Nodes send it telemetry; it stores
the history in a SQLite database and, with a web dashboard, shows registered radios, calls
and connection state, and lets you send commands such as an SDS from a base station. It is
useful as soon as you run more than one service or base station, or just to watch a cell.
It is not needed for the network to work. If you enable the dashboard, `infra_helper init`
asks for the password of the `admin` user.

## One host or remote hosts

Every service can run on the same machine or on different ones. The base station must run on
the host the SDR is plugged into; the servers can run anywhere the base station can connect to.

If you want to ever run BlueStation on multiple separate hosts, you'll need to think about how
they will connect to eachother. 


## Numbering plan: ISSI and GSSI

Radios have an individual address (**ISSI**) and attach to group addresses (**GSSI**). Both
are 24-bit numbers (0–16777215). Decide them in advance:

- **Which ISSIs do your radios get?** On TetraPack, use your BrandMeister DMR ID(s)
- **Which groups exist?** Group numbers must be programmed in radios and, if you use a
  subscriber service, need a talkgroup profile there (or a default one) and must be in an
  MS profile of the radio
- **What stays local?** By default SSIs 0–90 are *local*: traffic for them never leaves the
  cell over Brew, and Brew traffic for them is dropped. Change this with `local_ssi_ranges` in
  `[cell_info]` of `bs.toml` for your base stations. 

## Planning worksheet

Write down these answers; you will need them in the next chapters.

| Question | Your answer |
| --- | --- |
| Downlink and uplink frequencies (band, carrier, offset, duplex index) | |
| MCC / MNC | |
| Brew backend: TetraPack (with account) / own network core / none | |
| Subscriber service? Admit unknown radios, and to which groups? Default talkgroup profile, encrypted or not? | |
| Control service and dashboard? | |
| Number of base stations, and the SDR and host of each | |
| Hostname or IP address of each server, and which host runs it | |
| ISSIs and GSSIs to program in the radios | |
| Encryption wanted? (Needs your own network core, a subscriber service, licensed use, and approval) | |

Continue with [Hardware selection](02-Hardware-selection.md).

## Legal and regulatory considerations

Operating a TETRA base station involves radio transmission and falls under national and
international telecommunications regulations. You are solely responsible for complying with
all applicable laws and licensing requirements. BlueStation is meant for **research,
experimentation and education**; it grants no right to transmit on any frequency.

**In general**

- Make sure you are legally permitted to transmit on the selected frequencies.
- Use only power levels, bandwidths and emission types your licence allows.
- Comply with national spectrum regulations and ITU region allocations.

**Amateur radio**

- Operate only inside amateur bands and with emission types permitted in your jurisdiction.
- Check that your frequency is not used by repeaters, beacons or other services.
- Avoid continuous or unattended transmission unless local rules explicitly allow it.
- HAM radio users are not allowed to use encryption (authentication may be fine)

**Commercial use**



**Research and experimentation**

- Use setups without SDR where possible, or use dummy loads and/or faraday cages

**Commercial and public-safety spectrum**

- Ensure you've received a license and know what the license allows/disallows. 
- Never transmit on other non-HAM frequencies. Doing so can disrupt critical services and 
have severe legal consequences.

**Air interface encryption** (TEA1/2/3) may only be used by licensed parties. BlueStation
therefore requires an explicit, one-time approval before it enables it (see the
[infra_helper README](../bins/infra_helper/README.md)).

**The authors and contributors assume no responsibility for use of this software. All transmissions are at your own risk.**
