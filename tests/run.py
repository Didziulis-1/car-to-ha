#!/usr/bin/env python3
"""Runs the built package in sim/ihu-tile-sim.py, several scenes at a time.

  run.py package-folder/ output-folder/

This shows that the program works against stand-ins for Qt and the HMI. It does not show that a car
accepts it, nor that it reaches a real Home Assistant. The car's library is a stand-in too, made from what was read
out of a 3.2's: what a 3.0's does is not known."""
import datetime
import json
import re
import shlex
import shutil
import struct
import subprocess
import sys
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, rsa
from cryptography.x509.name import _ASN1Type
from cryptography.x509.oid import NameOID
from PIL import Image, ImageChops, ImageStat

pkg, out = Path(sys.argv[1]), Path(sys.argv[2])
SIM = Path(__file__).resolve().parents[1] / 'sim/ihu-tile-sim.py'
SDK = Path(__file__).resolve().parents[1] / 'sdk'   # vendored OpenIHU SDK (the sim defaults to OpenIHU/sdk)


def record(data: bytes, number: int = 1) -> bytes:
    """Wrap bytes as one of the app's saved records (see src/unit.rs)."""
    head = struct.pack('<II', number, len(data))
    return b'IHU1' + head + struct.pack('<I', zlib.crc32(head + data)) + data


# a saved Home Assistant config with publishing OFF, so the settings screen loads it but no network
# call is attempted.
HA_OFF = record(b'192.168.1.50\n8123\nTESTTOKEN123\nvolvo\n0')
# publishing ON, at a loopback IP (so no DNS); the sim's WS2 loopback answers HTTP 200.
HA_ON = record(b'127.0.0.1\n8123\nTESTTOKEN123\nvolvo\n1')
HA_NO_LOG = record(b'127.0.0.1\n8123\nTESTTOKEN123\nvolvo\n1\n0')      # these have the sixth line, new in 0.9.4

RUN_BEFORE = b'the run before'
VERSION = re.search(r'VersionName *= *(\S+)', (Path(__file__).resolve().parents[1] / 'app.conf').read_text())[1].encode()
HA_LONG = record(b'192.168.1.50\n8123\n' + b'eyJhbGciOi.' * 16 + b'\nvolvo\n0')
HA_TLS = record(b'https://ha.example.org\n443\nTESTTOKEN123\nvolvo\n0')
BUTTONS_TAB, CAR_TAB, HA_TAB = '134,873', '384,873', '633,873'      # the bar, which changes the page
TEST, SAVE, LOG = '540,665', '655,665', '80,665'         # on the page Settings
EYE, TOKEN, DONE = '669,531', '300,531', '685,874'
BUTTONS = record(b'button=Gate|cover.gate|cover.toggle|ask\nbutton=\xc5\xa0viesa|light.hall|light.toggle\nbutton=Heating|climate.house|climate.turn_on\nbutton=Evening|scene.evening|scene.turn_on\n')
GATE, LIGHT, TILE_LIGHT = '200,246', '560,246', '380,725'
OPEN_HA, OPEN_CAR = f'--tap 1,{HA_TAB}', f'--tap 1,{CAR_TAB}'
# The page Buttons while there are none for Home Assistant (ui/main.slint): below that card "Climate", "Text, voice and sound" and "Test in the car".
# All are the middle of a button on the screen, with the page at its top. A row is 68 of the page's pixels, 95 on the screen, and from the
# last row of a card to the first of the next it is NEXT_CARD. A finger that goes up by 600 brings the page to its end, which is GONE further up.
COLUMNS, ROW, NEXT_CARD = (150, 376, 602), 95, 254
FIRST_CLIMATE = 450
FIRST_SAY = FIRST_CLIMATE + 2 * ROW + NEXT_CARD
FIRST_TEST = FIRST_SAY + NEXT_CARD
GONE = FIRST_TEST + ROW - 740                            # the last row ends up there: measured in a picture
def to_end(t): return f'--drag {t},300,800,300,200'
def climate_at(i): return f'{COLUMNS[i % 3]},{FIRST_CLIMATE + ROW * (i // 3)}'                        # with the page at its top
def say_at(i): return f'{COLUMNS[i]},{FIRST_SAY - GONE}'                                              # these two always after to_end
def test_at(i): return f'{COLUMNS[i % 3]},{FIRST_TEST + ROW * (i // 3) - GONE}'
def twice(t, where): return f'--tap {t},{where} --tap {t + 1},{where}'                                # the first asks, the second begins
# src/climate.rs, one tap each, and src/controls.rs, which needs two: in the order of the screen
CL_REAR, CL_MIRRORS, CL_WINDSCREEN, CL_LESS, CL_MORE, CL_RECIRCULATION, CL_FLOOR, CL_VENTS, CL_TO_WINDSCREEN = map(climate_at, range(9))
SEAT, PASSENGER, TEMPERATURE, CONDITIONING, AUTO = range(5)
SEAT_ON, SEAT_OFF = 'A804 0301', 'A804 0001'              # the passenger's, whose reading there is none of
HA_LAN = record(b'192.168.1.50\n8123\nTESTTOKEN123\nvolvo\n1')
OLD_TRIP = record(b'12345 1200 1798316203 1798316203')     # it ended five hours before the time that the stand-in gives
HERE = '--car 51.4779,-0.0015'                          # a stand-in for the car's library (Greenwich)
OUT = {'UH1/CarToHa.txt': b'server = ha.example.org\r\ntoken = NEWTOKEN.a-b_c\r\n'}
DEMO = {'demo.txt': b''}
_sim = (Path(__file__).resolve().parents[1] / 'sim/ihu-tile-sim.py').read_text()
_lists = {}
_says = {}
exec(re.search(r'^SAY_FIRST = .*?\.items\(\)\}$', _sim, re.M | re.S)[0], _says)
GOES = int(re.search(r'^SPEECH_GOES = (\d)', _sim, re.M)[1])                          # what the library says to a start of speech when it goes
SAY_BAD = [name for name in _says['SAY_ANSWERS'] if name != 'controls']
exec(re.search(r'^SERVICE = .*?^LISTS = .*?\}$', _sim, re.M | re.S)[0], _lists)
LIST = record('\n'.join(_lists['LISTS']['good'] + ['end']).encode())
LIST_TRIES = VERSION + b'\n' + b''.join(b'%08X 3\n' % zlib.crc32(ln.encode()) for ln in _lists['LISTS']['good'][1:3])
OUT_ON = {'ha.a': record(b'https://ha.example.org\n443\nTESTTOKEN123\nvolvo\n1')}
HA_NAME = record(b'homeassistant.local\n8123\nTESTTOKEN123\nvolvo\n1')
address = lambda name, *ips: record(struct.pack('<5I', zlib.crc32(name), *ips, *[0] * (4 - len(ips))))
KNOWN = address(b'ha.example.org', 0xCB007101, 0xCB007102)
KNOWN_HOME = address(b'homeassistant.local', 0xC0A80132)
# a long log of a run before: with what is left out, with what JSON must not have as it is, and with no end to its last line
LONG_LOG = b''.join(b'06:00:00 [x] line %d\r\n06:00:00 [car] fix=00\r\n06:00:00 [ha] sending\r\n' % i for i in range(900)) + b'06:00:01 [x] "a\\b" \xff\r\n06:00:02 [x] it ends he'
# the driver display, a message read aloud, a short sound (src/say.rs). `say-test.txt` has a letter for each: - never tried, r under way, w went well
SAY_TEXT, SAY_MESSAGE, SAY_SOUND = (say_at(i) for i in range(3))
SAYS = f'{HERE} --says --state 0.3,4'
SAY_TAPS = f'{SAYS} {to_end(5)}'
WELL = {'ha.a': HA_ON, 'say-test.txt': VERSION + b' www'}
MADE = 'QVICIFBuilt'                                     # the library's objects are made at the first use only
SPOKEN = ['sim: speech', 'sim: now playing', 'sim: sound']
KEY, KEY_2 = (f'2026-12-31T09:0{n}:00.123456+00:00' for n in range(2))
LONG_TEXT, LONG_MESSAGE = 'Longtext' + 'x' * 54, 'Longtext' + 'y' * 191       # 62 and 199 bytes: a letter of two bytes does not fit behind them
# none of what was said may be in the app's log, nor in what it tells Home Assistant
SAID = 'Car to HA test', 'This is a test from', 'Hello from', 'Dinner is', 'Longtext', 'Ring the', 'Ring\x07', 'Astray'
GPS = '/api/states/device_tracker.volvo_gps '
LATE = 'sensor.volvo_gps_late HTTP'
def sent(*what): return [f'sim: sent to the car {w}' for w in what]
# what is set in the car, as its own buttons do it, from T on
def air(floor, vents, windscreen, t=0): return f'--choose {t},GetAirDistFloorSetting,{floor} --choose {t},GetAirDistVentSetting,{vents} --choose {t},GetAirDistDefrostSetting,{windscreen}'
def fan(n, t=0): return f'--choose {t},GetFanLevelFrontSetting,{n}'
def recirculation(n, t=0): return f'--choose {t},GetManualRecircSetting,{n}'
SENDS = f'{HERE} --sender --state 0.3,4'
KNOWS = f'{HERE} --sender --settings --state 0.3,4'         # what is set can be read after half a minute
UNIT = f'{HERE} --unit 3,83123,41.5'                        # the mileage is asked for after 45 s, and then it comes with a speed




