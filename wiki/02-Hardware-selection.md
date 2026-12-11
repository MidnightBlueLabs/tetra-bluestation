# 2. Hardware selection

You need a **host computer** and an **SDR** that can transmit and receive at the same time with
accurate sample timestamping, plus antennas.

- [Host computer](#host-computer)
- [Supported SDRs](#supported-sdrs)
- [Default settings per SDR](#default-settings-per-sdr)
- [Antennas, filters and amplification](#antennas-filters-and-amplification)
- [Test equipment](#test-equipment)

## Host computer

The base station runs real-time mod/demod code and has to keep a strict timing. A "good enough"
computer is one that does this reliably.

In all cases, high system load may/will cause samples to drop, degrading performance. GUI events
will typically cause this even on faster systems. 

| | Notes |
| --- | --- |
| Raspberry Pi 3, Pi Zero, Pi Zero 2 | UNSUPPORTED but reported by some to work. May be unstable, not recommended |
| **Raspberry Pi 4 (2 GB or more)** | **Use desktopless minimal trixie** Supported, runs reliably in typical setups |
| **Raspberry Pi 5** | **Use desktopless minimal trixie** Supported, runs reliably in typical setups |
| **x86_64 laptop, desktop or small server** | Should usually work fine for testing |

Minimum practical requirements:

- **CPU:** quad-core ARMv8 or x86_64, comparable to or better than a Raspberry Pi 4.
- **RAM:** 2 GB minimum, 4 GB recommended.
- **Storage:** an SSD or a fast SD card. Slow storage causes startup and logging problems.
- **USB:** stable USB 2.0/3.0 for the SDR. Use a good cable (the cable bundled with some
  boards is poor) and avoid unpowered hubs.
- **Network:** a wired connection is preferred when the base station talks to remote servers.
- **Access:** plan for SSH or a serial console if the machine is headless.

Real-time scheduling and CPU frequency scaling affect performance, as does logging. See
[Running BlueStation](06-Running-BlueStation.md).

### Operating system

- On Raspberry Pi most testing was done with
  [Raspberry Pi OS **Lite**, 64-bit, based on Debian 13 "Trixie"](https://www.raspberrypi.com/software/operating-systems/).
  Do **not** use the "Full" image with a desktop: the GUI causes performance drops which
  will cause samples to drop, degrading connection quality. 
- For desktop/laptop systems, Ubuntu LTS releases 24.04, 26.04 should work, same for recent 
  Debian builds. See [Software installation](03-Software-installation.md).
- Other Linux distributions may work but are not documented.

### Prebuilt binaries by CPU
Pre-built images of the `main` branch are available for each release. 

| Machine | Download suffix |
| --- | --- |
| PC / server / laptop (Intel or AMD, 64-bit) | `x86_64` |
| Raspberry Pi 5 | `rpi5` |
| Raspberry Pi 4 | `rpi4` |
| Other 64-bit ARM machines | `aarch64-generic` |

## Supported SDRs

BlueStation talks to the SDR through [SoapySDR](https://github.com/pothosware/SoapySDR).
It needs a transceiver with **full-duplex operation and reliable hardware timestamping**,
because the base station transmits and receives at the same time and has to place every burst
on the exact timeslot. That requirement rules out devices without it, however popular.

| Hardware | Status | Notes |
| --- | --- | --- |
| **LimeSDR USB**, **LimeSDR Mini** (v1/v2), **LimeNET Micro** | ✅ Supported | Detected automatically. Widely used for prototyping. |
| **USRP B200 / B210** | ✅ Supported | Detected automatically. Robust timing and synchronisation. |
| **SXceiver** | ✅ Supported | Through the [SoapySX driver](https://github.com/tejeez/sxxcvr). Detected automatically. |
| **µCell** | ✅ Supported | A Raspberry Pi HAT with an SX1255 transceiver, through the [µCell driver](https://github.com/Jankyneering/mu-cell). Detected automatically. |
| **PlutoSDR / Pluto+** | ✅ Supported, with extra setup | Needs a **timestamping firmware** and a **patched SoapyPlutoSDR driver**; the stock ones do not work. Original Pluto clones are not supported. See [Software installation](03-Software-installation.md). Most Plutos have a noticeable frequency error: correct with `ppm_err` or add a TCXO. |
| **LibreSDR B205/B210** | ⚠️ Possible | USRP clone; needs a [custom bitstream](https://github.com/lmesserStep/LibreSDRB210). RF performance is not guaranteed. |
| **LibreSDR ZynqSDR / OpenSourceSDRLab 7010/7020** | ⚠️ Possible | Only with a firmware that provides timestamping. |
| **BladeRF** | ⚠️ Not implemented | Hardware is expected to be suitable. A proof of concept exists in a [fork](https://github.com/sg217/tetra-bluestation/tree/feature/bladerf). |
| **uSDR** | ⚠️ Not implemented | Hardware is expected to be suitable. |
| **HackRF** | ❌ Not usable | Half-duplex: it cannot transmit and receive at the same time. |
| **RTL-SDR** | ❌ Not usable | Receive only. Useful as test equipment, see below. |

How to choose:

- **Easiest to get running:** LimeSDR (Mini) or a USRP B200/B210. Both are supported by
  standard Debian and Ubuntu packages.
- **Compact and low power, for a Pi-based cell:** SXceiver or µCell on a Raspberry Pi.
  Output power is low (see below), which suits a hotspot.
- Make sure the SDR tunes to your frequencies. Check the vendor's tuning range, and mind that
  some boards ship with filters or matching networks for part of a band only.

The base station only recognises the devices listed above as supported, because its defaults
and timing handling are specific to each of them. SDRs that SoapySDR supports but that are not
listed are not recognised automatically.

## Default settings per SDR

When the base station recognises a supported device it applies sensible default antennas,
gains and sample rate. You override them in `[phy_io.soapysdr]` of `bs.toml`. Valid names
and ranges for your device are shown by `SoapySDRUtil --probe`.

| Device | RX antenna | TX antenna | RX gains (dB) | TX gains (dB) |
| --- | --- | --- | --- | --- |
| LimeSDR USB | `LNAL` | `BAND1` | `lna` 18, `tia` 6, `pga` 10 | `pad` 22, `iamp` 6 |
| LimeSDR Mini, LimeNET Micro, other Lime | `LNAW` | `BAND2` | `lna` 18, `tia` 6, `pga` 10 | `pad` 22, `iamp` 6 |
| SXceiver, µCell | `RX` | `TX` | `lna` 42, `pga` 16 | `dac` 9, `mixer` 30 |
| USRP B200/B210 | `TX/RX` | `TX/RX` | `pga` 50 | `pga` 45 |
| PlutoSDR / Pluto+ | `A_BALANCED` | `A` | `pga` 20 | `pga` 89 |

Set them in `bs.toml` as `rx_antenna`, `tx_antenna`, `rx_gain_<name>` and `tx_gain_<name>`,
for example `tx_gain_pad = 50.0`. See the
[base station README](../bins/bluestation-bs/README.md) for all fields.

## Antennas, filters and amplification

- A base station transmits and receives **simultaneously**, with the two carriers only a few MHz
  apart (5 MHz by default in the 400 MHz band). For anything but a bench test, use
  **separate antennas** for TX and RX with enough spacing, or a **duplexer** (or filters)
  for the band. Strong transmit energy leaking into the receiver degrades or blocks reception.
- For bench tests and while experimenting, use a **dummy load or attenuators** and keep
  the radios close. This is also the preferred way to stay inside legal limits.
- Most SDRs cannot drive a TETRA transmitter at operational power, and many setups do not
  need to: a hotspot gets by with the 0–10 dBm that the SDR produces. If you want
  more coverage, read [Amplifying the SDR output](10-Amplifying-the-SDR-output.md) first:
  **linearity** is what matters, and an SWR/power meter is **not** enough to
  verify a TETRA signal.
- Spurious emissions and harmonics of the SDR need filtering before an antenna in many
  situations. Check the legal limits that apply to you.

## Test equipment

Being able to look at what you transmit is vital.

- An **RTL-SDR** is cheap and gives you a lot of information on your network. Use it with
  [osmocom tetra](https://github.com/osmocom/osmo-tetra) or with 
  [SDR++](https://www.sdrpp.org/) and the
  [SDR++ TETRA demodulator plugin](https://github.com/cropinghigh/sdrpp-tetra-demodulator)
  to see and decode your cell. SDR# works similarly.
- A **spectrum analyser** is ideal for checking spectral purity and adjacent channel power.
- Optionally, a **TETRA radio** programmed for your cell; see
  [Configuring your mobile radios](04-Configuring-your-mobile-radios.md).

Continue with [Software installation](03-Software-installation.md).
