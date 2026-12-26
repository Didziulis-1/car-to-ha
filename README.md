# Sensus HA

Reports vehicle telemetry — GPS position, speed, heading and gear — from a Volvo SPA **Sensus IHU**
to [Home Assistant](https://www.home-assistant.io), over its REST API.

An app for the Volvo Sensus centre display (IHU 3.2), written in Rust with [Slint](https://slint.dev)
and running natively on the unit. **It has run in a PC simulator only — not yet in a car** (see
[Status](#status)).

![the app's tile on the home screen](docs/screenshot-tile.png)

## What it does

- Reads the car's signals from `QtVictoriaIF.dll`, the IHU's vehicle-interface library, reverse-engineered
  in [docs/victoria-telemetry.md](docs/victoria-telemetry.md): synchronous CarSignal data (gear, speed)
  and the GNSS callback (position, heading).
- Publishes to Home Assistant with a long-lived access token: GPS as a `device_tracker` (so it shows on
  the map), and speed, heading and gear as sensors — `device_tracker.volvo_gps`, `sensor.volvo_speed`,
  `sensor.volvo_heading`, `sensor.volvo_gear` (the `volvo` prefix is configurable).
- Works off-car too: with no Victoria interface present it drives a built-in **simulated** source, so the
  UI and the publish path run and test on a PC.

## Set up

1. In Home Assistant, create a **long-lived access token** (your profile → Security).
2. Open the tile, go full screen, and under **Home Assistant** enter the server host or IP, the port
   (8123 by default), the token, and an entity prefix. Turn on **Publish** and press **Save**.
3. The entities appear in Home Assistant within a few seconds; the status line shows when it last
   published.

The app reports only while its tile is open (it has no background service yet — see Status).

## Install

It is an addable Homebrew / SPAppstore repository: point the Store's *add repository* at this repo's raw
base URL, then install **Sensus HA**. The index is [spappstore.json](spappstore.json) and the package is
under [packages/](packages). Or side-load `make dist`'s `dist/sensus-ha-<ver>.zip`.

## Build

Needs the Rust nightly in `rust-toolchain.toml` (with `rust-src`), `clang`/`lld-link`, and Python 3 with
`uv` for the simulator. The OpenIHU SDK is vendored under `sdk/` and builds its import libraries on first
use.

    make            # build the installable package in build/pkg
    make run        # show it in the PC simulator
    make test       # scripted simulator scenes (UI, settings, and an end-to-end publish)
    make dist       # dist/: the package and the source as zips
    ./repo.py       # refresh spappstore.json + packages/ after a version bump

`make test` passes a winsock loopback to the simulator so the Home Assistant publish path is exercised
without a car or a server.

## How it is built

- `src/` — the Rust app: `telemetry.rs` (the typed snapshot + simulator source), `sys/net.rs` (a no_std
  TCP client bound to the unit's winsock, `WS2.dll`), `http.rs` (a no_std HTTP/1.1 client), `ha.rs` (the
  Home Assistant client), `lib.rs` (the Slint side), `unit.rs` (threads and saved files).
- `host/` — the thin C++ that Rust runs on: the Slint/Qt host and `victoria.{h,cpp}`, the only part that
  must be C++ (it drives `QtVictoriaIF`'s C++ classes and GNSS callback). Everything else is Rust.
- `ui/` — the Slint screens. `sdk/` — the vendored OpenIHU SDK. `sim/`, `tests/` — the PC simulator.
- `ws2.spec` — the winsock import list the SDK turns into a library the Rust port links.

## Status

Reverse-engineering of the Victoria API is solid on the struct **offsets** and the call sequence, but the
field **semantics** (which signal is the gear, the lat/lon scale) are marked *provisional* and need one
on-car capture to confirm; every reading keeps its raw bytes for that. Whether a third-party app may read
Victoria at all, and reach a LAN host, is unproven off the car. See the notes in
[docs/victoria-telemetry.md](docs/victoria-telemetry.md).

## Licence

[GPL 3.0](LICENSE), because Slint is used under it; files marked `SPDX-License-Identifier: MIT` are also
under the MIT licence. Everything else in the program: [THIRD-PARTY.md](THIRD-PARTY.md). Not affiliated
with Volvo or SixtyFPS.
