# Car to HA

Reports vehicle telemetry — GPS position, speed, heading and gear — from a Volvo SPA **Sensus IHU**
to [Home Assistant](https://www.home-assistant.io), over its REST API.

**For the IHU 3.0.** Made from [elliotnash's Sensus HA](https://github.com/elliotnash/sensus-homeassistant), which is for the
3.2. It is an app of its own (`0x000000E7`): both can be installed. Written in Rust with
[Slint](https://slint.dev), running natively on the unit. **A beta, tried in one
car with a 3.0.** The gear is not found yet.
[What was changed](docs/ihu-3.0.md).

<img src="docs/screenshot-full.png" width="420" alt="Car to HA in full screen, with the car data open">

*Car to HA in full screen, with made-up values. There is also [a dashboard for Home Assistant](#dashboard).*

## Install

You need a Sensus unit with IHU 3.0 that has [Homebrew](https://github.com/aaayd/SPAppstore) on it, an internet connection in the car (the phone's
hotspot or Bluetooth tethering will do), and Home Assistant.

1. In the car, open **Homebrew** and go to **Repositories**.
2. Press **Add repository**, type `Didziulis-1/car-to-ha` and press **Add**.
3. Go to **Apps**, choose **Car to HA** and install it.

New versions appear in Homebrew too. Now it has to know where your Home Assistant is.

## Set up

**1. Make a token.** In Home Assistant, press your name at the bottom left, then **Security**, and under **Long-lived access tokens** press **Create token**. Copy it at once:
it is shown only once. The user has to be an administrator, as Home Assistant lets nobody else set states.

**2. Fill in the settings file.** Download [example/CarToHa.txt](example/CarToHa.txt) (the button *Download raw file*), open it in Notepad, and put in your own server and token:

    server = https://homeassistant.example.org
    token = PUT YOUR TOKEN HERE

| Line | What to put there | If left out |
|---|---|---|
| `server` | `https://` and the name, to reach it from anywhere. Or its address in numbers, such as `192.168.1.10`, which works on the Wi-Fi at home only. Names like `homeassistant.local` are not found | needed |
| `token` | the token from step 1, on one line | needed |
| `port` | the port, if it is not the usual one | 443 for `https`, else 8123 |
| `prefix` | how the names in Home Assistant begin | `volvo` |
| `publish` | `no` to keep the settings but send nothing | `yes` |
| `log` | `no` to send the car's values but not the app's log | `yes` |
| `button` | a button on the car's screen, see [Buttons](#buttons). Up to eight such lines | no buttons |

**3. Take it to the car.** Copy the file to a USB stick, at the top and not in a folder. It has to be called `CarToHa.txt`. Plug the stick in and open **Car to HA**. In full screen,
the part *Home Assistant* then says *set up from the USB stick*.

**4. Check it.** In *Home Assistant* press **Test**: it says whether the server and the token work, and changes nothing. The tile says *published ... ago* once data has arrived.

**5. Delete `CarToHa.txt` from the stick.** The app has kept the settings. The token opens all of Home Assistant, so treat it like a password: make one for the car alone, which can be
deleted alone, and never put your own file on GitHub. While the file is on the stick, it replaces the settings each time the app is started.

Without a stick: open the app in full screen, tap **Home Assistant**, type the same values, turn on **Publish to Home Assistant** and press **Save**.

## Use

- **Open the app once each time the unit has started.** It does not start by itself. After that you can open another app: it goes on sending in the background, though how long is not known.
- In Home Assistant, edit a dashboard, add a card and search for `volvo`: the entities are there within a minute of the first sending. For the car on a map, add a map card with `device_tracker.volvo_gps`.
- They have no settings page in Home Assistant, and are gone after it restarts until the car sends again: that is how its REST API works.
- To use it for "the car is home", take a **zone** trigger with `device_tracker.volvo_gps`, not its state.

## Buttons

Buttons in the app that have Home Assistant do something, such as open a gate or switch a light. They change nothing in the car. Each is a line in `CarToHa.txt`:

    button = Gate | cover.gate
    button = Hall light | light.hall
    button = Heating on | climate.house | turn_on | ask

First the name on the button, then the entity from Home Assistant, then what to do with it. That may be left out for lights, switches, covers and fans (`toggle`), scenes and
scripts (`turn_on`), buttons (`press`) and automations (`trigger`). With `ask`, the button has to be tapped a second time within five seconds.

- Covers, locks, valves and alarms always ask. For a gate that is a switch or a script in Home Assistant, write `ask` yourself.
- **Whoever sits in the car can press them.** Put nothing there that should need a key.
- The first three are on the open tile too. All of them are at the top of the full screen.
- A tap is sent once. *No answer* means that it is not known whether it was done: look before you tap again. If there is no connection within 15 seconds, nothing is sent.
- The file replaces all buttons: put it on the stick with all the lines you want, the server and the token too. With no `button` line in it, the buttons are gone.
- They work also while **Publish to Home Assistant** is off.

## Test buttons

At the end of the full screen, closed and off at each start. They try whether the app can change the climate: the fan one level higher, or the driver's temperature half a degree, for ten
seconds, and then back. **It is not known yet what a car does with it**: perhaps only a stored number changes. The app or the unit's screen may restart, and the value may have to be set
by hand afterwards. If you do not want to try this, leave them off: then nothing in the car is ever set.

They work only while the car stands with the ignition on, about a minute after the start, and need a second tap. Home Assistant cannot press them. If the car drives off, the value is set
back at once. If the car or you have changed it meanwhile, it is left as it is. A test during which the app ended is not offered again by the same version, and shows what the value was.

## Dashboard

![the dashboard in Home Assistant](docs/screenshot-dashboard.png)

It has the car with its tyres and range, a map, trips, graphs and the app's log, and suits a PC, a tablet and a phone. Tried with Home Assistant 2026.12.
Set up the app first, and let the car send once.

**1. Add two cards.** They come from [HACS](https://hacs.xyz), which has to be installed. In HACS, search for **button-card** and **apexcharts-card**, and download both.

**2. Add the calendar.** *Settings*, *Devices & services*, *Add integration*, **Local calendar**. Name it exactly `Volvo trips`.

**3. Add the helpers.** They count the kilometres per day, week and month, and write down trips and refuelling.

- In the folder where Home Assistant has its `configuration.yaml`, make a folder `packages`, and put [car_to_ha.yaml](home-assistant/car_to_ha.yaml) into it. The add-on *File editor* can do that.
- Put these lines into `configuration.yaml`. If it has a line `homeassistant:` already, add only the second line below it:

      homeassistant:
        packages: !include_dir_named packages

- In *Developer tools* (newer versions have it under *Settings*), *YAML*, press **Check configuration**. If it finds no errors, restart Home Assistant.

**4. Add the dashboard.** *Settings*, *Dashboards*, *Add dashboard*, *New dashboard from scratch*. Name it `Volvo`; its address has to be `dashboard-volvo`, or the links in it lead nowhere.

**5. Fill it.** Open the new dashboard, press the pencil, the three dots, and **Raw configuration editor**. Delete what is there, paste all of [dashboard.yaml](home-assistant/dashboard.yaml), and press **Save**.

Good to know:

- After the restart the cards are empty until the car sends again. Trips and kilometres are counted from then on, not from before.
- *Custom element doesn't exist*: a card from step 1 is missing, or the browser still has the old page. Reload it with Ctrl+F5.
- A trip is written into the calendar half an hour after its end.
- Which wheel is tyre 1, 2, 3 or 4 is not known yet, so they stand in a row.
- Both files expect the entity prefix `volvo`, so leave it as it is in the app.

## If it does not work

| It says | Do this |
|---|---|
| `no server in it`, `no token in it` | that line is missing in `CarToHa.txt`, or empty |
| `the token has a space or a strange character in it` | the example text is still there, or the token was cut in two. It has to be on one line |
| `over the internet only https` | write `https://` in front of the server. `http` works at home only |
| *the car is offline, or the server's name is wrong* | open Homebrew to see whether the car has internet, then check the name |
| *The token works, but its user is not an administrator* | make the token as an administrator |
| *Not set up: put CarToHa.txt on a USB stick*, with the stick in | the file is in a folder, or has another name |

More about the log and its messages: [docs/ihu-3.0.md](docs/ihu-3.0.md#finding-the-gear).

## Connection

Over the internet the connection is `https`, and the server's certificate is checked, so one you signed yourself is refused. Plain `http` works in a home network only.

## What it does

- Reads the car's signals from `QtVictoriaIF.dll`, the IHU's vehicle-interface library, reverse-engineered
  in [docs/victoria-telemetry.md](docs/victoria-telemetry.md): synchronous CarSignal data (gear, speed)
  and the GNSS callback (position, heading).
- Publishes to Home Assistant with a long-lived access token: GPS as a `device_tracker` (so it shows on
  the map), and speed and heading, worked out from the position, as sensors — `device_tracker.volvo_gps`,
  `sensor.volvo_speed`, `sensor.volvo_heading` (the `volvo` prefix is configurable). The gear is not sent yet.
- Also sends the range (`sensor.volvo_range`), the driver's door
  (`binary_sensor.volvo_driver_door`), the trip (`sensor.volvo_trip_distance`, `sensor.volvo_trip_time`), when the car last came to
  stand (`sensor.volvo_last_parked`), and how the app itself is doing (`sensor.volvo_app`: on the screen or hidden, its version, how
  many sends failed in each, the longest gap, the minutes since it was started). These go out when they change.
- Also sends what is open: the other doors (`binary_sensor.volvo_other_doors`), the boot (`binary_sensor.volvo_boot`), the windows
  (`binary_sensor.volvo_windows`) and the roof (`binary_sensor.volvo_roof`). A change is sent at once, also when it was shut again before the sending. The attribute
  `which` has the names of those that are open; number 1 is the driver's, 2 the front passenger's, 3 behind the driver, 4 behind the passenger. And two average
  speeds of the car's own: of this trip, TA (`sensor.volvo_average_speed`), and over a long time, TM (`sensor.volvo_average_speed_long`).
- Also sends the temperature that is set on the driver's side (`sensor.volvo_driver_temperature`, or `LO` and `HI`), and as a test whether the ignition is on
  (`binary_sensor.volvo_ignition`; off for a few seconds only is told too) and how warm the air from the vents is (`sensor.volvo_vent_air`, only while the climate works). These are only read. The app sets nothing in the car, but for the two *Test buttons* above.
- Also sends the fan (`sensor.volvo_fan`, 0 to 5) and the driver's seat heating (`sensor.volvo_seat_heat_driver`, 0 to 3), both 0 for off, and whether the climate works
  (`binary_sensor.volvo_climate`; it is off too while a door is open for more than about five seconds). There is nothing yet that tells whether the engine runs.
- Also sends the tyre pressures in bar (`sensor.volvo_tyre_1` to `_4`; which wheel is which is not known yet) and the fuel use of about the last
  kilometre (`sensor.volvo_fuel_last_km`, a test), if the unit gives them.
- Where the car was while it was offline is sent once there is a connection again, up to an hour of driving: `sensor.volvo_gps_late`, whose state is the time
  at which it was there. It is an entity of its own so that no automation takes an old place for the car arriving. For the whole way on a map, put both
  into a map card. These places are kept in memory only, so they are lost if the unit goes to sleep first.
- `sensor.volvo_car_values` has the car's bytes as they are, and the unit's own fuel and tyre numbers. What most of them
  mean is not known. Open a door or refuel, and its history shows which one changed.
- `sensor.volvo_car_settings` has 40 things that the driver has set, as plain numbers: the fan, the air's direction, the seat heating, Start/Stop, the lights and more. What most of
  them mean is not known yet, and they are what is stored, not measured: Start/Stop, the air conditioning and the lights did not follow what was done in the car. Change one in the car, and its history shows which number it was.
- Tells where the car is every ten seconds while it drives, and every thirty while it stands (at home, over `http`, always every ten).
- `sensor.volvo_log` has the app's log, in Home Assistant's history, so that no USB stick is needed to read it: new lines with each sending, and
  what was noted offline or before a crash as soon as there is a connection. It has no position, token or address. Its `text` is in UTC.
  To send no log, switch off **Send the log too** and press **Save**. What is noted meanwhile is not sent later either. A USB stick still gets all of it.
- The full screen has two parts that a tap opens: **Home Assistant**, with the settings and how the last sending went, and **Car data**, with
  everything the app has from the car: first what is identified, then the raw numbers.
- Sends only what the car tells. Without the car's interface it shows no values, and sends only its log and its own state. A make-believe drive for the PC
  runs only if the data folder has a file `demo.txt`.

## Build

Needs the Rust nightly in `rust-toolchain.toml` (with `rust-src`), `clang`/`lld-link`, and Python 3 with
`uv` for the simulator. The OpenIHU SDK is vendored under `sdk/` and builds its import libraries on first
use.

    make            # build the installable package in build/pkg
    make run        # show it in the PC simulator
    make test       # scripted simulator scenes (UI, settings, and an end-to-end publish)
    make dist       # dist/: the package and the source as zips
    make usb        # a .vbf for a USB stick
    ./repo.py       # refresh spappstore.json + packages/ after a version bump

`make test` passes a winsock loopback to the simulator so the Home Assistant publish path is exercised
without a car or a server.

To install your own build, put the `.vbf` into a folder on a USB stick, so that the car's own software download does not offer it, and choose *Repositories*,
*Install from USB* in Homebrew.

`make dist && ./repo.py` writes `spappstore.json` and `packages/`. The first is a Homebrew repository; it points to the zip at a GitHub release, which
has to be made with the one from `packages/`. With `./repo.py --here` it points to `packages/`, and needs no release. Its ID is
`0x000000E7`, not the original's `0x000000C0`.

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
