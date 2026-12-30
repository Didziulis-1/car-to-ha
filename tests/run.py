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
from PIL import Image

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
TEST, SAVE, LOG = '540,631', '655,631', '80,631'         # with the part Home Assistant open
EYE, TOKEN = '669,500', '300,500'
HA_HEAD, CAR_HEAD = '380,155', '380,262'                # a tap there opens a part, or closes it
BUTTONS = record(b'button=Gate|cover.gate|cover.toggle|ask\nbutton=\xc5\xa0viesa|light.hall|light.toggle\nbutton=Heating|climate.house|climate.turn_on\nbutton=Evening|scene.evening|scene.turn_on\n')
GATE, LIGHT, TILE_LIGHT = '200,150', '560,150', '380,725'
OPEN_HA, OPEN_CAR = f'--tap 1,{HA_HEAD}', f'--tap 1,{CAR_HEAD}'
# up to the button of the voltage test, which is below the list of car data, and the button. The page is then at its end
REAR = '380,178'   # the button below it
DOWN, VOLT = '--drag 5,300,850,300,400 --drag 6.5,300,850,300,283 --drag 7.5,300,850,300,283', '380,90'
HA_LAN = record(b'192.168.1.50\n8123\nTESTTOKEN123\nvolvo\n1')
OLD_TRIP = record(b'12345 1200 1798316203 1798316203')     # it ended five hours before the time that the stand-in gives
HERE = '--car 51.4779,-0.0015'                          # a stand-in for the car's library (Greenwich)
OUT = {'UH1/CarToHa.txt': b'server = ha.example.org\r\ntoken = NEWTOKEN.a-b_c\r\n'}
DEMO = {'demo.txt': b''}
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
    'settings': (f'--state 0.3,4 {OPEN_HA} --shot 1.5,a.png --exit-after 7', ['settings loaded'], {'ha.a': HA_OFF, **DEMO}),
    # each part is opened and closed again, also with the page moved and with the keyboard there: then it is as at the start
    'parts': (f'--state 0.3,4 --shot 1.7,a.png --tap 2,{CAR_HEAD} --shot 3,b.png --drag 3.3,300,600,300,560 --drag 3.9,300,350,300,850 --tap 4.8,{CAR_HEAD} --shot 5.3,c.png '
              f'--tap 5.6,{HA_HEAD} --tap 6.4,{TOKEN} --shot 7.6,d.png --tap 8,{HA_HEAD} --shot 9.2,e.png --exit-after 10', [], {'ha.a': HA_OFF, **DEMO}),
    'eye': (f'--state 0.3,4 {OPEN_HA} --shot 1.5,a.png --tap 2,{EYE} --shot 3,b.png --tap 3.5,{EYE} --shot 4.5,c.png --exit-after 9', [], {'ha.a': HA_LONG, **DEMO}),
    'eye-typing': (f'--state 0.3,4 {OPEN_HA} --tap 2,{TOKEN} --shot 3,a.png --tap 3.5,{EYE} --shot 5,b.png --exit-after 9.5', [], {'ha.a': HA_LONG, **DEMO}),
    'keyboard': (f'--state 0.3,4 {OPEN_HA} --shot 1.5,a.png --tap 2,{TOKEN} --shot 3,b.png --drag 3.5,300,560,300,300 --shot 5,c.png --exit-after 9.5', [], {'ha.a': HA_LONG, **DEMO}),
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
    'car': (f'{HERE} --state 0.3,4 {OPEN_CAR} --shot 1.5,a.png --exit-after 14',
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
    'log-off': (f'{HERE} --state 0.3,4 {OPEN_HA} --shot 2,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS, 'sensor.volvo_app HTTP', 'sensor.volvo_car_values HTTP'], {'ha.a': HA_NO_LOG, 'run.txt': b'2', 'run-2.log': LONG_LOG, 'log-sent.txt': b'2 0'}),
    'log-off-stick': (f'{HERE} --state 0.3,4 --exit-after 14', ['set up from the USB stick', 'sensor.volvo_log HTTP', GPS], {'UH1/CarToHa.txt': b'server = 127.0.0.1\ntoken = NEWTOKEN.a-b_c\nlog = no\n'}),
    'log-off-tap': (f'{HERE} --state 0.3,4 {OPEN_HA} --tap 4,{LOG} --tap 5,{SAVE} --shot 6.5,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS], {'ha.a': HA_ON}),
    'log-on-again': (f'{HERE} --state 0.3,4 {OPEN_HA} --tap 4,{LOG} --tap 5,{SAVE} --shot 6.5,a.png --exit-after 34', ['sensor.volvo_log HTTP', GPS], {'ha.a': HA_NO_LOG, 'run.txt': b'2', 'run-2.log': LONG_LOG, 'log-sent.txt': b'2 0'}),
    # the other library: all of it, a unit that lacks a function, and one where asking ends the app
    'fuel': (f'{HERE} --settings --state 0.3,4 --exit-after 42', ['[set] goes well', '"fuel_average":78,"fuel_now":-1,"fuel_unit":2,"speed_unit":0,"distance_unit":1,"temperature_unit":0,"temperature_driver":-5,"tyre_0":10,"tyre_1":11,"tyre_2":12,"tyre_3":13,"icon"'], {'ha.a': HA_ON}),
    'tyres': (f'{HERE} --settings --fuel 97,212,0,104 --state 0.3,4 {OPEN_CAR} --shot 34,a.png --exit-after 36', ['sensor.volvo_tyre_1 HTTP', '"state":2.60,', 'sensor.volvo_tyre_3 HTTP', '"state":2.65,', 'sensor.volvo_tyre_4 HTTP', 'sensor.volvo_fuel_last_km HTTP', '"state":21.2,'], {'ha.a': HA_ON}),
    'tyres-none': (f'{HERE} --settings --fuel 0,0,0,252 --state 0.3,4 --exit-after 36', ['[set] goes well', '"tyre_3":255'], {'ha.a': HA_ON}, ['volvo_tyre', 'volvo_fuel']),
    'fuel-less': (f'{HERE} --settings --no-export GetTirePressure --no-export GetTempDriver --state 0.3,4 --exit-after 36', ['misses ?GetTirePressure@APS', '"temperature_unit":0,"icon"'], {'ha.a': HA_ON}),
    'fuel-not-early': (f'{HERE} --settings --state 0.3,4 --exit-after 19', ['[ha] published', '090d100000001a0c1b01102b15060000 sats=9'], {'ha.a': HA_ON}, ['[set] asks']),
    # the oil level, a message of the car: after a stop, on the way, none, no library, and a listener that ends the app
    'oil': (f'{HERE} --oil 8=150,14=150,20=148 --state 0.3,4 {OPEN_CAR} --shot 24,a.png --exit-after 34', ["[oil] the car's messages come", '[oil] goes well', '[oil] 150 is Some(75.0) per cent', 'sensor.volvo_oil_level HTTP', '"state":75.0,', '"after_a_stop":true', '"raw":148'], {'ha.a': HA_ON, 'trip.a': OLD_TRIP}),
    'oil-on-the-way': (f'{HERE} --car-moves 50,90 --oil 12=151 --state 0.3,4 --exit-after 26', ['"state":75.5,', '"after_a_stop":false,"stood_min":null'], {'ha.a': HA_ON}),
    'oil-no-reading': (f'{HERE} --oil 8=0,10=255 --state 0.3,4 --exit-after 20', ['[oil] 255 is None', '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    'oil-no-library': (f'{HERE} --state 0.3,4 --exit-after 10', ['NDeviceLib.dll: error 126', '[oil] this unit does not have', '[ha] published'], {'ha.a': HA_ON}, ['volvo_oil_level']),
    # the library is there but cannot open the channel (no NDeviceLibInitializer::Initialize): nothing is received
    'oil-no-initializer': (f'{HERE} --oil 8=150 --no-export 0NDeviceLibInitializer --state 0.3,4 --exit-after 14', ['[oil] this unit does not have', '[ha] published'], {'ha.a': HA_ON}, ["[oil] the car's messages come", 'volvo_oil_level']),
    'oil-ends-it': (f'{HERE} --oil 8=150 --oil-crash --state 0.3,4 --exit-after 12', ['[oil] listens'], {'ha.a': HA_ON, 'oil-tries.txt': VERSION + b' 2'}, ['[oil] goes well']),
    'oil-left-out': (f'{HERE} --oil 8=150 --oil-crash --state 0.3,4 --exit-after 12', ['[oil] left out', '[ha] published'], {'ha.a': HA_ON, 'oil-tries.txt': VERSION + b' 3'}, ['[oil] listens']),
    # what else the library for apps can be asked for: all four, no route, no answer, another library, one that ends the app
    'unit': (f'{HERE} --unit 3,83123,41.5 --oil 48=150 --state 0.3,4 {OPEN_CAR} --shot 58,a.png --exit-after 66', ['[unit] power mode: [3]', '[unit] movement sensor: [-3, 12, 40]', '[unit] mileage: [90, 50, 83124]', '[unit] mileage: goes well',
              'sim: the library gets the position too', 'sensor.volvo_power_mode HTTP', 'sensor.volvo_movement HTTP', 'sensor.volvo_nav_mileage HTTP', '"state":83124,', 'sensor.volvo_arrival HTTP', '"state":"2026-12-30 14:05","attributes":{"minutes_left":85,"distance_left":41.5,"distance_unit":1,"result":1',
              '"power_mode":3,"movement":[-3, 12, 40]'], {'ha.a': HA_ON}),
    'unit-no-route': (f'{HERE} --unit 0,0,0 --state 0.3,4 --exit-after 58', ['"state":"none","attributes":{"minutes_left":0,"distance_left":0.0', '"state":0,"attributes":{"icon":"mdi:power"'], {'ha.a': HA_ON}),
    'unit-silent': (f'{HERE} --state 0.3,4 --exit-after 102', ['[unit] mileage: asks', '[unit] power mode: no answer yet', '[ha] published'], {'ha.a': HA_ON}, ['volvo_power_mode', 'volvo_movement', 'volvo_arrival', 'volvo_nav_mileage']),
    'unit-another': (f'{HERE} --unit 3,83123,41.5 --unit-other --state 0.3,4 --exit-after 58', ['another library: no mileage', '[unit] mileage: this unit does not have', 'volvo_arrival HTTP'], {'ha.a': HA_ON}, ['volvo_nav_mileage']),
    'unit-less': (f'{HERE} --unit 3,83123,41.5 --no-export RequestPowerModeStatus --state 0.3,4 --exit-after 58', ['[unit] power mode: this unit does not have', 'volvo_movement HTTP'], {'ha.a': HA_ON}, ['volvo_power_mode']),
    'unit-ends-it': (f'{HERE} --unit 3,83123,41.5 --unit-crash arrival --state 0.3,4 --exit-after 58', ['[unit] arrival: asks'], {'ha.a': HA_ON, 'unit-tries.txt': VERSION + b' 0010'}, ['[unit] mileage: asks']),
    'unit-left-out': (f'{HERE} --unit 3,83123,41.5 --unit-crash arrival --state 0.3,4 --exit-after 62', ['[unit] arrival: left out', 'volvo_nav_mileage HTTP'], {'ha.a': HA_ON, 'unit-tries.txt': VERSION + b' 0030'}, ['[unit] arrival: asks', 'volvo_arrival']),
    # the other messages of the car, among them the VIN, which is nowhere to be seen; and the rest of the settings, with the equipment
    'signals': (f'{HERE} --oil 8=150 --say 6,AD94,40E201 --say 6,AD95,7B --say 6,DB82,4E4F5653484F57 --say 7,AD93,0201 --say 7,5383,03 --say 7,B389,012C00 --say 7,A985,0E00 --say 7,AE9A,01 --say 7,AE86,680000 --say 7,B096,FF --say 7,A895,01 --say 7,A880,02 --say 7,AE92,03 --say 7,AE80,01 --say 7,AC81,0200 --say 7,A886,01 --say 20,5383,01 --state 0.3,4 {OPEN_CAR} --shot 24,a.png --exit-after 78',
                ['[msg] AD94 total_distance: 40e201 (3 bytes)', 'sensor.volvo_odometer HTTP', '"state":123456,', 'sensor.volvo_supply_voltage HTTP', '"state":12.3,', 'sensor.volvo_door_lock HTTP', '"state":2,"attributes":{"cause":1,', 'sensor.volvo_car_speed HTTP', '"state":50,', 'binary_sensor.volvo_low_fuel HTTP', 'sensor.volvo_passenger_seat HTTP', 'sensor.volvo_windscreen_defroster HTTP', 'sensor.volvo_drive_mode HTTP', 'sensor.volvo_parking_brake HTTP', '"rear_seat_heat":"0200"', 'binary_sensor.volvo_rear_defroster HTTP', 'sensor.volvo_car_messages HTTP',
                 '"total_distance":"40e201"', '[msg] 5383 gear_selector: 01'], {'ha.a': HA_ON}, ['4e4f56', '4E4F56', 'DB82', 'sent to the car', 'volvo_adblue']),
    'more': (f'{HERE} --settings --choose 0,GetLanguage,7 --choose 0,GetSpeedAlertOneForRestrictedSettings,300 --choose 0,GetTowbarGuideline,0 --choose 0,GetChassisType,2 --state 0.3,4 --exit-after 85',
             ['[more] settings: the unit has 161 of 161', '[more] settings: goes well', '[more] equipment: the unit has 137 of 137', '[more] equipment: goes well', 'sensor.volvo_more_settings HTTP', '"language":7', '"speed_alert_one_for_restricted_settings":300',
              '"towbar_guideline":0', 'sensor.volvo_equipment HTTP', '"chassis_type":2', '"selective_catalytic_reduction":1'], {'ha.a': HA_ON}, ['GetProfileName', 'GetVINCurrent']),
    'more-ends-it': (f'{HERE} --settings --more-crash GetChassisType --state 0.3,4 --exit-after 85', ['[more] settings: goes well', '[more] equipment: asks'], {'ha.a': HA_ON, 'equipment-tries.txt': VERSION + b' 1'}, ['[more] equipment: goes well']),
    'more-left-out': (f'{HERE} --settings --more-crash GetChassisType --state 0.3,4 --exit-after 85', ['[more] equipment: left out', 'sensor.volvo_more_settings HTTP'], {'ha.a': HA_ON, 'equipment-tries.txt': VERSION + b' 2'}, ['[more] equipment: asks', 'volvo_equipment']),
    # the voltage test: one tap sends nothing, two do, once; not while it drives, not before a message came; without an answer it is ended all the same
    'voltage': (f'{HERE} --oil 8=150 --volts 126,124 --state 0.3,4 {OPEN_CAR} {DOWN} --shot 9,a.png --tap 10,{VOLT} --tap 11,{VOLT} --shot 20,b.png --exit-after 34',
                ['sim: sent to the car D303 1000', 'sim: sent to the car D303 1001', 'sim: sent to the car D303 0900', 'sim: sent to the car D303 0901', '[volt] ended. First: 12.6 V. Second: 12.4 V', 'sensor.volvo_battery_voltage HTTP', '"state":12.6,', 'sensor.volvo_battery_voltage_2 HTTP'], {'ha.a': HA_ON}),
    'voltage-one-tap': (f'{HERE} --oil 8=150 --volts 126,124 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --shot 11,a.png --exit-after 18', ["[oil] the car's messages come"], {'ha.a': HA_ON}, ['sent to the car', 'battery_voltage']),
    'voltage-no-answer': (f'{HERE} --oil 8=150 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --tap 11,{VOLT} --exit-after 34', ['sim: sent to the car D303 1001', 'sim: sent to the car D303 0901', '[volt] ended. First: no answer. Second: no answer'], {'ha.a': HA_ON}, ['battery_voltage']),
    'voltage-drives': (f'{HERE} --car-moves 6,60 --oil 7=150 --volts 126,124 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 14,{VOLT} --tap 15,{VOLT} --exit-after 22', ['[volt] no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car']),
    'voltage-car-speed': (f'{HERE} --oil 8=150 --say 7,A985,0E00 --volts 126,124 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --tap 11,{VOLT} --exit-after 18', ['[volt] no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car']),
    'voltage-no-messages': (f'{HERE} --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --tap 11,{VOLT} --exit-after 18', ['[volt] no. Not yet: no messages'], {'ha.a': HA_ON}, ['sent to the car']),
    'voltage-ends-it': (f'{HERE} --oil 8=150 --volts-crash --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --tap 11,{VOLT} --exit-after 20', ['[volt] sends 10 00'], {'ha.a': HA_ON}, ['[volt] ended']),
    # the heating of the rear window: on and, 15 seconds later, off again, whatever the car answers
    'rear': (f'{HERE} --oil 8=150 --rear 1 --state 0.3,4 {OPEN_CAR} {DOWN} --shot 9,a.png --tap 10,{REAR} --tap 11,{REAR} --shot 13,b.png --shot 34,c.png --exit-after 36', ['[rear] sends on', 'sim: sent to the car A80A 01', '[rear] the car answers 1', 'sim: sent to the car A80A 00', '[rear] the car answers 0', 'It worked'], {'ha.a': HA_ON}, ['D303']),
    'rear-one-tap': (f'{HERE} --oil 8=150 --rear 1 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{REAR} --exit-after 18', ["[oil] the car's messages come"], {'ha.a': HA_ON}, ['sent to the car']),
    'rear-no-answer': (f'{HERE} --oil 8=150 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{REAR} --tap 11,{REAR} --exit-after 36', ['sim: sent to the car A80A 01', 'sim: sent to the car A80A 00', 'The car did not answer'], {'ha.a': HA_ON}, ['It worked']),
    'rear-on-already': (f'{HERE} --oil 8=150 --say 7,A886,01 --rear 1 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{REAR} --tap 11,{REAR} --exit-after 18', ['[rear] no. The rear window heating is on already'], {'ha.a': HA_ON}, ['sent to the car']),
    'rear-drives': (f'{HERE} --car-moves 6,60 --oil 7=150 --rear 1 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 14,{REAR} --tap 15,{REAR} --exit-after 22', ['[rear] no. Only while the car stands'], {'ha.a': HA_ON}, ['sent to the car']),
    'rear-ends-it': (f'{HERE} --oil 8=150 --rear-crash --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{REAR} --tap 11,{REAR} --exit-after 20', ['[rear] sends on'], {'ha.a': HA_ON}, ['[rear] ended']),
    'rear-left-out': (f'{HERE} --oil 8=150 --rear 1 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{REAR} --tap 11,{REAR} --exit-after 20', ['[rear] no. The app ended during this test'], {'ha.a': HA_ON, 'rear-window-test.txt': VERSION + b' running'}, ['sent to the car']),
    'voltage-left-out': (f'{HERE} --oil 8=150 --volts 126,124 --state 0.3,4 {OPEN_CAR} {DOWN} --tap 10,{VOLT} --tap 11,{VOLT} --exit-after 20', ['[volt] no. The app ended during this test'], {'ha.a': HA_ON, 'voltage-test.txt': VERSION + b' running'}, ['sent to the car']),
    'fuel-none': (f'{HERE} --state 0.3,4 --exit-after 24', ['AppSettingLib.dll: error 126', '[ha] published'], {'ha.a': HA_ON}, ['fuel_']),
    'fuel-ends-it': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['asks AppSettingLib'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 1'}, ['[set] goes well']),
    'fuel-left-out': (f'{HERE} --settings --settings-crash --state 0.3,4 --exit-after 32', ['[set] left out', '[ha] published'], {'ha.a': HA_ON, 'set-tries.txt': VERSION + b' 2'}, ['asks AppSettingLib']),
    # speed and heading from the position alone
    'drive': (f'{HERE} --car-moves 50,250 --state 0.3,4 {OPEN_CAR} --shot 8,a.png --exit-after 14', ['volvo_speed', '"state":250,', '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear']),
    'drive-slowly': (f'{HERE} --car-moves 6,0 --state 0.3,4 --exit-after 14', ['"state":6,', 'deg=0'], {'ha.a': HA_ON}),
    'no-library': (f'--state 0.3,4 {OPEN_CAR} --shot 1.5,a.png --exit-after 4', ['QtVictoriaIF.dll: error 126', 'source: Nothing', 'sensor.volvo_log HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed', '_car_values', '48.8']),
    'other-size': (f'{HERE} --car-size 900 --state 0.3,4 --exit-after 4', ['signals: 900 bytes', 'source: Car', GPS, '[ha] published'], {'ha.a': HA_ON}, ['volvo_gear', ' car=']),
    'no-signals': (f'{HERE} --no-export GetInfo --state 0.3,4 --exit-after 4', ['misses ?GetInfo@', 'source: Car', GPS], {'ha.a': HA_ON}, ['volvo_gear']),
    'no-position': (f'{HERE} --no-export RequestGNSSData --state 0.3,4 --exit-after 4', ['source: Car', '[car] changed', 'sensor.volvo_log HTTP', 'sensor.volvo_app HTTP'], {'ha.a': HA_ON}, ['_gps', '_speed']),
    'car-ends-it': (f'{HERE} --car-crash --state 0.3,4 --exit-after 4', [], {'car-tries.txt': b'1'}, ['source:']),
    'held-back': (f'{HERE} --car-crash --state 0.3,4 {OPEN_CAR} --shot 1.5,a.png --exit-after 4', ['source: HeldBack', 'first frame'], {'ha.a': HA_ON, 'car-tries.txt': b'2'}, ['_gps', '_speed', '_car_values']),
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
                       capture_output=True, text=True, timeout=120)
    log = p.stdout + p.stderr
    (d / 'log.txt').write_text(log)
    bad = [ln for ln in log.splitlines() if re.search('PROBLEM|ERROR|NOT |panick', ln)] + [f'exit code {p.returncode}'] * (p.returncode != (5 if name in ('car-ends-it', 'fuel-ends-it', 'oil-ends-it', 'unit-ends-it', 'choices-end-it', 'more-ends-it', 'voltage-ends-it', 'rear-ends-it') else 0))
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
    if name == 'voltage-ends-it' and (data / 'voltage-test.txt').read_bytes() != VERSION + b' running': bad.append('it is not noted that the test ended the app')
    if name == 'oil-ends-it' and (data / 'oil-tries.txt').read_bytes() != VERSION + b' 3':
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
    # the full screen: two parts, closed at the start. Open, the list of car data has a value in each of its first lines
    light = lambda p, x0, x1, y0, y1: any(min(p.getpixel((x, y))) > 180 for x in range(x0, x1) for y in range(y0, y1))
    a, b, c, d, e = (pic(f'parts/{n}.png') for n in 'abcde')
    for name, p in (('full', pic('full/a.png')), ('parts', a)):
        if not light(p, 40, 300, 125, 155) or not light(p, 40, 300, 235, 262) or light(p, 20, 730, 300, 900):
            bad.append(f'{name}: not two closed parts')
    if not all(light(b, 550, 710, 328 + 39 * n - 14, 328 + 39 * n + 14) for n in range(14)):
        bad.append('the car data is not listed')
    if d.getpixel((18, 890)) == a.getpixel((18, 890)):
        bad.append('no keyboard')
    # the last lines of the page are the place of the keyboard, too
    bad += [f'parts: {n} is not closed again' for n, p in (('the car data', c), ('Home Assistant', e)) if p.crop((10, 56, 758, 912)).tobytes() != a.crop((10, 56, 758, 912)).tobytes()]
    # the buttons: four in two rows, and the first three on the tile; the one that waits for its second tap is lit
    for n, (x, y) in {'gate': (200, 150), 'light': (560, 150), 'heating': (200, 245), 'evening': (560, 245)}.items():
        if not light(pic('button/a.png'), x - 100, x + 100, y - 14, y + 14): bad.append(f'no button {n}')
    if not all(light(pic('button-tile/a.png'), x - 60, x + 60, 712, 738) for x in (150, 380, 610)): bad.append('no buttons on the tile')
    lit = lambda p: p.getpixel((60, 150)) != pic('button/a.png').getpixel((60, 150))
    if not lit(pic('button-ask/a.png')) or lit(pic('button-ask/b.png')): bad.append('the button does not ask')
    # the whole form fits, down to the button that saves
    accent = lambda p, x, y: p.getpixel((x, y))[2] > 230 and p.getpixel((x, y))[1] < 215
    row = lambda p, y: sum(min(p.getpixel((x, y))) > 180 for x in range(60, 620))
    a, b, c = (pic(f'eye/{n}.png') for n in 'abc')
    if not accent(a, 620, 631):
        bad.append('the button that saves is not on the screen')
    # the eye shows the whole token, all four lines of it, the last a short one, without the keyboard, and hides it again.
    # Measured from the box's own borders: after typing, the page may stand further down
    for p, name in ((b, 'eye'), (pic('eye-typing/b.png'), 'eye-typing')):
        box = [y for y in range(430, 640) if sum(min(p.getpixel((x, y))) > 120 for x in range(60, 620)) > 540]
        lines = [max(row(p, y) for y in range(box[0] + 16 + 22 * n, box[0] + 32 + 22 * n)) for n in range(4)] if box else [0] * 4
        if not box or box[-1] - box[0] < 100 or min(lines[:3]) <= 20 or not 8 < lines[3] < 200 or p.getpixel((18, 890)) != p.getpixel((18, 660)):
            bad.append(f'{name}: the token is not shown')
    if a.crop((40, 450, 710, 620)).tobytes() != c.crop((40, 450, 710, 620)).tobytes():
        bad.append('the token is not hidden again')
    # the field that is typed in stands above the keyboard, and a finger moves the page
    a, b, c = (pic(f'keyboard/{n}.png') for n in 'abc')
    lines = [y for y in range(430, 620) if accent(b, 300, y)]
    if not lines or lines[-1] - lines[0] < 60:
        bad.append('the keyboard covers the field')
    if b.getpixel((400, 64)) != a.getpixel((400, 64)) or c.getpixel((400, 64)) == a.getpixel((400, 64)):
        bad.append('the page does not scroll')
    # no text may widen the page: the cards end inside it, with a margin before the scroll bar, and there is no bar below
    for name in ('car', 'held-back', 'no-library', 'refused', 'settings', 'stick', 'stick-no-token', 'https', 'drive', 'trip', 'trip-kept', 'tyres', 'ignition', 'set-temperature', 'log-off', 'log-on-again'):
        p = pic(f'{name}/a.png')
        page, card = p.getpixel((20, 660)), p.getpixel((500, 118))
        if page == card or p.getpixel((730, 660)) != page or any(p.getpixel((500, y)) != page for y in range(896, 911)):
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
