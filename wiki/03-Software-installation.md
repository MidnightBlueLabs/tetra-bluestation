# 3. Software installation

This chapter prepares your system, installs the driver for your SDR, and gets the BlueStation
binaries onto the machine, either as a **prebuilt download** or **built from source**.

- [Choose your path](#choose-your-path)
- [Preparing the system](#preparing-the-system): [Ubuntu](#ubuntu-2404--2604-lts) · [Debian 13 / Raspberry Pi OS](#debian-13-trixie-and-raspberry-pi-os-lite)
- [SDR drivers](#sdr-drivers): [SXceiver](#sxceiver) · [µCell](#µcell) · [LimeSDR](#limesdr) · [USRP](#usrp) · [PlutoSDR](#plutosdr)
- [Downloading a prebuilt release](#downloading-a-prebuilt-release)
- [Building from source](#building-from-source)
- [Updating](#updating)
- [Checking the installation](#checking-the-installation)

> ⚠️ **These commands have no brain, please use your own.**
> Take time to read and understand a command before pasting it, and be especially careful
> with anything that is piped into a shell or run with `sudo`
> ([why](https://www.bleepingcomputer.com/news/security/dont-copy-paste-commands-from-webpages-you-can-get-hacked/)).
> We document as precisely as we can, but mistakes happen, and these commands can break your setup.

## Choose your path

| | Prebuilt download | Build from source |
| --- | --- | --- |
| Effort | Unzip and run | Install Rust, compile (minutes on a PC, much longer on a Pi) |
| Contents | `bluestation-bs`, `bluestation-bs-virtual`, `bluestation-control-service`, `bluestation-network-core`, `bluestation-subscriber-service`, `infra_helper`, `example_configs/` and `contrib/systemd/` | Everything in the repository, any branch or fork |
| Architectures | x86_64, aarch64 (generic, Raspberry Pi 4, Raspberry Pi 5) | Anything Rust and SoapySDR support |
| Use it when | You want to get going, or run on a Pi | You want the latest `main`, a fork, or you change code |
| Constraint | Built on a recent Ubuntu: older distributions may report a missing `GLIBC_x.y` | |

Both paths need the system preparation and the driver for your SDR.

## Preparing the system

Start from a freshly installed, updated 64-bit system with SSH access. The base station needs
**SoapySDR** (the SDR abstraction layer) and **OpenSSL** (for `infra_helper`). Building from
source needs more packages and Rust.

### Ubuntu 24.04 / 26.04 LTS

Use the regular server or desktop release. Releases older than 24.04 are not covered: their
older C library can also prevent the prebuilt binaries from starting. The SoapySDR packages
live in the **universe** repository, which is enabled by default on most installs.

```bash
sudo add-apt-repository universe        # only if SoapySDR packages are not found
sudo apt update && sudo apt upgrade -y
```

Packages to **run** BlueStation (prebuilt download):

```bash
sudo apt install -y --no-install-recommends \
  soapysdr-tools openssl unzip curl ca-certificates
```

Additional packages to **build** from source:

```bash
sudo apt install -y --no-install-recommends \
  git make g++ cmake pkg-config \
  libsoapysdr-dev libasound2-dev \
  clang llvm-dev libclang-dev
```

Only `bluestation-bs-virtual` plays audio. If you use it, also install the ALSA runtime:
`sudo apt install -y libasound2t64`.

Distribution Rust packages are often older than the version BlueStation needs (Rust 1.89 or
newer), so install Rust with [rustup](#building-from-source) when building.

### Debian 13 "Trixie" and Raspberry Pi OS Lite

This is the best-tested platform. On a Raspberry Pi, use **Raspberry Pi OS Lite (64-bit)**,
written with the Raspberry Pi Imager; do not use the desktop image (see
[Hardware selection](02-Hardware-selection.md)). Enable SSH in the imager.

```bash
sudo apt update && sudo apt full-upgrade -y
sudo reboot
```

Packages to **run** BlueStation (prebuilt download):

```bash
sudo apt install -y --no-install-recommends \
  soapysdr-tools openssl unzip curl ca-certificates
```

Additional packages to **build** from source:

```bash
sudo apt install -y --no-install-recommends \
  git make g++ cmake pkg-config \
  libsoapysdr-dev libasound2-dev \
  clang llvm-dev libclang-dev
```

For `bluestation-bs-virtual` audio, also `sudo apt install -y libasound2t64`.

Trixie's packaged Rust is older than Rust 1.89, so use [rustup](#building-from-source) when
building.

## SDR drivers

Install only the section for your SDR. After each, `SoapySDRUtil --info` should list the
module, and `SoapySDRUtil --find` should show your device. If the device is only found as
root, check its udev rules and your group membership (for example `plugdev`).

### SXceiver

**Only needed if you plan on using a Pi + sxceiver SDR**

SoapySX is built from source. It needs `git cmake g++ make libsoapysdr-dev`
(see [above](#preparing-the-system)).

```bash
cd
git clone https://github.com/tejeez/sxxcvr.git
cd sxxcvr/SoapySX
mkdir build && cd build
cmake ..
make
sudo make install
sudo ldconfig
cd
```

Check that the driver is available and the device detected:

```bash
SoapySDRUtil --info
ls -l /proc/device-tree/hat
SoapySDRUtil --probe=driver=sx
```

If detection fails, consult the [sxxcvr project](https://github.com/tejeez/sxxcvr) for how to
enable the hardware on your Pi. The SXceiver does not like a desktop environment running.

### µCell

**Only needed if you plan on using a Pi + µCell SDR**

The [µCell](https://github.com/Jankyneering/mu-cell) is a Raspberry Pi HAT. Its installer
sets up the device-tree overlay and builds the SoapyMuCell driver. Download it, **read it**,
then run it:

```bash
cd
curl -fsSLO https://raw.githubusercontent.com/Jankyneering/mu-cell/main/install-mu-cell-sw.sh
cat install-mu-cell-sw.sh
bash install-mu-cell-sw.sh
```

The script checks its dependencies, clones the driver repository, installs the overlay and the
driver, and offers to reboot. **Reboot** so that the device tree is reloaded, then check:

```bash
SoapySDRUtil --info
ls -l /proc/device-tree/hat
SoapySDRUtil --probe=driver=mucell
```

The script is safe to re-run on an existing install, for example to update. The µCell
[quick start guide](https://github.com/Jankyneering/mu-cell/blob/main/docs/quickStartGuide.md)
has the manual procedure.

### LimeSDR

```bash
sudo apt update
sudo apt install -y limesuite liblimesuite-dev limesuite-udev soapysdr-module-lms7
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Check that the device appears in both outputs:

```bash
LimeUtil --find
SoapySDRUtil --find
```

### USRP

```bash
sudo apt update
sudo apt install -y uhd-host libuhd-dev soapysdr-module-uhd
sudo uhd_images_downloader            # firmware, loaded onto the SDR at each reset
```

Check:

```bash
uhd_find_devices
SoapySDRUtil --find
```

If nothing is found, check USB or Ethernet connectivity and power. For USRP clones such as
the LibreSDR B210, you may need to replace the bitstream; see
[LibreSDRB210](https://github.com/lmesserStep/LibreSDRB210).

### PlutoSDR

Applies to the original Adalm Pluto and the Pluto+ only; other clones are not supported. Use
a good USB cable. The standard firmware and the standard SoapyPlutoSDR driver do **not**
support the hardware timestamping BlueStation needs, so both must be replaced.

**1. Flash a timestamping firmware**

- Original Adalm Pluto: <https://github.com/pgreenland/plutosdr-fw/releases>
- Pluto+: <https://github.com/wahlm/plutosdr-fw-timestamp/releases>

Follow the flashing instructions of the respective project (for the Pluto+ you can also
create a bootable SD card).

**2. Install the patched SoapySDR driver** (needs `git cmake g++ make libsoapysdr-dev` plus
the libiio and AD9361 libraries)

```bash
sudo apt install -y libiio-dev libad9361-dev
cd
git clone https://github.com/pgreenland/SoapyPlutoSDR.git -b sdr_gadget_timestamping
cd SoapyPlutoSDR
mkdir build && cd build
cmake ..
make -j"$(nproc)"
sudo make install
sudo ldconfig
cd
```

**3. Check**

```bash
SoapySDRUtil --info          # the plutosdr module must be listed
SoapySDRUtil --find
```

To pick one interface explicitly (for example for a Pluto+ over Ethernet):

```bash
SoapySDRUtil --find="driver=plutosdr,uri=ip:pluto.local"
SoapySDRUtil --find="driver=plutosdr,uri=ip:192.168.42.42"
SoapySDRUtil --find="driver=plutosdr,uri=usb:1.3.5"
```

The same string goes into `device` of `bs.toml`, or into the SDR prompt of `infra_helper add bs`.

**4. Use it as a normal user.** Allow USB access:

```bash
echo 'SUBSYSTEM=="usb", ATTR{idVendor}=="0456", ATTR{idProduct}=="b673", MODE="666"' | sudo tee /etc/udev/rules.d/90-libiio_pluto.rules
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Real-time priority for a normal user is covered in
[Running BlueStation](06-Running-BlueStation.md).

## Downloading a prebuilt release

Every push to `main` builds release packages, published as GitHub releases tagged
`v<version>-<commit>`:
<https://github.com/MidnightBlueLabs/tetra-bluestation/releases/latest>.

Each release has one ZIP per architecture, named
`bluestation-bs-<version>-<commit>-<suffix>.zip`. Pick the suffix for your machine:

| Suffix | For |
| --- | --- |
| `x86_64` | Intel/AMD 64-bit PCs and servers |
| `rpi5` | Raspberry Pi 5 (optimised for Cortex-A76) |
| `rpi4` | Raspberry Pi 4 (optimised for Cortex-A72) |
| `aarch64-generic` | Other 64-bit ARM machines |

Unpack the release into a fixed folder that every user can read (a home directory is often not
readable by a service user), and link the binaries into `/usr/bin` **once**. The links point at the
unpacked files, so later updates only replace those files.

```bash
sudo mkdir -p /opt/bluestation-bin && sudo chown "$USER" /opt/bluestation-bin
cd /opt/bluestation-bin
gh release download --repo MidnightBlueLabs/tetra-bluestation --pattern '*-rpi4.zip'   # adapt the suffix
unzip -o bluestation-bs-*.zip && rm bluestation-bs-*.zip
chmod +x bluestation-* infra_helper

for bin in bluestation-bs bluestation-bs-virtual bluestation-control-service \
           bluestation-network-core bluestation-subscriber-service infra_helper; do
  sudo ln -sf "/opt/bluestation-bin/$bin" "/usr/bin/$bin"
done
```

(Download the ZIP in a browser instead of `gh` if you prefer, and unpack it in the same folder.)

The ZIP contains the binaries (`bluestation-bs`, `bluestation-bs-virtual`,
`bluestation-control-service`, `bluestation-network-core`, `bluestation-subscriber-service`,
`infra_helper`), an `example_configs/` folder, which `infra_helper` generates your configs from,
and `contrib/systemd/` with the systemd unit templates `infra_helper systemd install` adapts to
your nodes (see [Running BlueStation](06-Running-BlueStation.md#installing-as-system-services)).
Work in a separate folder and pass `--example-config /opt/bluestation-bin/example_configs` to it
(see [Configuring BlueStation](05-Configuring-BlueStation.md)), so your private `my_infra/`
directory does not end up next to the binaries.

> Releases made before the multi-binary packaging only contain `bluestation-bs` as a single
> file. Use the latest release, or build from source.

To update, download and unpack the new release over the old one (the same `gh release download`,
`unzip -o` and `chmod` lines). The links keep working, so no further step is needed; restart the
services afterwards. To remove everything, delete the links in `/usr/bin` and the
`/opt/bluestation-bin` folder.

## Building from source

### 1. Install Rust

BlueStation needs Rust **1.89 or newer**, which is why rustup is used rather than the
distribution package:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
rustc --version
```

### 2. Get the source

```bash
git clone https://github.com/MidnightBlueLabs/tetra-bluestation
cd tetra-bluestation
```

`main` has the latest stable features. Use `git checkout <branch>` for another branch. 

### 3. Build

```bash
cargo build --release                             # All base binaries
cargo build --release --workspace --all-features  # All binaries
```

The binaries end up in `target/release/`. Link them into `/usr/bin` once; every later `cargo build
--release` replaces the files the links point at, so the newest build is used without any further
step:

```bash
for bin in bluestation-bs bluestation-bs-virtual bluestation-control-service \
           bluestation-network-core bluestation-subscriber-service infra_helper; do
  sudo ln -sf "$PWD/target/release/$bin" "/usr/bin/$bin"
done
```

If you run the services as a separate user, clone and build in a folder that user can read, such as
`/opt/tetra-bluestation`, instead of a home directory. Or, for the current shell only:
`export PATH="$PWD/target/release:$PATH"`.

The first build downloads and compiles many crates. On a Raspberry Pi this takes long and
can run out of memory on small boards; limit the parallelism with `cargo build --release -j2`,
add swap, or compile on a faster machine. The repository includes a cross-compilation set-up
for 64-bit ARM, `contrib/cross-compile/` (the release workflow uses
[`cross`](https://github.com/cross-rs/cross) with it).

Run `infra_helper` from the repository root so it finds `./example_configs`.

## Updating

**Source:**

```bash
cd tetra-bluestation
git pull
cargo build --release
```

Dependencies that did not change are not rebuilt, so this is much faster.

**Prebuilt:** download the new release and replace the binaries, `example_configs/` **and**
`contrib/systemd/`. Installed units are not changed by this.

After any update, restart the services you run. A new version may bump the config format
(`config_version` in `bs.toml`, currently `"0.7"`; a different version is rejected, as are
unknown fields). `infra_helper generate-configs` keeps your edited main configs, so compare
them with the new examples when the format changes. See the
[infra_helper README](../bins/infra_helper/README.md).

## Checking the installation

```bash
SoapySDRUtil --info              # lists the SoapySDR modules (drivers)
SoapySDRUtil --find              # lists connected SDRs
bluestation-bs --help
infra_helper --help
```

If your SDR shows up in `SoapySDRUtil --find`, continue with
[Configuring your mobile radios](04-Configuring-your-mobile-radios.md) and
[Configuring BlueStation](05-Configuring-BlueStation.md).
