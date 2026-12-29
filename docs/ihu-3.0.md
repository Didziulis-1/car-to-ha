# The port to the IHU 3.0

Changed in December 2026, from elliotnash's 0.1.0-beta (commit 2ac6d7b), which is for the 3.2. Licence as before: GPL 3.0.

The program was already built for the Cortex-A9 of the 3.0. What it takes from the car was read out of a 3.2's
`QtVictoriaIF.dll`, and nobody here has seen a 3.0's. So the port does not suppose that it is the same: it looks, and does
without what is missing.

| | before | now |
|---|---|---|
| A function that is missing | tried silently | each one is looked up, and the log says which are there |
| The size of the car's data | 40 bytes, written straight into 40 | measured first, in 1024 bytes of room. Another size: gear and speed are left out |
| The car's library ends the app | at every start | after two such starts, the next one does not read the car |
| No car data | a make-believe drive in Paris was shown **and sent** | nothing is sent |
| Position | latitude first, in 1e-7 degrees | longitude first, in thousandths of an arcsecond |
| State of the tracker | always `home` | always `not_home`; use a zone trigger, which goes by the coordinates |
| Speed and heading | two numbers of the car's that were taken for them | from how the position changes (`src/motion.rs`) |
| Gear | a guess | not sent until it is known where the car has it |
| The log | had the position | does not have it |
| The network | tried once in the ordinary way, which a unit's firewall refuses (error 10013, seen with Homebrew) | after a refusal the address is registered with the unit's own framework, in two forms, and last a rule is added to the unit's firewall for this one address and port. The rule ends with the app |
| An app of its own | `0x000000C0`, Sensus HA | `0x000000E7`, Car to HA: does not replace it |
| Over the internet | http only | https with BearSSL: TLS 1.2, and the certificate is checked against 16 authorities (`host/roots.h`). http is refused outside a home network. One connection for all of a round, every 30 seconds |
| A connection that fails late | error 0 | the real one |
| Settings | typed in the car | or read from `CarToHa.txt` at the top of a USB stick, each time the app is opened with it. Only with both a server and a token in it: else a stranger's stick could have the saved token sent to another server |
| Failures on the screen | one text | the unit's firewall (10013) and a refused token are named |

The position's layout is from nis057489's Smart Home and Fuel, whose source says that it works in a car with a 3.2. The
original's was a guess, marked as one. No code of theirs is used here. The firewall rule in
`host/permit.cpp` is from Android Auto+ (aaayd, GPL 3.0), and the order of the framework's calls from Homebrew's documentation.

## Seen in a car

0.2.0, in one car with a 3.0, 27 December 2026, for 45 seconds:

* `QtVictoriaIF.dll` has every function that is looked for, and its data has the sizes of a 3.2's (40 and 14 bytes).
* The position comes. Bytes 14 to 19 of what comes with it are year, month, day, hour, minute, second in UTC.
* The app reached Home Assistant over https at the first try. Homebrew had run just before; whether its rules helped is not known.
* The number at 28, taken for the speed, was 33 and now and then 256 in a car that stood. The one at 12, taken for the gear, was 0.
* The log ended when another app was opened: this one seems to be stopped then.

0.7.0, in the same car, 28 December 2026:

* A drive of 1.2 km came to Home Assistant whole, a position every 30 seconds, with speeds that fit. The car was online by the
  phone's Bluetooth tethering.
* There was a gap of four minutes before it. The app had been started anew in it, and could not look up the server's name (11001).
  Hence 0.8.0 remembers the address, and tries again after five seconds.
* Two sends that the log calls failed (`Timeout`) had arrived: only the answer was lost.
* Of the 14 bytes, the first was 2, and 1 as the driver got out. The last four of the 40 were 750, and 710 the day before: the range.
* The number at 28 goes back and forth between 33 and 256, so it is of no use. The other read-only functions gave zeros, but for
  `GetDriverDistraction`, whose numbers change and are not understood.
* "Check car", a button of 0.7.0 that asked the car's own network for data by diagnostics over IP: the gateway takes the connection and
  closes it without a word. The button is gone, and the app asks nothing of that network.

## What 0.8.0 works out

* **Trip**: begins at 8 km/h, is added up in steps of eight metres or more, and ends when the car has stood for 20 seconds. After a pause of up
  to ten minutes it goes on, also if the app was started anew. Kept are metres, seconds and times, never a place.
* **Last parked**: the time of the last movement, sent within some seconds after the car has stood for 20. A long red light looks the same until the car goes on.
* **An address from before** is used only with https: whoever has it now would have to show the server's certificate.

