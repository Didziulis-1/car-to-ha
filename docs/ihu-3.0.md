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
* The lines `[trial] ...` in the log have the number before, each change of it with the time, and the air from the vents before and after.
* Tried in a car on 30 December 2026, twice each: the stored number changed within a tenth of a second (3 to 4, and 8 to 9), stayed until it was set back, and nothing changed in the
  climate. So these `Set` functions only store. Nothing in the car can be set this way.

## New in 0.9.12

* A lighter version. The program is a quarter smaller: fewer sizes of letters are built in.
* Gone are the test buttons (`src/trial.rs`), the search for names in the unit's files (`src/find.rs`, `CarToHa-files.txt`) and the car's other read-only functions (the `src/more.rs` of before,
  `CarToHa-names.txt`): 18 of the 19 gave nothing but zeros at every start. So the app no longer looks around in the unit.
* What the driver has set is asked for 20 seconds after the first reading of the car.
* A position without any change in the car's bytes is in the log only once every ten seconds. Home Assistant gets as many as before.
* The tyres have the names of their wheels: 1 front left, 2 front right, 3 rear left, 4 rear right. `VehicleFunction.exe` keeps them under these names, and `QtArbiter.exe` asks for them in this order.
* The oil level (`src/oil.rs`, `sensor.volvo_oil_level`, `[oil] ...` in the log), untried in a car. It is message AF8B of those that the car sends to the unit's programs: one byte, twice the per cent,
  and the unit shows no more than 120. This was read out of a 3.0's `VehicleFunction.exe`. No library keeps it, so the app listens for it with an `NSubCpuEventCallback` of `NDeviceLib.dll`, as that
  program does. It sends nothing and asks for nothing. Whether the messages reach this app, and when the car sends this one, is what the test is to show. If three starts bring nothing within five
  minutes, or the app ends, it is left out (`oil-tries.txt`).
* Four more things that `QtVictoriaIF.dll` can be asked for (`src/probe.rs`, `[unit] ...` in the log), untried in a car. They are asked for from 30 seconds after the first reading, five seconds
  apart. One during which the app ended at three starts is left out (`unit-tries.txt`), the others stay:
  * The power mode: `QVICIFCarSignal::RequestPowerModeStatus`, answered in function 3 of the callback. 0, 1 or 3.
  * The movement sensor: `QVICIFSensor::RequestLocDiagInfo(true)`, function 1: yaw, roll, pitch. The unit's `qtsensors_victoria.dll` gives them to programs as a gyroscope, so they are likely
    rates of turning and do not tell whether the car stands level. That is why the oil level does not go by them; they and the power mode are only kept beside each reading.
  * The arrival: `QVICIFCarStat::RequestDestinationInfomation`, function 2, a struct of 56 bytes: result, year, month, day, hour, minute, second, hours and minutes left, distance (a double at 0x28)
    and its unit (0x30).
  * The mileage: `RequestNotificationSetCarStat(1)`. `QtArbiter.exe` sends direction, speed, mileage and the place, but the library's callback leaves the mileage out. So the app takes it where the
    library's receiver gets the message, by giving that object a copy of its table of functions, in the app's own memory. Only with the very library of which this is known; else there is none.
