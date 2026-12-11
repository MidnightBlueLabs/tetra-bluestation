# 1. Planning your base station and infrastructure

Decide a handful of things before you install anything. Most of them end up as answers to
the prompts of `infra_helper`, and some (hostnames, MCC/MNC) are annoying to change later.

> ⚠️ **BlueStation transmits radio signals.** You are responsible for having the right to
> use the frequencies, power and network codes you choose. Read [Legal and regulatory
> considerations](#legal-and-regulatory-considerations) below before you transmit anything.

- [What you can build](#what-you-can-build)
- [Frequencies](#determining-your-frequencies)
- [MCC and MNC](#determining-mcc-and-mnc)
- [TetraPack or your own infrastructure](#tetrapack-or-your-own-infrastructure)
- [Optional services](#optional-services-subscriber-service-and-control-panel)
- [One host or several](#one-host-or-remote-hosts)
- [Numbering plan](#numbering-plan-issi-and-gssi)
- [Planning worksheet](#planning-worksheet)
- [Legal considerations](#legal-and-regulatory-considerations)

## What you can build

BlueStation consists of a base station and a few optional infrastructure services. Each runs
as its own program, and each is documented in its README.

| Component | Required? | What it does |
| --- | --- | --- |
| [`bluestation-bs`](../bins/bluestation-bs/README.md) | **Yes** | The base station: a TETRA carrier through an SDR. Radios register with it and make calls through it. |
| [`bluestation-subscriber-service`](../bins/bluestation-subscriber-service/README.md) | No | Holds the list of allowed radios, their groups and authentication keys; answers the base station's queries. |
| [`bluestation-network-core`](../bins/bluestation-network-core/README.md) | No | Your own switching core: routes group calls, individual calls and SDS between several base stations. |
| [`bluestation-control`](../bins/bluestation-control/README.md) | No | Control service with an optional web dashboard: telemetry of all nodes, history, and commands such as sending an SDS. |
| [`infra_helper`](../bins/infra_helper/README.md) | Recommended | Offline tool that creates your private CA, certificates, passwords and a ready-to-run config folder per node. |
| [`bluestation-bs-virtual`](../bins/bluestation-bs-virtual/README.md) | No | A base station without a radio, for testing a network core or playing calls on a sound card. |

All connections are **started by the base station**. The base station listens on nothing;
the servers (subscriber service, network core, control) only accept connections. This
matters for firewalls and for [remote hosts](#one-host-or-remote-hosts).

```mermaid
flowchart LR
    MS[Radios] <-->|TETRA air interface| BS[bluestation-bs + SDR]
    BS -->|Netcom: auth, subscribers, groups| SS[subscriber service]
    BS -->|Netcom: telemetry, commands| CTL[control service + dashboard]
    BS -->|Brew| NC[network core]
    BS -.->|Brew, instead of a network core| TP[TetraPack]
    SS -->|Netcom| CTL
    NC -->|Netcom| CTL
```

Typical setups:

| Setup | Components | Use it for |
| --- | --- | --- |
| **Hotspot** | `bluestation-bs` only, optionally with TetraPack | One cell at home, a few radios, optional connection to the wider TetraPack network. |
| **Private network, one host** | BS + subscriber service + network core + control, all on one machine | Lab, club, or a first multi-service setup. Requires no network configuration. |
| **Multi-site network** | One BS per site; servers on a central host | Several cells that share calls and SDS, managed from one dashboard. |
| **Test bench** | `bluestation-bs-virtual` + network core | Trying out a core or dispatcher setup without a radio. |

## Determining your frequencies

A TETRA cell uses a **downlink** carrier (the base station transmits, radios receive) and an
**uplink** carrier (radios transmit, the base station receives). BlueStation describes the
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

`infra_helper add bs` prints the table for the band you pick and shows the resulting
frequencies for confirmation.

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
   and bandwidth. A TETRA carrier is 25 kHz wide.
2. **They are free.** Listen on both the downlink and the uplink frequency with a receiver
   (an RTL-SDR with [SDR++](https://www.sdrpp.org/) is enough) over a longer period, and
   look for repeaters, beacons and other users.
3. **Your hardware reaches them.** Your SDR must tune to both frequencies (see
   [Hardware selection](02-Hardware-selection.md)) and so must your radios. Many radios are
   locked to a frequency range in their programming (see
   [Configuring your mobile radios](04-Configuring-your-mobile-radios.md)).
4. **The duplex spacing is supported by your radios.** Stick to a standard spacing index
   unless you can program the radios with a custom spacing.
5. **Several base stations use different carriers.** Give neighbouring cells different
   carriers, and different location areas and colour codes (`[cell_info]` in `bs.toml`).

## Determining MCC and MNC

A TETRA network is identified by a **Mobile Country Code (MCC)** and a **Mobile Network
Code (MNC)**. The base station broadcasts both, and radios only register on networks in
their network list, so the radios must be programmed with the same pair.

| Field | Range | Default of `infra_helper` |
| --- | --- | --- |
| MCC | 0–1023 | 204 (the Netherlands) |
| MNC | 0–16383 | 1337 |

These defaults are placeholders from the example configs. **Do not assume you may use
them**: network codes are assigned by national authorities. Consult your regulator or
your network operator, or, for amateur use, the community you are joining.

- If you connect to [TetraPack](#tetrapack-or-your-own-infrastructure) or the tmo.services
  community, use the MCC and MNC that network specifies. At the time of writing these
  communities use MCC `901` (a code used for international networks), with MNC `9999` for
  TetraPack and `9998` for tmo.services. Confirm with the network before relying on this.
- For a private network that is not bridged anywhere, any consistent pair works technically,
  but choose it with legality and interference in mind. Do not use the codes of a real
  operator.
- MCC, MNC and the `node_id` are part of the approval for air interface encryption: changing
  any of them later revokes it (see the [infra_helper README](../bins/infra_helper/README.md)).

## TetraPack or your own infrastructure

Calls and SDS only leave your cell if the base station is connected to a **Brew backend**.
There are two choices, and a network uses one or the other:

| | TetraPack | Your own network core |
| --- | --- | --- |
| What it is | A hosted, community-run TETRA network and bridge (Brew), at `core.tetrapack.online`. | The [`bluestation-network-core`](../bins/bluestation-network-core/README.md) service that you run yourself. |
| Reach | The TetraPack network and the networks bridged to it. | Only the base stations you connect to it. |
| Needs | An account (username and password) from TetraPack. See the [TetraPack documentation](https://wiki.tetrapack.online/). | Your own host, reachable by all your base stations. |
| Authentication | HTTP Digest (`use_digest_auth = true`) | HTTP Basic over TLS, with credentials from `infra_helper` |
| Air interface encryption | Not possible: a class 3 base station refuses to connect to TetraPack. | Possible. |
| Multiple base stations | Each one connects separately. | The core routes between them. |

You can also run a **stand-alone cell** with neither: the base station then works without a
Brew section, and radios only talk to each other through that one cell.

`infra_helper init` asks whether you want a network core, and if you decline, whether to use
TetraPack instead and for the credentials. You can swap later: `infra_helper add network-core`
offers to replace TetraPack. Brew itself is specified by the TetraPack project at
<https://wiki.tetrapack.online/tetra/specifications/brew/>.

## Optional services: subscriber service and control panel

### Subscriber service

Add the subscriber service when you want to **control which radios may use the cell**, or
keep subscriber data in one place for several base stations. It answers four queries of the
base station:

| Query | Provides |
| --- | --- |
| `MsAuthQuery` | Whether a radio is allowed to register, and its authentication key (K) |
| `SubscriberStoreQuery` | The list of subscribers and the groups they may attach to |
| `GroupStoreQuery` | Group definitions, such as labels and per-group encryption algorithm |
| `CckQuery` | Common Cipher Keys for air interface encryption |

You probably want it for: a closed network with a known list of radios, per-radio group
permissions, authentication with keys, or encryption. You can skip it for a hotspot where any
radio may register. `infra_helper init` asks two follow-up questions:

- Should a base station allow radios while the subscriber service is unreachable?
- Should the subscriber service accept radios that are not in its database?

You add radios with `infra_helper add-ms` (see
[Configuring BlueStation](05-Configuring-BlueStation.md)).

### Control service and web dashboard

The control service is the operator's view of the network. Nodes send it telemetry; it stores
the history in a SQLite database and, with a web dashboard, shows registered radios, calls
and connection state, and lets you send commands such as an SDS from a base station. It is
useful as soon as you run more than one service or base station, or just to watch a cell.
It is not needed for the network to work. If you enable the dashboard, `infra_helper init`
asks for the password of the `admin` user.

## One host or remote hosts

Every service can run on the same machine or on different ones. The base station must run on
the host the SDR is plugged into (or can reach, for a network SDR); the servers can run anywhere
the base station can connect to.

| Layout | When it fits | What you need to do |
| --- | --- | --- |
| **Everything on one host** | Lab, hotspot with a few services, first experiments. | Nothing special: `infra_helper` defaults to `*.localhost` names, and servers listen on loopback only. |
| **BS on one host, servers on another** | The BS is a Pi next to the antenna; servers run on a PC, home server or VPS. | Pick real hostnames, make servers listen on a reachable address, open firewall ports, and make sure the BS can resolve the names. |
| **Several BSs on different sites** | Multi-site network. | As above, plus a reachable central host, and one set of credentials per base station (done for you by `infra_helper add bs`). |

Decide this **before** running `infra_helper init`, because it asks for the hostname or IP
address that clients use to reach each server, and puts it in that server's certificate. The
name must match exactly what the clients connect to (one name per server). Changing it later
means removing and re-adding the server node. Details are in
[Configuring BlueStation](05-Configuring-BlueStation.md).

Remote hosts also need:

- **Reachability:** the servers use TCP ports 9002 (control), 9003 (subscriber service) and
  9005 (network core), plus 8443 for the dashboard. The base station only makes outgoing
  connections, so it needs no open ports. Port forwarding or a VPN (WireGuard, Tailscale)
  is your responsibility.
- **Names that resolve:** public DNS, your own DNS, or a hosts file on each client.
- **Latency and uptime:** the base station waits at most two seconds at startup for
  subscriber data and Brew, then starts transmitting and retries missing connections in the
  background. It can run when a server is down, but with the limitations of the missing service
  (see the `allow_subscriber_service_unavailable` option in the
  [base station README](../bins/bluestation-bs/README.md)).

For anything beyond a lab, prefer a VPN or private network between hosts instead of
exposing ports to the internet. All links use TLS and authentication, but fewer exposed
services means fewer worries.

## Numbering plan: ISSI and GSSI

Radios have an individual address (**ISSI**) and attach to group addresses (**GSSI**). Both
are 24-bit numbers (0–16777215). Decide them in advance:

- **Which ISSIs do your radios get?** On TetraPack, use the ID that network assigns you
  (typically based on your DMR ID). On a private network, pick your own range.
- **Which groups exist?** Group numbers must be programmed in radios and, if you use a
  subscriber service, allowed there.
- **What stays local?** By default SSIs 0–90 are *local*: traffic for them never leaves the
  cell over Brew, and Brew traffic for them is dropped. Change this with `local_ssi_ranges` in
  `[cell_info]` of `bs.toml`.

## Planning worksheet

Write down these answers; you will need them in the next chapters.

| Question | Your answer |
| --- | --- |
| Downlink and uplink frequencies (band, carrier, offset, duplex index) | |
| MCC / MNC | |
| Brew backend: TetraPack (with account) / own network core / none | |
| Subscriber service? Allow unknown radios? | |
| Control service and dashboard? | |
| Number of base stations, and the SDR and host of each | |
| Hostname or IP address of each server, and which host runs it | |
| ISSIs and GSSIs to program in the radios | |
| Encryption wanted? (Needs your own network core, licensed use, and approval) | |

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
- Stop transmitting immediately if you cause or are told about harmful interference.

**Amateur radio**

- Operate only inside amateur bands and with emission types permitted in your jurisdiction.
- Check that your frequency is not used by repeaters, beacons or other services.
- Avoid continuous or unattended transmission unless local rules explicitly allow it.

**Research and experimentation**

- Prefer shielded rooms, dummy loads, attenuated or conducted setups.
- Avoid over-the-air transmission unless you are explicitly licensed or authorised.
- Decoding, impersonating or simulating real networks may itself be regulated.

**Commercial and public-safety spectrum**

- Never transmit on frequencies of operational TETRA networks without explicit authorisation.
  Doing so can disrupt critical services and have severe legal consequences.

**Air interface encryption** (TEA1/2/3) may only be used by licensed parties. BlueStation
therefore requires an explicit, one-time approval before it enables it (see the
[infra_helper README](../bins/infra_helper/README.md)).

The authors and contributors assume no responsibility for improper or unlawful use of this
software. All transmissions are at your own risk.