## New in 0.9.0

Three ideas are from nis057489's [Volvo Remote Access](https://github.com/nis057489/volvo-remote-access), which reports to a server of its own. No code
is from there: its car app is under the PolyForm Noncommercial License, which does not go together with this app's GPL.

* **More often while driving**, so that the place where the car is parked has arrived before the phone, and the internet with it, leaves the car.
* **The raw values go to Home Assistant** (`sensor.volvo_car_values`): `car` is what the log calls `car=`, `extra` is `extra=`. They hold no place.
* **`AppSettingLib.dll`** has the fuel used and the tyres on a 3.2. Whether a 3.0 has it is not known. It is asked last, about 20 seconds after
  the start, and not any more if the app has ended twice while asking. In the log: `[set] ...`. Units and scale are not known: do not read the tyre values as pressures.

And `running_min` of `sensor.volvo_app` counts the minutes since the start. As it changes each minute, the time of its last change is when the app was last heard of:
that shows how long it goes on after the car is locked.

**The log goes to Home Assistant too** (`sensor.volvo_log`, `src/journal.rs`): the state is the newest line, the attribute `text` has all new ones, and the history
has those before. Lines noted offline or just before a crash are sent once there is a connection. Left out are those that repeat all the time: every position, every
change of the raw bytes, the drawing speed, and sendings that went well in under three seconds. The files on the stick have all of it. The log and the app's
state are sent without a position as well, as that is when they are needed.

Not taken over: the way through a VPN app (the server is reached by https), and
a destination for the car's navigation (it would be the first thing that this app tells the car to do).

## 0.9.0 in the same car, and what 0.9.1 makes of it

28 December 2026, two drives, all of it read in Home Assistant:

* The log, the trip, the door and the values of `AppSettingLib.dll` came, and asking for those did not end the app. The speed was within 2% of the
  one between the positions sent.
* The four tyre numbers were 103 to 108 when the car's display had 2.6 to 2.7 bar: times 0.025 that fits. 255 is none, as after the car was switched off.
* `fuel_now` is a new number about every kilometre, 90 to 506: probably the use in that kilometre, in tenths of a litre per 100 km. `fuel_average` was 97 when the
  display had averages of 10.2 and 26.6, so it is neither of them, and is not shown as one.
* The connection was gone for four minutes. Both addresses from before timed out and the name was not found, so it was not the look-up alone. The places of such a time are now
  sent later (`src/late.rs`).
* The trip came to 8.0 km when the display had 9.7. Part of that is the app's: after each stop of 20 seconds or more, it did not count the way until it was found to
  move at 8 km/h. Now it counts from where the car stood.
* `GetDriverDistraction` was a third of the log. It is not asked any more.

## New in 0.9.2

* The full screen has two parts, *Home Assistant* and *Car data*, both closed until they are tapped.
* *Car data* lists all that the app has (`src/car_list.rs`): on top what is identified, with its unit, and below the numbers as the car gives them. `Car 28` is the number at
  byte 28 of the 40, `Extra 3` byte 3 of the 14, `Satellite 9` byte 9 of what comes with a position. The last ones are the answers of the
  read-only functions (`src/more.rs`), those that are not zero with their place.
* The package is downloaded from a GitHub release, so that downloads are counted.

## New in 0.9.3

* About 20 seconds after the start the app looks whether the unit has a file `PhysicalMemory.dll`, and logs the names of its functions (`[find] ...`, `src/find.rs`).
  Somebody on Discord read the engine speed with it on a 3.2, from memory of another core. The addresses from there are not used: a 3.0 has another chip, and a
  wrong one can restart the unit. The file is only read as a file. The library is not loaded, and no memory is read with it.

## New in 0.9.4

* The log need not go to Home Assistant: the switch *Send the log too*, or `log = no` in `CarToHa.txt`. It is on unless switched off, also with the settings of an
  older version. While it is off, the state of `sensor.volvo_log` is `off`; all else is sent as before, and the stick still gets the log. Switched on again, the
  log is sent from there on, without what was noted meanwhile.

## New in 0.9.5

* About 20 seconds after the start, once for each version, the app lists what the unit's own files have names for (`[find] ...`, `src/find.rs`): the functions of
  `AppSettingLib.dll`, `IPILib.dll`, `iccom_if.dll`, `shm.dll` and `PhysicalMemory.dll`, and the names `VF...Handler` and `Notify...` in `VehicleFunction.exe`, which is said to pass
  the car's signals on. All names go to the stick as `CarToHa-files.txt`, and up to 1500 of each file to the log.