* 149 other messages of the car (`src/signals.rs`, `[msg] ...` in the log, no more than 40 lines for each, of the climate, the seats, the parking brake, the trailer and the drive mode 200), heard by the same listener as the oil level and untried in a car. The names are those of the
  handlers in `VehicleFunction.exe` of a 3.0; 47 are from the message list of a 3.2 in [sensus-apps](https://github.com/Enzo-Amorim/sensus-apps) (MIT). The first eight bytes of the last one are kept.
  `sensor.volvo_car_messages` is sent once a minute at most. Message DB82, the VIN, is not kept, logged or sent; nor are the messages that only say that another one is missing.
  Read out of the 3.0's programs: AE99 and AE9A are 0 or 1, not litres; A985 is a speed, high byte first, a step 0.00391, likely m/s; AD93 is the state of the lock, 0 to 3 (3 perhaps locked), and likely what caused it, 0 to 8;
  AE86 to AE89 are the pressure of a tyre and a state, 0 to 3, with which 3 the pressure is not taken; B094 to B096 are 0 to 31, or 255 for none; A895 is 0 to 3;
  A880, the windscreen's defroster, and A896, CleanZone, are 0 to 2; A886 and A88B, those of the rear window and the mirrors, and A891, the parking climate, 0 or 1; AE92 is 0 to 7, likely the drive mode;
  A984, ESC Sport, is 0 to 4. No command that sets the drive mode was found.
* The rest of what `AppSettingLib.dll` gives as a number (`src/more.rs`, `[more] ...` in the log), untried in a car: 161 Get functions of `APS_UserDataSetting`, once a minute, and then, once, 137 of
  `APS_SharedMemoryCarConfigGetter`, asked of an `APS_SystemSetting` as `QtVictoriaIF.dll` does it. They come after the 40 have gone well. Either is left out if the app ended during it at two starts
  (`more-tries.txt`, `equipment-tries.txt`). Those that give a text or a struct are left out: profile names, accounts, the VIN, paths.
* A test that sends (`src/voltage.rs`, `[volt] ...` in the log), untried in a car: the button *Read battery voltage (test)*. `Diag.exe` of a 3.0 has the second processor measure with the command D303, through
  `NSubCpuSystem::SendCmd` of `NDeviceLib.dll`: 10 00 begins the one measurement and 10 01 ends it, 09 00 and 09 01 the other. The answer is message D384, the same first byte and then tenths of a volt; 255
  is none. With other first bytes the same command does other things, so `host/victoria.cpp` sends no others with it. Each is ended after its answer, after five seconds, or when the car begins to move.
  That the app itself is closed by the unit within these seconds is the one case in which a measurement is not ended.
* A second one (`src/rear.rs`, `[rear] ...` in the log), untried in a car: the button *Rear window heating (test)*. `VehicleFunction.exe` of a 3.0 answers the message A885, the car's own button, by sending A80A
  with 1 or 0, and takes A886 as the answer. The app sends 1 and, 15 seconds later or when the car moves, 0. The unit's program has not asked for it, so it does not switch it off after its usual time: the app has to.
* Known and left out: the way ahead and the route, whose structs are not known well enough and hold the destination; whether the sound is muted; the versions of the unit's programs; the last sources.
* While the app is on the screen, it looks ten times a second at how the buttons are to look, not fifty times, and at once after a tap.

## New in 0.9.14

* The unit hands each message of the car only to the programs in a fixed list in its ROM (`NHandlerInfo::info_table` in `NSystemInfoLib.dll`, which `NEventWatcher.exe` goes by), and this app is not in it. So the
  listeners of 0.9.12 and 0.9.13 could not hear anything. Gone are the messages (`src/signals.rs`) with all that was made of them, and the voltage test (`src/voltage.rs`), whose answer goes to `Diag.exe`.
* The oil level and the warning of little fuel (`src/oil.rs`, `[oil] ...` in the log), untried in a car: `VehicleFunction.exe` gets both and keeps them in a table of whole numbers in its memory. A pointer at
  0xDBFDC leads to it, 0 until it is made. Number 0x70 is the oil in per cent (-1 before it came; the byte of message AF8B, halved, and 120 at most, which is also what becomes of 255, none), 0x6A the
  warning, 0 or 1. Number 0x69, the "fuel level", is only 0 or 1 too. Once a minute the app looks at the two with `ReadProcessMemory`. It writes nothing there.
* Before each look, ten words of that program's code are compared, among them the address of the pointer. Another version, or the same at another place, is left alone. If the app ends during the first look at
  three starts, it is left out (`vehicle-tries.txt`).
* The days and the distance until the service (`src/service.rs`, `[service] ...` in the log), untried in a car, the same way (`src/peek.rs` does it for both): messages DB87 and DB88 go to `Telematics.exe`, which
  keeps them in its `BookingList` at 0x30 and 0x34, whole numbers with a sign, 0 at first. The way there: the pointer at 0x1A540C to `UITelematicsService`, 0x14 to `DataManagerTelem`, 0x2C to
  `ConnectedServiceBooking`, 0x2CC to `BookingList`. The steps 0x14 and 0x2C are worked out from how they are used, so each object has to begin with the address that its class has; if not, nothing is taken.
  It has its own count of tries (`service-tries.txt`), so if the one is left out, the other stays.
* Asking that program, or `Diag.exe`, by the queue `UI_FUNCDB_QUEUE_FUNCTION_nn` is left out on purpose: it is made for one client, `HMIManager.exe`, and a second one could make them hang.
* The test of the rear window's heating is blind now, as the answer, A886, does not come either: the driver looks at the lamp.
* Such a number needs no new version of the app any more: `src/list.rs` takes lines from Home Assistant, untried in a car. See below.
* The full screen has three pages, Buttons, Car and Settings. A short drag no longer throws a page to its end when the unit is busy.

## New in 0.9.15

* Tests that send (`src/controls.rs`, `[control] ...` in the log), in place of the one for the rear window, which was tried in a car on 31 December 2026: it went on, and off after 15 seconds. The others are
  untried. Their commands were read out of `VehicleFunction.exe` of a 3.0, which asks what the car has just before it sends some of them:

  | What | Command | Bytes |
  |---|---|---|
  | rear window, mirrors, windscreen, heating | A80A, A80B, A807 | 0 or 1. The second goes with the first; before the third it asks `GetHeatedWindscreen` |
  | seat heating | A804 | level 0 to 3, seat. 0 and 1 are the front ones (`GetHeatedFrontSeats`), most likely driver and passenger with the wheel on the left |
  | driver's temperature | A103 | 4 to 24 for 17 to 27 degrees, 0, side 0 |
  | fan | A105 | 0, 9 to 14 for level 0 to 6; with `GetHvacVariants` 6 other numbers, not used here |
  | where the air goes | A801 | from the sum of 1 floor, 2 vents, 4 windscreen, 0 for automatic: 7, 0, 1, 4, 2, 3, 5, 6 |
  | air conditioning; the greatest defrosting (then taken for the automatic climate) | A101; A806 | 0 or 1 |
  | recirculation | A802 | 2 for on, 0 for off |

* `host/victoria.cpp` makes these bytes itself and sends no others. Where the setting can be read, it is read before, to put it back, and after, to say whether it changed.
* Bytes 10 and 11 are how fast the air is blown, not how warm it is: they rise and fall gently after the fan is set higher or lower. `sensor.volvo_vent_air` has no unit any more.

## New in 0.9.16

Tried in a car on 31 December 2026: all of it works.

* The speed that comes with the navigation's mileage (`src/probe.rs`, `[unit] speed: ...` in the log). It came once for each start only, always 0. `QtArbiter.exe` keeps a list of the programs that want it, asks the
  navigation only for the first of them, and passes over one that asks again. So while the car drives, the app lets go of it (`RequestNotificationSetCarStat` with 0) and a second later asks anew (1), every ten
  seconds. It is a whole number of two bytes with a sign, not converted on its way; its unit is not known. If another program wants it as well, asking anew does nothing.
* Asking the navigation itself through `IPILib.dll`, as `AndroidAuto.exe` does, is left out on purpose: the queue of a listener holds one message, and if this app ended while it listens, the navigation would wait up
  to three seconds for each until the unit restarts.
* Text, voice and sound (`src/say.rs`, `[say] ...` in the log), by functions of `QtVictoriaIF.dll`: `QVICIFBuiltInDIM::RequestSetNowPlayingInfo`, `QVICIFBuiltInSpeech` (start with a language, read, end) and
  `QVICIFBuiltInSystemUI::RequestPlaySystemSound`, of which `QtArbiter.exe` takes the types 1 to 11. What was tested is in `say-test.txt`: one during which the app ended is left out in that version, and
  Home Assistant can use only what went well once. The text that was sent is never in the log, only how long it is.

## New in 0.9.17

What a drive and the tests in a car showed on 31 December 2026, and what came of it.

* The speed beside the navigation's mileage is in whole km/h and comes on its own during a drive, so it is the main speed now, and the position's stands in for it when none came for five seconds. The app lets go of it
  and asks anew only if none came for 30 seconds of a drive.
* These worked and are normal buttons now (`src/climate.rs`, `[climate] ...` in the log): A80A, A80B, A807, A105, A801 and A802. The unit's stored settings do not follow them, so the app remembers what it sent, until the
  car's own reading changes. The unit's program sends 0 for a heating when the car tells that it has ended; as the app does not hear that, it sends 0 itself after 10 minutes.
* A806 is **not** the automatic climate, as 0.9.15 and 0.9.16 had it, but the greatest defrosting: their test ended with it switched on. The app cannot send A806 with 1 any more. There is no one command for the automatic
  climate: the unit's program sends A801 with 7, A806 with 0, and what else is needed. The test *Automatic air* sends these two.
* A101, A103 and A804 did nothing that was noticed, although `VehicleFunction.exe` sends the very same bytes. So their tests last longer now, and change more.

### The list of more numbers

In Home Assistant, *Settings*, *Devices & services*, *Helpers*, *Create helper*, *Dropdown*, with the name `Car to HA list`. Its first option is `car-to-ha-list 1`, each further one is a line. The app asks for it when it
sends, at most every three minutes, and keeps the last good one for when Home Assistant is away. A changed list needs no restart of anything. What a line reads becomes `sensor.volvo_<name>`, and a row of the page Car.

    list_test | Test, days to service | d | telematics.exe | C5BC4=E59F3004 C5BC8=E5930000 C5BD0=1A540C B7F64=E5900014 1380C=E590302C 33334=E59032CC 309A8=E30D3B87 26870=E5801030 | 1A540C:160014 > 14:120824 > 2C:131544 > 2CC:12C7CC > 30 | i32 not0

The parts: name, title, unit (`-` for none), program, words of its code that have to be the same (three at least), the steps to the number (after the colon the class of what is there), and the kind of number:
`u8` to `i32`, then if wanted a factor (`x0.5`) and values that mean nothing (`not0`). All places and words are hexadecimal.

It can only read, one number a line, 16 lines at most, out of the six programs that `src/list.rs` names. It cannot run anything or send anything to the car. If the app ends at a line's first look at three
starts, only that line is left out (`list-tries.txt`), until it is changed. In the log: `[list] ...`.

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
| `[car] fix=... kmh=... deg=...` | what comes with a position, and the speed and heading worked out from it. Alone at most every ten seconds |
| `[choice] changed: ...` | what the driver has set, by name, with the number before and after |
| `[ui] stood still for ... ms` | the app was held, as when another one is open |
| `[car] asked for the position: 1 1`, `position` | the position works |
| `Connect(10013)` | the unit's firewall refused. `way 1` to `way 3` say what was tried then |
| `Resolve(...)` | the car is offline, or the name is wrong |
| `Tls(54)` | the certificate is out of date, or the car's clock is wrong; 56 it is for another name, 62 it is from an unknown authority |
| `[ha] published` | it has reached Home Assistant |

The log has the time of each reading, but neither the position, the token nor the address of Home Assistant.
