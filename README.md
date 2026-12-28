# Car to HA

Reports vehicle telemetry — GPS position, speed, heading and gear — from a Volvo SPA **Sensus IHU**
to [Home Assistant](https://www.home-assistant.io), over its REST API.

**For the IHU 3.0.** Made from [elliotnash's Sensus HA](https://github.com/elliotnash/sensus-homeassistant), which is for the
3.2. It is an app of its own (`0x000000E7`): both can be installed. Written in Rust with
[Slint](https://slint.dev), running natively on the unit. **A beta: 0.7.0 has sent a short
drive from one car; what is new since then has run in the simulator only.** The gear is not found yet.
[What was changed](docs/ihu-3.0.md).

![the app's tile on the home screen](docs/screenshot-tile.png)

## What it does

- Reads the car's signals from `QtVictoriaIF.dll`, the IHU's vehicle-interface library, reverse-engineered
  in [docs/victoria-telemetry.md](docs/victoria-telemetry.md): synchronous CarSignal data (gear, speed)
  and the GNSS callback (position, heading).
- Publishes to Home Assistant with a long-lived access token: GPS as a `device_tracker` (so it shows on
  the map), and speed and heading, worked out from the position, as sensors — `device_tracker.volvo_gps`,
  `sensor.volvo_speed`, `sensor.volvo_heading` (the `volvo` prefix is configurable). The gear is not sent yet.
- Also sends the range (`sensor.volvo_range`, a test until it has been compared with the driver display), the driver's door
  (`binary_sensor.volvo_driver_door`), the trip (`sensor.volvo_trip_distance`, `sensor.volvo_trip_time`), when the car last came to
  stand (`sensor.volvo_last_parked`), and how the app itself is doing (`sensor.volvo_app`: on the screen or hidden, its version, how
  many sends failed in each, the longest gap, the minutes since it was started). These go out when they change.
- Also sends the tyre pressures in bar (`sensor.volvo_tyre_1` to `_4`; which wheel is which is not known yet) and the fuel use of about the last
  kilometre (`sensor.volvo_fuel_last_km`, a test), if the unit gives them.
- Where the car was while it was offline is sent once there is a connection again, up to an hour of driving: `sensor.volvo_gps_late`, whose state is the time
  at which it was there. It is an entity of its own so that no automation takes an old place for the car arriving. For the whole way on a map, put both
  into a map card. These places are kept in memory only, so they are lost if the unit goes to sleep first.
- `sensor.volvo_car_values` has the car's bytes as they are, and the unit's own fuel and tyre numbers. What most of them
  mean is not known. Open a door or refuel, and its history shows which one changed.
- Tells where the car is every ten seconds while it drives, and every thirty while it stands (at home, over `http`, always every ten).
- `sensor.volvo_log` has the app's log, in Home Assistant's history, so that no USB stick is needed to read it: new lines with each sending, and
  what was noted offline or before a crash as soon as there is a connection. It has no position, token or address. Its `text` is in UTC.
- The full screen has two parts that a tap opens: **Home Assistant**, with the settings and how the last sending went, and **Car data**, with
  everything the app has from the car: first what is identified, then the raw numbers.
- Sends only what the car tells. Without the car's interface it shows no values, and sends only its log and its own state. A make-believe drive for the PC
  runs only if the data folder has a file `demo.txt`.

## Set up

1. In Home Assistant, create a **long-lived access token** (your profile → Security).
2. Open the tile, go full screen, tap **Home Assistant** and enter the server host or IP, the port
   (8123 by default), the token, and an entity prefix. Turn on **Publish** and press **Save**.
   Or, without typing: make a text file `CarToHa.txt` with the lines `server = https://...` and
   `token = ...`, put it at the top of a USB stick and open the app with it.
3. The entities appear in Home Assistant within a few seconds; the status line shows when it last
   published.

The app has to be opened once after the unit starts (it has no background service). It goes on while
another app is on the screen, for some minutes at least: longer was not tried.

Over the internet the connection is `https`, and the server's certificate is checked; plain `http` works in a home network
only. Home Assistant lets only an administrator set states over its REST API, so the token has to be that of an
administrator, and opens all of Home Assistant: make one for the car alone, so that it can be deleted alone, and delete
`CarToHa.txt` from the stick.

## Install

`make usb` writes a `.vbf` for a USB stick: in Homebrew, *Repositories*, *Install from USB*. Put it into a folder on the stick,
so that the car's own software download does not offer it.

`make dist && ./repo.py` writes `spappstore.json` and `packages/`. The first is a Homebrew repository; it points to the zip at a GitHub release, which
has to be made with the one from `packages/`. With `./repo.py --here` it points to `packages/`, and needs no release. Its ID is
`0x000000E7`, not the original's `0x000000C0`.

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
  Home Assistant client), `trip.rs` (the trip), `more.rs` and `settings.rs` (what else the unit gives), `lib.rs` (the Slint side), `unit.rs` (threads and saved files).
- `host/` — the thin C++ that Rust runs on: the Slint/Qt host and `victoria.{h,cpp}`, the only part that
  must be C++ (it drives `QtVictoriaIF`'s C++ classes and GNSS callback). Everything else is Rust.
- `ui/` — the Slint screens. `sdk/` — the vendored OpenIHU SDK. `sim/`, `tests/` — the PC simulator.
- `ws2.spec` — the winsock import list the SDK turns into a library the Rust port links.

## Status

A beta. What was seen in a car, and what is still open: [docs/ihu-3.0.md](docs/ihu-3.0.md).

## Licence

[GPL 3.0](LICENSE), because Slint is used under it; files marked `SPDX-License-Identifier: MIT` are also
under the MIT licence. Everything else in the program: [THIRD-PARTY.md](THIRD-PARTY.md). Not affiliated
with Volvo or SixtyFPS.
