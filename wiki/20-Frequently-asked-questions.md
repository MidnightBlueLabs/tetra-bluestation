# Frequently asked questions

## General

### What is BlueStation?

A free and open source TETRA base station and infrastructure stack for experimentation,
research and HAM use. See the [Home page](Home.md) and the
[README](../README.md).

### Is it ready for production or operational use?

No. It is beta software; see the warning on the [Home page](Home.md).

### May I connect it to TetraPack or tmo.services?

Yes. They speak the Brew protocol, which BlueStation implements. See
[Planning](01-Planning-your-network.md#tetrapack-or-your-own-network-core). Your radio may need
to be authorised by the network's sysop first.

### Is it legal to run this?

Transmitting requires authorisation, and you are solely responsible for complying. See
[Legal and regulatory considerations](01-Planning-your-network.md#legal-and-regulatory-considerations).

## Hardware

### Is my SDR compatible?

See [Hardware selection](02-Hardware-selection.md#supported-sdrs). Only SDRs with reliable
**full-duplex operation and hardware timestamping** are supported.

### Is the HackRF compatible?

No. It is half-duplex and cannot transmit and receive simultaneously, which a TETRA base station
must do. 

### Is the PlutoSDR compatible?

Yes, the original Adalm Pluto and the Pluto+, with a timestamping firmware and a patched
SoapyPlutoSDR driver. See [Software installation](03-Software-installation.md#plutosdr).

### I need a power amplifier!

A hotspot normally needs nothing beyond the SDR's own output. For more coverage read
[Amplifying the SDR output](10-Amplifying-the-SDR-output.md) first. **An SWR/power meter is not
enough:** you need proper equipment to verify that your signal is clean.

### Can I run this on a Raspberry Pi?

Yes: a Pi 4 (2 GB) has been confirmed to work, and prebuilt binaries exist for the Pi 4 and
Pi 5. See [Hardware selection](02-Hardware-selection.md#host-computer). Lower-spec boards are
reported unstable.

## Software

### Is there a prebuilt binary?

Yes: every push to `main` is built for x86_64 and aarch64 and published as a
[release](https://github.com/MidnightBlueLabs/tetra-bluestation/releases/latest). See
[Downloading a prebuilt release](03-Software-installation.md#downloading-a-prebuilt-release).

### Should I use `main` or a fork?

Use `main` for the most stable experience. Forks carry experimental features.

### Does it support voice calls, SDS, packet data?

Group and individual calls and SDS are supported. Packet data (SNDCP) is not implemented yet,
and only a placeholder exists. Check the READMEs for the current state.

### Does it support encryption?

Air interface encryption (TEA1/2/3, class 3) is supported with your own infrastructure, and only
after an explicit approval. It cannot be combined with TetraPack. See
[Configuring BlueStation](05-Configuring-BlueStation.md#air-interface-encryption).

## Configuration

### Where do I start?

Read the chapters in order, starting with [Planning](01-Planning-your-network.md), and use
`infra_helper`: [Configuring BlueStation](05-Configuring-BlueStation.md).

### Do I need all the services?

No. Only the base station is required. See
[Planning](01-Planning-your-network.md#what-bluestation-offers).

### Can the base station and servers run on different machines?

Yes, see [Remote hosts](05-Configuring-BlueStation.md#remote-hosts).

### My radio does not register.

See the [checklist](04-Configuring-your-mobile-radios.md#checking-registration-and-troubleshooting).

## Getting help

### I have a question

Join the community Telegram group: <https://t.me/+ZhT3bvs_LHUwNmQ0>.

### I think I found a bug

1. Check the [open issues](https://github.com/MidnightBlueLabs/tetra-bluestation/issues).
2. Make sure you run the latest build. The version is printed when the program starts.
3. Open a new issue using the template, and fill it in completely, including the log. Issues
   without enough detail are hard to act on.