* It looks in the usual folders first, then by name in the others, but not on a USB stick. The files are only read: none is loaded, nothing of them is called.
* Of `\SD1\VFUNC_INFO` only the size is noted, as it may hold something of the driver's.

## New in 0.9.6

* In a car, 0.9.5 found 189 names in `VehicleFunction.exe`, among them handlers for the fuel level, the oil level and the door lock, and none for the engine speed, the
  coolant or the gear. `AppSettingLib.dll`, `IPILib.dll` and `PhysicalMemory.dll` are part of the ROM there and cannot be opened as files.
* The app has `AppSettingLib.dll` loaded anyway, for the fuel used and the tyres. 0.9.6 looks for the names of its functions in the app's own memory, up to 2 MB to each side
  of its code (`[find] AppSettingLib.dll as the app has it loaded: ...`). It reads only, no other program's memory, and calls none of what it finds.
* Should that end the app, it is left out after the second time (`find-tries.txt`).

## New in 0.9.7

* The other doors, the boot, the windows and the roof, two average speeds, and day or night. Where they are in the car's bytes was compared with the layout that
  [Dash](https://github.com/Enzo-Amorim/sensus-apps) and [Car Test](https://github.com/ionut-raveica/car-test) use, and with what one car gave on 28 and 29 December 2026.
* Seen in the car: the driver's door open and shut; all others shut; the first number 1 by day and 2 in the dark. Not seen: any other door, a window or the roof open. To try it, parked:
  open one after the other, and look at *Car data* or at the attributes of the entities.
* Byte 28 is the average speed, twice: the plain number stayed at 32 to 33 all day, and the one with 256 added grew on the way, fell while the car stood, and began anew after a night.
  Not yet compared with the driver display.
* The others call bytes 10 and 11 of the 14 "climate". Here they were 198 to 270 and changed by up to 40 within a minute, so they are shown as numbers only.
* According to a study of a 3.2 ([sensus-ihu-architecture](https://github.com/pengee/sensus-ihu-architecture)) the fuel level in per cent does not reach the unit at all, only a low fuel
  flag. The oil level, the door lock and the odometer do reach it, as messages to other programs.
* It also does what 0.9.6 does, once more: list the names in `AppSettingLib.dll`.

## New in 0.9.8

* Each door, each window, the boot and the roof was opened by itself in a car on 29 December 2026. Of the 14 bytes, 0 to 3 are the doors: the driver's, the front passenger's, behind the
  driver, behind the passenger. 4 is the boot, 5 to 8 are the windows in the same order, and 9 is the roof, 31 while it moves. The roof's curtain is not among them.
* What is opened and shut again between two sendings was lost before. Now it is told as open, and as shut with the next sending.
* The set temperature on the driver's side: 8 was 19 degrees, 12 was 21, and 3 was LO, so it is 15 and half the number. 25 for HI follows from that and was not seen. The passenger's side is not there.
* The ignition: the last four of the 14 bytes were all zero for the three minutes it was off, and at no other time. The app went on sending meanwhile. Seen once, so it is a test.
* Bytes 10 and 11 are tenths of a degree, 43 to 46 with the passenger's side at HI and 21 later: most likely the air from the vents. It is not the temperature outside. A test.
* Of the two average speeds, the one with 256 added is that of TA on the driver display, and the plain one that of TM. The range is that of the driver display.
* The lines `[car] changed` now go to `sensor.volvo_log` too, without the part about the position. If only the average speed or the air from the vents has changed, the line begins
  with `[car] a little:` and is on the stick only.
* Tried without any change in these bytes: the seat belt, the heating of the seats, the gear, the handbrake and the drive mode. Locking the car is still to be tried with the lines above.

* The list of the names in `AppSettingLib.dll` that went to Home Assistant was cut after the first 1500 of 2490, so none of the names from `?GetThirdRow...` on was seen there. Now up
  to 3000 go to the log, the last ones first. It takes about four minutes until all are there. The app only lists them and calls none.

## New in 0.9.9

* The ignition: it was off for nine seconds in the car, and Home Assistant was not told. Now an ignition that was off between two sendings is told as off, and as on with the next one.
  It is known by byte 12 of the 14 alone, which was 0 in every line with the ignition off and in no other.
* The air from the vents was given as 6.5 just after the ignition had come on. Now it is told only after ten seconds of ignition.
* 25 for HI, which 0.9.8 took from how the other numbers go, was seen in the car.
* 40 things that the driver has set, from `AppSettingLib.dll`, as numbers (`src/choices.rs`, `sensor.volvo_car_settings`, *Car data*, and `[choice] changed: ...` in the log). The names of
  the functions are from the list that 0.9.8 made in a car. None had been called before, and none is known to follow the car at once. Only `Get` functions are called. The profile is a
  number: its name is not read. Should one of them end the app, all of them are left out after the second time (`choice-tries.txt`), and the tyres and the temperature are still read.
* Buttons for Home Assistant (`src/buttons.rs`), from lines in `CarToHa.txt`. Each tap is one `POST /api/services/...`, on a connection of its own, and never sent a second time, but for
  a connection that the unit's firewall has refused, when nothing went out. The log has the number of the button, not its name or its entity.

## New in 0.9.10

Tried with 0.9.9 in a car, parked:

* The fan (0 to 5) and the driver's seat heating (0 to 3) follow the car within two seconds. They are now `sensor.volvo_fan` and `sensor.volvo_seat_heat_driver`.
* Byte 12 of the 14 is 2 while the climate works, and 1 when it is off or a door has been open for about five seconds. It looked like the engine at first, but is not. It is now
  `binary_sensor.volvo_climate`.
* Bytes 10 and 11 are zero while the climate is off, and for some seconds after it has come on. 0.9.9 sent that as 0.0 degrees. Now the air is told only when the climate has worked for
  ten seconds and the fan is not off.
* No change in any of the 40 numbers: Start/Stop off and on, the interior light, the front passenger's seat heating. `air_conditioning` stayed 1 with the climate off, and `auto_climate` always.

## New in 0.9.11

* Two tests that write (`src/trial.rs`), the first of this app: `SetFanLevelFrontSetting` and `SetTempDriver` of `APS_UserDataEditor` in `AppSettingLib.dll`. The object is made, asked to
  set one number, and unmade. `VehicleFunction.exe` uses the same functions; for the temperature nothing was found there that sends it on to the car, so it may well be only what is stored.
  Nothing else is set: no command goes to the car's other computers, and the function that seems to store the settings for good (`SetSaveSetgToMemPrmnt`) is not called.
* The lines `[trial] ...` in the log have the number before, each change of it with the time, and the air from the vents before and after. Untried in a car as yet.

## Finding the gear

Most of this can be read in `sensor.volvo_log` and `sensor.volvo_car_values` too. With a stick: parked, with it plugged in, and the car online. The server is `https://` and its name, or on the Wi-Fi at home its
address in numbers, such as `192.168.1.10`: names like `homeassistant.local` are not found.

Write `CarToHa.txt` on a PC, with the lines `server = https://...` and `token = ...`, and put it at the top of the stick, not into a folder. Delete it from the stick
after the test: the token in it is like a password. While it is there, it replaces what was entered by hand at each start.

1. Open the app. The part *Home Assistant* says whether it was set up from the stick. *Car data* says where the readings come from.
   In *Home Assistant*, the button *Test* tries the server and the token that stand there, and says what is wrong. It changes nothing in Home Assistant.
2. With a foot on the brake, stay for ten seconds each in P, R, N and D.
3. Wait half a minute. The log is copied to the stick as `CarToHa.log`, every ten seconds in the first five minutes, and that
   of the run before as `CarToHa-before.log`. The three runs before that follow within a minute, as `CarToHa-before2.log` to `4`.
   Each line begins with the time by the unit's clock, in UTC.

| In the log | means |
|---|---|
| `[car] has ...`, `[car] misses ...` | what this unit's library has |
| `[car] signals: N bytes and M, a 3.2 has 40 and 14` | whether the data has the same size |
| `[car] changed car=... extra=...` | the raw bytes, each time they change. Those that change with the lever are the gear |
| `[car] fix=... kmh=... deg=...` | what comes with each position, and the speed and heading worked out from it |
| `[more] ...=...` | what the car's other read-only functions give, each time it changes (`src/more.rs`) |
| `[choice] changed: ...` | what the driver has set, by name, with the number before and after |
| `[ui] stood still for ... ms` | the app was held, as when another one is open |
| `[car] asked for the position: 1 1`, `position` | the position works |
| `Connect(10013)` | the unit's firewall refused. `way 1` to `way 3` say what was tried then |
| `Resolve(...)` | the car is offline, or the name is wrong |
| `Tls(54)` | the certificate is out of date, or the car's clock is wrong; 56 it is for another name, 62 it is from an unknown authority |
| `[ha] published` | it has reached Home Assistant |

The log has the time of each reading, but neither the position, the token nor the address of Home Assistant.
