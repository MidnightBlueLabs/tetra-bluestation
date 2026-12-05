```
░▀█▀░█▀▀░▀█▀░█▀▄░█▀█░░░░░█▀▄░█░░░█░█░█▀▀░█▀▀░▀█▀░█▀█░▀█▀░▀█▀░█▀█░█▀█
░░█░░█▀▀░░█░░█▀▄░█▀█░▄▄▄░█▀▄░█░░░█░█░█▀▀░▀▀█░░█░░█▀█░░█░░░█░░█░█░█░█
░░▀░░▀▀▀░░▀░░▀░▀░▀░▀░░░░░▀▀░░▀▀▀░▀▀▀░▀▀▀░▀▀▀░░▀░░▀░▀░░▀░░▀▀▀░▀▀▀░▀░▀
```

BlueStation is a free and open source TETRA base station and infrastructure stack, intended for HAM radio use as well as research and practical deployments. It consists of a base station stack
that can use a variety of SDR radios, and various infrastructure components that provide monitoring, fleet management and inter-base station communication capabilities. 

It's currently in beta, it should be largely functional but is by no means feature-complete or bug-free. 

## Getting started

Build and configure a network with [`infra_helper`](bins/infra_helper/README.md). It is the
recommended starting point: from a few prompts it creates your private infrastructure CA, 
certificates for the various services, credentials for authorizing access to those services,
and a ready-to-run config folder per node (with a `RUN.txt` holding the start command). 
Start there, then adjust the generated configs.

## Binaries

Each binary lives in `bins/<name>/`, with a README on its purpose, usage and configuration.

| Binary | Purpose |
| --- | --- |
| [`bluestation-bs`](bins/bluestation-bs/README.md) | The base station: serves a TETRA carrier through a SoapySDR radio. Connects to the other services below and, optionally, a Brew backend. |
| [`bluestation-bs-virtual`](bins/bluestation-bs-virtual/README.md) | A base station stack without a radio, for testing and non-radio uses such as audio playback. |
| [`bluestation-network-core`](bins/bluestation-network-core/README.md) | Switching core: routes group calls, individual calls and SDS between connected base stations, instead of TetraPack. |
| [`bluestation-subscriber-service`](bins/bluestation-subscriber-service/README.md) | Answers authentication, subscriber, group and cipher key queries from base stations. |
| [`bluestation-control`](bins/bluestation-control/README.md) | Control service (executable `bluestation-control-service`) with optional web dashboard; collects telemetry from all nodes. |
| [`bluestation-mon`](bins/bluestation-mon/README.md) | Passive monitor for one DL/UL carrier pair. Work in progress, not fully functional. |
| [`infra_helper`](bins/infra_helper/README.md) | Offline provisioning of configs, certificates and credentials. |

## Documentation

Project features source-level documentation which can be generated using `cargo doc-local`. 
READMEs are available for the various binaries, and separate documentation is maintained in a wiki:

https://github.com/MidnightBlueLabs/tetra-bluestation-docs/wiki

The wiki contains:
- Hardware and SDR considerations 
- Configuration file reference and examples  
- Build and runtime instructions   
- Practical notes 

## Acknowledgements

- Many thanks to Stichting NLnet, who funded a large part of the original development of the BlueStation project. 
- Thanks to Harald Welte and the osmocom crew for their amazing initial work on osmocom-tetra, without which this project would not have existed. 
- Many thanks to Tatu Peltola, who graciously augmented rust-soapysdr with the required timestamping functionality to facilitate robust rx/tx, and also provided a rust-native Viterbi encoder/decoder class used in the LMAC.
- Many thanks to the awesome contributers helping to make BlueStation as stable, fancy and feature-rich as can be. 
