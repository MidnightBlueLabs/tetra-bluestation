# TETRA BlueStation documentation

```
░▀█▀░█▀▀░▀█▀░█▀▄░█▀█░░░░░█▀▄░█░░░█░█░█▀▀░█▀▀░▀█▀░█▀█░▀█▀░▀█▀░█▀█░█▀█
░░█░░█▀▀░░█░░█▀▄░█▀█░▄▄▄░█▀▄░█░░░█░█░█▀▀░▀▀█░░█░░█▀█░░█░░░█░░█░█░█░█
░░▀░░▀▀▀░░▀░░▀░▀░▀░▀░░░░░▀▀░░▀▀▀░▀▀▀░▀▀▀░▀▀▀░░▀░░▀░▀░░▀░░▀▀▀░▀▀▀░▀░▀
```

BlueStation is a free and open source TETRA base station and infrastructure stack for HAM
radio use, research and practical deployments. This is its getting-started documentation: it
takes you from "I have an idea" to a running cell.

> ⚠️ **Experimental software.** BlueStation is in beta. Interfaces and behaviour change,
> things break, and the documentation can lag behind the code by a few days. Do not rely on it
> for production, safety-critical systems or operational networks. If something does not match
> what you see, consult the READMEs of the binaries, the source code and recent commits, and
> please report or fix it.
>
> **BlueStation transmits radio signals.** Check your licence and local regulations first
> (see [Legal considerations](01-Planning-your-network.md#legal-and-regulatory-considerations)).

## Getting started

Follow the chapters in order:

1. [Planning your base station and infrastructure](01-Planning-your-network.md): frequencies,
   MCC/MNC, TetraPack or your own network, which services, one host or several.
2. [Hardware selection](02-Hardware-selection.md): host computers and supported SDRs.
3. [Software installation](03-Software-installation.md): preparing Ubuntu or Debian/Raspberry Pi
   OS, SDR drivers, prebuilt binaries or building from source.
4. [Configuring your mobile radios](04-Configuring-your-mobile-radios.md): what must match in
   the radio programming, and how to program known radios.
5. [Configuring BlueStation](05-Configuring-BlueStation.md): `infra_helper init`, `add bs`,
   `generate-configs`, editing configs, remote hosts and the hosts file.
6. [Running BlueStation](06-Running-BlueStation.md): first runs, real-time priority, system
   services, logging, troubleshooting.

Additional pages:

- [Amplifying the SDR output](10-Amplifying-the-SDR-output.md): why linearity matters.
- [Frequently asked questions](20-Frequently-asked-questions.md)

## The fast path

For a **single cell on one machine**, once the hardware and software are installed:

```bash
infra_helper init              # MCC/MNC, services, hostnames (accept the *.localhost defaults)
infra_helper add bs            # SDR and frequencies
infra_helper generate-configs  # writes my_infra/<node>/ for every node
cd my_infra/bs01 && bluestation-bs bs.toml
```

Start the servers you chose (see `RUN.txt` in each folder) before the base station, program
your radio, and you are on the air. Read the chapters above before you do.

## Reference documentation

Each program has a README with its purpose, usage, connectivity and a full configuration
reference:

| Binary | Purpose |
| --- | --- |
| [`bluestation-bs`](../bins/bluestation-bs/README.md) | The base station |
| [`bluestation-network-core`](../bins/bluestation-network-core/README.md) | Your own Brew switching core |
| [`bluestation-subscriber-service`](../bins/bluestation-subscriber-service/README.md) | Subscriber, group and authentication data |
| [`bluestation-control`](../bins/bluestation-control/README.md) | Control service and web dashboard |
| [`bluestation-bs-virtual`](../bins/bluestation-bs-virtual/README.md) | A base station without a radio |
| [`bluestation-mon`](../bins/bluestation-mon/README.md) | Passive monitor (work in progress) |
| [`infra_helper`](../bins/infra_helper/README.md) | Offline provisioning of configs, certificates and credentials |

Annotated example configurations are in [`example_configs/`](../example_configs/). Source-level
documentation (API docs of the library crates) is published at
<https://midnightbluelabs.github.io/tetra-bluestation/>, and built locally with `cargo doc-local`.

## Community and contributing

- Chat with the community on Telegram: <https://t.me/+ZhT3bvs_LHUwNmQ0>
- Report bugs in the [issue tracker](https://github.com/MidnightBlueLabs/tetra-bluestation/issues),
  with the version printed at start-up, your config (without passwords) and the log.
- Contributions are welcome. Discuss larger changes first, and prefer small, focused pull
  requests. Forks are encouraged for experiments, but code from forks is only merged after
  review for correctness, fit, stability, security and maintainability.

### Improving this documentation

This documentation lives in the [`wiki/`](https://github.com/MidnightBlueLabs/tetra-bluestation/tree/main/wiki)
folder of the repository, and is published to the GitHub wiki by a workflow when changes
reach `main`. **Do not edit the wiki pages in the GitHub UI: the next publish overwrites
them.** Change the Markdown files in `wiki/` and open a pull request. File names become page
titles (dashes become spaces), `Home.md` is the front page, and links between pages should be
relative Markdown links (`[text](02-Hardware-selection.md)`), which also work when browsing the
repository.

## Acknowledgements

- Stichting NLnet, who funded a large part of the original development, as part of the
  [RETETRA3](https://nlnet.nl/project/RETETRA3/) project.
- Harald Welte and the osmocom crew, for their initial work on osmocom-tetra.
- Tatu Peltola, who augmented rust-soapysdr with the timestamping needed for robust RX/TX, and
  provided the Rust-native Viterbi code used in the LMAC.
- All contributors who help to make BlueStation stable and feature-rich.