# name -> (simulator arguments, texts that must be in its output, {file: bytes} to pre-seed, texts that must not be there)
SCENES = {
    'tile': ('--state 0.3,3 --shot 1.5,a.png --tap 2,380,783 --shot 3.5,b.png --state 4,3 --state 4.6,2 --exit-after 5.2',
             ['asking for full screen', 'state 4', 'hidden', "tile text 'Car to HA'"], DEMO),
    'full': ('--state 0.3,4 --shot 1.5,a.png --exit-after 7', ['first frame', 'state 4', 'source: Demo'], DEMO),
    'settings': (f'--state 0.3,4 {OPEN_HA} --shot 3.4,a.png --exit-after 7', ['settings loaded'], {'ha.a': HA_OFF, **DEMO}),
    # from page to page, also with one moved and after the keyboard: then the first is as at the start
    'parts': (f'--state 0.3,4 --shot 3.7,a.png --tap 4,{CAR_TAB} --shot 5,b.png --drag 5.3,300,600,300,560 --tap 6.8,{BUTTONS_TAB} --shot 7.8,c.png '
              f'--tap 8,{HA_TAB} --tap 8.8,{TOKEN} --shot 9.8,d.png --tap 10.1,{DONE} --tap 10.8,{BUTTONS_TAB} --shot 11.8,e.png --exit-after 12.5', [], {'ha.a': HA_OFF, **DEMO}),
    # a finger that goes up by 60 pixels, evenly, and with the last touches in a burst: the page goes as far, not to its end
    'scroll': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 3,a.png --stroke 4,380,700,20,-15,20,-15,20,-15,20,-15 --shot 6.5,b.png --exit-after 7', [], {'ha.a': HA_OFF}),
    'scroll-burst': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 3,a.png --stroke 4,380,700,20,-15,60,-15,2,-15,2,-15 --shot 6.5,b.png --exit-after 7', [], {'ha.a': HA_OFF}),
    'scroll-late': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 3,a.png --stroke 4,380,700,60,-20,3,-40 --shot 6.5,b.png --exit-after 7', [], {'ha.a': HA_OFF}),
    'eye': (f'--state 0.3,4 --tap 3,{HA_TAB} --shot 4,a.png --tap 4.5,{EYE} --shot 5.5,b.png --tap 6,{EYE} --shot 7,c.png --exit-after 11', [], {'ha.a': HA_LONG, **DEMO}),
    'eye-typing': (f'--state 0.3,4 --tap 3,{HA_TAB} --tap 4,{TOKEN} --shot 5,a.png --tap 5.5,{EYE} --shot 7,b.png --exit-after 11.5', [], {'ha.a': HA_LONG, **DEMO}),
    'keyboard': (f'--state 0.3,4 --tap 3,{HA_TAB} --shot 4,a.png --tap 4.2,{TOKEN} --shot 5.2,b.png --drag 5.5,300,585,300,325 --shot 7,c.png --exit-after 11.5', [], {'ha.a': HA_LONG, **DEMO}),
    # publishing is off in these, so that whatever is sent comes from the test
    'test': (f'--state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --shot 3.5,a.png --exit-after 8', ['sent GET /api/ HTTP', 'sent POST /api/template', 'test: It works'], {'ha.a': HA_OFF, **DEMO}, ['/api/states']),
    'test-token': (f'--http 401 --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 8', ['does not accept this token'], {'ha.a': HA_OFF, **DEMO}, ['/api/template']),
    'test-not-admin': (f'--not-admin --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --shot 3.5,a.png --exit-after 8', ['not an administrator'], {'ha.a': HA_OFF, **DEMO}, ['It works']),
    'test-other': (f'--other-server --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 8', ['it is not Home Assistant'], {'ha.a': HA_OFF, **DEMO}, ['/api/template']),
    'test-offline': (f'--net-error 10060 --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 8', ['test: Failed: no good answer (10060)'], {'ha.a': HA_OFF, **DEMO}),
    'test-firewall': (f'--firewall 3 --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 14', ['way 3', 'test: It works'], {'ha.a': HA_OFF, **DEMO}),
    'test-https': (f'--tls good.pem --state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 14', ['secure connection', 'test: It works'], {'ha.a': HA_TLS, **DEMO}, ['/api/states']),
    'test-empty': (f'--state 0.3,4 {OPEN_HA} --tap 1.5,{TEST} --exit-after 6', [], DEMO, ['sim: sent', '[ha] testing']),
    'publish': ('--state 0.3,3 --exit-after 4', ['[ha] published'], {'ha.a': HA_ON, **DEMO}),
    'a15': (f'{HERE} --cpu a15 --state 0.3,4 --exit-after 2.5', ['first frame', 'source: Car'], None),
    'no-hmi': ('--without iviextension.dll --exit-after 3', ['IVIExtension.dll: error', 'first frame'], None),
    'idle': ('--state 0.3,3 --exit-after 14', [], DEMO),
    'runs': ('--state 0.3,3 --exit-after 42', [], {**DEMO, 'run.txt': b'1', **{f'run-{n}.log': b'run %d' % n for n in range(5)}}),
    # the car's library, on the processor of an IHU 3.0
    'car': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 3.4,a.png --exit-after 14',
            ['source: Car', 'signals: 40 bytes and 14', '[car] changed', 'kmh=0.0 deg=-1', GPS, '"latitude":51.477900,"longitude":-0.001500', 'volvo_speed', '"state":0,', '[ha] published',
             'sensor.volvo_range HTTP', '"state":710,', 'binary_sensor.volvo_driver_door HTTP', '"state":"off"', 'sensor.volvo_app HTTP', '"state":"on screen"', '"running_min":0', 'sensor.volvo_car_values HTTP', '"extra":"02020202020101010101e1000200"', 'sensor.volvo_day_or_night HTTP', 'sensor.volvo_satellites HTTP'],
            {'ha.a': HA_ON}, ['"home"', 'volvo_gear', 'volvo_heading', 'volvo_trip', 'volvo_last_parked']),
    # the trip begins, ends with the car at rest for 20 seconds, and that is told at once
    'trip': (f'{HERE} --car-moves 72,90 --car-starts 3 --car-stops 23 --state 0.3,4 {OPEN_CAR} --shot 30,a.png --exit-after 52', ['volvo_trip_distance', '"state":0.4,', 'volvo_trip_time', 'volvo_last_parked', '"state":"2026-12-27T01:16:43+00:00"'], {'ha.a': HA_ON}),
    # a trip from before is still there, and its record is not spoilt by one that is damaged
    'trip-kept': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 3,a.png --exit-after 14', ['"state":12.3,', '"state":20,', '"state":"2026-12-28T06:40:38+00:00"'], {'ha.a': HA_ON, 'trip.a': record(b'12345 1200 1798440038 1798440038')}),
    'trip-damaged': (f'{HERE} --state 0.3,4 --exit-after 14', ['[ha] published'], {'ha.a': HA_ON, 'trip.a': record(b'12345 x')}, ['volvo_trip']),
    'door': (f'{HERE} --door-opens 13 --state 0.3,4 --exit-after 19', ['"state":"off"', '"state":"on"'], {'ha.a': HA_ON}),
    # the other doors, the boot, the windows and the roof: shut at first, then the third door, the boot and the last window open, and each is told
    'openings': (f'{HERE} --opens 3=13,4=15,8=17,9=19 --state 0.3,4 {OPEN_CAR} --shot 22,a.png --exit-after 25',
                 ['binary_sensor.volvo_other_doors HTTP', '"state":"off","attributes":{"door_2":"shut","door_3":"shut","door_4":"shut"', '"state":"on","attributes":{"door_2":"shut","door_3":"shut","door_4":"open"',
                  'binary_sensor.volvo_boot HTTP', '"state":"on","attributes":{"device_class":"door","icon":"mdi:car-back"', 'binary_sensor.volvo_windows HTTP', '"state":"off","attributes":{"window_1":"shut"',
                  '"state":"on","attributes":{"window_1":"shut","window_2":"shut","window_3":"shut","window_4":"open"', 'binary_sensor.volvo_roof HTTP', '"state":"on","attributes":{"device_class":"window","friendly_name":"Roof"', '"which":"Rear, passenger\'s side"', '"which":""', 'binary_sensor.volvo_ignition HTTP', 'sensor.volvo_vent_air HTTP', '"state":22.5,',
                  'sensor.volvo_average_speed HTTP', '"state":7,', 'sensor.volvo_average_speed_long HTTP', '"state":33,'], {'ha.a': HA_ON}, ['"state":263']),
    # open for a moment only, between two sendings: told all the same, and then shut; also when the sending it was in fails
    'opened-shortly': (f'{HERE} --opens 2=13 --shuts 2=13.4 --state 0.3,4 --exit-after 24', ['"state":"on","attributes":{"door_2":"shut","door_3":"open"'], {'ha.a': HA_ON}),
    'opened-offline': (f'{HERE} --tls good.pem --net-error 10060 --net-error-until 19 --opens 2=9 --shuts 2=9.4 --state 0.3,4 --exit-after 36', ['"state":"on","attributes":{"door_2":"shut","door_3":"open"'], OUT_ON),
    'ignition': (f'{HERE} --ignition-off 13 --state 0.3,4 {OPEN_CAR} --shot 17,a.png --exit-after 19', ['"state":"on","attributes":{"icon":"mdi:key-variant"', '"state":"off","attributes":{"icon":"mdi:key-variant"'], {'ha.a': HA_ON}),
    # off for a moment, between two sendings: told as off, and then as on. The air is told only when the ignition has been on for a while
    'ignition-shortly': (f'{HERE} --ignition-off 13 --ignition-on 13.6 --state 0.3,4 --exit-after 40', ['volvo_vent_air'], {'ha.a': HA_ON}, ['"state":6.5,']),
    # the climate off and on: told at once, with the fan, and its air of zero degrees is not. Then as when a door is open: the fan stays, and there are no settings
    'climate': (f'{HERE} --tls good.pem --settings --choose 38,GetFanLevelFrontSetting,0 --climate-off 42 --choose 48,GetFanLevelFrontSetting,3 --climate-on 50 --state 0.3,4 {OPEN_CAR} --shot 46,a.png --exit-after 75',
                ['sensor.volvo_seat_heat_driver HTTP', '"state":22.5,'], OUT_ON, ['"state":0.0,', 'PROBLEM']),
    'climate-door': (f'{HERE} --climate-off 13 --climate-on 17 --state 0.3,4 --exit-after 40', ['"state":22.5,'], {'ha.a': HA_ON}, ['"state":0.0,', 'sensor.volvo_fan', 'volvo_seat_heat']),
    # what the driver has set: all of it, a change told at once, a unit that lacks some, and one where asking ends the app
    'choices': (f'{HERE} --tls good.pem --settings --choose 0,GetSpeedLimit,300 --choose 34,GetSeatHeatDriverSetting,3 --state 0.3,4 {OPEN_CAR} --shot 38,a.png --exit-after 45',
                ['[choice] goes well', 'sensor.volvo_car_settings HTTP', '"fan_level":1,"air_conditioning":1', '"speed_limit":300,', '"brakes":1,"icon"', '[choice] changed: seat_heat_driver 1 -> 3', '"seat_heat_driver":3,'], OUT_ON),
    'choices-less': (f'{HERE} --settings --no-export GetFanLevelFrontSetting --state 0.3,4 --exit-after 36', ['misses ?GetFanLevelFrontSetting@APS', '{"air_conditioning":1'], {'ha.a': HA_ON}, ['fan_level']),
    'choices-end-it': (f'{HERE} --settings --choice-crash --state 0.3,4 --exit-after 45', ['[choice] asks'], {'ha.a': HA_ON, 'choice-tries.txt': VERSION + b' 1'}, ['[choice] goes well']),
    'choices-left-out': (f'{HERE} --settings --choice-crash --fuel 97,212,0,104 --state 0.3,4 --exit-after 40', ['[choice] left out', 'sensor.volvo_tyre_1 HTTP'], {'ha.a': HA_ON, 'choice-tries.txt': VERSION + b' 2'}, ['[choice] asks', 'car_settings']),
    # the buttons for Home Assistant. A gate needs a second tap, in time, and one that is no bounce; whatever goes wrong, it is sent once
    'button': (f'--state 0.3,4 --shot 1.5,a.png --tap 2,{LIGHT} --shot 3.5,b.png --exit-after 6', ['sent POST /api/services/light/toggle HTTP', '{"entity_id":"light.hall"}', '[ha] button 2: done'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['cover', '/api/states']),
    'button-ask': (f'--state 0.3,4 --tap 2,{GATE} --shot 3,a.png --tap 3.3,{GATE} --shot 4.6,b.png --exit-after 6', ['sent POST /api/services/cover/toggle HTTP', '{"entity_id":"cover.gate"}', '[ha] button 1: done'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['light.hall"']),
    'button-ask-late': (f'--state 0.3,4 --tap 2,{GATE} --tap 8,{GATE} --shot 8.8,a.png --exit-after 10', ['first frame'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['sim: sent']),
    'button-ask-bounce': (f'--state 0.3,4 --tap 2,{GATE} --tap 2.25,{GATE} --exit-after 5', ['first frame'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['sim: sent']),
    'button-ask-other': (f'--state 0.3,4 --tap 2,{GATE} --tap 3,{LIGHT} --tap 4,{GATE} --exit-after 7', ['[ha] button 2: done'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['cover.gate"']),
    'button-tile': (f'{HERE} --state 0.3,3 --shot 2,a.png --tap 3,{TILE_LIGHT} --shot 4.5,b.png --exit-after 6', ['[ha] button 2: done'], {'ha.a': HA_ON, 'buttons.a': BUTTONS}, ['PROBLEM']),
    'button-refused': (f'--services 400 --state 0.3,4 --tap 2,{LIGHT} --shot 4,a.png --exit-after 8', ['button 2: refused 400'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}),
    'button-unknown': (f'--services 1 --state 0.3,4 --tap 2,{LIGHT} --shot 4,a.png --exit-after 8', ['button 2: no answer'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}),
    'button-offline': (f'--net-error 10060 --state 0.3,4 --tap 2,{LIGHT} --exit-after 8', ['button 2: not sent 10060'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['sim: sent']),
    'button-firewall': (f'--firewall 3 --state 0.3,4 --tap 2,{LIGHT} --exit-after 14', ['way 3', '[ha] button 2: done'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}),
    'button-https': (f'--tls good.pem --state 0.3,4 --tap 2,{LIGHT} --exit-after 10', ['secure connection', '[ha] button 2: done'], {'ha.a': HA_TLS, 'buttons.a': BUTTONS}),
    'stick-buttons': (f'--state 0.3,4 --shot 4,a.png --exit-after 6', ['[ha] 4 buttons'],
                      {'ha.a': HA_OFF, 'UH1/CarToHa.txt': 'server = 127.0.0.1\ntoken = NEWTOKEN.a-b_c\npublish = no\nbutton = Gate | cover.gate\nbutton: Šviesa | light.hall\n#button = X | light.x\nButton = Heating | climate.house | turn_on\nbutton = Evening | scene.evening |'.encode()}),
    'stick-no-buttons': (f'--state 0.3,4 --shot 4,a.png --exit-after 6', ['[ha] 0 buttons'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS, 'UH1/CarToHa.txt': b'server = 127.0.0.1\ntoken = NEWTOKEN.a-b_c\npublish = no\n'}),
    'stick-bad-button': (f'--state 0.3,4 --shot 4,a.png --exit-after 6', ['CarToHa.txt: button 2 needs an action'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS, 'UH1/CarToHa.txt': b'server = 127.0.0.1\ntoken = NEWTOKEN.a-b_c\nbutton = A | light.a\nbutton = Front | lock.front\n'}, ['set up from']),
    'set-temperature': (f'{HERE} --settings --fuel 97,212,0,104 --set-temperature 8 --opens 1=13,2=13,3=13,4=13,6=13,7=13,8=13,9=13 --state 0.3,4 {OPEN_CAR} --shot 34,a.png --exit-after 36', ['sensor.volvo_driver_temperature HTTP', '"state":19.0,'], {'ha.a': HA_ON}),
    'set-low': (f'{HERE} --settings --fuel 97,212,0,104 --set-temperature 3 --state 0.3,4 --exit-after 36', ['"state":"LO","attributes":{"icon"'], {'ha.a': HA_ON}),
    'hidden': (f'{HERE} --state 0.3,4 --state 13,3 --state 13.6,2 --exit-after 24', ['"state":"on screen"', '"state":"hidden"'], {'ha.a': HA_ON}),
    # the server's name cannot be looked up: the address from before is used, also one from the run before, but only with a certificate
    'name-lost': (f'{HERE} --tls good.pem --no-names 5 --state 0.3,4 --exit-after 36', ['sim: no such name', '[ha] published'], OUT_ON, ['publish failed']),
    'name-lost-start': (f'{HERE} --tls good.pem --no-names 0 --state 0.3,4 --exit-after 6', ['sim: no such name', '[ha] published'], {**OUT_ON, 'address.a': KNOWN}, ['publish failed']),
    'name-lost-stranger': (f'{HERE} --tls name.pem --no-names 0 --state 0.3,4 --exit-after 4', ['publish failed: Tls(56)'], {**OUT_ON, 'address.a': KNOWN}, ['sim: sent']),
    'name-lost-http': (f'{HERE} --no-names 0 --state 0.3,4 --exit-after 4', ['Resolve(11001)'], {'ha.a': HA_NAME, 'address.a': KNOWN_HOME}, ['sim: sent']),
    # after a lost connection it is tried again in five seconds, not in thirty
    'soon-again': (f'{HERE} --tls good.pem --net-error 10060 --net-error-until 7 --state 0.3,4 --exit-after 14', ['publish failed: Net(Connect(10060))', '[ha] published'], OUT_ON),
    # over the internet: every ten seconds while the car drives, every thirty while it stands; and a sign of life each minute
    'often': (f'{HERE} --tls good.pem --car-moves 50,90 --state 0.3,4 --exit-after 38', ['[ha] published'], OUT_ON, [LATE]),
    'seldom': (f'{HERE} --tls good.pem --state 0.3,4 --exit-after 38', ['[ha] published'], OUT_ON, [LATE]),
    # where it was while nothing could be sent comes later, with its time; not for a car that stood
    'late': (f'{HERE} --tls good.pem --gps-clock --car-moves 50,90 --net-error 10060 --net-error-until 36 --state 0.3,4 --exit-after 58', [LATE, 'places from before'], OUT_ON),
    'late-stood': (f'{HERE} --tls good.pem --net-error 10060 --net-error-until 17 --state 0.3,4 --exit-after 34', ['[ha] published'], OUT_ON, [LATE]),
    'lives': (f'{HERE} --state 0.3,4 --exit-after 72', ['"running_min":0', '"running_min":1'], {'ha.a': HA_ON}),
    # the log for Home Assistant: the run before from where it was, this one as it grows, also what was noted while the car was offline
    'log': (f'{HERE} --car-moves 50,90 --state 0.3,4 --exit-after 34', ['sensor.volvo_log HTTP'], {'ha.a': HA_ON, 'run.txt': b'2', 'run-2.log': LONG_LOG, 'log-sent.txt': b'2 %d' % LONG_LOG.index(b'06:00:00 [x] line 5\r')}),
    'log-offline': (f'{HERE} --tls good.pem --net-error 10060 --net-error-until 19 --state 0.3,4 --exit-after 34', ['[ha] published'], {**OUT_ON, 'run.txt': b'2', 'run-2.log': b'', 'log-sent.txt': b'2 0'}),
    'log-refused': (f'{HERE} --log-status 400 --state 0.3,4 --exit-after 14', ['[ha] published'], {'ha.a': HA_ON}, ['publish failed']),
    # the log switched off: by the settings, by the stick, on the screen; and on again, when what was noted before is not sent
    'log-off': (f'{HERE} --state 0.3,4 {OPEN_HA} --shot 3.4,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS, 'sensor.volvo_app HTTP', 'sensor.volvo_car_values HTTP'], {'ha.a': HA_NO_LOG, 'run.txt': b'2', 'run-2.log': LONG_LOG, 'log-sent.txt': b'2 0'}),
    'log-off-stick': (f'{HERE} --state 0.3,4 --exit-after 14', ['set up from the USB stick', 'sensor.volvo_log HTTP', GPS], {'UH1/CarToHa.txt': b'server = 127.0.0.1\ntoken = NEWTOKEN.a-b_c\nlog = no\n'}),
    'log-off-tap': (f'{HERE} --state 0.3,4 {OPEN_HA} --tap 4,{LOG} --tap 5,{SAVE} --shot 6.5,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS], {'ha.a': HA_ON}),
    'log-on-again': (f'{HERE} --state 0.3,4 {OPEN_HA} --tap 4,{LOG} --tap 5,{SAVE} --shot 6.5,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS], {'ha.a': HA_NO_LOG, 'run.txt': b'2', 'run-2.log': LONG_LOG, 'log-sent.txt': b'2 0'}),
    # the other library: all of it, a unit that lacks a function, and one where asking ends the app
    'fuel': (f'{HERE} --settings --state 0.3,4 --exit-after 42', ['[set] goes well', '"fuel_average":78,"fuel_now":-1,"fuel_unit":2,"speed_unit":0,"distance_unit":1,"temperature_unit":0,"temperature_driver":-5,"tyre_0":10,"tyre_1":11,"tyre_2":12,"tyre_3":13,"icon"'], {'ha.a': HA_ON}),
    'tyres': (f'{HERE} --settings --fuel 97,212,0,104 --state 0.3,4 {OPEN_CAR} --shot 34,a.png --exit-after 36', ['sensor.volvo_tyre_1 HTTP', '"state":2.60,', 'sensor.volvo_tyre_3 HTTP', '"state":2.65,', 'sensor.volvo_tyre_4 HTTP', 'sensor.volvo_fuel_last_km HTTP', '"state":21.2,'], {'ha.a': HA_ON}),
    'tyres-none': (f'{HERE} --settings --fuel 0,0,0,252 --state 0.3,4 --exit-after 36', ['[set] goes well', '"tyre_3":255'], {'ha.a': HA_ON}, ['volvo_tyre', 'volvo_fuel']),
    'fuel-less': (f'{HERE} --settings --no-export GetTirePressure --no-export GetTempDriver --state 0.3,4 --exit-after 36', ['misses ?GetTirePressure@APS', '"temperature_unit":0,"icon"'], {'ha.a': HA_ON}),
    'fuel-not-early': (f'{HERE} --settings --state 0.3,4 --exit-after 19', ['[ha] published', '090d100000001a0c1b01102b15060000 sats=9'], {'ha.a': HA_ON}, ['[set] asks']),
    # the oil level and the warning of little fuel, out of the memory of the unit's own program: once a minute
    'oil': (f'{HERE} --vehicle 0=75/0,30=74/1 --state 0.3,4 {OPEN_CAR} --shot 24,a.png --exit-after 84', ["[oil] looks into the unit's program", '[oil] the unit has 75 and 0', 'sensor.volvo_oil_level HTTP', '"state":75,"attributes":{"after_a_stop":null,"stood_min":null,"came":null',
             'binary_sensor.volvo_low_fuel HTTP', '[oil] the unit has 74 and 1', '"state":74,"attributes":{"after_a_stop":true,'], {'ha.a': HA_ON, 'trip.a': OLD_TRIP}),
    'oil-on-the-way': (f'{HERE} --car-moves 50,90 --vehicle 0=-1/0,30=76/0 --state 0.3,4 --exit-after 84', ['[oil] the unit has -1 and 0', '"state":76,"attributes":{"after_a_stop":false,"stood_min":null,"came":"'], {'ha.a': HA_ON}),
    # -1 is before the car told anything: then the warning's 0 says nothing either; 120 is what the program makes of "none"
    'oil-no-reading': (f'{HERE} --vehicle 0=-1/0 --state 0.3,4 --exit-after 24', ['[oil] the unit has -1 and 0', '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level', 'volvo_low_fuel']),
    'oil-none': (f'{HERE} --vehicle 0=120/0 --state 0.3,4 --exit-after 24', ['[oil] the unit has 120 and 0', 'volvo_low_fuel HTTP'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-not-yet': (f'{HERE} --vehicle 0=none --state 0.3,4 --exit-after 24', ["[oil] the unit's program has nothing yet", '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-no-program': (f'{HERE} --state 0.3,4 --exit-after 24', ["[oil] the unit's program does not run", '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-refused': (f'{HERE} --vehicle 0=75/0 --vehicle-refused --state 0.3,4 --exit-after 24', ['[oil] the unit does not let the app look: error 5', '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-another': (f'{HERE} --vehicle 0=75/0 --vehicle-other --state 0.3,4 --exit-after 24', ["[oil] another version of the unit's program: 12788 differs", '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-no-library': (f'{HERE} --without toolhelp.dll --state 0.3,4 --exit-after 24', ['[oil] this unit does not have', '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-ends-it': (f'{HERE} --vehicle 0=75/0 --vehicle-crash --state 0.3,4 --exit-after 24', ['[oil] looks into'], {'ha.a': HA_ON, 'vehicle-tries.txt': VERSION + b' 2'}, ['[oil] the unit has']),
    'oil-left-out': (f'{HERE} --vehicle 0=75/0 --vehicle-crash --state 0.3,4 --exit-after 24', ['[oil] left out', '[ha] published'], {'ha.a': HA_ON, 'vehicle-tries.txt': VERSION + b' 3'}, ['[oil] looks into']),
    # the days and the distance until the service, out of Telematics.exe: likewise, five seconds before the minute is over
    'service': (f'{HERE} --vehicle 0=75/0 --service 0=143/9800 --state 0.3,4 {OPEN_CAR} --shot 66,a.png --exit-after 74', ["[service] looks into the unit's program", '[service] the unit has 143 and 9800', 'sensor.volvo_service_days HTTP', '"state":143,', 'sensor.volvo_service_distance HTTP', '"state":9800,', '[oil] the unit has 75 and 0'], {'ha.a': HA_ON}),
    'service-zeros': (f'{HERE} --service 0=0/0 --state 0.3,4 --exit-after 72', ['[service] the unit has 0 and 0', '[ha] published'], {'ha.a': HA_ON}, ['volvo_service']),
    # one of them is 0: that is told when it still is at the second look
    'service-one-zero': (f'{HERE} --service 0=0/9800 --state 0.3,4 --exit-after 84', ['[service] the unit has 0 and 9800', '[ha] published'], {'ha.a': HA_ON}, ['volvo_service']),
    'service-due': (f'{HERE} --service 0=0/9800 --state 0.3,4 --exit-after 134', ['[service] the unit has 0 and 9800', 'sensor.volvo_service_days HTTP', '"state":0,"attributes":{"unit_of_measurement":"d"'], {'ha.a': HA_ON}),
    'service-overdue': (f'{HERE} --service 0=-12/-340 --state 0.3,4 --exit-after 72', ['[service] the unit has -12 and -340', '"state":-12,', '"state":-340,'], {'ha.a': HA_ON}),
    'service-no-booking': (f'{HERE} --service 0=none --state 0.3,4 --exit-after 72', ["[service] the unit's program has nothing yet"], {'ha.a': HA_ON}, ['volvo_service']),
    'service-astray': (f'{HERE} --service 0=143/9800 --service-astray --state 0.3,4 --exit-after 72', ['[service] a step does not lead to 131544'], {'ha.a': HA_ON}, ['volvo_service']),
    'service-another': (f'{HERE} --service 0=143/9800 --service-other --state 0.3,4 --exit-after 72', ["[service] another version of the unit's program: C5BD0 differs"], {'ha.a': HA_ON}, ['volvo_service']),
    'service-refused': (f'{HERE} --vehicle 0=75/0 --service 0=143/9800 --service-refused --state 0.3,4 --exit-after 72', ['[service] the unit does not let the app look: error 5', 'volvo_oil_level HTTP'], {'ha.a': HA_ON}, ['volvo_service']),
    'service-no-program': (f'{HERE} --state 0.3,4 --exit-after 72', ["[service] the unit's program does not run"], {'ha.a': HA_ON}, ['volvo_service']),
    'service-ends-it': (f'{HERE} --vehicle 0=75/0 --service 0=143/9800 --service-crash --state 0.3,4 --exit-after 72', ['[service] looks into', '[oil] the unit has 75 and 0'], {'ha.a': HA_ON, 'service-tries.txt': VERSION + b' 2'}, ['[service] the unit has']),
    # the one is left out, the other stays
    'service-left-out': (f'{HERE} --vehicle 0=75/0 --service 0=143/9800 --service-crash --state 0.3,4 --exit-after 72', ['[service] left out', 'volvo_oil_level HTTP'], {'ha.a': HA_ON, 'service-tries.txt': VERSION + b' 3'}, ['[service] looks into']),
    # the list in Home Assistant of more numbers: a good one, over https in chunks, one that changes, none, broken lines, from before, one that ends the app
    'list': (f'{HERE} --list 0,good --vehicle 0=75/1 --service 0=143/9801 --state 0.3,4 {OPEN_CAR} --shot 96,a.png --exit-after 100', ['[list] 3 lines', '[list] x_days: 143', 'sensor.volvo_x_days HTTP', '"state":143,"attributes":{"unit_of_measurement":"d"', '"friendly_name":"Days, listed (list)"',
             '"state":4900.5,', 'sensor.volvo_x_oil HTTP', '"state":75,"attributes":{"unit_of_measurement":"%","icon":"mdi:playlist-star"'], {'ha.a': HA_ON}),
    'list-https': (f'{HERE} --tls good.pem --list 0,good --vehicle 0=120/1 --service 0=143/9801 --state 0.3,4 --exit-after 92', ['[list] 3 lines', '[list] x_days: 143', '[list] x_oil: 120'], {'ha.a': record(b'https://ha.example.org\n443\nTESTTOKEN123\nvolvo\n1')}, ['volvo_x_oil']),
    'list-changes': (f'{HERE} --list 0,good --list 100,other --vehicle 0=75/1 --service 0=143/9801 --state 0.3,4 --exit-after 262', ['[list] 3 lines', '[list] 2 lines', '[list] x_low: 1', 'sensor.volvo_x_low HTTP'], {'ha.a': HA_ON}),
    'list-docs': (f'{HERE} --list 0,docs --service 0=143/9801 --state 0.3,4 --exit-after 90', ['[list] 1 lines', '[list] list_test: 143', 'sensor.volvo_list_test HTTP'], {'ha.a': HA_ON}),
    'list-none': (f'{HERE} --vehicle 0=75/1 --state 0.3,4 --exit-after 90', ['car_to_ha_list', '[ha] published'], {'ha.a': HA_ON}, ['[list]']),
    'list-newer': (f'{HERE} --list 0,newer --vehicle 0=75/1 --state 0.3,4 --exit-after 90', ['[list] not a list that this version knows'], {'ha.a': HA_ON}, ['volvo_x_']),
    'list-broken': (f'{HERE} --list 0,broken --vehicle 0=75/1 --state 0.3,4 --exit-after 90', ['line 1 is left out: not seven parts', 'line 2 is left out: name', 'line 3 is left out: title', 'line 4 is left out: program', 'line 5 is left out: code', 'line 6 is left out: steps',
                    'line 7 is left out: the number lies across', 'line 8 is left out: kind', 'line 11 is left out: its name is there already', '[list] 2 lines', 'sensor.volvo_x_ok HTTP'], {'ha.a': HA_ON}),
    # Home Assistant is away: the list from before
    'list-kept': (f'{HERE} --http 500 --vehicle 0=75/1 --service 0=143/9801 --state 0.3,4 --exit-after 84', ['[list] 3 lines', '[list] x_days: 143'], {'ha.a': HA_ON, 'list.a': LIST}),
    'list-another': (f'{HERE} --list 0,good --vehicle 0=75/1 --service 0=143/9801 --service-other --state 0.3,4 --exit-after 90', ['[list] x_days: another version of the program: C5BD0 differs', '[list] x_oil: 75'], {'ha.a': HA_ON}, ['volvo_x_days']),
    'list-ends-it': (f'{HERE} --service 0=143/9801 --vehicle 0=75/1 --service-crash --state 0.3,4 --exit-after 90', ['[list] x_days is looked at'], {'ha.a': HA_ON, 'list.a': LIST, 'service-tries.txt': VERSION + b' 3'}, ['[list] x_days: ']),
    'list-left-out': (f'{HERE} --service 0=143/9801 --vehicle 0=75/1 --service-crash --list 0,good --state 0.3,4 --exit-after 90', ['[list] x_days is left out', '[list] x_half is left out', '[list] x_oil: 75'], {'ha.a': HA_ON, 'list.a': LIST, 'service-tries.txt': VERSION + b' 3', 'list-tries.txt': LIST_TRIES}),
    # what else the library for apps can be asked for: all four, no route, no answer, another library, one that ends the app
    'unit': (f'{HERE} --unit 3,83123,41.5 --state 0.3,4 {OPEN_CAR} --shot 58,a.png --exit-after 66', ['[unit] power mode: [3]', '[unit] movement sensor: [-3, 12, 40]', '[unit] mileage: [90, 0, 83124]', '[unit] mileage: goes well',
              'sim: the library gets the position too', 'sensor.volvo_power_mode HTTP', 'sensor.volvo_movement HTTP', 'sensor.volvo_nav_mileage HTTP', '"state":83124,', 'sensor.volvo_arrival HTTP', '"state":"2026-12-30 14:05","attributes":{"minutes_left":85,"distance_left":41.5,"distance_unit":1,"result":1'], {'ha.a': HA_ON}),
    'unit-no-route': (f'{HERE} --unit 0,0,0 --state 0.3,4 --exit-after 58', ['"state":"none","attributes":{"minutes_left":0,"distance_left":0.0', '"state":0,"attributes":{"icon":"mdi:power"'], {'ha.a': HA_ON}),
    'unit-silent': (f'{HERE} --state 0.3,4 --exit-after 102', ['[unit] mileage: asks', '[unit] power mode: no answer yet', '[ha] published'], {'ha.a': HA_ON}, ['volvo_power_mode', 'volvo_movement', 'volvo_arrival', 'volvo_nav_mileage']),
    'unit-another': (f'{HERE} --unit 3,83123,41.5 --unit-other --state 0.3,4 --exit-after 58', ['another library: no mileage', '[unit] mileage: this unit does not have', 'volvo_arrival HTTP'], {'ha.a': HA_ON}, ['volvo_nav_mileage']),
    'unit-less': (f'{HERE} --unit 3,83123,41.5 --no-export RequestPowerModeStatus --state 0.3,4 --exit-after 58', ['[unit] power mode: this unit does not have', 'volvo_movement HTTP'], {'ha.a': HA_ON}, ['volvo_power_mode']),
    'unit-ends-it': (f'{HERE} --unit 3,83123,41.5 --unit-crash arrival --state 0.3,4 --exit-after 58', ['[unit] arrival: asks'], {'ha.a': HA_ON, 'unit-tries.txt': VERSION + b' 0010'}, ['[unit] mileage: asks']),
    'unit-left-out': (f'{HERE} --unit 3,83123,41.5 --unit-crash arrival --state 0.3,4 --exit-after 62', ['[unit] arrival: left out', 'volvo_nav_mileage HTTP'], {'ha.a': HA_ON, 'unit-tries.txt': VERSION + b' 0030'}, ['[unit] arrival: asks', 'volvo_arrival']),
    # the rest of the settings, with the equipment
    'more': (f'{HERE} --settings --choose 0,GetLanguage,7 --choose 0,GetSpeedAlertOneForRestrictedSettings,300 --choose 0,GetTowbarGuideline,0 --choose 0,GetChassisType,2 --state 0.3,4 --exit-after 85',
             ['[more] settings: the unit has 161 of 161', '[more] settings: goes well', '[more] equipment: the unit has 137 of 137', '[more] equipment: goes well', 'sensor.volvo_more_settings HTTP', '"language":7', '"speed_alert_one_for_restricted_settings":300',
              '"towbar_guideline":0', 'sensor.volvo_equipment HTTP', '"chassis_type":2', '"selective_catalytic_reduction":1'], {'ha.a': HA_ON}, ['GetProfileName', 'GetVINCurrent']),
    'more-ends-it': (f'{HERE} --settings --more-crash GetChassisType --state 0.3,4 --exit-after 85', ['[more] settings: goes well', '[more] equipment: asks'], {'ha.a': HA_ON, 'equipment-tries.txt': VERSION + b' 1'}, ['[more] equipment: goes well']),
    'more-left-out': (f'{HERE} --settings --more-crash GetChassisType --state 0.3,4 --exit-after 85', ['[more] equipment: left out', 'sensor.volvo_more_settings HTTP'], {'ha.a': HA_ON, 'equipment-tries.txt': VERSION + b' 2'}, ['[more] equipment: asks', 'volvo_equipment']),
    # the buttons for the climate, src/climate.rs: one tap. On and off, lit while on, and nothing is sent beside it
    **{f'heat-{n}': (f'{SENDS} --shot 9,a.png --tap 10,{climate_at(i)} --shot 12,b.png --tap 13,{climate_at(i)} --shot 15,c.png --exit-after 18', [f'[climate] {name}: sends 1: 0', f'[climate] {name}: sends 0: 0'], {'ha.a': HA_ON}, ['[control]'])
       for i, n, name in ((0, 'rear', 'Rear window'), (1, 'mirrors', 'Mirrors'), (2, 'windscreen', 'Windscreen'))},
    # each goes off by itself ten minutes after it came on, also when the car drives by then. The clock goes on by 580 seconds, so that is at 30 and 34 here
    'heat-ten-minutes': (f'{SENDS} --car-moves 50,90 --car-starts 20 --tap 10,{CL_REAR} --tap 14,{CL_MIRRORS} --clock-jump 17,580 --shot 24,a.png --exit-after 40',
                         ['[climate] Rear window: off after 10 minutes', '[climate] Mirrors: off after 10 minutes'], {'ha.a': HA_ON}),
    'heat-drives-off': (f'{SENDS} --car-moves 50,90 --car-starts 13 --tap 10,{CL_REAR} --tap 20,{CL_REAR} --exit-after 24', ['[climate] Rear window: sends 0: 0'], {'ha.a': HA_ON}),
    # a finger that bounces switches it on, and not off again
    'heat-bounce': (f'{SENDS} --tap 10,{CL_REAR} --tap 10.25,{CL_REAR} --exit-after 14', ['[climate] Rear window: sends 1: 0'], {'ha.a': HA_ON}),
    # one that the unit did not take is not on; one that it did not switch off still is, and is switched off again and again, five times
    'heat-refused': (f'{SENDS} --send-refused-from 1 --shot 9,a.png --tap 10,{CL_REAR} --shot 12,b.png --tap 13,{CL_REAR} --exit-after 16', ['[climate] Rear window: sends 1: 1'], {'ha.a': HA_ON}),
    'heat-off-refused': (f'{SENDS} --send-refused-from 2 --tap 10,{CL_REAR} --tap 13,{CL_REAR} --exit-after 23', ['[climate] Rear window: sends 1: 0', '[climate] Rear window: sends 0: 1', '[climate] Rear window: no. The unit did not take the command to switch it off'], {'ha.a': HA_ON}),
    'heat-no-library': (f'{HERE} --state 0.3,4 --tap 10,{CL_REAR} --exit-after 14', ['[climate] Rear window: sends 1: -1'], {'ha.a': HA_ON}, ['sent to the car']),
    # nothing is switched on or changed while the car drives, but what is on may go off, and the air back
    'climate-drives': (f"{KNOWS} --car-moves 6,60 {fan(3)} {recirculation(0)} {' '.join(f'--tap {50 + 2 * i},{climate_at(i)}' for i in range(9))} --exit-after 70",
                       [f'[climate] {name}: no. Only while the car stands' for name in ('Rear window', 'Mirrors', 'Windscreen', 'Fan -', 'Fan +', 'Recirculation', 'Air: floor', 'Air: vents', 'Air: windscreen')], {'ha.a': HA_ON}, ['sent to the car']),
    'climate-drives-back': (f'{KNOWS} --car-moves 50,90 --car-starts 55 {recirculation(0)} {air(1, 1, 0)} --tap 50,{CL_RECIRCULATION} --tap 52,{CL_VENTS} --tap 62,{CL_RECIRCULATION} --tap 64,{CL_VENTS} --tap 66,{CL_FLOOR} --exit-after 69',
                            ['[climate] Air: floor: no. Only while the car stands'], {'ha.a': HA_ON}),
    # what is set is not known yet, so there is nothing to go on from
    'climate-not-known': (f'{SENDS} --tap 10,{CL_MORE} --tap 12,{CL_LESS} --tap 14,{CL_RECIRCULATION} --tap 16,{CL_VENTS} --exit-after 20', [f'[climate] {name}: no. What is set now cannot be read' for name in ('Fan -', 'Fan +', 'Recirculation', 'Air: vents')], {'ha.a': HA_ON}, ['sent to the car']),
    # the fan goes on from what the app sent, as the car's reading does not follow that; or from the reading where it does
    'fan': (f'{KNOWS} {fan(3)} --tap 50,{CL_MORE} --tap 52,{CL_MORE} --tap 54,{CL_LESS} --exit-after 58', ['[climate] Fan: sends 4: 0', '[climate] Fan: sends 5: 0'], {'ha.a': HA_ON}),
    'fan-obeys': (f'{KNOWS} --obeys {fan(3)} --tap 50,{CL_MORE} --tap 56,{CL_MORE} --tap 62,{CL_LESS} --exit-after 66', ['[climate] Fan: sends 4: 0', '[climate] Fan: sends 5: 0'], {'ha.a': HA_ON}),
    'fan-most': (f'{KNOWS} {fan(5)} --tap 50,{CL_MORE} --tap 52,{CL_MORE} --exit-after 56', ['[climate] Fan: sends 6: 0', '[climate] Fan +: no. '], {'ha.a': HA_ON}),
    'fan-least': (f'{KNOWS} {fan(2)} --tap 50,{CL_LESS} --tap 52,{CL_LESS} --exit-after 56', ['[climate] Fan: sends 1: 0', '[climate] Fan -: no. '], {'ha.a': HA_ON}, ['[climate] Fan: sends 0']),
    'fan-off': (f'{KNOWS} {fan(0)} --tap 50,{CL_MORE} --tap 52,{CL_LESS} --exit-after 56', ['[climate] Fan +: no. The fan is off', '[climate] Fan -: no. The fan is off'], {'ha.a': HA_ON}, ['sent to the car']),
    'fan-refused': (f'{KNOWS} --send-refused-from 1 {fan(3)} --tap 50,{CL_MORE} --tap 52,{CL_MORE} --exit-after 56', ['[climate] Fan: sends 4: 1'], {'ha.a': HA_ON}, ['[climate] Fan: sends 5']),
    # somebody used the car's own button in between: from then on that counts
    'fan-own-button': (f'{KNOWS} {fan(3)} --tap 50,{CL_MORE} {fan(1, 53)} --tap 60,{CL_MORE} --exit-after 64', ['[climate] Fan: sends 4: 0', '[climate] Fan: sends 2: 0'], {'ha.a': HA_ON}, ['[climate] Fan: sends 5']),
    'recirculation': (f'{KNOWS} {recirculation(0)} --shot 49,a.png --tap 50,{CL_RECIRCULATION} --shot 52,b.png --tap 53,{CL_RECIRCULATION} --shot 55,c.png --exit-after 58', ['[climate] Recirculation: sends 1: 0', '[climate] Recirculation: sends 0: 0'], {'ha.a': HA_ON}),
    # on by the app, then on and off with the car's: it is off, though the reading is again the one from before
    'recirculation-own-button': (f'{KNOWS} {recirculation(0)} --tap 50,{CL_RECIRCULATION} {recirculation(1, 53)} {recirculation(0, 60)} --tap 67,{CL_RECIRCULATION} --exit-after 71', ['[climate] Recirculation: sends 1: 0'], {'ha.a': HA_ON}),
    # one direction at a time; the lit one once more goes back to what was set before the first
    'air': (f'{KNOWS} {recirculation(0)} {air(1, 1, 0)} --shot 49,a.png --tap 50,{CL_TO_WINDSCREEN} --shot 52,b.png --tap 53,{CL_VENTS} --shot 55,c.png --tap 56,{CL_VENTS} --shot 58,d.png --exit-after 61',
            ['[climate] Air: sends 4: 0', '[climate] Air: sends 2: 0', '[climate] Air: sends 3: 0'], {'ha.a': HA_ON}),
    'air-automatic': (f'{KNOWS} {air(0, 0, 0)} --tap 50,{CL_FLOOR} --tap 53,{CL_FLOOR} --exit-after 57', ['[climate] Air: sends 1: 0', '[climate] Air: sends 0: 0'], {'ha.a': HA_ON}),
    'air-own-button': (f'{KNOWS} {air(1, 1, 0)} --tap 50,{CL_FLOOR} {air(0, 1, 1, 53)} --tap 60,{CL_TO_WINDSCREEN} --tap 63,{CL_TO_WINDSCREEN} --exit-after 67', ['[climate] Air: sends 1: 0', '[climate] Air: sends 4: 0', '[climate] Air: sends 6: 0'], {'ha.a': HA_ON}),
    # the same from Home Assistant: on, once though it comes in every answer, and off with the next press. What is on is told there
    'climate-ha': (f"{SENDS} --say '12,climate|{KEY}|5|rear_window' --say '36,climate|{KEY_2}|1|rear_window' --exit-after 62", ['[climate] from Home Assistant: rear_window', '[climate] Rear window: sends 1: 0', '[climate] Rear window: sends 0: 0', 'sensor.volvo_from_ha HTTP', '"state":"done"', '"what":"rear_window"',
                   'sensor.volvo_climate_buttons HTTP', '"rear_window":"on"', '"minutes_left"'], {'ha.a': HA_ON}),
    'climate-ha-drives': (f"{SENDS} --car-moves 6,60 --say '12,climate|{KEY}|5|rear_window' --exit-after 36", ['[climate] from Home Assistant: rear_window', '[climate] Rear window: no. Only while the car stands', '"state":"refused"'], {'ha.a': HA_ON}, ['sent to the car', '"state":"done"']),
    'climate-ha-drives-off': (f"{SENDS} --car-moves 50,90 --car-starts 26 --say '12,climate|{KEY}|5|mirrors' --say '36,climate|{KEY_2}|1|mirrors' --exit-after 58", ['[climate] Mirrors: sends 0: 0'], {'ha.a': HA_ON}, ['"state":"refused"']),
    'climate-ha-refused': (f"{SENDS} --send-refused-from 1 --say '12,climate|{KEY}|5|windscreen' --exit-after 36", ['[climate] Windscreen: sends 1: 1', '"state":"refused"'], {'ha.a': HA_ON}, ['"state":"done"']),
    # several in one answer: each is done, beside a sound
    'climate-ha-several': (f"{KNOWS} --says {fan(3)} {recirculation(0)} {air(1, 1, 0)} {' '.join(f"--say '45,climate|{KEY}|5|{n}'" for n in ('rear_window', 'fan_up', 'recirculation', 'air_vents'))} --say '45,sound|{KEY}|5|7' --exit-after 84",
                           ['[climate] Rear window: sends 1: 0', '[climate] Fan: sends 4: 0', '[climate] Recirculation: sends 1: 0', '[climate] Air: sends 2: 0', 'sim: sound 7'], WELL),
    # too old, not one of them, and done in a run before
    'climate-ha-old': (f"{SENDS} --say '12,climate|{KEY}|301|rear_window' --exit-after 36", ['car_to_ha_message', '"state":"left out"', '"what":"rear_window"'], {'ha.a': HA_ON}, ['[climate] from Home Assistant', '[climate] Rear window', 'sent to the car']),
    'climate-ha-unknown': (f"{SENDS} --say '12,climate|{KEY}|5|seat_heating' --say '12,climate|{KEY}|5|mirrors' --exit-after 36", ['[climate] from Home Assistant: mirrors'], {'ha.a': HA_ON}, ['[climate] from Home Assistant: seat']),
    'climate-ha-done': (f"{SENDS} --say '12,climate|{KEY}|5|rear_window' --exit-after 36", ['car_to_ha_message', '[ha] published'], {'ha.a': HA_ON, 'say-done.txt': f'rear_window|{KEY}\nend'.encode()}, ['[climate]', 'sent to the car']),
    # it is noted before it is done
    'climate-ha-ends-it': (f"{SENDS} --send-crash --say '12,climate|{KEY}|5|rear_window' --exit-after 36", ['[climate] from Home Assistant: rear_window'], {'ha.a': HA_ON}),
    # the tests of what is not clear yet, src/controls.rs. One tap sends nothing, two do, and a third puts it back before its time; not while it drives
    'try': (f'{SENDS} {to_end(5)} --shot 9,a.png --tap 10,{test_at(PASSENGER)} --shot 11,d.png --tap 11.5,{test_at(PASSENGER)} --shot 13.5,b.png --tap 16,{test_at(PASSENGER)} --shot 19,c.png --exit-after 21', ['[control] Passenger seat: sends 3', '[control] Passenger seat: ended. Sent, and put back'], {'ha.a': HA_ON}),
    # by itself after 120 seconds, of which 110 go by at once: at 21 here
    'try-whole-time': (f'{SENDS} {to_end(5)} {twice(10, test_at(PASSENGER))} --clock-jump 13,110 --exit-after 26', ['[control] Passenger seat: ended. Sent, and put back'], {'ha.a': HA_ON}),
    'try-one-tap': (f'{SENDS} {to_end(5)} --tap 10,{test_at(PASSENGER)} --shot 11,a.png --exit-after 18', ['[ha] published'], {'ha.a': HA_ON}, ['sent to the car', '[control]']),
    'try-stuck': (f'{SENDS} --send-refused-from 2 {to_end(5)} {twice(10, test_at(PASSENGER))} --tap 14,{test_at(PASSENGER)} --exit-after 26', ['ended. The unit did not take the command to put it back'], {'ha.a': HA_ON}),
    'try-no-library': (f'{HERE} --state 0.3,4 {to_end(5)} {twice(10, test_at(PASSENGER))} --exit-after 18', ['[control] Passenger seat: sent: -1'], {'ha.a': HA_ON}, ['sent to the car', ': ended']),
    'try-drives': (f'{SENDS} --car-moves 6,60 {to_end(5)} {twice(14, test_at(PASSENGER))} --exit-after 22', ['[control] Passenger seat: no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car']),
    'try-drives-off': (f'{SENDS} --car-moves 50,90 --car-starts 15 {to_end(5)} {twice(10, test_at(PASSENGER))} --exit-after 24', ['[control] Passenger seat: ended. '], {'ha.a': HA_ON}),
    'try-ends-it': (f'{SENDS} --send-crash {to_end(5)} {twice(10, test_at(PASSENGER))} --exit-after 20', ['[control] Passenger seat: sends 3'], {'ha.a': HA_ON}, [': ended']),
    # only the one that ended the app is left out
    'try-left-out': (f'{SENDS} {to_end(5)} {twice(10, test_at(PASSENGER))} {twice(13, test_at(AUTO))} --exit-after 20', ['[control] Passenger seat: no. The app ended during this test'], {'ha.a': HA_ON, 'control-test.txt': VERSION + b' Passenger seat running'}),
    # one after the other, each with what it sends and what it puts back; a tap on another while one is under way does nothing
    **{f'control-{n}': (f'{KNOWS} --obeys {more} {to_end(40)} {twice(50, test_at(i))} {twice(54, test_at((i + 1) % 5))} --tap 59,{test_at(i)} --exit-after 63', [f"the car's reading went from {read}"] if read else ['Sent, and put back'], {'ha.a': HA_ON})
       for n, i, more, read in (
        ('seat', SEAT, '--choose 0,GetSeatHeatDriverSetting,0', '0 to 3'), ('seat-was-on', SEAT, '', '1 to 3'), ('passenger', PASSENGER, '', ''), ('temperature', TEMPERATURE, '--set-temperature 12', '12 to 22'),
        ('temperature-high', TEMPERATURE, '--set-temperature 20', '20 to 10'), ('conditioning', CONDITIONING, '', '1 to 0'))},
    # as in the car: its reading does not follow
    'control-stays': (f'{KNOWS} {to_end(40)} --shot 49,a.png {twice(50, test_at(CONDITIONING))} --tap 55,{test_at(CONDITIONING)} --exit-after 59', ["The car's reading stayed at 1"], {'ha.a': HA_ON}),
    # ends the greatest defrosting, and a second later lets the air go by itself. That is all: nothing is put back
    'control-auto': (f'{KNOWS} {to_end(40)} {twice(50, test_at(AUTO))} --exit-after 72', ['[control] Automatic air: '], {'ha.a': HA_ON}),
    # nothing goes out when it could not be put back: not known, LO
    'control-not-known': (f'{SENDS} {to_end(5)} --tap 10,{test_at(SEAT)} --tap 12,{test_at(TEMPERATURE)} --tap 14,{test_at(CONDITIONING)} --exit-after 18', ["Driver's seat: no. What is set now cannot be read", 'Temperature: no. What', 'Air conditioning: no. What'], {'ha.a': HA_ON}, ['sent to the car']),
    'control-not-now': (f'{KNOWS} --set-temperature 3 {to_end(40)} --tap 50,{test_at(TEMPERATURE)} --exit-after 54', ['Temperature: no. '], {'ha.a': HA_ON}, ['sent to the car']),
    # the driver display, a message read aloud, a short sound. By two taps while the car stands, and each only then from Home Assistant
    'say-text': (f'{SAY_TAPS} --shot 9,a.png --tap 10,{SAY_TEXT} --shot 11,b.png --tap 11.5,{SAY_TEXT} --shot 13.5,c.png --exit-after 16', ['[say] Driver display: sends 14 bytes', "sim: now playing 'Car to HA test'", '[say] Driver display: sent: 1'], {'ha.a': HA_ON}, ['sim: speech', 'sim: sound']),
    'say-message': (f'{SAY_TAPS} {twice(10, SAY_MESSAGE)} --shot 12.5,a.png --shot 20,b.png --exit-after 22', ['[say] Read aloud: starts', 'sim: speech starts in 0', f'[say] Read aloud: started: {GOES}, language 0', '[say] Read aloud: reads 30 bytes',
                    "sim: speech reads 'This is a test from Car to HA.'", '[say] Read aloud: read: 0', 'sim: speech ends', '[say] Read aloud: ended'], {'ha.a': HA_ON}, ['sim: now playing', 'sim: sound']),
    'say-message-language': (f'{SAY_TAPS} --speech-language 9 {twice(10, SAY_MESSAGE)} --exit-after 20', ['sim: speech starts in 9', f'[say] Read aloud: started: {GOES}, language 9', '[say] Read aloud: ended'], {'ha.a': HA_ON}),
    # another sound at each test
    'say-sound': (f'{SAY_TAPS} {twice(10, SAY_SOUND)} {twice(17, SAY_SOUND)} --shot 13,a.png --exit-after 21', ['[say] Short sound: plays ', '[say] Short sound: sent: 1'], {'ha.a': HA_ON}, ['sim: speech', 'sim: now playing']),
    'say-one-tap': (f'{SAY_TAPS} --tap 10,{SAY_TEXT} --tap 17,{SAY_MESSAGE} --tap 24,{SAY_SOUND} --exit-after 31', ['[ha] published'], {'ha.a': HA_ON}, [MADE, '[say]', *SPOKEN]),
    'say-drives': (f'{SAYS} --car-moves 6,60 {to_end(5)} {twice(14, SAY_TEXT)} {twice(17, SAY_MESSAGE)} {twice(20, SAY_SOUND)} --exit-after 24', [f'[say] {name}: no. Only while the car stands' for name in ('Driver display', 'Read aloud', 'Short sound')], {'ha.a': HA_ON}, [MADE, *SPOKEN]),
    # one thing at a time: the sound is asked for while the message is read
    'say-busy': (f'{SAY_TAPS} {twice(10, SAY_MESSAGE)} --tap 12.2,{SAY_SOUND} --tap 13.2,{SAY_SOUND} --exit-after 22', ['[say] Read aloud: ended'], {'ha.a': HA_ON}, ['sim: sound']),
    'say-no-library': (f'{HERE} --state 0.3,4 {to_end(5)} {twice(10, SAY_TEXT)} {twice(17, SAY_MESSAGE)} {twice(24, SAY_SOUND)} --exit-after 28', ['[say] Driver display: sent: -1', '[say] Read aloud: no. ', '[say] Short sound: sent: -1'], {'ha.a': HA_ON}, SPOKEN),
    'say-refused': (f'{SAY_TAPS} --says-refuse text --says-refuse message --says-refuse sound {twice(10, SAY_TEXT)} {twice(17, SAY_MESSAGE)} {twice(24, SAY_SOUND)} --exit-after 28',
                    ['[say] Driver display: sent: 0', 'sim: speech starts in 0', '[say] Read aloud: no. ', '[say] Short sound: sent: 0'], {'ha.a': HA_ON}, ['sim: speech reads']),
    # speech that does not come about: it is ended wherever a start was asked for
    'say-message-no-language': (f'{SAY_TAPS} --speech-language 255 {twice(10, SAY_MESSAGE)} --exit-after 16', ['[say] Read aloud: starts', '[say] Read aloud: no. '], {'ha.a': HA_ON}, ['sim: speech']),
    'say-message-not-started': (f'{SAY_TAPS} --speech-started {1 - GOES} {twice(10, SAY_MESSAGE)} --exit-after 18', [f'[say] Read aloud: started: {1 - GOES}', 'sim: speech ends'], {'ha.a': HA_ON}, ['sim: speech reads']),
    'say-message-no-start': (f'{SAY_TAPS} --speech-started never {twice(10, SAY_MESSAGE)} --exit-after 52', ['sim: speech starts in 0', 'sim: speech ends'], {'ha.a': HA_ON}, ['sim: speech reads', '[say] Read aloud: started: ']),
    # the unit takes the sound for something else, and a voice that did not finish
    'say-message-taken': (f'{SAY_TAPS} --speech-taken 1 {twice(10, SAY_MESSAGE)} --exit-after 24', ['sim: the sound is taken away', 'interrupted', 'sim: speech ends', '[say] Read aloud: ended'], {'ha.a': HA_ON}, ['[say] Read aloud: read: 0']),
    'say-message-not-read': (f'{SAY_TAPS} --speech-read 2 {twice(10, SAY_MESSAGE)} --exit-after 24', ['[say] Read aloud: read: 2', 'sim: speech ends', '[say] Read aloud: no. '], {'ha.a': HA_ON}),
    'say-message-no-end': (f'{SAY_TAPS} --speech-read never {twice(10, SAY_MESSAGE)} --exit-after 80', ['sim: speech reads', 'sim: speech ends'], {'ha.a': HA_ON}, ['[say] Read aloud: read: ']),
    # one ends the app in the call; at the next start that one is left out, and another one goes
    **{f'say-{n}-ends-it': (f'{SAY_TAPS} --says-crash {n} {twice(10, say_at(i))} --exit-after 20', [f'[say] {name}: {last}'], {'ha.a': HA_ON}, [f'[say] {name}: {after}'])
       for i, n, name, last, after in ((0, 'text', 'Driver display', 'sends 14 bytes', 'sent: '), (1, 'message', 'Read aloud', 'starts', 'started: '), (2, 'sound', 'Short sound', 'plays ', 'sent: '))},
    **{f'say-{n}-left-out': (f'{SAY_TAPS} --says-crash {n} {twice(10, say_at(i))} {twice(14, say_at((i + 1) % 3))} --exit-after 28', [f'[say] {name}: no. ', other], {'ha.a': HA_ON, 'say-test.txt': VERSION + kept}, [never])
       for i, n, name, kept, never, other in ((0, 'text', 'Driver display', b' r--', 'sim: now playing', '[say] Read aloud: ended'), (1, 'message', 'Read aloud', b' -r-', 'sim: speech', '[say] Short sound: sent: 1'),
                                              (2, 'sound', 'Short sound', b' --r', 'sim: sound', '[say] Driver display: sent: 1'))},
    # from Home Assistant: also while the car drives, and once, though it comes in every answer
    'say-ha-text': (f"{SAYS} --say '0,text|{KEY}|5|Hello from home | Ąžuolas' --exit-after 34", ['[say] from Home Assistant: text', "sim: now playing 'Hello from home | Ąžuolas'", '[say] Driver display: sent: 1', 'sensor.volvo_from_ha HTTP', '"state":"shown"', '"what":"text"'], WELL),
    'say-ha-message': (f"{SAYS} --car-moves 50,90 --say '0,message|{KEY}|5|Dinner is ready' --exit-after 34", ['[say] from Home Assistant: message', "sim: speech reads 'Dinner is ready'", '[say] Read aloud: ended', '"state":"read aloud"', '"what":"message"'], WELL),
    'say-ha-sound': (f"{SAYS} --say '0,sound|{KEY}|5|7' --exit-after 34", ['[say] from Home Assistant: sound', 'sim: sound 7', '[say] Short sound: sent: 1', '"state":"played"', '"what":"sound"'], WELL),
    'say-ha-https': (f"{SAYS} --tls good.pem --say '0,sound|{KEY}|5|7' --exit-after 36", ['secure connection', 'sim: sound 7'], {**OUT_ON, 'say-test.txt': VERSION + b' www'}),
    # one after the other; and a second press, which has another key
    'say-ha-all': (f"{SAYS} --say '0,text|{KEY}|5|Hello from home' --say '0,message|{KEY}|5|Dinner is ready' --say '0,sound|{KEY}|5|7' --exit-after 64", ["sim: now playing 'Hello from home'", "sim: speech reads 'Dinner is ready'", 'sim: sound 7'], WELL),
    'say-ha-again': (f"{SAYS} --say '0,sound|{KEY}|5|2' --say '24,sound|{KEY_2}|1|2' --exit-after 48", ['sim: sound 2'], WELL),
    'say-ha-not-tested': (f"{SAYS} --say '0,text|{KEY}|5|Hello from home' --say '0,message|{KEY}|5|Dinner is ready' --say '0,sound|{KEY}|5|7' --exit-after 64",
                          [f'[say] {name}: not tested in the car yet' for name in ('Driver display', 'Read aloud', 'Short sound')] + ['"state":"not tested yet"'], {'ha.a': HA_ON}, [MADE, *SPOKEN]),
    # tested in another version: that one counts, and what ended the app there is only not tested here
    'say-ha-another-version': (f"{SAYS} --say '0,text|{KEY}|5|Hello from home' --say '0,message|{KEY}|5|Dinner is ready' --exit-after 44", ["sim: now playing 'Hello from home'", '[say] Read aloud: not tested in the car yet'], {'ha.a': HA_ON, 'say-test.txt': b'0.0.1 wrw'}, ['sim: speech']),
    'say-ha-left-out': (f"{SAYS} --say '0,sound|{KEY}|5|7' --exit-after 34", ['"state":"left out"'], {'ha.a': HA_ON, 'say-test.txt': VERSION + b' wwr'}, [MADE, *SPOKEN]),
    # too old, and out of a time that is still to come; but clocks that differ a little do no harm
    'say-ha-old': (f"{SAYS} --say '0,text|{KEY}|301|Hello from home' --say '0,message|{KEY}|-100|Dinner is ready' --say '0,sound|{KEY}|86400|7' --exit-after 44", ['"state":"left out"'], WELL, ['[say] from Home Assistant', MADE, *SPOKEN]),
    'say-ha-clock': (f"{SAYS} --say '0,sound|{KEY}|-30|7' --exit-after 24", ['sim: sound 7'], WELL),
    'say-ha-refused': (f"{SAYS} --says-refuse sound --say '0,sound|{KEY}|5|7' --exit-after 34", ['[say] Short sound: sent: 0', '"state":"refused"'], WELL),
    # what was done in a run before is known, and when that cannot be told, it is not done
    'say-ha-done': (f"{SAYS} --say '0,text|{KEY}|5|Hello from home' --say '0,sound|{KEY}|5|7' --exit-after 24", ['car_to_ha_message', '[ha] published'], {**WELL, 'say-done.txt': f'text|{KEY}\nsound|{KEY}\nend'.encode()}, ['[say]', MADE, *SPOKEN]),
    'say-ha-done-damaged': (f"{SAYS} --say '0,sound|{KEY}|5|7' --exit-after 24", ['[say] Short sound: no. '], {**WELL, 'say-done.txt': b'text|2026-1'}, [MADE, *SPOKEN]),
    # an empty text clears the display, an empty message is none
    'say-ha-empty': (f"{SAYS} --say '0,text|{KEY}|5|' --say '0,message|{KEY}|5|' --exit-after 44", ["sim: now playing ''", '[say] Read aloud: no. '], WELL, ['sim: speech']),
    # it is noted before it is done: an app that ended in it does not do it again
    'say-ha-ends-it': (f"{SAYS} --says-crash sound --say '14,sound|{KEY}|5|7' --exit-after 34", ['[say] Short sound: plays 7'], WELL, ['[say] Short sound: sent: ']),
    # cut where a letter begins
    'say-ha-long': (f"{SAYS} --say '0,text|{KEY}|5|{LONG_TEXT}žžžž' --say '0,message|{KEY}|5|{LONG_MESSAGE}žžžž' --exit-after 64", [f"sim: now playing '{LONG_TEXT}'", '[say] Driver display: sends 62 bytes', f"sim: speech reads '{LONG_MESSAGE}'", '[say] Read aloud: reads 199 bytes'], WELL),
    'say-ha-controls': (f'{SAYS} --say-answer 0,controls --exit-after 24', ["sim: now playing 'Ring the bell'"], WELL),
    'say-ha-none': (f'{SAYS} --exit-after 24', ['car_to_ha_message', '[ha] published'], WELL, ['[say]', MADE, *SPOKEN]),
    # answers that are none: nothing comes of them, and the good one after them is still taken
    'say-ha-malformed': (f"{SAYS} {' '.join(f'--say-answer {11 * i},{n}' for i, n in enumerate(SAY_BAD))} --say '{11 * len(SAY_BAD)},sound|{KEY}|5|4' --exit-after {11 * len(SAY_BAD) + 24}", ['sim: sound 4'], WELL, ['sim: speech', 'sim: now playing', '[climate]']),
    # the speed that comes with the navigation's mileage goes before that of the position, which is there until then
    'speed': (f'{UNIT} --car-moves 50,90 --nav-speed 0,52 --state 0.3,4 {OPEN_CAR} --shot 60,a.png --exit-after 78', ['[unit] speed: 52, position ', '[unit] mileage: [90, 52, 83124]', 'sensor.volvo_nav_mileage HTTP'], {'ha.a': HA_ON}, ['volvo_nav_speed', 'sim: the position is asked for anew']),
    # it stops coming: that of the position again, and after half a minute the app asks anew
    'speed-stops': (f'{UNIT} --car-moves 50,90 --nav-speed 0,52 --nav-quiet 60 --state 0.3,4 --exit-after 118', ['sim: the position is asked for anew'], {'ha.a': HA_ON}, ['volvo_nav_speed']),
    # not a speed: that of the position, and the mileage all the same. It does come, so nothing is asked anew
    'speed-too-high': (f'{UNIT} --car-moves 50,90 --nav-speed 0,301 --state 0.3,4 --exit-after 84', ['[unit] mileage: [90, 301, 83124]', 'sensor.volvo_nav_mileage HTTP'], {'ha.a': HA_ON}, ['"state":301,', 'sim: the position is asked for anew']),
    'speed-below-0': (f'{UNIT} --car-moves 50,90 --nav-speed 0,-3 --state 0.3,4 --exit-after 72', ['[unit] mileage: [90, -3, 83124]', 'sensor.volvo_nav_mileage HTTP'], {'ha.a': HA_ON}, ['"state":-3,']),
    # a car that stands is left alone, though nothing comes for longer than that
    'speed-stands': (f'{UNIT} --state 0.3,4 --exit-after 88', ['[unit] mileage: goes well'], {'ha.a': HA_ON}, ['[unit] speed', 'sim: the position is asked for anew']),
    # it stands only if both say so: for the climate and for the tests
    **{f'speed-moves-by-{n}': (f'{UNIT} --sender {more} --state 0.3,4 --tap 55,{CL_REAR} {to_end(57)} {twice(61, test_at(PASSENGER))} --exit-after 65', ['[climate] Rear window: no. Only while the car stands', '[control] Passenger seat: no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car'])
       for n, more in (('car', '--nav-speed 0,12'), ('position', '--car-moves 6,60 --nav-speed 0,0'))},
    'speed-both-stand': (f'{UNIT} --sender --nav-speed 0,0 --state 0.3,4 --tap 55,{CL_REAR} --exit-after 59', ['[climate] Rear window: sends 1: 0'], {'ha.a': HA_ON}),
    'speed-ends-it': (f'{UNIT} --unit-crash speed --nav-quiet 51 --car-moves 50,90 --state 0.3,4 --exit-after 100', ['[unit] speed: asks again'], {'ha.a': HA_ON}, ['sim: the position is asked for anew']),
    'speed-left-out': (f'{UNIT} --unit-crash speed --nav-quiet 51 --car-moves 50,90 --state 0.3,4 --exit-after 100', ['[unit] speed: left out', 'volvo_nav_mileage HTTP'], {'ha.a': HA_ON, 'speed-test.txt': VERSION + b' asks'}, ['[unit] speed: asks again']),
    'speed-another': (f'{UNIT} --unit-other --car-moves 50,90 --state 0.3,4 --exit-after 100', ['another library: no mileage'], {'ha.a': HA_ON}, ['"source":"car"', 'sim: the position is asked for anew']),
    'fuel-none': (f'{HERE} --state 0.3,4 --exit-after 24', ['AppSettingLib.dll: error 126', '[ha] published'], {'ha.a': HA_ON}, ['fuel_']),
    'fuel-ends-it': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['asks AppSettingLib'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 1'}, ['[set] goes well']),
    'fuel-left-out': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['[set] left out', '[ha] published'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 2'}, ['asks AppSettingLib']),
    # speed and heading from the position alone
    'drive': (f'{HERE} --car-moves 50,250 --state 0.3,4 {OPEN_CAR} --shot 8,a.png --exit-after 14', ['volvo_speed', '"state":250,', '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear']),
    'drive-slowly': (f'{HERE} --car-moves 6,0 --state 0.3,4 --exit-after 14', ['"state":6,', 'deg=0'], {'ha.a': HA_ON}),
    'no-library': (f'--state 0.3,4 {OPEN_CAR} --shot 3.4,a.png --exit-after 4', ['QtVictoriaIF.dll: error 126', 'source: Nothing', 'sensor.volvo_log HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed', '_car_values', '48.8', '_day_or_night', '_satellites']),
    'other-size': (f'{HERE} --car-size 900 --state 0.3,4 --exit-after 4', ['signals: 900 bytes', 'source: Car', GPS, '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear', ' car=']),
    'no-signals': (f'{HERE} --no-export GetInfo --state 0.3,4 --exit-after 4', ['misses ?GetInfo@', 'source: Car', GPS], {'ha.a': HA_ON}, ['volvo_gear']),
    'no-position': (f'{HERE} --no-export RequestGNSSData --state 0.3,4 --exit-after 4', ['source: Car', '[car] changed', 'sensor.volvo_log HTTP', 'sensor.volvo_app HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed']),
    'car-ends-it': (f'{HERE} --car-crash --state 0.3,4 --exit-after 4', [], {'car-tries.txt': b'1'}, ['source:']),
    'held-back': (f'{HERE} --car-crash --state 0.3,4 {OPEN_CAR} --shot 3.4,a.png --exit-after 4', ['source: HeldBack', 'first frame'], {'ha.a': HA_ON, 'car-tries.txt': b'2'}, ['_gps', '_speed', '_car_values', '_day_or_night', '_satellites']),
    'firewall-1': (f'{HERE} --firewall 1 --state 0.3,4 --exit-after 6', ['publish failed: Net(Connect(10013))', 'way 1', '[ha] published'], {'ha.a': HA_LAN}, ['way 2']),
    'firewall-2': (f'{HERE} --firewall 2 --late --state 0.3,4 --exit-after 9', ['publish failed: Net(Connect(10013))', 'way 2', '[ha] published'], {'ha.a': HA_LAN}, ['way 3']),
    'firewall-3': (f'{HERE} --firewall 3 --state 0.3,4 --exit-after 12', ['way 3', '[ha] published'], {'ha.a': HA_LAN}),
    'no-framework': (f'{HERE} --firewall 3 --no-export RequestStreamControl --state 0.3,4 --exit-after 6', ['no StreamCore', 'way 3', '[ha] published'], {'ha.a': HA_LAN}),
    'refused': (f'{HERE} --firewall 9 --state 0.3,4 --shot 34,a.png --exit-after 45', ['way 3', 'publish failed: Net(Connect(10013))'], {'ha.a': HA_LAN}, ['[ha] published']),
    'no-server': (f'{HERE} --net-error 10061 --late --state 0.3,4 --exit-after 4', ['publish failed: Net(Connect(10061))'], {'ha.a': HA_ON}, ['way 1']),
    # CarToHa.txt on the stick: as Notepad may save it, and with the address as it stands in a browser
    'stick': (f'{HERE} --state 0.3,4 --shot 3,a.png --exit-after 14', ['set up from the USB stick', GPS, '[ha] published'],
              {'UH1/CarToHa.txt': b'\xef\xbb\xbf# my car\r\nserver = http://127.0.0.1:8123/\r\ntoken = NEWTOKEN.a-b_c\r\n'}),
    'stick-utf16': (f'{HERE} --state 0.3,4 --exit-after 4', ['set up from the USB stick'],
                    {'ha.a': HA_OFF, 'UH1/CarToHa.txt.txt': b'\xff\xfe' + 'Token: "NEWTOKEN.a-b_c"\r\nServer: 127.0.0.1\r\nPort: 8124\r\nPrefix: v60\r\nPublish: no'.encode('utf-16-le')}, ['sim: sent']),
    # nothing of these may be used, least of all a server without a token
    'stick-no-token': (f'{HERE} --state 0.3,4 --shot 3,a.png --exit-after 4', ['CarToHa.txt: no token in it'], {'ha.a': HA_OFF, 'UH1/CarToHa.txt': b'server = 10.9.8.7\ntoken =\n'}, ['set up from']),
    'stick-http-out': (f'{HERE} --state 0.3,4 --exit-after 4', ['CarToHa.txt: over the internet only https'], {'ha.a': HA_OFF, 'UH1/CarToHa.txt': b'server = http://ha.example.org\ntoken = NEWTOKEN\n'}, ['set up from']),
    # https over the internet: a round of all requests on one connection, and nothing for a server that cannot prove its name
    'https': (f'{HERE} --tls good.pem --state 0.3,4 --shot 11,a.png --exit-after 36', ['secure connection, TLSv1.2 ECDHE-ECDSA', GPS, 'volvo_speed', '[ha] published'], OUT),
    'https-rsa': (f'{HERE} --tls rsa.pem --state 0.3,4 --exit-after 12', ['secure connection, TLSv1.2 ECDHE-RSA', GPS, '[ha] published'], OUT),
    'https-token': (f'{HERE} --tls good.pem --http 401 --state 0.3,4 --exit-after 12', ['publish failed: Status(401)'], OUT),
    'https-name': (f'{HERE} --tls name.pem --state 0.3,4 --exit-after 12', ['publish failed: Tls(56)'], OUT, ['sim: sent']),
    'https-old': (f'{HERE} --tls old.pem --state 0.3,4 --exit-after 12', ['publish failed: Tls(54)'], OUT, ['sim: sent']),
    'https-stranger': (f'{HERE} --tls good.pem --state 0.3,4 --exit-after 12', ['publish failed: Tls(62)'], OUT, ['sim: sent']),
    'https-no-clock': (f'{HERE} --tls good.pem --no-clock --state 0.3,4 --exit-after 12', ['publish failed: Tls(54)'], OUT, ['sim: sent']),
    'https-firewall-1': (f'{HERE} --tls good.pem --firewall 1 --state 0.3,4 --exit-after 14', ['Connect(10013)', 'way 1', '[ha] published'], OUT, ['way 2']),
    'https-firewall-3': (f'{HERE} --tls good.pem --firewall 3 --late --state 0.3,4 --exit-after 17', ['way 3', 'addresses (2)', '[ha] published'], OUT),
    'stick-bad-token': (f'{HERE} --state 0.3,4 --exit-after 4', ['CarToHa.txt: the token has'], {'ha.a': HA_OFF, 'UH1/CarToHa.txt': b'server = 127.0.0.1\ntoken = NEW TOKEN\n'}, ['set up from']),
    'token': (f'{HERE} --http 401 --state 0.3,4 --exit-after 4', ['publish failed: Status(401)'], {'ha.a': HA_ON}),
}
# what must stand in say-test.txt in the end
SAY_KEPT = {'say-text': b'w--', 'say-message': b'-w-', 'say-sound': b'--w', 'say-text-ends-it': b'r--', 'say-message-ends-it': b'-r-', 'say-sound-ends-it': b'--r', 'say-ha-ends-it': b'wwr',
            'say-text-left-out': b'rw-', 'say-message-left-out': b'-rw', 'say-sound-left-out': b'w-r', 'say-ha-text': b'www', 'say-ha-message': b'www', 'say-ha-left-out': b'wwr'}
# all that the climate's buttons and the tests send
SENT = {'heat-rear': ['A80A 01', 'A80A 00'], 'heat-mirrors': ['A80B 01', 'A80B 00'], 'heat-windscreen': ['A807 01', 'A807 00'], 'heat-ten-minutes': ['A80A 01', 'A80B 01', 'A80A 00', 'A80B 00'], 'heat-drives-off': ['A80A 01', 'A80A 00'],
        'heat-bounce': ['A80A 01'], 'heat-refused': ['A80A 01', 'A80A 01'], 'heat-off-refused': ['A80A 01'] + ['A80A 00'] * 5, 'climate-drives-back': ['A802 02', 'A801 01', 'A802 00', 'A801 04'],
        'fan': ['A105 0c', 'A105 0d', 'A105 0c'], 'fan-obeys': ['A105 0c', 'A105 0d', 'A105 0c'], 'fan-most': ['A105 0e'], 'fan-least': ['A105 09'], 'fan-refused': ['A105 0c', 'A105 0c'], 'fan-own-button': ['A105 0c', 'A105 0a'],
        'recirculation': ['A802 02', 'A802 00'], 'recirculation-own-button': ['A802 02', 'A802 02'], 'air': ['A801 02', 'A801 01', 'A801 04'], 'air-automatic': ['A801 00', 'A801 07'], 'air-own-button': ['A801 00', 'A801 02', 'A801 05'],
        'climate-ha': ['A80A 01', 'A80A 00'], 'climate-ha-drives-off': ['A80B 01', 'A80B 00'], 'climate-ha-refused': ['A807 01'], 'climate-ha-several': ['A80A 01', 'A105 0c', 'A802 02', 'A801 01'], 'climate-ha-unknown': ['A80B 01'], 'climate-ha-ends-it': ['A80A 01'],
        'speed-both-stand': ['A80A 01'], 'try': [SEAT_ON, SEAT_OFF], 'try-whole-time': [SEAT_ON, SEAT_OFF], 'try-stuck': [SEAT_ON] + [SEAT_OFF] * 5, 'try-drives-off': [SEAT_ON, SEAT_OFF], 'try-ends-it': [SEAT_ON], 'try-left-out': ['A806 00', 'A801 07'],
        'control-seat': ['A804 0300', 'A804 0000'], 'control-seat-was-on': ['A804 0300', 'A804 0100'], 'control-passenger': [SEAT_ON, SEAT_OFF], 'control-temperature': ['A103 160000', 'A103 0c0000'], 'control-temperature-high': ['A103 0a0000', 'A103 140000'],
        'control-conditioning': ['A101 00', 'A101 01'], 'control-stays': ['A101 00', 'A101 01'], 'control-auto': ['A806 00', 'A801 07']}
# where the speed that is told comes from, one after the other
SOURCES = {'speed': ['gps', 'car'], 'speed-stops': ['gps', 'car', 'gps', 'car'], 'speed-too-high': ['gps'], 'speed-below-0': ['gps'], 'speed-left-out': ['gps', 'car', 'gps'], 'speed-another': ['gps']}
# how often what is done
SAY_COUNTS = {'say-text': (1, 0, 0), 'say-message': (0, 1, 0), 'say-sound': (0, 0, 2), 'say-ha-text': (1, 0, 0), 'say-ha-message': (0, 1, 0), 'say-ha-sound': (0, 0, 1), 'say-ha-https': (0, 0, 1), 'say-ha-all': (1, 1, 1),
              'say-ha-again': (0, 0, 2), 'say-ha-another-version': (1, 0, 0), 'say-ha-refused': (0, 0, 1), 'say-ha-long': (1, 1, 0), 'say-ha-malformed': (0, 0, 1)}
# what must be kept in the end: the settings, and the file that counts the tries
SETTINGS = {'stick': b'127.0.0.1\n8123\nNEWTOKEN.a-b_c\nvolvo\n1\n1', 'stick-utf16': b'127.0.0.1\n8124\nNEWTOKEN.a-b_c\nv60\n0\n1',
            'log-off': HA_NO_LOG[16:], 'log-off-stick': b'127.0.0.1\n8123\nNEWTOKEN.a-b_c\nvolvo\n1\n0', 'log-off-tap': HA_NO_LOG[16:], 'log-on-again': HA_ON[16:] + b'\n1',
            'https': b'https://ha.example.org\n443\nNEWTOKEN.a-b_c\nvolvo\n1\n1', 'stick-no-token': HA_OFF[16:], 'stick-http-out': HA_OFF[16:], 'stick-bad-token': HA_OFF[16:], 'stick-bad-button': HA_OFF[16:]}
KEPT_BUTTONS = {'stick-buttons': BUTTONS[16:], 'stick-no-buttons': b'', 'stick-bad-button': BUTTONS[16:]}
TRIES = {'car': b'0', 'car-ends-it': b'2', 'held-back': b'1', 'no-library': b'1'}


def certificates():
    """A stand-in for one of the authorities in host/roots.h, and what it has signed. The app itself knows no test authority:
    in a copy of the program, one real authority's public key is replaced by the stand-in's."""
    day = datetime.timedelta(days=1)
    now = datetime.datetime.now(datetime.timezone.utc)
    roots = (Path(__file__).resolve().parents[1] / 'host/roots.h').read_text().split('/* GTS Root R4,')[1]
    dn, q = (bytes(map(int, m.replace('\n', '').rstrip(', ').split(','))) for m in re.findall(r'\{\n([\d,\s]+)\}', roots)[:2])
    printable = _ASN1Type.PrintableString
    ca = x509.Name([x509.NameAttribute(NameOID.COUNTRY_NAME, 'US'), x509.NameAttribute(NameOID.ORGANIZATION_NAME, 'Google Trust Services LLC', printable),
                    x509.NameAttribute(NameOID.COMMON_NAME, 'GTS Root R4', printable)])
    assert ca.public_bytes() == dn
    ca_key = ec.generate_private_key(ec.SECP384R1())
    (out / 'certs').mkdir(parents=True)
    for name, host, key, end in (('good', 'ha.example.org', ec.generate_private_key(ec.SECP256R1()), 30), ('rsa', '*.example.org', rsa.generate_private_key(65537, 2048), 30),
                                 ('name', 'ha.example.net', ec.generate_private_key(ec.SECP256R1()), 30), ('old', 'ha.example.org', ec.generate_private_key(ec.SECP256R1()), -2)):
        c = (x509.CertificateBuilder().subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, host)])).issuer_name(ca).public_key(key.public_key())
             .serial_number(x509.random_serial_number()).not_valid_before(now - 40 * day).not_valid_after(now + end * day)
             .add_extension(x509.SubjectAlternativeName([x509.DNSName(host)]), False).sign(ca_key, hashes.SHA384()))
        (out / f'certs/{name}.pem').write_bytes(c.public_bytes(serialization.Encoding.PEM) + key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    shutil.copytree(pkg, out / 'pkg-test')
    exe = (pkg / 'cartoha.exe').read_bytes()
    assert exe.count(q) == 1
    (out / 'pkg-test/cartoha.exe').write_bytes(exe.replace(q, ca_key.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)))


def scene(name):
    args, want, seed, never = (*SCENES[name], [])[:4]
    d = out / name
    data = d / 'root/HDD3/Qt/0x000000E7/data'
    data.mkdir(parents=True)
    (d / 'root/UH1').mkdir()
    (d / 'root/Windows').mkdir()
    (data / 'view.log').write_bytes(RUN_BEFORE)
    (data / 'before.log').write_bytes(b'and the one before it')
    for rec, raw in (seed or {}).items():
        to = d / 'root' / rec if '/' in rec else data / rec
        to.parent.mkdir(parents=True, exist_ok=True)
        to.write_bytes(raw)
    args = re.sub(r'\w+\.pem', lambda m: str(out / 'certs' / m[0]), args)
    program = out / 'pkg-test' if '--tls' in args and name != 'https-stranger' else pkg
    args = re.sub(r'(?<=,)(\w+\.png)', lambda m: str(d / m[1]), args)
    no_car = [] if '--car ' in args else ['--without', 'qtvictoriaif.dll']
    p = subprocess.run([str(SIM), str(program / 'cartoha.exe'), '--id', '0x000000E7', '--sdk', str(SDK),
                        *no_car, '--root', str(d / 'root'), *shlex.split(args)],
                       capture_output=True, text=True, timeout=450)
    log = p.stdout + p.stderr
    (d / 'log.txt').write_text(log)
    bad = [ln for ln in log.splitlines() if re.search('PROBLEM|ERROR|NOT |panick', ln)] + [f'exit code {p.returncode}'] * (p.returncode != (5 if name in ('car-ends-it', 'fuel-ends-it', 'oil-ends-it', 'unit-ends-it', 'choices-end-it', 'more-ends-it', 'try-ends-it', 'climate-ha-ends-it', 'service-ends-it', 'list-ends-it', 'say-text-ends-it', 'say-message-ends-it', 'say-sound-ends-it', 'say-ha-ends-it', 'speed-ends-it') else 0))
    bad += [f'no {t!r} in the log' for t in want if t not in log] + [f'{t!r} is in the log' for t in never if t in log]
    if name in SETTINGS:
        kept = max((f.read_bytes() for f in data.glob('ha.?')), key=lambda b: struct.unpack('<I', b[4:8]), default=b'')[16:]
        if kept != SETTINGS[name]:
            bad.append(f'settings kept: {kept}')
        bad += [f'{f} was changed' for f, raw in seed.items() if '/' in f and (d / 'root' / f).read_bytes() != raw]
    if name in KEPT_BUTTONS:
        kept = max((f.read_bytes() for f in data.glob('buttons.?')), key=lambda b: struct.unpack('<I', b[4:8]), default=b'')[16:]
        if kept != KEPT_BUTTONS[name]: bad.append(f'buttons kept: {kept}')
    if name.startswith('button') and log.count('sent POST /api/services/') > 1: bad.append('sent more than once')
    if name == 'ignition-shortly':
        told_on = re.findall(r'volvo_ignition HTTP.*?"state":"(\w+)"', log)
        if told_on != ['on', 'off', 'on']: bad.append(f'ignition told: {told_on}')
        if 0 <= log.find('volvo_vent_air') < log.find('[ha] published'): bad.append('the air was told at once')
    if name in ('climate', 'climate-door'):
        told = lambda what: re.findall(rf'volvo_{what} HTTP.*?"state":"?(\w+)', log)
        if told('climate') != ['on', 'off', 'on']: bad.append(f'climate told: {told("climate")}')
        if name == 'climate' and told('fan') != ['1', '0', '3']: bad.append(f'fan told: {told("fan")}')
    if name == 'choices-end-it' and (data / 'choice-tries.txt').read_bytes() != VERSION + b' 2': bad.append('the try is not counted')
    if name in TRIES and (data / 'car-tries.txt').read_bytes() != TRIES[name]:
        bad.append(f'tries: {(data / "car-tries.txt").read_bytes()}')
    written = b''.join(f.read_bytes() for f in (d / 'root').rglob('*.log')).decode('ascii', 'replace')
    if not written: bad.append('no log')
    if name.startswith(('button', 'stick-b', 'stick-no-b')) and any(w in written for w in ('cover.gate', 'light.hall', 'Gate', 'Heating')): bad.append('the buttons are named in the log')
    bad += [f'{t} is in the app\'s own log' for t in ('51.477', '185320440', 'TESTTOKEN', 'NEWTOKEN', '192.168.1.50', '10.9.8.7', 'ha.example') if t in written]
    bad += [f'no {s}' for s in re.findall(r'\w+\.png', SCENES[name][0]) if not (d / s).exists()]
    bad += [f'{f} is not on the USB stick' for f in ('CarToHa.log', 'CarToHa-before.log') if name != 'car-ends-it' and not (d / 'root/UH1' / f).exists()]
    rounds = sum('[ha] published' in ln for ln in log.splitlines() if not ln.startswith('sim: sent'))    # a slow one is told in the log that is sent, too
    if name in ('often', 'seldom') and rounds != (4 if name == 'often' else 2):
        bad.append(f'sent {rounds} times')
    # the log that was sent: nothing private in it, and all lines once and in their order
    told = [json.loads(m[1]) for m in re.finditer(r'^sim: sent POST /api/states/sensor\.\w+_log HTTP.*? \|  \| (\{.*\})$', log, re.M)]
    text = ''.join(j['attributes']['text'] for j in told)
    bad += [f'{t} is in the log that was sent' for t in ('51.477', '185320440', 'TESTTOKEN', 'NEWTOKEN', '192.168.1.50', '10.9.8.7', 'ha.example') if t in text]
    bad += ['a part of the log is too long'] * any(len(json.dumps(j['attributes'])) > 16000 or len(j['state']) > 255 for j in told)
    if name.startswith('opened-'):
        doors = re.findall(r'volvo_other_doors HTTP.*?"state":"(\w+)"', log)
        if doors[-2:] != ['on', 'off']: bad.append(f'doors told: {doors}')
    if name in ('log', 'log-offline'):
        runs = [LONG_LOG[LONG_LOG.index(b'06:00:00 [x] line 5\r'):]] * (name == 'log') + [(data / 'run-3.log').read_bytes()]
        left_out = r'^(\d\d:\d\d:\d\d )?(\[car\] (fix=|a little:|has )|\[ha\] (sending|published)|\[qt|\[tele\] .* gear=|\[ui\] .* frames in |$)'
        lines = [ln for r in runs for ln in re.sub(r'[^\x20-\x7e\n]', '?', r.decode('latin-1').replace('\r', '')).split('\n') if not re.search(left_out, ln)]
        lines = [re.sub(r'(\[car\] changed.*?) fix=.*', r'\1', ln) for ln in lines]
        if ' fix=' in text or 'kmh=' in text or '[car] changed car=' not in text: bad.append('the car lines in the log that was sent are not as they should be')
        got = [ln for ln in text.split('\n') if ln and '[ha] published' not in ln]
        if got != lines[:len(got)] or len(lines) - len(got) > 6 or len(got) < (900 if name == 'log' else 20):
            at = next((i for i, (a, b) in enumerate(zip(got, lines)) if a != b), -1)
            bad.append(f'the log that was sent is another one: {len(got)} lines of {len(lines)}, first {got[at:at + 1]} for {lines[at:at + 1]}')
    if name.startswith(('log-off-', 'log-on')) or name == 'log-off':
        states = [j['state'] for j in told]
        whole = (d / 'root/UH1/CarToHa.log').read_text(errors='replace')
        if '[ha] sending' not in whole:
            bad.append('the stick has no log')
        if name == 'log-off-tap':
            if len(states) < 2 or states[-1] != 'off' or 'off' in states[:-1] or '[set] asks' in text:
                bad.append(f'not the log and then off: {states}')
        elif name == 'log-on-again':
            if len(states) < 2 or states[0] != 'off' or 'off' in states[1:] or '[x]' in text or 'first frame' in text or '[set] asks' not in text or 'first frame' not in whole:
                bad.append(f'not off and then only what is new: {states}')
        elif states != ['off'] or log.count('[ha] published') < 2 - (name == 'log-off-stick'):
            bad.append(f'the log is not off: {states}')
    if name == 'log-offline' and text.count('publish failed: Net(Connect(10060))') < 2:
        bad.append('what went wrong offline was not told')
    if name == 'late':
        late = [(m[1], float(m[3]), m.start()) for m in re.finditer(r'volvo_gps_late HTTP.*?"state":"([^"]+)".*?"latitude":([\d.-]+),"longitude":([\d.-]+)', log)]
        when, where = [datetime.datetime.fromisoformat(p[0]).timestamp() for p in late], [p[1] for p in late]
        if not 3 <= len(late) <= 6 or any(not 8 <= b - a <= 16 for a, b in zip(when, when[1:])) or any(b - a < 0.00035 for a, b in zip(where, where[1:])):
            bad.append(f'the places from before are not one way: {when}, {where}')
        if late and log.index(GPS) > late[0][2]:
            bad.append('the places from before came before the one where the car is')
    if name == 'fuel-ends-it' and (data / 'set-tries.txt').read_bytes() != VERSION + b' 2':
        bad.append('the try is not counted')
    if name == 'soon-again':
        # the first may go wrong before the unit says that the app is on the screen
        m = re.search(r'"failed_on_screen":(\d+),"failed_hidden":(\d+)', log)
        if not m or int(m[1]) + int(m[2]) != 2:
            bad.append(f'failures told: {m and m[0]}, not two')
        at = [int(h) * 3600 + int(m) * 60 + int(s) for h, m, s in re.findall(r'(\d\d):(\d\d):(\d\d) \[ha\] sending', (d / 'root/UH1/CarToHa.log').read_text())]
        if len(at) < 3 or any(not 4 <= (b - a) % 86400 <= 7 for a, b in zip(at, at[1:3])):
            bad.append(f'sent at {at}, not every five seconds')
    if name == 'idle' and [f.read_bytes() for f in (d / 'root/UH1/CarToHa-before.log', d / 'root/UH1/CarToHa-before2.log')] != [RUN_BEFORE, b'and the one before it']:
        bad.append('the logs of 0.7.0 are not on the stick')
    if name == 'runs':
        kept = {f.name: f.read_bytes() for f in (d / 'root/UH1').glob('*.log')}
        if [kept.get(f'CarToHa-before{n}.log') for n in ('', 2, 3, 4)] != [b'run 1', b'run 0', b'run 4', b'run 3'] or (data / 'run.txt').read_bytes() != b'2':
            bad.append(f'the runs before: {({k: v[:9] for k, v in kept.items()})}')
    if name == 'more-ends-it' and (data / 'equipment-tries.txt').read_bytes() != VERSION + b' 2': bad.append('the try is not counted')
    if name == 'try-ends-it' and (data / 'control-test.txt').read_bytes() != VERSION + b' Passenger seat running': bad.append('it is not noted that the test ended the app')
    if name in ('try-whole-time', 'control-auto'):
        # when the second command went, after the first
        at = [float(t) for t in re.findall(r'^ *([\d.]+) .*\[control\] .*: sends ', log, re.M)]
        first, last = (8.5, 11.5) if name == 'try-whole-time' else (0.8, 2)
        if len(at) != 2 or not first <= at[1] - at[0] <= last: bad.append(f'sent at {at}')
    # what went out, in this order, and nothing more
    if name in SENT and (went := re.findall(r'^sim: sent to the car (.*)', log, re.M)) != SENT[name]: bad.append(f'sent to the car: {went}, not {SENT[name]}')
    if name == 'heat-ten-minutes':
        when = [float(t) for t in re.findall(r'^ *([\d.]+) .*\[climate\] .*: off after 10 minutes', log, re.M)]
        if len(when) != 2 or not (29.5 <= when[0] <= 32 and 33.5 <= when[1] <= 36): bad.append(f'off at {when}, not at 30 and 34')
    if name == 'car':
        # the stand-in's car says that it is day, and after 8 seconds that it is night; its position comes with 9 satellites
        told = {what: re.findall(rf'volvo_{what} HTTP.*?"state":("?\w+"?)', log) for what in ('day_or_night', 'satellites')}
        if told['day_or_night'][-1:] != ['"night"'] or set(told['day_or_night']) - {'"day"', '"night"'} or set(told['satellites']) != {'9'}: bad.append(f'told: {told}')
    if name == 'climate-ha':
        on = [int(n) for n in re.findall(r'volvo_climate_buttons HTTP.*?"state":(\d+)', log)]
        if [a for a, b in zip(on, [None, *on]) if a != b] != [0, 1, 0]: bad.append(f'told how many are on: {on}')
    if name == 'climate-ha-ends-it' and f'rear_window|{KEY}'.encode() not in (data / 'say-done.txt').read_bytes(): bad.append('it is not noted as done')
    if name in SAY_KEPT and (kept := (data / 'say-test.txt').read_bytes()) != VERSION + b' ' + SAY_KEPT[name]: bad.append(f'the tests that were made: {kept}')
    if name.startswith('say-'):
        bad += [f'{t!r} is in the log' for t in SAID if t in written or t in text]
        bad += [f'{t!r} was told to Home Assistant' for t in SAID if any(t in ln for ln in log.splitlines() if ln.startswith('sim: sent'))]
        if not name.endswith('ends-it') and log.count('sim: speech starts') > log.count('sim: speech ends') + (name == 'say-refused'): bad.append('speech was not ended')
        if name == 'say-sound' and (sounds := [int(n) for n in re.findall(r'^sim: sound (\d+)', log, re.M)])[1:] != [n % 11 + 1 for n in sounds[:1]]: bad.append(f'the sounds {sounds} do not follow each other')
        # "" clears the driver display, and is no text
        done = tuple(len(re.findall(rf'^sim: {what}', log, re.M)) for what in ("now playing '(?!')", 'speech reads', 'sound'))
        if done != SAY_COUNTS.get(name, done): bad.append(f'done {done} times, not {SAY_COUNTS[name]}')
    if name in ('say-ha-old', 'say-ha-ends-it') and KEY.encode() not in (data / 'say-done.txt').read_bytes(): bad.append('it is not noted as done')
    if name == 'speed-ends-it' and (data / 'speed-test.txt').read_bytes() != VERSION + b' asks': bad.append('the try is not noted')
    if name.startswith('speed'):
        told_speed = [json.loads(m[1]) for m in re.finditer(r'^sim: sent POST /api/states/sensor\.volvo_speed HTTP.*? \|  \| (\{.*\})$', log, re.M)]
        sources = [j['attributes'].get('source') for j in told_speed]
        changes = [a for a, b in zip(sources, [None, *sources]) if a != b]
        if name in SOURCES and changes != SOURCES[name]: bad.append(f'the speed told was from {changes}, not from {SOURCES[name]}')
        if name in ('speed', 'speed-stops', 'speed-too-high', 'speed-below-0'):          # on a busy PC the position comes a little late now and then
            for j in told_speed:
                kmh, by, gps = j['state'], j['attributes'].get('source'), j['attributes'].get('gps_speed')
                if by == 'car' and kmh != 52 or by == 'gps' and kmh != gps or not isinstance(gps, (int, float)) or not 44 <= gps <= 56: bad.append(f'speed told: {j}')
        # in the log at most every ten seconds, though it comes every second
        own = [ln for ln in log.splitlines() if not ln.startswith('sim: sent')]
        for what in ('speed: 5', 'mileage: ['):
            when = [float(m[1]) for ln in own if (m := re.match(r' *([\d.]+) .*\[unit\] ' + re.escape(what), ln))]
            if any(b - a < 9.5 for a, b in zip(when, when[1:])): bad.append(f'"{what}" is in the log at {when}')
        if any(not 44 <= int(n) <= 56 for n in re.findall(r'\[unit\] speed: 52, position (\d+) km/h', log)): bad.append('not the speed of the position')
    if name == 'oil' and log.count('[oil] the unit has') < 2: bad.append('it looks only once')
    if name == 'list-ends-it' and not re.fullmatch(VERSION + rb'\n[0-9A-F]{8} 1\n', (data / 'list-tries.txt').read_bytes()): bad.append('the try is not counted')
    if name in ('list', 'list-changes') and (data / 'list-tries.txt').read_bytes() != VERSION + b'\n': bad.append('a try that went well is still counted')
    if name == 'service-ends-it' and (data / 'service-tries.txt').read_bytes() != VERSION + b' 3': bad.append('the try is not counted')
    if name == 'oil-ends-it' and (data / 'vehicle-tries.txt').read_bytes() != VERSION + b' 3':
        bad.append('the try is not counted')
    if name == 'unit-ends-it' and (data / 'unit-tries.txt').read_bytes()[-2:-1] != b'2':
        bad.append('the try is not counted')
    if name == 'unit-left-out' and (data / 'unit-tries.txt').read_bytes()[-2:-1] != b'3':
        bad.append('what is left out is forgotten')
    if name == 'refused' and log.count(': way ') != 9:
        bad.append(f"asked {log.count(': way ')} times, not three rounds of three")
    if name == 'drive':
        alone = len(re.findall(r'^\d\d:\d\d:\d\d \[car\] fix=', written, re.M))
        if not 1 <= alone <= 2: bad.append(f'{alone} positions in the log, not one every ten seconds')
        sent = [int(v) for v in re.findall(r'volvo_speed .*?"state":(\d+),', log)]
        if not any(sent) or any(not 48 <= v <= 52 for v in sent):
            bad.append(f'speeds sent: {sent}, not about 50')
    if name == 'https' and log.count('sim: secure connection') != 2:
        bad.append('not one connection for each of two rounds')
    if name == 'idle':
        fps = [1000 * int(m[1]) / int(m[2]) for m in re.finditer(r'(\d+) frames in (\d+) ms', log)][1:]
        if fps and max(fps) > 5:
            bad.append(f'the idle tile draws {max(fps):.0f} times a second (telemetry updates at ~2 Hz)')
    return bad


def pictures():
    bad = []
    pic = lambda s: Image.open(out / s).convert('RGB')
    tile = pic('tile/a.png')
    # the banner shows the app's name in light text
    if not any(min(tile.getpixel((x, y))) > 190 for x in range(160, 400) for y in range(410, 460)):
        bad.append('no title in the banner')
    # the app must draw only inside its place on the home screen (8,320 to 756,896)
    bare = tile.getpixel((2, 2))
    tile.paste(bare, (8, 320, 756, 896))
    if len(tile.getcolors(1 << 20)) != 1:
        bad.append('something is drawn outside the tile')
    # the full screen: the bar with three pages. Without settings it begins with those, else with the buttons
    light = lambda p, x0, x1, y0, y1: any(min(p.getpixel((x, y))) > 180 for x in range(x0, x1) for y in range(y0, y1))
    accent = lambda p, x, y: p.getpixel((x, y))[2] > 230 and p.getpixel((x, y))[1] < 215
    a, b, c, d, e = (pic(f'parts/{n}.png') for n in 'abcde')
    for name, p, here in (('full', pic('full/a.png'), 2), ('parts', a, 0), ('the car', b, 1)):
        if [accent(p, x, 829) for x in (134, 384, 633)] != [n == here for n in range(3)] or not light(p, 27, 140, 78, 106):
            bad.append(f'{name}: not the page {here}')
        if not all(light(p, x - 40, x + 40, 880, 898) for x in (134, 384, 633)[here:here + 1]): bad.append(f'{name}: no bar')
    named = lambda p, y: all(light(p, x - 60, x + 60, y - 20, y - 2) for x in COLUMNS)              # a row of buttons
    if not all(named(a, FIRST_CLIMATE + ROW * n) for n in range(3)): bad.append('the climate is not with the buttons')
    if not all(light(b, 550, 710, round(183 + 39.2 * n) - 14, round(183 + 39.2 * n) + 14) for n in range(14)):
        bad.append('the car data is not listed')
    if d.getpixel((18, 650)) == d.getpixel((18, 100)):
        bad.append('no keyboard')
    bad += [f'parts: not as at the start after {n}' for n, p in (('the car data', c), ('the keyboard', e)) if p.crop((10, 56, 758, 912)).tobytes() != a.crop((10, 56, 758, 912)).tobytes()]
    # the names in the list of car data, 60 pixels further up
    for name in ('scroll', 'scroll-burst', 'scroll-late'):
        p, q = (pic(f'{name}/{n}.png') for n in 'ab')
        off = ImageStat.Stat(ImageChops.difference(p.crop((40, 230, 340, 800)), q.crop((40, 170, 340, 740)))).mean
        if max(off) > 1: bad.append(f'{name}: the page did not go as far as the finger ({max(off):.1f})')
    # the buttons: four in two rows, and the first three on the tile; the one that waits for its second tap is lit
    for n, (x, y) in {'gate': (200, 246), 'light': (560, 246), 'heating': (200, 342), 'evening': (560, 342)}.items():
        if not light(pic('button/a.png'), x - 100, x + 100, y - 14, y + 14): bad.append(f'no button {n}')
    if not all(light(pic('button-tile/a.png'), x - 60, x + 60, 712, 738) for x in (150, 380, 610)): bad.append('no buttons on the tile')
    lit = lambda p: p.getpixel((60, 246)) != pic('button/a.png').getpixel((60, 246))
    if not lit(pic('button-ask/a.png')) or lit(pic('button-ask/b.png')): bad.append('the button does not ask')
    # the climate's buttons are lit while on: each by itself
    def lit_ones(s): p = pic(s); return [i for i in range(9) if accent(p, (60, 286, 512)[i % 3], FIRST_CLIMATE + ROW * (i // 3))]
    for name, which in (('heat-rear', 0), ('heat-mirrors', 1), ('heat-windscreen', 2), ('recirculation', 5)):
        if (got := [lit_ones(f'{name}/{n}.png') for n in 'abc']) != [[], [which], []]: bad.append(f'{name}: lit before, while and after it is on: {got}')
    if (got := [lit_ones(f'air/{n}.png') for n in 'abcd']) != [[], [8], [7], []]: bad.append(f'air: lit one after the other: {got}')
    if (got := lit_ones('heat-ten-minutes/a.png')) != [0, 1]: bad.append(f'heat-ten-minutes: lit are {got}')
    if lit_ones('heat-refused/b.png'): bad.append('heat-refused: it is lit')
    # the other parts of the page, at its end, and the ones that wait for their second tap
    if not named(pic('say-text/a.png'), FIRST_SAY - GONE): bad.append('text, voice and sound are not with the buttons')
    if not named(pic('try/a.png'), FIRST_TEST - GONE) or not light(pic('try/a.png'), COLUMNS[1] - 60, COLUMNS[1] + 60, FIRST_TEST + ROW - GONE - 20, FIRST_TEST + ROW - GONE - 2): bad.append('the tests are not with the buttons')
    asks = [pic(f'try/{n}.png').getpixel((286, FIRST_TEST - GONE)) for n in 'adb']
    if asks[0] == asks[1] or asks[1] == asks[2]: bad.append('the test does not ask')
    asks = [pic(f'say-text/{n}.png').getpixel((60, FIRST_SAY - GONE)) for n in 'abc']
    if asks[0] == asks[1] or asks[1] == asks[2]: bad.append('the driver display does not ask')
    # the whole form fits, down to the button that saves
    row = lambda p, y: sum(min(p.getpixel((x, y))) > 180 for x in range(60, 620))
    a, b, c = (pic(f'eye/{n}.png') for n in 'abc')
    if not accent(a, 620, 665):
        bad.append('the button that saves is not on the screen')
    # the eye shows the whole token, all four lines of it, the last a short one, without the keyboard, and hides it again.
    # Measured from the box's own borders: after typing, the page may stand further down
    for p, name in ((b, 'eye'), (pic('eye-typing/b.png'), 'eye-typing')):
        box = [y for y in range(461, 671) if sum(min(p.getpixel((x, y))) > 120 for x in range(60, 620)) > 540]
        lines = [max(row(p, y) for y in range(box[0] + 16 + 22 * n, box[0] + 32 + 22 * n)) for n in range(4)] if box else [0] * 4
        if not box or box[-1] - box[0] < 100 or min(lines[:3]) <= 20 or not 8 < lines[3] < 200 or p.getpixel((18, 100)) != p.getpixel((18, 650)):
            bad.append(f'{name}: the token is not shown')
    if a.crop((40, 481, 710, 651)).tobytes() != c.crop((40, 481, 710, 651)).tobytes():
        bad.append('the token is not hidden again')
    # the field that is typed in stands above the keyboard, and a finger moves the page
    a, b, c = (pic(f'keyboard/{n}.png') for n in 'abc')
    lines = [y for y in range(430, 620) if accent(b, 300, y)]
    if not lines or lines[-1] - lines[0] < 60:
        bad.append('the keyboard covers the field')
    if b.getpixel((400, 64)) != a.getpixel((400, 64)) or c.getpixel((400, 64)) == a.getpixel((400, 64)):
        bad.append('the page does not scroll')
    # no text may widen the page: the cards end inside it, with a margin before the scroll bar, and there is no scroll bar below
    for name in ('car', 'held-back', 'no-library', 'refused', 'settings', 'stick', 'stick-no-token', 'https', 'drive', 'trip', 'trip-kept', 'tyres', 'ignition', 'set-temperature', 'log-off', 'log-on-again'):
        p = pic(f'{name}/a.png')
        page, card = p.getpixel((20, 660)), p.getpixel((500, 153))
        if page == card or p.getpixel((730, 660)) != page or any(p.getpixel((500, y)) != page for y in range(814, 826)):
            bad.append(f'{name}: the page is wider than the screen')
    return bad


# run.py package folder [scene ...]: with names, only these once more, and then the pictures of all
only = sys.argv[3:]
for old in [out / n for n in only] or [out]: shutil.rmtree(old, ignore_errors=True)
if not (out / 'certs').exists(): certificates()              # with names: those of the last run
with ThreadPoolExecutor(8) as pool:
    # the longest first, so that none is left over to run alone at the end
    order = sorted(only or SCENES, key=lambda n: -float(re.search(r'--exit-after ([\d.]+)', SCENES[n][0])[1]))
    def one(name):
        try: return scene(name)
        except Exception as e: return [f'the check itself failed: {e!r}']      # and the others go on
    done = dict(zip(order, pool.map(one, order)))
results = {name: done[name] for name in SCENES if name in done}
results['pictures'] = pictures() if not any(results.values()) else ['not looked at']
for name, bad in results.items():
    print('PASS' if not bad else 'FAIL', name, *bad, sep='  ')
sys.exit(int(any(results.values())))
