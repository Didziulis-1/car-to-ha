# Victoria telemetry API (QtVictoriaIF.dll)

How the Sensus IHU 3.2 exposes vehicle telemetry to apps, reverse-engineered from
`QtVictoriaIF.dll` (the Volvo "Victoria" vehicle-interface library) with Ghidra/pyghidra.

- Binary: `APL/QtVictoriaIF.dll`, PE32 WinCE 7 ARMv4T, image base `0x10000000`
  (p2 A-bank copy, MD5 `4d706faf…`). Annotations saved in `ghidra/IHU-3.2.gpr`.
- Exports: `repos/Sensus/def/QtVictoriaIF.def` (the mangled public API).
- Addresses below are image-relative (`0x10000000` base) as Ghidra shows them.

> Field **offsets and the API/ABI are verified statically.** Individual field **semantics**
> (which GNSS word is speed vs heading, which CarSignal field is the gear) are best-effort and
> marked *(confirm on-car)* — the producing process (not this DLL) defines them, and the host
> logs raw bytes so they can be pinned while driving. See [bring-up](#on-car-bring-up).

## Architecture

Every domain (CarSignal, Location, Sensor, CarStat, …) follows the same shape:

```
QVICIFxxx           (public singleton, GetInstance/Initialize)   this+4 -> ComManager
  QVICIFxxxComManager   holds the user callback at +8, owns a Receiver at +4
  QVICIFxxxReceiver     registered in the global QVICIFEventReceiver singleton
QVICIFSharedMemoryDataManager  (singleton) maps a named shared-memory block that the
                               server process fills; sync getters read it under a mutex
QVICIFEventReceiver   (singleton, qexec IPC) routes incoming events to each domain receiver
```

Two ways data reaches an app:

1. **Synchronous shared memory** — `GetInfo()`-style calls read a snapshot the server keeps in
   shared memory, under a named `NProcSyncObject` mutex. Used by **CarSignal**. Just poll it.
2. **Async callback** — `SetOnEventCallback(cb)` + a `Request…()` that sends a qexec message; the
   reply is routed `QVICIFEventReceiver → QVICIFxxxReceiver → ComManager → cb->vtable[1]`. Used by
   **Location (GNSS)** and **Sensor**.

Key functions (renamed in the project):

| addr | name | role |
|---|---|---|
| `0x10011368` | `Victoria_SharedMemoryDataManager_instance` | the shared-memory data store singleton |
| `0x10015728` | `Victoria_EventReceiver_instance` | global qexec event router singleton |
| `0x1002fca4` | `QVICIFCarSignal::GetInfo` | sync read of `QVICIF_CarSignal_Info` |
| `0x10030168` | `QVICIFCarSignal::GetInfoExtension` | sync read of `..._Extension` (doors) |
| `0x1004b758` | `Victoria_SharedMem_getCarSignalInfo` | copies 40B from `region+0x2f0` under mutex |
| `0x1004c760` | `Victoria_SharedMem_getCarSignalInfoExt` | copies 14B from `region+0x318` under mutex |
| `0x10048154` | `QVICIFLocation::RequestGNSSData` | ask for GNSS (bool = one-shot/stream) |
| `0x10048034` | `QVICIFLocation::SetOnEventCallback` | register the GNSS callback |
| `0x10026374` | `Victoria_EventReceiver_onGnssEvent` | qexec GNSS event unpack |
| `0x100484b8` | `Victoria_LocationReceiver_handleGnss` | builds the 24B GNSS struct |
| `0x10048384` | `Victoria_LocationComManager_notifyGnssCallback` | calls `cb->vtable[1]` |

## CarSignal — `QVICIF_CarSignal_Info` (40 bytes)

Read synchronously: `QVICIFCarSignal::GetInstance()->Initialize(); auto i = GetInfo();`. No callback
needed — the host polls it each tick. `GetInfo` zero/defaults the struct then `memcpy`s 0x28 bytes
from `sharedRegion+0x2f0` under a named mutex.

| off | type | default | note *(confirm on-car)* |
|---|---|---|---|
| 0  | u32 | 0 | 3-state status/validity enum (decoder maps 0/1→1/2, else 0) |
| 4  | s8  | 0 | signed byte signal |
| 5  | u8  | 0 | byte signal (one of a 4-byte group written together with 6/7/8) |
| 6  | u8  | 0 | byte signal |
| 7  | u8  | 0 | byte signal |
| 8  | u8  | 0 | byte signal |
| 12 | u32 | 4 | enum (4 = "invalid/unknown" sentinel) — gear candidate |
| 16 | u32 | 2 | enum (2 = default) |
| 20 | u32 | 2 | enum (2 = default) |
| 24 | u32 | 0 | value |
| 28 | u32 | 0 | value — vehicle-speed candidate |
| 32 | u32 | 0 | value |
| 36 | u32 | 0 | value |

`QVICIF_CarSignal_Info_Extension` (14 bytes, `region+0x318`) carries door states
(`QVICIF_CarSignal_Info_Extension_Door`). `..._TirePressure` is a separate struct.

The per-field decoders that write the shared block are
`Victoria_CarSignalReceiver_*` (e.g. `0x10030e34`, `0x10030f3c`, `0x10031024`); each handles one
qexec signal message and updates one field, so values arrive incrementally.

## Location / GNSS — `QVICIF_GNSS_Info` (24 bytes) + satellites

Callback-based. Sequence:

```cpp
auto* loc = QVICIFLocation::GetInstance();
loc->Initialize();
loc->SetOnEventCallback(myCallback);     // subclass of AbstractQVICIFLocationCallback
loc->RequestGNSSData(true);              // true => request; stream follows
```

The callback is **vtable slot 1** of `AbstractQVICIFLocationCallback` (offset `+4`; slot 0 is the
virtual destructor, slot 1 is a pure-virtual the subclass must override). Invoked by
`notifyGnssCallback` as:

```
cb->slot1(w0, w1, w2, w3, w4, w5, SatInfo* sats, int nSats)
```

where `w0..w5` are the 24-byte `QVICIF_GNSS_Info` passed **by value** (6 words). i.e. in C++ the
override is `virtual void onGnss(QVICIF_GNSS_Info gnss, SatInfo* sats, int n)`.

`QVICIF_GNSS_Info` layout (from the field copies in `handleGnss`):

| off | type | note *(confirm on-car)* |
|---|---|---|
| 0  | u32 | **latitude** (scaled int) |
| 4  | u32 | **longitude** (scaled int) |
| 8  | u16 | altitude / speed candidate |
| 10 | u16 | speed / heading candidate |
| 12 | u16 | heading candidate |
| 14 | u8  | fix type / quality |
| 15 | u8  | |
| 16 | u8  | |
| 17 | u8  | |
| 18 | u8  | |
| 19 | u8  | |
| 20 | u8  | #satellites candidate |
| 21 | u8  | |

`SatInfo` (satellites-in-view) = 6-byte records: `{u8 used, u8 prn, u16 snr/azimuth, u8 elevation}`.

Lat/lon as the first two u32 is a strong, standard inference; the three u16 and the byte fields
(altitude / ground speed / course-over-ground / fix quality / satellite count) need one on-car
capture to assign and to find the lat/lon scale factor.

## Sensor — heading / gyro

`QVICIFSensor` is the same callback shape (`GetInstance`/`Initialize`/`SetOnEventCallback`/
`RequestLocDiagInfo`); its receiver sits at `EventReceiver+0x1c` (handlers log `0x212xx`). Not needed
for v1 if course-over-ground from GNSS is enough for a compass; documented for later.

## On-car bring-up

The host (`host/victoria.cpp`) exposes the **raw** `GetInfo`/`GetInfoExtension` bytes and the raw
GNSS callback words to Rust, and the app can show/log them. To pin semantics:

1. Park, open the app, read the CarSignal bytes while moving the shifter P→R→N→D — the field that
   changes is the gear; note the value per position.
2. Drive slowly — the field that tracks speed is vehicle speed; derive the scale.
3. For GNSS, compare `w0/w1` against a known lat/lon to get the scale, and watch `w2..w5` vs a phone
   GPS for speed/heading/altitude/fix.

Record findings back into this file and `host/victoria.h`.

## Feasibility risk

Whether a third-party Homebrew app may attach to the Victoria shared memory / qexec bus (it may be
restricted to HMI processes) is **unverified** — provable only on the unit. The simulator path uses a
Rust fake source so the rest of the app builds and tests regardless.
