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

## Finding the gear

Parked, with a USB stick plugged in, and the car online. The server is `https://` and its name, or on the Wi-Fi at home its
address in numbers, such as `192.168.1.10`: names like `homeassistant.local` are not found.

Write `CarToHa.txt` on a PC, with the lines `server = https://...` and `token = ...`, and put it at the top of the stick, not into a folder. Delete it from the stick
after the test: the token in it is like a password. While it is there, it replaces what was entered by hand at each start.

1. Open the app. The card *Home Assistant* says whether it was set up from the stick. *Full screen* says where the readings come from.
   The button *Test* tries the server and the token that stand there, and says what is wrong. It changes nothing in Home Assistant.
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
| `[ui] stood still for ... ms` | the app was held, as when another one is open |
| `[car] asked for the position: 1 1`, `position` | the position works |
| `Connect(10013)` | the unit's firewall refused. `way 1` to `way 3` say what was tried then |
| `Resolve(...)` | the car is offline, or the name is wrong |
| `Tls(54)` | the certificate is out of date, or the car's clock is wrong; 56 it is for another name, 62 it is from an unknown authority |
| `[ha] published` | it has reached Home Assistant |

The log has the time of each reading, but neither the position, the token nor the address of Home Assistant.
