#!/usr/bin/env python3
"""Runs the built package in sim/ihu-tile-sim.py, several scenes at a time.

  run.py package-folder/ output-folder/

This shows that the program works against stand-ins for Qt and the HMI. It does not show that a car
accepts it, nor that it reaches a real Home Assistant. The car's library is a stand-in too, made from what was read
out of a 3.2's: what a 3.0's does is not known."""
import datetime
import json
import re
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
REAR = '380,397'                                        # the test, on the page Buttons, while there are no buttons
HA_LAN = record(b'192.168.1.50\n8123\nTESTTOKEN123\nvolvo\n1')
OLD_TRIP = record(b'12345 1200 1798316203 1798316203')     # it ended five hours before the time that the stand-in gives
HERE = '--car 51.4779,-0.0015'                          # a stand-in for the car's library (Greenwich)
OUT = {'UH1/CarToHa.txt': b'server = ha.example.org\r\ntoken = NEWTOKEN.a-b_c\r\n'}
DEMO = {'demo.txt': b''}
_sim = (Path(__file__).resolve().parents[1] / 'sim/ihu-tile-sim.py').read_text()
_lists = {}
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
GPS = '/api/states/device_tracker.volvo_gps '
LATE = 'sensor.volvo_gps_late HTTP'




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
    'eye': (f'--state 0.3,4 --tap 3,{HA_TAB} --shot 3.5,a.png --tap 4,{EYE} --shot 5,b.png --tap 5.5,{EYE} --shot 6.5,c.png --exit-after 11', [], {'ha.a': HA_LONG, **DEMO}),
    'eye-typing': (f'--state 0.3,4 --tap 3,{HA_TAB} --tap 4,{TOKEN} --shot 5,a.png --tap 5.5,{EYE} --shot 7,b.png --exit-after 11.5', [], {'ha.a': HA_LONG, **DEMO}),
    'keyboard': (f'--state 0.3,4 --tap 3,{HA_TAB} --shot 3.9,a.png --tap 4,{TOKEN} --shot 5,b.png --drag 5.5,300,585,300,325 --shot 7,c.png --exit-after 11.5', [], {'ha.a': HA_LONG, **DEMO}),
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
             'sensor.volvo_range HTTP', '"state":710,', 'binary_sensor.volvo_driver_door HTTP', '"state":"off"', 'sensor.volvo_app HTTP', '"state":"on screen"', '"running_min":0', 'sensor.volvo_car_values HTTP', '"extra":"02020202020101010101e1000200"'],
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
    'button-ask': (f'--state 0.3,4 --tap 2,{GATE} --shot 2.8,a.png --tap 3.3,{GATE} --shot 4.6,b.png --exit-after 6', ['sent POST /api/services/cover/toggle HTTP', '{"entity_id":"cover.gate"}', '[ha] button 1: done'], {'ha.a': HA_OFF, 'buttons.a': BUTTONS}, ['light.hall"']),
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
    'unit': (f'{HERE} --unit 3,83123,41.5 --state 0.3,4 {OPEN_CAR} --shot 58,a.png --exit-after 66', ['[unit] power mode: [3]', '[unit] movement sensor: [-3, 12, 40]', '[unit] mileage: [90, 50, 83124]', '[unit] mileage: goes well',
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
    # the heating of the rear window: one tap sends nothing, two do: on and, 15 seconds later, off again; not while it drives
    'rear': (f'{HERE} --sender --state 0.3,4 --shot 9,a.png --tap 10,{REAR} --tap 11,{REAR} --shot 13,b.png --shot 34,c.png --exit-after 36', ['[rear] sends on', 'sim: sent to the car A80A 01', 'sim: sent to the car A80A 00', '[rear] ended. Sent: on, and then off'], {'ha.a': HA_ON}),
    'rear-one-tap': (f'{HERE} --sender --state 0.3,4 --tap 10,{REAR} --shot 11,a.png --exit-after 18', ['[ha] published'], {'ha.a': HA_ON}, ['sent to the car', '[rear]']),
    'rear-stuck': (f'{HERE} --sender --rear-stuck --state 0.3,4 --tap 10,{REAR} --tap 11,{REAR} --exit-after 40', ['sim: sent to the car A80A 01', '[rear] ended. The unit did not take the command to switch it off'], {'ha.a': HA_ON}),
    'rear-no-library': (f'{HERE} --state 0.3,4 --tap 10,{REAR} --tap 11,{REAR} --exit-after 18', ['[rear] sent: -1'], {'ha.a': HA_ON}, ['sent to the car', '[rear] ended']),
    'rear-drives': (f'{HERE} --car-moves 6,60 --sender --state 0.3,4 --tap 14,{REAR} --tap 15,{REAR} --exit-after 22', ['[rear] no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car']),
    'rear-drives-off': (f'{HERE} --car-moves 50,90 --car-starts 15 --sender --state 0.3,4 --tap 10,{REAR} --tap 11,{REAR} --exit-after 24', ['sim: sent to the car A80A 01', 'sim: sent to the car A80A 00'], {'ha.a': HA_ON}),
    'rear-ends-it': (f'{HERE} --sender --rear-crash --state 0.3,4 --tap 10,{REAR} --tap 11,{REAR} --exit-after 20', ['[rear] sends on'], {'ha.a': HA_ON}, ['[rear] ended']),
    'rear-left-out': (f'{HERE} --sender --state 0.3,4 --tap 10,{REAR} --tap 11,{REAR} --exit-after 20', ['[rear] no. The app ended during this test'], {'ha.a': HA_ON, 'rear-window-test.txt': VERSION + b' running'}, ['sent to the car']),
    'fuel-none': (f'{HERE} --state 0.3,4 --exit-after 24', ['AppSettingLib.dll: error 126', '[ha] published'], {'ha.a': HA_ON}, ['fuel_']),
    'fuel-ends-it': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['asks AppSettingLib'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 1'}, ['[set] goes well']),
    'fuel-left-out': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['[set] left out', '[ha] published'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 2'}, ['asks AppSettingLib']),
    # speed and heading from the position alone
    'drive': (f'{HERE} --car-moves 50,250 --state 0.3,4 {OPEN_CAR} --shot 8,a.png --exit-after 14', ['volvo_speed', '"state":250,', '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear']),
    'drive-slowly': (f'{HERE} --car-moves 6,0 --state 0.3,4 --exit-after 14', ['"state":6,', 'deg=0'], {'ha.a': HA_ON}),
    'no-library': (f'--state 0.3,4 {OPEN_CAR} --shot 3.4,a.png --exit-after 4', ['QtVictoriaIF.dll: error 126', 'source: Nothing', 'sensor.volvo_log HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed', '_car_values', '48.8']),
    'other-size': (f'{HERE} --car-size 900 --state 0.3,4 --exit-after 4', ['signals: 900 bytes', 'source: Car', GPS, '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear', ' car=']),
    'no-signals': (f'{HERE} --no-export GetInfo --state 0.3,4 --exit-after 4', ['misses ?GetInfo@', 'source: Car', GPS], {'ha.a': HA_ON}, ['volvo_gear']),
    'no-position': (f'{HERE} --no-export RequestGNSSData --state 0.3,4 --exit-after 4', ['source: Car', '[car] changed', 'sensor.volvo_log HTTP', 'sensor.volvo_app HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed']),
    'car-ends-it': (f'{HERE} --car-crash --state 0.3,4 --exit-after 4', [], {'car-tries.txt': b'1'}, ['source:']),
    'held-back': (f'{HERE} --car-crash --state 0.3,4 {OPEN_CAR} --shot 3.4,a.png --exit-after 4', ['source: HeldBack', 'first frame'], {'ha.a': HA_ON, 'car-tries.txt': b'2'}, ['_gps', '_speed', '_car_values']),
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
                        *no_car, '--root', str(d / 'root'), *args.split()],
                       capture_output=True, text=True, timeout=450)
    log = p.stdout + p.stderr
    (d / 'log.txt').write_text(log)
    bad = [ln for ln in log.splitlines() if re.search('PROBLEM|ERROR|NOT |panick', ln)] + [f'exit code {p.returncode}'] * (p.returncode != (5 if name in ('car-ends-it', 'fuel-ends-it', 'oil-ends-it', 'unit-ends-it', 'choices-end-it', 'more-ends-it', 'rear-ends-it', 'service-ends-it', 'list-ends-it') else 0))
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
    if name == 'rear-ends-it' and (data / 'rear-window-test.txt').read_bytes() != VERSION + b' running': bad.append('it is not noted that the test ended the app')
    if name == 'rear-stuck' and log.count('sent to the car A80A 00') != 5: bad.append('off is not sent five times')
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
    if not light(a, 200, 550, 375, 395) or light(a, 200, 550, 470, 490): bad.append('the one test is not with the buttons')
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
if not only: certificates()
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
