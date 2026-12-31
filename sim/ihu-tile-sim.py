#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["unicorn>=2.1", "glfw>=2.7"]
# ///
"""ihu-tile-sim - run a clang-built view program (a Qt host as in apps/slint-showcase) on a PC.

ihu-sim.py with stand-ins for the unit's Qt 5.1 and IVIExtension.dll. The ARM program is the real one. The stand-ins
check what real Qt would trip over: the hand-written meta-object, the vtable slot of timerEvent, connections to slots that
exist, unanswered HMI signals, and OpenGL state that is not put back. QML is not loaded (only its signal is played).
On the open tile the unit takes the touches above the free part, as here. CreateThread gives a second CPU on the same memory;
the two take turns, a few milliseconds each. Qt, OpenGL and the HMI may be called by the first thread only.

  ihu-tile-sim.py app.exe                                   window; F full screen, T tile, H hide
  ihu-tile-sim.py app.exe --tap 2,380,600 --drag 4,384,800,384,400 --state 6,2 --shot 3,a.png --exit-after 8
"""
import importlib.util
import math
import os
import re
import select
import socket
import ssl
import struct
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('ihu_sim', HERE / 'ihu-sim.py')
S = importlib.util.module_from_spec(spec)
spec.loader.exec_module(S)
import glfw  # noqa: E402

PLACES = {2: (0, 0, 0, 0, 0, 0, 2), 3: (8, 320, 748, 576, 8, 499, 3), 4: (10, 56, 748, 856, 10, 56, 4)}
QT, IVI = ('qt5core.dll', 'qt5gui.dll', 'qt5quick.dll', 'qt5qml.dll'), 'iviextension.dll'
VIC = 'qtvictoriaif.dll'
APS = 'appsettinglib.dll'
DEV = 'ndevicelib.dll'
GL_SET = {'viewport': (0xBA2, 4), 'program': (0x8B8D, 1), 'array buffer': (0x8894, 1), 'texture unit': (0x84E0, 1),
          'texture': (0x8069, 1), 'unpack alignment': (0xCF5, 1)}


# what Home Assistant has as the list of src/list.rs, with --list NAME
SERVICE = 'telematics.exe | C5BC4=E59F3004 C5BC8=E5930000 C5BD0=1A540C | 1A540C:160014 > 14:120824 > 2C:131544 > 2CC:12C7CC >'
OIL = 'VehicleFunction.exe | 12730=E59F4050 12734=E5940000 12788=DBFDC | DBFDC >'
LISTS = {'good': ['car-to-ha-list 1', f'x_days | Days, listed | d | {SERVICE} 30 | i32', f'x_half | Half the way | km | {SERVICE} 34 | i16 x0.5', f'x_oil | Oil, listed | % | {OIL} 1C0 | u8 not0 not120'],
         'other': ['car-to-ha-list 1', f'x_days | Days, listed | d | {SERVICE} 30 | i32', f'x_low | Low, listed | - | {OIL} 1A8 | u8'],
         # the line of docs/ihu-3.0.md
         'docs': ['car-to-ha-list 1', 'list_test | Test, days to service | d | telematics.exe | C5BC4=E59F3004 C5BC8=E5930000 C5BD0=1A540C B7F64=E5900014 1380C=E590302C 33334=E59032CC 309A8=E30D3B87 26870=E5801030 | 1A540C:160014 > 14:120824 > 2C:131544 > 2CC:12C7CC > 30 | i32 not0'],
         'none': ['car-to-ha-list 1'], 'newer': ['car-to-ha-list 2', 'whatever'],
         'broken': ['car-to-ha-list 1', 'x_a | too | short', f'speed | Speed | - | {OIL} 1C0 | u8', f'x_b | B "quoted" | - | {OIL} 1C0 | u8', 'x_c | C | - | nk.exe | 1000=1 1004=2 1008=3 | 10 | u32', 'x_d | D | - | diag.exe | 1000=1 | 10 | u32',
                    f'x_e | E | - | {OIL} zz | u8', f'x_f | F | - | {OIL} 1C3 | u16', f'x_g | G | - | {OIL} 1C0 | bool', f'range | Range | - | {OIL} 1C0 | u8', f'x_ok | Good one | - | {OIL} 1C0 | u8', f'x_ok | Again | - | {OIL} 1A8 | u8']}

# with --say-answer NAME: answers for src/say.rs that are not as they should be. Nothing in them may be acted on, but for "controls"
SAY_FIRST = 'car-to-ha-say 1'
SAY_ANSWERS = {name: b if isinstance(b, bytes) else '\n'.join(b).encode() for name, b in {
    'nothing': b'', 'junk': b'\xff\xfe\x00|\x80|||\n\n|', 'page': ['<!DOCTYPE html>', '<html>|||</html>', 'end'],
    'newer': ['car-to-ha-say 2', 'sound|n1|5|7', 'end'], 'cut': [SAY_FIRST, 'sound|n2|5|7'],
    'few': [SAY_FIRST, 'sound', 'sound|n3', 'sound|n4|5', '||||', '', 'end'], 'age': [SAY_FIRST, 'sound|n5|soon|7', 'text|n6||Astray', 'message|n7|99999999999999999999|Astray', 'end'],
    'number': [SAY_FIRST, 'sound|n8|5|12', 'end'], 'number-0': [SAY_FIRST, 'sound|n9|5|0', 'end'], 'number-none': [SAY_FIRST, 'sound|n10|5|', 'end'], 'number-word': [SAY_FIRST, 'sound|n11|5|unknown', 'end'],
    'climate': [SAY_FIRST, 'climate', 'climate|n13', 'climate|n14|5', 'climate||5|rear_window', 'climate|n15|soon|rear_window', 'climate|n16|5|', 'end'],
    'other': [SAY_FIRST, 'horn|n12|5|7', 'end'], 'no-key': [SAY_FIRST, 'sound||5|7', 'end'],
    'controls': [SAY_FIRST, 'text|c1|5|Ring\x07the\tbell', 'end']}.items()}
# the buttons for the climate, in the order of src/climate.rs; and one that there is not
CLIMATE = 'rear_window', 'mirrors', 'windscreen', 'fan_down', 'fan_up', 'recirculation', 'air_floor', 'air_vents', 'air_windscreen', 'seat_heating'
SAY_CLASSES = 'QVICIFBuiltInSystemUI', 'QVICIFBuiltInSpeech', 'QVICIFBuiltInDIM', 'QVICIFHUInfo'      # only there with --says
SPEECH_GOES = 0                                          # what the library says to a start when it goes; 1: it does not, or no longer. A read is answered with 0, 1 or 2


class TileSim(S.Sim):
    def __init__(self, o):
        self.package = f'\\HDD3\\Qt\\0x{o.id:08X}\\'
        self.todo, self.links, self.beats, self.strings = S.deque(), {}, [], {}
        self.place, self.visible, self.update_wanted = PLACES[2], False, False
        self.waiting, self.problems, self.frames, self.props = [], [], 0, {}
        self.states = sorted(o.state) if o.state else [(0.3, 3)]
        self.drags = sorted(o.drag)
        self.signals = sorted(o.signal)
        self.holds = sorted(o.hold)
        self.strokes = sorted(o.stroke)
        self.mods, self.down = {}, False
        self.turn, self.cpus, self.gui = threading.RLock(), [], threading.get_ident()
        super().__init__(o)
        self.next_stub = self.stub('sim', 'qt_next')
        self.args = self.alloc(16)
        self.loop = self.alloc(64)          # ARM: while ((r0 = next())) r0(args[0..3], and five more on the stack)
        self.wr(self.loop, struct.pack('<14I', 0xE92D4010, 0xE24DD018, 0xE59FC020, 0xE12FFF3C, 0xE3500000, 0x028DD018, 0x08BD8010, 0xE1A04000,
                                       0xE59FC00C, 0xE89C000F, 0xE12FFF34, 0xEAFFFFF5, self.next_stub, self.args))

    def problem(self, s):
        self.problems.append(s)
        print('sim: PROBLEM', s)

    def GetTickCount(self, *_):
        """the app's clock; with --clock-jump it is ahead of all the times that are given to this program"""
        return int((self.now() + sum(s for t, s in self.o.clock_jump if t <= self.now())) * 1000)

    # ---- threads ----
    def stub(self, dll, name):
        a = super().stub(dll, name)
        for cpu in self.cpus: cpu.mem_write(a, struct.pack('<I', 0xE12FFF1C))
        return a

    def rest(self, seconds):
        """lets the other threads have their turn"""
        self.turn.release()
        try: time.sleep(seconds)
        finally: self.turn.acquire()

    def pump(self, wait=0):
        if threading.get_ident() != self.gui: return self.rest(wait)
        if self.error: raise S.SimError(self.error)
        if self.exit_code is not None: raise S.GuestExit(self.exit_code)      # a second thread ended the program
        self.fixes()
        self.nav()
        while self.laters and self.laters[0][0] <= self.now(): self.laters.pop(0)[2]()
        if wait > 0: self.rest(wait)
        super().pump()

    def CreateThread(self, sa, stack, fn, arg, flags, tid, *_):
        A, size = S.A, 0x40000
        top = self.alloc(size) + size
        u = S.Uc(S.UC_ARCH_ARM, S.UC_MODE_ARM)
        u.ctl_set_cpu_model({'a9': A.UC_CPU_ARM_CORTEX_A9, 'a15': A.UC_CPU_ARM_CORTEX_A15}[self.o.cpu])
        u.mem_map_ptr(S.NULL_TOP, S.MEM - S.NULL_TOP, S.UC_PROT_ALL, self.host + S.NULL_TOP)
        u.mem_map(S.STUBS, 0x10000, S.UC_PROT_READ | S.UC_PROT_EXEC)
        u.mem_write(S.STUBS, struct.pack('<I', 0xE12FFF1C) * len(self.stubs))
        self.cpus.append(u)
        u.reg_write(A.UC_ARM_REG_C1_C0_2, u.reg_read(A.UC_ARM_REG_C1_C0_2) | 0xF << 20)
        u.reg_write(A.UC_ARM_REG_FPEXC, 1 << 30)
        end = self.stub('sim', '__thread_end')
        in_stub = lambda pc: S.STUBS <= pc < S.STUBS + 0x10000
        for reg, v in ((A.UC_ARM_REG_SP, top - 0x100), (A.UC_ARM_REG_LR, end), (A.UC_ARM_REG_R0, arg)): u.reg_write(reg, v)
        u.hook_add(S.UC_HOOK_CODE, lambda uc, *_: uc.emu_stop(), begin=S.STUBS, end=S.STUBS + 0xFFFF)
        u.hook_add(S.UC_HOOK_MEM_INVALID, self.on_fault)
        def go():
            pc = fn
            while pc != end and not self.error and self.exit_code is None:
                with self.turn:
                    try: u.emu_start(pc, end, timeout=4000)
                    except S.UcError as e: self.error = self.error or f'a second thread stopped: {e} at pc {u.reg_read(A.UC_ARM_REG_PC):#x}'
                    pc = u.reg_read(A.UC_ARM_REG_PC)
                    if in_stub(pc) and pc != end:               # a system call, not made yet
                        name = self.stubs[(pc - S.STUBS) // 4][1]
                        if name[:1] == '?' or name[:2] in ('gl', 'eg'): self.error = f'{name} called from a second thread'
                        else: self.on_stub(u, pc, 4, None)
                        pc = u.reg_read(A.UC_ARM_REG_R12)
                    elif pc != end: pc |= u.reg_read(A.UC_ARM_REG_CPSR) >> 5 & 1
                time.sleep(0.0003)                               # or the first thread never gets its turn
        t = threading.Thread(target=go, daemon=True)
        t.start()
        print('sim: a second thread starts')
        t.close = lambda: None
        return self.handle(t)

    def SetThreadPriority(self, h, n, *_):
        print(f'sim: thread priority {n}')
        return 1

    # ---- which stand-in answers ----
    def find(self, dll, name):
        if name == 'qt_next':
            return self.qt_next
        if dll == 'ws2.dll':                             # the app's winsock loopback (see ws2_* below)
            return self.o.real_net and getattr(self, 'net_' + name, None) or getattr(self, 'ws2_' + name, None)
        if dll == VIC and self.o.car and not self.o.says and self.of_say(name): return None
        if dll == VIC and self.o.car:
            return getattr(self, 'v_' + name.split('@@')[0].lstrip('?').replace('@', '_'), None) if name.split('@')[0].lstrip('?') not in self.o.no_export else None
        if dll == DEV: return {'??0NSubCpuSystem@@QAA@XZ': self.d_sender, '?SendCmd@NSubCpuSystem@@QAA?AW4NSUBCPU_SEND_RET@@KPAXK@Z': self.d_send,
                                 '??0NDeviceLibInitializer@@QAA@XZ': self.d_init_make,
                                 '?Initialize@NDeviceLibInitializer@@QAAXXZ': self.d_init}.get(name) if name.split('@')[0].lstrip('?') not in self.o.no_export else None
        if dll == 'toolhelp.dll': return getattr(self, 't_' + name, None) if name not in self.o.no_export else None
        if dll == APS:
            short = {'??0': 'make', '??1': 'unmake'}.get(name[:3]) or name.split('@')[0].lstrip('?')
            if short in self.o.no_export: return None
            if not re.search('APS_UserDataSetting|APS_SystemSetting|APS_SharedMemoryCarConfigGetter', name): self.problem(f'{name}: only what the driver has set is read')
            return getattr(self, 's_' + short, None) or (self.choice(short, name[-3]) if re.fullmatch(r'\?Ge\w+@APS_(UserDataSetting|SharedMemoryCarConfigGetter)@@QAA(E|F|H|_N)XZ', name) else None)
        if dll == 'iphlpapi.dll': return getattr(self, 'i_' + name, None)
        if dll == 'fwpuclnt.dll': return getattr(self, 'f_' + name, None)
        if dll in QT or dll == IVI:
            short = name.split('@@')[0].lstrip('?') if not name.startswith('??') else name[2:].split('@@')[0]
            return getattr(self, 'q_' + short.replace('@', '_'), None)
        return super().find(dll, name) if name not in self.o.no_export else None

    # ---- WS2.dll on this PC's own network, with --real-net: https to that one name only. What is sent is never printed. ----
    def net_socket(self, *_):
        fd = getattr(self, '_ws2next', 0x6000)
        self._ws2next = fd + 1
        self.__dict__.setdefault('_net', {})[fd] = None
        return fd
    def net_gethostbyname(self, name, *_):
        host = self.cstr(name).decode()
        if host != self.o.real_net: self.problem('another server than the one allowed'); self.why = 11001; return 0
        try: self._ips = [socket.inet_aton(a) for a in socket.gethostbyname_ex(host)[2]][:4]
        except OSError: self.why = 11001; return 0
        at = self.alloc(4 * len(self._ips)); self.wr(at, b''.join(self._ips))
        lst = self.alloc(4 * len(self._ips) + 4)
        for i in range(len(self._ips)): self.w32(lst + 4 * i, at + 4 * i)
        he = self.alloc(16); self.w32(he + 8, 2 | (4 << 16)); self.w32(he + 12, lst)
        return he
    def net_connect(self, s, addr, length, *_):
        ip, port = self.rd(addr + 4, 4), int.from_bytes(self.rd(addr + 2, 2), 'big')
        if ip not in getattr(self, '_ips', []) or port != 443: self.problem('a connection that is not allowed'); self.why = 10013; return 0xFFFFFFFF
        try: self._net[s] = socket.create_connection((socket.inet_ntoa(ip), port), 8)
        except OSError: self.why = 10060; return 0xFFFFFFFF
        print('sim: connected to the real server')
        return 0
    def net_select(self, n, rd, wr, ex, tv, *_):
        s = self._net[self.r32((rd or wr) + 4)]
        ok = bool(wr) or bool(select.select([s], [], [], self.r32(tv) + self.r32(tv + 4) / 1e6)[0])
        if ok: self.w32(ex, 0)
        return int(ok)
    def net_send(self, s, buf, length, flags, *_):
        try: self._net[s].sendall(self.rd(buf, length)); return length
        except OSError: self.why = 10054; return 0xFFFFFFFF
    def net_recv(self, s, buf, length, flags, *_):
        try: d = self._net[s].recv(length)
        except OSError: self.why = 10054; return 0xFFFFFFFF
        self.wr(buf, d)
        return len(d)
    def net_closesocket(self, s, *_):
        c = self._net.pop(s, None)
        if c: c.close()
        return 0

    # ---- WS2.dll loopback -------------------------------------------------------------------
    # A tiny Winsock stand-in so the Home Assistant publish path (src/sys/net.rs -> http -> ha)
    # can be exercised off-car: every connection "succeeds" and answers one HTTP 200. It is not a
    # network; it only proves the request is formed and the reply is parsed. ha::publish runs on a
    # worker thread, which this sim runs cooperatively, so the whole path is covered.
    why = late_why = 0
    def ws2_WSAStartup(self, ver, data, *_): return 0
    def ws2_WSAGetLastError(self, *_): return self.why
    def ws2_socket(self, af, ty, proto, *_):
        fd = getattr(self, '_ws2next', 0x6000)
        self._ws2next = fd + 1
        self.__dict__.setdefault('_ws2socks', {})[fd] = {'in': b'', 'out': b'', 'tls': None}
        return fd
    def ws2_ioctlsocket(self, s, cmd, arg, *_): return 0
    def passes(self, ip):
        """the firewall. Of a name's two addresses a registration opens the second only, as was seen in a car"""
        if not self.o.firewall: return True
        if ip in self.NAME: return 3 in self.opened if self.o.firewall == 3 else self.o.firewall in self.opened and ip == self.NAME[1]
        return self.o.firewall in self.opened
    def ws2_connect(self, s, addr, length, *_):
        so = self._ws2socks[s]
        ip, port = self.rd(addr + 4, 4), int.from_bytes(self.rd(addr + 2, 2), 'big')
        if ip[:2] in (b'\xc6\x12', b'\xc6\x13'): self.problem("a connection to the car's own network")
        self.why = (self.o.net_error if self.now() < self.o.net_error_until else 0) or (0 if self.passes(ip) else 10013)
        if not self.why and self.o.tls:
            if port != 443: self.problem(f'https to port {port}')
            c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            c.load_cert_chain(self.o.tls)
            so['bio'] = ssl.MemoryBIO(), ssl.MemoryBIO()
            so['tls'] = c.wrap_bio(*so['bio'], server_side=True)
            so['shaken'] = False
        if self.why and self.o.late: self.late_why, self.why = self.why, 10035
        else: self.late_why = 0
        return 0xFFFFFFFF if self.why else 0
    def ws2_select(self, n, rd, wr, ex, tv, *_):          # always ready; a connection that failed is in the error set only
        so = self._ws2socks[self.r32((rd or wr) + 4)]
        self.w32((rd or wr) if self.late_why else ex, 0)
        self.why = 0
        return 1
    def ws2_getsockopt(self, s, level, name, val, length, *_):
        self.w32(val, self.late_why)                         # SO_ERROR: 0 is connected
        return 0
    def answer(self, so):
        """to every whole request, on the same connection; with https in chunks, as Cloudflare does"""
        out = b''
        while b'\r\n\r\n' in so['in']:
            head, rest = so['in'].split(b'\r\n\r\n', 1)
            n = int((re.search(rb'(?i)content-length: *(\d+)', head) or [0, 0])[1])
            get, admin = head.startswith(b'GET '), re.match(rb'POST /api/(states|template)', head)
            if get and n: self.problem('a GET with a body')
            status = 401 if admin and self.o.not_admin else self.o.log_status if b'_log HTTP' in head and self.o.http == 200 else self.o.http
            action = head.startswith(b'POST /api/services/')
            if action and self.o.services > 1: status = self.o.services
            body = b'{"message":"API running."}' if get and not self.o.other_server else b'{"a":1}'
            if len(rest) < n: break
            if b'car_to_ha_list' in rest[:n]:
                name = next((v for t, v in reversed(self.o.list) if t <= self.now()), None)
                body = '\n'.join(LISTS[name] + ['end']).encode() if name else b''
            if head.startswith(b'POST /api/template') and b'car_to_ha_message' in rest[:n]: body = self.say_answer()
            print('sim: sent', (head + b' |  | ' + rest[:n]).decode().replace('\r\n', ' | '))
            so['in'] = rest[n:]
            if action and self.o.services == 1: continue
            out += f'HTTP/1.1 {status} X\r\n'.encode() + (b'Transfer-Encoding: chunked\r\n\r\n%x\r\n%b\r\n2;x=y\r\n%b\r\n0\r\n\r\n' % (len(body) - 2, body[:-2], body[-2:]) if so['tls'] and len(body) > 2 else b'Content-Length: %d\r\n\r\n%b' % (len(body), body))
        return out
    def ws2_send(self, s, buf, length, flags, *_):
        so, data = self._ws2socks[s], self.rd(buf, length)
        if not so['tls']:
            so['in'] += data
            so['out'] += self.answer(so)
            return length
        if b'Bearer' in data or b'latitude' in data: self.problem('sent for all to read')
        (into, out), t = so['bio'], so['tls']
        into.write(data)
        try:
            if not so['shaken']:
                t.do_handshake()
                so['shaken'] = True
                print('sim: secure connection,', t.version(), t.cipher()[0])
            while got := t.read(65536):
                so['in'] += got
                if reply := self.answer(so): t.write(reply)
        except ssl.SSLWantReadError: pass
        except ssl.SSLError as e: print('sim: the app has refused:', e.reason)
        so['out'] += out.read()
        return length
    def ws2_recv(self, s, buf, length, flags, *_):
        so = self._ws2socks[s]
        data, so['out'] = so['out'][:length], so['out'][length:]
        self.wr(buf, data)
        return len(data)
    def ws2_closesocket(self, s, *_):
        self._ws2socks.pop(s, None)
        return 0
    NAME = b'\xcb\x00\x71\x01', b'\xcb\x00\x71\x02'       # 203.0.113.1 and 2: what every name stands for
    def ws2_gethostbyname(self, name, *_):
        if self.now() >= self.o.no_names: self.why = 11001; print('sim: no such name'); return 0
        at = self.alloc(8); self.wr(at, b''.join(self.NAME))
        lst = self.alloc(12); self.w32(lst, at); self.w32(lst + 4, at + 4); self.w32(lst + 8, 0)
        he = self.alloc(16); self.w32(he + 8, 2 | (4 << 16)); self.w32(he + 12, lst)
        return he
    def GetSystemTime(self, t, *_):
        n = time.gmtime(0 if self.o.no_clock else None)
        self.wr(t, struct.pack('<8H', n.tm_year, n.tm_mon, (n.tm_wday + 1) % 7, n.tm_mday, n.tm_hour, n.tm_min, n.tm_sec, 0))
    def CeGenRandom(self, n, buf, *_): self.wr(buf, os.urandom(n)); return 1

    # ---- QtVictoriaIF.dll, with --car: what the app was seen to need of it. The sizes are those of a 3.2, or as given. ----
    def v_GetInstance_QVICIFCarSignal(self, *_): return self.__dict__.setdefault('_vcar', self.alloc(16))
    def v_Initialize_QVICIFCarSignal(self, *_):
        if self.o.car_crash: raise S.GuestExit(5)            # as if the unit had ended the program
        return 0
    def v_GetInfo_QVICIFCarSignal(self, this, out, *_):
        if this != self._vcar: self.problem('GetInfo: this and the result are swapped')
        n, unit, km = self.o.car_size, *((2, 0) if self.now() < 1 else (0, 710))      # as in the car: nothing is known at first
        self.wr(out, (struct.pack('<12xIII4xI', unit, unit, unit, 33) + b'\1' * 1000)[:n] if n > 40 else struct.pack('<I8xIII4xI4xI', 0 if unit else 2 if self.now() > 8 else 1, unit, unit, unit, 0 if unit else 256 + 7 if int(self.now()) % 4 < 2 else 33, km))
        return out
    # ---- AppSettingLib.dll, with --settings: an object that the caller makes room for, and that writes more than one would think
    def s_make(self, this, *_):
        if this % 8: self.problem('the settings object is not aligned')
        self.wr(this, b'\x5E' * 600); self._aps = this; return this
    def s_unmake(self, this, *_): self.aps(this); self._aps = None; return 0
    def aps(self, this):
        if this != getattr(self, '_aps', None): self.problem('a setting is asked of something else than the object')
        if self.o.settings_crash: raise S.GuestExit(5)
    def s_GetAvgFuelConsumption(self, this, *_): self.aps(this); return self.o.fuel[0]
    def s_GetCurrentFuelConsumption(self, this, *_): self.aps(this); return self.o.fuel[1] & 0xFFFFFFFF
    def s_GetFuelConsumptionUnit(self, this, *_): self.aps(this); return 0xABCDEF00 | self.o.fuel[2]      # a byte: the rest is rubbish
    def s_GetSpeedUnit(self, this, *_): self.aps(this); return 0xABCDEF00
    def s_GetDistanceLongUnit(self, this, *_): self.aps(this); return 0xABCDEF01
    def s_GetTempUnit(self, this, *_): self.aps(this); return 0xABCDEF00
    def s_GetTempDriver(self, this, *_): self.aps(this); return 0xABCD0000 | self.o.set_temperature & 0xFFFF    # a short
    def choice(self, short, kind):
        """what the driver has set: 1, or as --choose says; above its byte, or its 16 bits, is rubbish"""
        def get(this, *_):
            self.aps(this)
            if self.o.choice_crash or short == self.o.more_crash: raise S.GuestExit(5)
            n = next((int(v) for t, k, v in reversed(self.o.choose) if k == short and float(t) <= self.now()), 1)
            return n if kind == 'H' else 0xABCD0000 | n if kind == 'F' else 0xABCDEF00 | n
        return get
    def s_GetTirePressure(self, this, which, *_): self.aps(this); return 0xABCDEF00 | self.o.fuel[3] + which
    # ---- the programs that run, and the memory of two of them: VehicleFunction.exe with --vehicle, Telematics.exe with --service. They can only be looked at ----
    TABLE = 0x2A5010                                     # where the first one's table of numbers lies
    CODE = {0x12730: 0xE59F4050, 0x12734: 0xE5940000, 0x12788: 0x000DBFDC, 0x13E0C: 0xE5953000, 0x13E10: 0xE7803106, 0x796B4: 0xE1A030C3,
            0x796F4: 0xE3A01070, 0x796F8: 0xEBFE69C0, 0x79320: 0xE3A0106A, 0x79324: 0xEBFE6AB5}
    OBJECTS = ((0x1A540C, 0x3B0010, 0x160014), (0x3B0010 + 0x14, 0x3B1020, 0x120824), (0x3B1020 + 0x2C, 0x3B2030, 0x131544), (0x3B2030 + 0x2CC, 0x3B4040, 0x12C7CC))
    CODE_2 = {0xC5BC4: 0xE59F3004, 0xC5BC8: 0xE5930000, 0xC5BD0: 0x001A540C, 0xB7F64: 0xE5900014, 0x1380C: 0xE590302C, 0x33334: 0xE59032CC,
              0x309A8: 0xE30D3B87, 0x309B4: 0xE30D3B88, 0x26870: 0xE5801030, 0x26878: 0xE5801034}
    def t_CreateToolhelp32Snapshot(self, what, of, *_):
        if (what, of) != (0x40000002, 0): self.problem(f'the programs are listed with {what:#x}')
        lists = self.__dict__.setdefault('_lists', {})
        h = 0x6100 + 4 * len(lists); lists[h] = 0
        return h
    def t_CloseToolhelp32Snapshot(self, h, *_): self._lists[h] = None; return 1
    def t_Process32First(self, h, p, *_):
        if self.r32(p) != 564: self.problem('the size of an entry is not given')
        names = [(0x400, 'NK.EXE'), (0x401, 'VehicleFunctionX.exe')] + [(0x402, 'VehicleFunction.exe')] * (self.o.vehicle is not None) + [(0x403, 'Telematics.exe')] * (self.o.service is not None) + [(0x404, 'HMIManager.exe')]
        i = self._lists[h]
        if i >= len(names): self.last_error = 18; return 0
        self.w32(p + 8, names[i][0]); self.wr(p + 36, (names[i][1] + '\0').encode('utf-16-le'))
        self._lists[h] += 1
        return 1
    t_Process32Next = t_Process32First
    def OpenProcess(self, access, inherit, number, *_):
        if access not in (0, 0x410) or inherit: self.problem(f'a program is opened with {access:#x}, more than a look needs')
        if number not in (0x402, 0x403): self.problem('another program is opened')
        if self.o.vehicle_refused if number == 0x402 else self.o.service_refused: self.last_error = 5; return 0
        opened = self.__dict__.setdefault('_opened', {})
        if number in opened.values(): self.problem('it is opened again before it was closed')
        class Program:
            def close(program): opened.pop(program.handle)
        program = Program()
        program.handle = self.handle(program)
        opened[program.handle] = number
        return program.handle
    def ReadProcessMemory(self, h, at, to, n, got, *_):
        number = getattr(self, '_opened', {}).get(h)
        if not number: self.problem('something else than the program is read'); return 0
        if self.o.vehicle_crash if number == 0x402 else self.o.service_crash: raise S.GuestExit(5)
        one, two = next((v for t, *v in reversed(self.o.vehicle if number == 0x402 else self.o.service) if t <= self.now()), (None, 0))
        if number == 0x402:
            memory = {**self.CODE, 0xDBFDC: 0 if one is None else self.TABLE, self.TABLE + 0x1C0: one or 0, self.TABLE + 0x1A8: two}
            if self.o.vehicle_other: memory[0x12788] += 0x10
        else:
            memory = {**self.CODE_2, self.OBJECTS[3][1] + 0x30: one or 0, self.OBJECTS[3][1] + 0x34: two}
            for where, there, kind in self.OBJECTS: memory[where], memory[there] = there, kind
            if one is None: memory[self.OBJECTS[2][0]] = 0                       # there is no booking
            if self.o.service_astray: memory[self.OBJECTS[2][1]] = 0x131000      # it is something else
            if self.o.service_other: memory[0xC5BD0] += 0x10
        if n != 4 or at not in memory: self.problem(f'{n} bytes at {at:#x} are read, which nobody needs'); self.last_error = 299; return 0
        self.w32(to, memory[at] & 0xFFFFFFFF); self.w32(got, 4)
        return 1

    # ---- NDeviceLib.dll, with --sender: for the tests that send. The channel has to be opened first ----
    def d_init_make(self, this, *_):
        if hasattr(self, '_init'): self.problem('the initializer is made twice')
        self._init = this; return this
    def d_init(self, this, *_):
        if getattr(self, '_init', None) != this: self.problem('Initialize is called on something other than the initializer object')
        self._channel = True; return 0
    def d_sender(self, this, *_): self.wr(this, b'\x5E' * 8); self._sender = this; return this
    def d_send(self, this, number, data, n, *_):
        what = self.rd(data, n) if 1 <= n <= 4 else b''
        print(f'sim: sent to the car {number:X} {what.hex()}')
        if this != getattr(self, '_sender', None): self.problem('a command is sent with something else than the object')
        if not hasattr(self, '_channel'): self.problem('a command is sent before the channel was opened')
        two, one = (b'\0', b'\1'), lambda *v: tuple(bytes([x]) for x in v)
        # A806 01 is the greatest defrosting: only ever switched off
        may = {0xA80A: two, 0xA80B: two, 0xA807: two, 0xA101: two, 0xA806: one(0), 0xA802: one(0, 2), 0xA801: one(*range(8)), 0xA105: one(0, *range(9, 15)),
               0xA804: tuple(bytes([v, seat]) for v in range(4) for seat in (0, 1)), 0xA103: tuple(bytes([v, 0, 0]) for v in range(4, 25))}
        if what not in may.get(number, ()): self.problem('this is never to be sent')
        if self.o.send_crash: raise S.GuestExit(5)
        self.sent += 1
        if self.sent >= self.o.send_refused_from: return 1
        if self.o.obeys:                                     # what it is set to can be read then
            say = lambda name, v: self.o.choose.append((0, name, v))
            if number == 0xA804 and what[1] == 0: say('GetSeatHeatDriverSetting', what[0])
            elif number == 0xA105: say('GetFanLevelFrontSetting', max(what[0] - 8, 0))
            elif number == 0xA101: say('GetAirconditionerSetting', what[0])
            elif number == 0xA802: say('GetManualRecircSetting', what[0] // 2)
            elif number == 0xA103: self.o.set_temperature = what[0]
            elif number == 0xA801:
                to = [7, 0, 1, 4, 2, 3, 5, 6].index(what[0])
                for i, name in enumerate(('GetAirDistFloorSetting', 'GetAirDistVentSetting', 'GetAirDistDefrostSetting')): say(name, to >> i & 1)
        return 0
    sent = 0
    # ---- the rest of QtVictoriaIF.dll: with --unit it answers, without it is there and says nothing ----
    def call(self, function, *args):
        """the app's function, with more than the four words that the loop hands over: a struct by value lies on the stack"""
        if not hasattr(self, '_caller'):                 # caller(block): block = function, r0 to r3, twelve words for the stack
            self._caller = self.alloc(64)
            self.wr(self._caller, struct.pack('<16I', 0xE92D4070, 0xE1A04000, 0xE24DD030, 0xE2845014, 0xE1A0600D, *(0xE8B5000F, 0xE8A6000F) * 3,
                                              0xE994000F, 0xE594C000, 0xE12FFF3C, 0xE28DD030, 0xE8BD8070))
        block = self.alloc(68)
        self.wr(block, struct.pack('<17I', function, *[a & 0xFFFFFFFF for a in args], *[0xDEADBEEF] * (16 - len(args))))
        self.todo.append((self._caller, block))
    def function_of(self, object, n): return self.r32(self.r32(object) + 4 * n)
    OFFSETS = {'GetInstance@QVICIFCarStat': 0x15004, 'Initialize@QVICIFCarStat': 0x2D378, 'RequestNotificationSetCarStat@QVICIFCarStat': 0x2D4C4,
               'RequestPowerModeStatus@QVICIFCarSignal': 0x2FB98, 'RequestLocDiagInfo@QVICIFSensor': 0x47174, 'GetInstance@QVICIFSensor': 0x151B4}
    def at_home(self, name, stub):
        """where the library of a 3.0 has it, for the few that the app compares"""
        at = self.OFFSETS.get(name.split('@@')[0].lstrip('?'))
        if at is None or self.o.unit_other: return stub
        if not hasattr(self, '_image'):
            i = self._image = self.alloc(0x84000)
            self.w32(i + 0x82C1C, i + 0x5D844)
            for n in range(65): self.w32(i + 0x5D844 + 4 * n, self.stub(VIC, 'other message'))
            self.w32(i + 0x5D844 + 4 * 5, i + 0x25374)
            self.wr(i + 0x25374, struct.pack('<2I', 0xE51FF004, self.stub(VIC, '?Position@Library@@')))
        self.wr(self._image + at, struct.pack('<2I', 0xE51FF004, stub))      # ldr pc, the word behind
        return self._image + at
    def v_Position_Library(self, this, *_):
        if this != self._image + 0x82C1C: self.problem('the position is passed on with another object')
        if not getattr(self, '_passed', 0): print('sim: the library gets the position too')
        self._passed = 1; return 0
    def asked(self, what):
        if self.o.unit_crash == what: raise S.GuestExit(5)
        return self.o.unit
    def v_AddEventCallback_QVICIFCarSignal(self, this, cb, *_): self._power_cb = cb; return 0xABCD01
    def v_RequestPowerModeStatus_QVICIFCarSignal(self, this, *_):
        if this != self._vcar: self.problem('the power mode is asked of something else than the object')
        if self.asked('power'): self.call(self.function_of(self._power_cb, 3), self._power_cb, self.o.unit[0])
        return 0
    def v_GetInstance_QVICIFSensor(self, *_): return self.__dict__.setdefault('_vsensor', self.alloc(16))
    def v_Initialize_QVICIFSensor(self, *_): return 0
    def v_SetOnEventCallback_QVICIFSensor(self, this, cb, *_): self._move_cb = cb; return 0xABCD01
    def v_RequestLocDiagInfo_QVICIFSensor(self, this, on, *_):
        if self.asked('movement'): self.call(self.function_of(self._move_cb, 1), self._move_cb, -3, 12, 40)
        return 0xABCD01
    def v_GetInstance_QVICIFCarStat(self, *_): return self.__dict__.setdefault('_vstat', self.alloc(16))
    def v_Initialize_QVICIFCarStat(self, *_): return 0
    def v_AddEventCallback_QVICIFCarStat(self, this, cb, *_): self._stat_cb = cb; return 0xABCD01
    def v_RequestDestinationInfomation_QVICIFCarStat(self, *_):
        if self.asked('arrival'):
            when = (2026, 12, 30, 14, 5, 0, 1, 25) if self.o.unit[2] else (0,) * 8
            self.call(self.function_of(self._stat_cb, 2), self._stat_cb, 0xABCDEF00 | (self.o.unit[2] > 0), *when, 0xDEADBEEF, *struct.unpack('<2I', struct.pack('<d', self.o.unit[2])), 1, 0)
        return 0
    def v_RequestNotificationSetCarStat_QVICIFCarStat(self, this, on, *_):
        if on not in (0, 1): self.problem(f'the position is asked for with {on}')
        if not self.asked('mileage'): return 0
        if not on: self.asked('speed')
        was, first = getattr(self, '_told', None), not hasattr(self, '_told')
        if not on and not was: self.problem('the position is stopped before it was asked for')
        self._told = on
        if not on or was: return 0                         # asked for again without a stop before: nothing comes, as from QtArbiter
        if first: self.nav_say(0, self.o.unit[1])          # it came at the start in the car, with a speed of 0
        else:
            self.nav_anew = True
            print('sim: the position is asked for anew')
        self.nav_say(self.nav_speed() or 0, self.o.unit[1] + 1)
        self.next_nav = self.now() + 1
        return 0
    nav_anew, next_nav = False, 0
    def nav_say(self, speed, mileage):
        """as the library is called: a head of three words, direction, speed, mileage, place"""
        me = self._image + 0x82C1C
        self.call(self.function_of(me, 5), me, 0x70000000, 1, 0, 90, speed, mileage, 11, 22)
    def nav_speed(self):
        """whole km/h; None: nothing comes, as from a car that stands. When it stops, the 0 still comes for three seconds: a guess"""
        given = max((x for x in self.o.nav_speed if x[0] <= self.now()), default=None)
        if given: return int(given[1])
        if self.o.car_moves[0] and self.o.car_starts <= self.now() < self.o.car_stops + 3: return round(self.o.car_moves[0]) if self.now() < self.o.car_stops else 0
    def nav(self):
        """what comes with the navigation's mileage, about every second while the car drives"""
        if not getattr(self, '_told', 0) or self.now() < self.next_nav: return
        self.next_nav = self.now() + 1
        if self.now() >= self.o.nav_quiet and not self.nav_anew or (speed := self.nav_speed()) is None: return
        self.nav_say(speed, self.o.unit[1] + 1)
    def fixes(self):
        """a position every second, from a car that stands or goes straight on"""
        if self.now() < getattr(self, 'next_fix', 1e9): return
        self.next_fix = self.now() + 1
        (lat, lon), (kmh, deg) = self.o.car, self.o.car_moves if self.now() >= self.o.car_starts else (0, 0)
        n, m = getattr(self, 'began', None) or max(self.now(), self.o.car_starts), kmh / 3.6
        self.began = n
        m *= max(0, min(self.now(), self.o.car_stops) - n)
        lat, lon = lat + m * math.cos(math.radians(deg)) / 111195, lon + m * math.sin(math.radians(deg)) / 111195 / math.cos(math.radians(lat))
        u = lambda deg: round(deg * 3_600_000) & 0xFFFFFFFF
        self.todo.append((self.r32(self.r32(self._vcb) + 4), self._vcb, u(lon), u(lat), 0x100D09))        # the rest as it came in the car, but for the time
    def v_GetInfoExtension_QVICIFCarSignal(self, this, out, *_): self.wr(out, bytes([1 if self.now() >= self.o.door_opens else 2, *((1 if i < 5 else 3) if self.o.opens.get(i, 1e9) <= self.now() < self.o.shuts.get(i, 1e9) else (2 if i < 5 else 1) for i in range(1, 10)), *(((0xE1, 0, 2, 0) if not self.o.climate_off <= self.now() < self.o.climate_on + 2 else (0, 0, 1 + (self.now() >= self.o.climate_on), 0)) if not self.o.ignition_off <= self.now() < self.o.ignition_on else (65, 0, 0, 0) if self.o.ignition_on < 1e9 else bytes(4))]) if self.now() >= 1 else bytes(14)); return out
    def v_GetInstance_QVICIFLocation(self, *_): return self.__dict__.setdefault('_vloc', self.alloc(16))
    def v_Initialize_QVICIFLocation(self, *_): return 0
    def v_SetOnEventCallback_QVICIFLocation(self, this, cb, *_): self._vcb = cb; return 0xABCD01      # a bool: the rest is rubbish
    def v_RequestGNSSData_QVICIFLocation(self, this, on, *_):
        self.next_fix = 0
        return 0xABCD01

    # ---- for src/say.rs, with --says: the driver display, a message read aloud, a short sound. They check what must hold ----
    laters, later_n = [], 0
    def in_a_while(self, seconds, do):
        self.later_n += 1
        self.laters = sorted(self.laters + [(self.now() + seconds, self.later_n, do)])
    def of_say(self, name): return any(f'@{c}@@' in name for c in SAY_CLASSES)
    def say_answer(self):
        """what Home Assistant has for them now. The age of a press goes on"""
        t = self.now()
        line = max((at for at, _ in self.o.say if at <= t), default=-1)
        bad = max((x for x in self.o.say_answer if x[0] <= t), default=None)
        if bad and bad[0] > line: return SAY_ANSWERS[bad[1]]
        have = {}
        for at, text in sorted(self.o.say, key=lambda x: x[0]):
            kind, key, age, what = text.split('|', 3)
            if at <= t: have[(kind, what) if kind == 'climate' else kind] = f'{kind}|{key}|{int(age) + int(t - at)}|{what}'      # each of the climate's is a button of its own
        return '\n'.join([SAY_FIRST, *(have[k] for k in ('text', 'message', 'sound', *(('climate', c) for c in CLIMATE)) if k in have), 'end']).encode() if have else b''
    def say_make(self, name):
        objects = self.__dict__.setdefault('_says', {})
        if name not in objects: objects[name] = [self.alloc(16), False]; print(f'sim: {name} is made')
        return objects[name][0]
    def say_ready(self, name): self._says[name][1] = True; return 0
    def say_used(self, name, this):
        at, ready = getattr(self, '_says', {}).get(name, (None, False))
        if this != at: self.problem(f'{name}: called with something else than the object')
        if not ready: self.problem(f'{name}: used before Initialize')
    def say_done(self, what):
        """a bool: the rest is rubbish"""
        if what in self.o.says_crash: raise S.GuestExit(5)
        return 0xABCDEF00 | (what not in self.o.says_refuse)
    def said(self, at, length):
        """a text as the library gets it: the length counts its final 0"""
        if not at: self.problem('a text is a null pointer'); return ''
        raw = self.rd(at, length)
        if not raw.endswith(b'\0'): self.problem(f'the length {length} does not count the final 0')
        raw = raw.removesuffix(b'\0')
        if b'\0' in raw: self.problem(f'the length {length} is more than the text has')
        try: text = raw.decode()
        except UnicodeDecodeError: self.problem(f'a text is not whole UTF-8: {raw}'); return ''
        if any(ord(c) < 32 or ord(c) == 127 for c in text): self.problem(f'a control character in {text!r}')
        return text

    def v_GetInstance_QVICIFBuiltInSystemUI(self, *_): return self.say_make('QVICIFBuiltInSystemUI')
    def v_Initialize_QVICIFBuiltInSystemUI(self, this, *_): return self.say_ready('QVICIFBuiltInSystemUI')
    def v_RequestPlaySystemSound_QVICIFBuiltInSystemUI(self, this, kind, *_):
        self.say_used('QVICIFBuiltInSystemUI', this)
        if not 1 <= kind <= 11: self.problem(f'there is no sound {kind}')
        print(f'sim: sound {kind}')
        return self.say_done('sound')

    def v_GetInstance_QVICIFBuiltInDIM(self, *_): return self.say_make('QVICIFBuiltInDIM')
    def v_Initialize_QVICIFBuiltInDIM(self, this, *_): return self.say_ready('QVICIFBuiltInDIM')
    # The one place to switch: how the five {text, length} arrive, in the words after `this` (r1 to r3, then the stack).
    # True: the address of each, as was read in the 3.0's own file. False: they themselves, two words each
    BY_ADDRESS = True
    def five(self, words): return [struct.unpack('<2I', self.rd(at, 8)) for at in words[:5]] if self.BY_ADDRESS else list(zip(words[0:10:2], words[1:10:2]))
    def v_RequestSetNowPlayingInfo_QVICIFBuiltInDIM(self, this, *words):
        self.say_used('QVICIFBuiltInDIM', this)
        five, texts = self.five(words), []
        for at, length in five:
            if length > 0x40: self.problem(f'a text of {length} bytes, more than 64'); length = 0x40
            if at: self.rd(at, 0x40)                       # so much is copied, whatever the length
            texts.append(self.said(at, length))
        places = sorted({at for at, _ in five})
        if any(b - a < 0x40 for a, b in zip(places, places[1:])): self.problem('a text has less than 64 bytes of its own')
        if self.now() - getattr(self, '_shown', -9) < 0.68: self.problem('two texts for the driver display within 700 ms')
        self._shown = self.now()
        if any(texts[1:]): self.problem('more than the first of the four lines and the picture is set')
        print(f"sim: now playing '{texts[0]}'")
        return self.say_done('text')

    SYSTEM_LANGUAGE = 7
    def v_GetInstance_QVICIFHUInfo(self, *_): return self.say_make('QVICIFHUInfo')
    def v_Initialize_QVICIFHUInfo(self, this, *_): return self.say_ready('QVICIFHUInfo')
    def v_RequestGetSystemLanguage_QVICIFHUInfo(self, this, *_): self.say_used('QVICIFHUInfo', this); return self.SYSTEM_LANGUAGE
    def v_RequestGetSpeechLanguage_QVICIFHUInfo(self, this, system, *_):
        self.say_used('QVICIFHUInfo', this)
        if system != self.SYSTEM_LANGUAGE: self.problem(f'the speech language is asked for the language {system}')
        return self.o.speech_language

    speech = 'closed'                                    # starting, started, reading, read; or failed, taken
    def v_GetInstance_QVICIFBuiltInSpeech(self, *_): return self.say_make('QVICIFBuiltInSpeech')
    def v_Initialize_QVICIFBuiltInSpeech(self, this, *_): return self.say_ready('QVICIFBuiltInSpeech')
    def v_AddEventCallback_QVICIFBuiltInSpeech(self, this, cb, *_):
        self.say_used('QVICIFBuiltInSpeech', this)
        if hasattr(self, '_speech_cb'): self.problem('the callback for speech is given twice')
        self._speech_cb = cb
        if not all(self.function_of(cb, n) for n in range(3)): self.problem('the callback for speech lacks a function')
        return 0xABCD01
    def v_RequestStartTextToSpeech_QVICIFBuiltInSpeech(self, this, language, *_):
        self.say_used('QVICIFBuiltInSpeech', this)
        if not hasattr(self, '_speech_cb'): self.problem('speech starts without a callback')
        if self.speech != 'closed': self.problem('speech starts before it was ended')
        if language != self.o.speech_language & 0xFF or language == 0xFF: self.problem(f'speech starts in the language {language}')
        print(f'sim: speech starts in {language}')
        done = self.say_done('message')
        if not done & 1: return done
        self.speech, self._speech_n = 'starting', getattr(self, '_speech_n', 0) + 1
        def started(n=self._speech_n, result=self.o.speech_started):
            if (self.speech, self._speech_n) != ('starting', n): return
            self.speech = 'started' if result == SPEECH_GOES else 'failed'
            self.call(self.function_of(self._speech_cb, 1), self._speech_cb, result)
        if self.o.speech_started is not None: self.in_a_while(1, started)
        return done
    def v_RequestReadTextToSpeech_QVICIFBuiltInSpeech(self, this, sequence, at, length, *_):
        self.say_used('QVICIFBuiltInSpeech', this)
        if self.speech != 'started': self.problem(f'a text is to be read while speech is {self.speech}')
        if sequence > 0xFF or sequence == getattr(self, '_sequence', None): self.problem(f'the sequence number {sequence}')
        if not 2 <= length <= 201: self.problem(f'{length} bytes to read')
        text = self.said(at, min(length, 201))
        if len(text.encode()) > 200: self.problem('more than 200 bytes to read')
        print(f"sim: speech reads '{text}'")
        self.speech, self._sequence, self._reads = 'reading', sequence, (self.now(), len(text))
        def read(n=self._speech_n):
            if (self.speech, self._speech_n) != ('reading', n): return
            self.speech = 'read'
            self.call(self.function_of(self._speech_cb, 2), self._speech_cb, sequence, self.o.speech_read)
        def taken(n=self._speech_n):
            if (self.speech, self._speech_n) != ('reading', n): return
            self.speech = 'taken'
            print('sim: the sound is taken away')
            self.call(self.function_of(self._speech_cb, 1), self._speech_cb, 1 - SPEECH_GOES)
        if self.o.speech_taken is not None: self.in_a_while(self.o.speech_taken, taken)
        if self.o.speech_read is not None: self.in_a_while(0.5 + 0.06 * len(text), read)        # when the voice has finished
        return 0xABCDEF01
    def v_RequestEndTextToSpeech_QVICIFBuiltInSpeech(self, this, *_):
        self.say_used('QVICIFBuiltInSpeech', this)
        if self.speech == 'closed' and 'message' not in self.o.says_refuse: self.problem('speech ends that was not started')
        if self.speech in ('reading', 'read'):
            since, n = self._reads
            if self.now() - since < 0.95 + 0.08 * n: self.problem(f'speech ends {self.now() - since:.1f} s after a text of {n} letters')
        if self.speech in ('started', 'reading', 'read'): self.in_a_while(0.2, lambda: self.call(self.function_of(self._speech_cb, 1), self._speech_cb, 1 - SPEECH_GOES))      # it says so after the end too
        self.speech = 'closed'
        print('sim: speech ends')
        return 0xABCDEF01

    # the unit's firewall, with --firewall N: a connection is refused until the app has gone way N of host/permit.cpp
    opened = frozenset()
    def v_GetInstance_QVICIFStreamCore(self, *_): return self.__dict__.setdefault('_vstream', self.alloc(16))
    def v_SetOnEventCallback_QVICIFStreamCore(self, *_): return 0xABCD01
    def v_SetOffEventCallback_QVICIFStreamCore(self, *_): return 0xABCD01
    def v_RequestStreamConnection_QVICIFStreamCore(self, this, url, kind, stream, none, *_):
        s = self.rd(self.r32(url), self.r32(url + 4)).decode()
        print('sim: registered', s)
        self._url = s
        return int((kind, stream) == (1, 0))
    def v_RequestStreamControl_QVICIFStreamCore(self, this, what, *_):
        if what: self.opened -= {1, 2}
        else: self.opened |= {1 if self._url in ('https://192.168.1.50:443/', 'https://ha.example.org:443/') else 2 if self._url == 'http://192.168.1.50:8123/' else 0}
        return 1
    def f_FwpmEngineOpen0(self, server, authn, ident, session, out, *_):
        if authn != 10 or self.r32(session + 24) != 1: self.problem('the rule would stay behind')
        self.engines += 1
        self.w32(out, 0x7000 + self.engines)
        return 0
    engines, home_engine = 0, 0
    def f_FwpmEngineClose0(self, engine, *_):
        if engine == self.home_engine: self.opened -= {3}; self.rules = set(); print("sim: the home rules have ended")
        return 0
    def f_FwpmSubLayerAdd0(self, *_): return 0
    def f_FwpmFilterAdd0(self, engine, f, *_):
        n, conds, action = self.r32(f + 80), self.r32(f + 84), self.r32(f + 88)
        got = sorted((self.r32(conds + 28 * i + 20), self.r32(conds + 28 * i + 24)) for i in range(n))
        self.home_engine = engine
        if got not in ([(1, 6), (2, 8123), (3, 0xC0A80132)], [(1, 6), (2, 443), (3, 0xCB007101)], [(1, 6), (2, 443), (3, 0xCB007102)]) or action != 0x1002 or self.r32(f + 24) != 8: self.problem(f'the rule is not for this address and port only: {got}')
        self.rules = getattr(self, 'rules', set()) | {got[2][1]}
        if self.rules in ({0xC0A80132}, {0xCB007101, 0xCB007102}): self.opened |= {3}
        return 0

    def load(self, d):
        super().load(d)
        self.super_meta = self.alloc(32)     # QObject::staticMetaObject is data: its import slot holds an address
        for i, (dll, name) in enumerate(self.stubs):
            if name.startswith('?staticMetaObject@'):
                a = struct.pack('<I', S.STUBS + 4 * i)
                p = self.buf.find(a, self.base)
                self.w32(p, self.super_meta)

    def GetModuleFileNameW(self, mod, out, n, *_):
        s = self.package + 'app\\' + Path(self.o.exe).name
        self.wr(out, (s + '\0').encode('utf-16-le'))
        return len(s)

    def LoadLibraryW(self, name, *_):
        n = self.wstr(name).lower()
        if any(x in n for x in ('physicalmemory', 'ipilib', 'iccom_if', 'shm.dll', 'vehiclefunction')): self.problem(f'{n} is not to be loaded')
        if n in self.o.without or (n == APS and not self.o.settings) or (n == DEV and not self.o.sender):
            self.last_error = 126
            return 0
        self.mods[0x5000 + len(self.mods)] = n
        return 0x5000 + len(self.mods) - 1

    def GetProcAddressW(self, mod, name, *_):
        dll, fn = self.mods[mod], self.wstr(name)
        if fn == 'WriteProcessMemory': self.problem('nothing is ever written there')
        if not self.find(dll, fn):
            if fn.split('@')[0].lstrip('?') not in self.o.no_export and not (dll == VIC and not self.o.says and self.of_say(fn)): self.problem(f'{dll} stand-in has no {fn}')
            return 0
        return self.at_home(fn, self.stub(dll, fn)) if dll == VIC else self.stub(dll, fn)

    def FindFirstFileW(self, pattern, fd, *_):
        p = self.wstr(pattern)
        if not p.startswith('\\') or '*' in p.rpartition('\\')[0]:
            raise S.SimError(f'FindFirstFileW({p})')
        h = self.handle(None)
        self.found[h] = sorted(self.root.glob(p[1:].replace('\\', '/')))
        return h if self.FindNextFileW(h, fd) else S.INVALID
    found = {}

    def FindNextFileW(self, h, fd, *_):
        if not self.found[h]:
            return 0
        f = self.found[h].pop(0)
        self.w32(fd, 0x10 if f.is_dir() else 0x80)
        self.wr(fd + 40, (f.name + '\0').encode('utf-16-le'))
        return 1

    def FindClose(self, *_): return 1
    def TerminateProcess(self, h, code, *_): raise S.GuestExit(code)

    # ---- Qt5Core ----
    def new_string(self, at, s):
        d = self.alloc(2 * len(s) + 2)
        self.wr(d, s.encode('utf-16-le'))
        self.strings[d] = s
        self.w32(at, d)

    def string(self, at): return self.strings[self.r32(at)]
    def q_fromWCharArray_QString(self, ret, s, n, *_):
        self.new_string(ret, self.rd(s, 2 * n).decode('utf-16-le') if n else '')
        return ret
    def q_1QString(self, *_): return 0
    def q_utf16_QString(self, s, *_): return self.r32(s)
    def q_qInstallMessageHandler(self, *_): return 0
    def q_fromLocalFile_QUrl(self, ret, s, *_): self.new_string(ret, self.string(s)); return ret
    def q_1QUrl(self, *_): return 0
    def q_0QObject(self, o, *_): return o
    def q_1QObject(self, *_): return 0
    def q_0QVariant(self, v, n, *_): self.w32(v, n); return v
    def q_1QVariant(self, *_): return 0
    def q_1Connection_QMetaObject(self, *_): return 0

    def q_setProperty_QObject(self, o, name, v, *_):
        self.props[self.cstr(name).decode()] = self.r32(v)
        return 1

    def slots(self, obj):
        """reads the receiver's meta-object as Qt 5.1 does -> ({signature: index}, its metacall)"""
        code = self.r32(self.r32(obj))                              # metaObject() is virtual function 0
        meta = self.find_meta(code)
        sup, strs, data, call = struct.unpack('<4I', self.rd(meta, 16))
        if sup != self.super_meta:
            self.problem('the meta-object has no parent')
        def text(i):
            ref, n, _, off = struct.unpack('<iiIi', self.rd(strs + 16 * i, 16))
            s = self.rd(strs + 16 * i + off, n + 1)
            if ref != -1 or s[-1:] != b'\0' or b'\0' in s[:-1]:
                self.problem(f'string {i} of the meta-object is wrong: {s}')
            return s[:-1].decode()
        u = lambda i: self.r32(data + 4 * i)
        if u(0) != 7:
            self.problem(f'meta-object revision {u(0)}')
        out = {}
        for m in range(u(4)):
            nm, argc, par, _, flags = (u(u(5) + 5 * m + k) for k in range(5))
            out[f'{text(nm)}({",".join({2: "int"}[u(par + 1 + k)] for k in range(argc))})'] = m
        return out, call

    def find_meta(self, fn):
        """metaObject() only returns a constant: read it from its code ([push, mov;] ldr r0, [pc, #n]; return)"""
        a = fn & ~1
        if self.rd(a, 2) == b'\x2d\xe9':
            a += 6
        op = struct.unpack('<H', self.rd(a, 2))[0]
        if op >> 11 != 9:
            raise S.SimError('metaObject() does not look as expected')
        return self.r32(((a + 4) & ~3) + 4 * (op & 0xFF))

    def q_connect_QObject(self, ret, sender, signal, recv, slot, how, *_):
        sig, sl = self.cstr(signal).decode(), self.cstr(slot).decode()
        slots, call = self.slots(recv)
        known = ('2afterRendering()', '2frameSwapped()', '2notifyWillSetWidgetState()', '2notifyDidSetWidgetState()', '2touched(int,int,int)', '2wantsFullScreen()')
        ok = sig in known and sl[:1] == '1' and sl[1:] in slots
        if not ok:
            self.problem(f'cannot connect {sig} to {sl}; slots: {list(slots)}')
        else:
            self.links[sig[1:].split('(')[0]] = (recv, call, slots[sl[1:]])
        self.w32(ret, int(ok))
        return ret

    def q_startTimer_QObject(self, o, ms, *_):
        self.beats.append([self.now() + ms / 1000, ms / 1000, o])
        return len(self.beats)

    # ---- Qt5Gui, Qt5Quick ----
    def q_0QGuiApplication(self, o, argc, argv, *_):
        a = [self.cstr(self.r32(self.r32(argv) * 0 + argv + 4 * i)).decode() for i in range(self.r32(argc))]
        print('sim: Qt got', a)
        if a[1:3] != self.o.args.split()[:2]:
            self.problem('Qt did not get the launch and package IDs')
        return o

    def q_0QQuickView(self, o, *_): self.view = o; return o
    def q_setResizeMode_QQuickView(self, *_): return 0
    def q_resize_QWindow(self, *_): return 0
    def q_0QColor(self, c, n, *_):
        if n != 19: self.problem('the window is not see-through')
        return c
    def q_setColor_QQuickWindow(self, *_): return 0
    def q_requestActivate_QWindow(self, *_): return 0
    def q_update_QQuickWindow(self, *_): self.update_wanted = True; return 0

    def q_setSource_QQuickView(self, v, url, *_):
        p = self.string(url)
        self.root_item = self.alloc(16) if (Path(self.o.exe).parent / 'qml' / p.rsplit('\\', 1)[-1]).exists() else 0
        print('sim: QML', p, '' if self.root_item else 'NOT FOUND beside the exe')
        return 0

    def q_rootObject_QQuickView(self, *_): return self.root_item

    def q_show_QWindow(self, *_):
        if not self.win:
            self.windows[1] = 0
            self.eglCreateWindowSurface(0, 0, 1)
            glfw.make_context_current(self.win)
            glfw.swap_interval(0)
            glfw.set_mouse_button_callback(self.win, self.on_button)
            glfw.set_cursor_pos_callback(self.win, lambda *_: self.down and self.touch(2, *self.cursor()))
            glfw.set_key_callback(self.win, self.on_key)
            if self.o.exit_after:                                   # a test: what is typed on this PC meanwhile is not for it
                for f in (glfw.set_mouse_button_callback, glfw.set_cursor_pos_callback, glfw.set_key_callback): f(self.win, None)
        self.visible = self.update_wanted = True
        return 0

    def q_hide_QWindow(self, *_): self.visible = False; return 0
    def q_exec_QGuiApplication(self, *_): self.call_guest(self.loop); return 0

    # ---- IVIExtension ----
    def q_0QIVIBuiltInSystemUI(self, o, *_): self.ui = o; return o

    def q_getWidgetAttribute_QIVIBuiltInSystemUI(self, this, ret, *_):
        if this != self.ui: self.problem('getWidgetAttribute: this and the result are swapped')
        self.wr(ret, struct.pack('<7i', *self.place))
        return ret

    def answered(self, what):
        if what in self.waiting: self.waiting.remove(what)
        else: self.problem(f'{what} was answered without being asked')
        return 0

    def q_reportWillSetWidgetStateCompleted_QIVIBuiltInSystemUI(self, *_): return self.answered('will')
    def q_reportDidSetWidgetStateCompleted_QIVIBuiltInSystemUI(self, *_): return self.answered('did')
    def q_requestFullScreenView_QIVIBuiltInSystemUI(self, *_): self.set_state(4); return 0

    def q_registerAppDescriptions_QIVIBuiltInSystemUI(self, this, name, spoken, icon, *_):
        name, icon = self.string(name), self.string(icon)
        print(f'sim: tile text {name!r}, picture {icon!r}')
        if (self.place[6] == 2) != bool(name): self.problem('tile text given at the wrong time')
        f = icon.rsplit('\\', 1)[-1]
        if icon and not (Path(self.o.exe).parent / f).exists(): self.problem(f'{f} is not beside the exe')
        return 0

    # ---- events ----
    def emit(self, signal, *ints):
        if signal not in self.links:
            return
        recv, call, slot = self.links[signal]
        a = self.alloc(4 + 8 * len(ints) + 4)
        for i, v in enumerate(ints):
            self.w32(a + 4 + 4 * i, a + 4 + 4 * len(ints) + 4 * i)
            self.w32(a + 4 + 4 * len(ints) + 4 * i, v)
        self.todo.append((call, recv, 0, slot, a))

    def set_state(self, n):
        if IVI in self.o.without: return
        def change(): self.place = PLACES[n]; print(f'sim: HMI state {n}'); self.waiting.append('did')
        self.waiting.append('will')
        self.emit('notifyWillSetWidgetState')
        self.todo.append(change)
        self.emit('notifyDidSetWidgetState')
        self.todo.append(lambda: self.waiting and self.problem(f'the HMI got no answer to {self.waiting}'))

    def touch(self, kind, x, y):
        x, y = int(x), int(y)
        px, py, pw, ph = (self.props.get(k, 0) for k in ('placeX', 'placeY', 'placeWidth', 'placeHeight'))
        if kind == 1:
            self.down = self.visible and px <= x < px + pw and py <= y < py + ph
            if self.down and self.place[6] == 3 and y < self.place[5]:
                self.down = False
                print(f"sim: touch at {x},{y} is in the unit's banner")
            elif not self.down: print(f'sim: touch at {x},{y} is outside the app')
        if self.down: self.emit('touched', kind, x, y)
        if kind == 0: self.down = False

    def on_button(self, win, b, action, mods): self.touch(int(action == glfw.PRESS), *self.cursor())
    def on_key(self, win, key, code, action, mods):
        n = {glfw.KEY_F: 4, glfw.KEY_T: 3, glfw.KEY_H: 2}.get(key)
        if n and action == glfw.PRESS: self.set_state(n)

    def gl_state(self):
        out = {}
        for k, (e, n) in GL_SET.items():
            v = (S.C.c_int * 4)(); self.gl.glGetIntegerv(e, v); out[k] = tuple(v[:n])
        for k, e in (('blend', 0xBE2), ('scissor', 0xC11), ('depth', 0xB71)): out[k] = bool(self.gl.glIsEnabled(e))
        v = S.C.c_int(); self.gl.glGetVertexAttribiv(0, 0x8622, S.C.byref(v)); out['attribute 0'] = v.value
        return out

    def frame_start(self):
        g = self.gl
        if not self.frames:
            b = S.C.c_uint(); g.glGenBuffers(1, S.C.byref(b)); g.glBindBuffer(0x8892, b)
            g.glEnable(0xBE2); g.glEnable(0xC11); g.glPixelStorei(0xCF5, 4); g.glActiveTexture(0x84C1)
        g.glViewport(0, 0, S.W, S.H); g.glScissor(0, 0, S.W, S.H)
        g.glClearColor(*[S.C.c_float(v) for v in (0.05, 0.06, 0.08, 1)]); g.glClear(0x4000)
        self.before = self.gl_state()

    def frame_end(self):
        after = self.gl_state()
        if after != self.before: self.problem(f'OpenGL state not put back: {self.before} -> {after}')
        self.frames += 1
        self.eglSwapBuffers()
        self.emit('frameSwapped')

    def qt_next(self, *_):
        # w3, w4, w5, satellites, how many: what the position's callback gets beyond its first four
        s = 16 * 60 + 43 + (int(self.now()) if self.o.gps_clock else 0)      # 01:16:43, or later
        self.wr(self.uc.reg_read(S.A.UC_ARM_REG_SP), struct.pack('<5I', 0x0C1A0000, 0x011B | s // 60 << 16 | s % 60 << 24, 0x615, 0, 9))
        while True:
            self.pump()
            t = self.now()
            while self.states and self.states[0][0] <= t: self.set_state(int(self.states.pop(0)[1]))
            while self.signals and self.signals[0][0] <= t: self.emit(self.signals.pop(0)[1])
            while self.drags and self.drags[0][0] <= t:
                _, x0, y0, x1, y1 = self.drags.pop(0)
                self.touch(1, x0, y0)
                for i in range(1, 11): self.path_later(t + i * 0.025, x0 + (x1 - x0) * i / 10, y0 + (y1 - y0) * i / 10, i == 10)
            while self.holds and self.holds[0][0] <= t:
                _, x0, y0, x1, y1, s = self.holds.pop(0)
                self.touch(1, x0, y0)
                self.path_later(t + s, x1, y1, False)
                self.path_later(t + s + 0.05, x1, y1, True)
            while self.strokes and self.strokes[0][0] <= t:
                at, x, y, *steps = self.strokes.pop(0)
                self.touch(1, x, y)
                for i in range(0, len(steps), 2):
                    at += steps[i] / 1000; y += steps[i + 1]
                    self.path_later(at, x, y, i + 2 >= len(steps))
            while self.later and self.later[0][0] <= t:
                _, x, y, last = self.later.pop(0)
                self.touch(2, x, y)
                if last: self.touch(0, x, y)
            if self.todo:
                e = self.todo.popleft()
                if callable(e):
                    e(); continue
                self.wr(self.args, struct.pack('<4I', *e[1:], *[0] * (5 - len(e))))
                return e[0]
            for b in self.beats:
                if t >= b[0]:
                    b[0] = t + b[1]
                    self.wr(self.args, struct.pack('<4I', b[2], self.args, 0, 0))
                    return self.r32(self.r32(b[2]) + 4 * 6)       # timerEvent: virtual function 6 of QObject
            if self.visible and self.update_wanted:
                self.update_wanted = False
                self.todo.append(self.frame_start)
                self.emit('afterRendering')
                self.todo.append(self.frame_end)
                continue
            self.pump(0.002)

    later = []
    def path_later(self, *a): self.later = sorted(self.later + [a])

    def mouse(self, msg, x, y):                                  # --tap
        self.touch(1 if msg == S.WM_LBUTTONDOWN else 0, x, y)

    def run(self):
        with self.turn: rc = super().run()
        print(f'sim: {self.frames} frames, {len(self.problems)} problems')
        return rc or int(bool(self.problems))


def main():
    import argparse
    nums = lambda n: lambda s: tuple(map(float, s.split(','))) if s.count(',') == n - 1 else 1 / 0
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('exe')
    ap.add_argument('--id', type=lambda s: int(s, 0), default=0xB5)
    ap.add_argument('--tap', action='append', default=[], type=nums(3), metavar='T,X,Y')
    ap.add_argument('--drag', action='append', default=[], type=nums(5), metavar='T,X0,Y0,X1,Y1')
    ap.add_argument('--stroke', action='append', default=[], type=lambda v: [float(n) for n in v.split(',')], metavar='T,X,Y,MS,DY,...', help='press, then after each MS move by DY, release: touches as uneven as a busy unit gives them')
    ap.add_argument('--hold', action='append', default=[], type=nums(6), metavar='T,X0,Y0,X1,Y1,SECONDS', help='press, wait, slide to the second place, release')
    ap.add_argument('--state', action='append', default=[], type=nums(2), metavar='T,2|3|4', help='the HMI collapses the tile, opens it, or gives the full screen')
    ap.add_argument('--shot', action='append', default=[], type=lambda s: (float(s.split(',', 1)[0]), s.split(',', 1)[1]), metavar='T,FILE.png')
    ap.add_argument('--signal', action='append', default=[], type=lambda s: (float(s.split(',')[0]), s.split(',')[1]), metavar='T,NAME', help='a signal without arguments from main.qml')
    ap.add_argument('--without', action='append', default=[], metavar='DLL', help='a DLL that cannot be loaded')
    ap.add_argument('--car', type=lambda s: tuple(map(float, s.split(','))), metavar='LAT,LON', help='a stand-in for QtVictoriaIF.dll, with the car there')
    ap.add_argument('--car-moves', type=lambda s: tuple(map(float, s.split(','))), default=(0, 0), metavar='KMH,DEGREES')
    ap.add_argument('--car-starts', type=float, default=0, metavar='T', help='it stands until then')
    ap.add_argument('--car-stops', type=float, default=1e9, metavar='T')
    ap.add_argument('--clock-jump', action='append', default=[], type=nums(2), metavar='T,SECONDS', help="at T the app's clock goes on by so much at once: for what takes ten minutes")
    ap.add_argument('--gps-clock', action='store_true', help='the time that comes with the position goes on')
    ap.add_argument('--door-opens', type=float, default=1e9, metavar='T', help="the driver's")
    ap.add_argument('--opens', type=lambda s: {int(i): float(t) for i, t in (x.split('=') for x in s.split(','))}, default={}, metavar='I=T,...', help='1 to 3 the other doors, 4 the boot, 5 to 8 the windows, 9 the roof')
    ap.add_argument('--no-names', type=float, default=1e9, metavar='T', help='from then on no name can be looked up')
    ap.add_argument('--net-error-until', type=float, default=1e9, metavar='T')
    ap.add_argument('--real-net', metavar='NAME', help='https goes to this server over the real network, and nowhere else')
    ap.add_argument('--not-admin', action='store_true')
    ap.add_argument('--other-server', action='store_true')
    ap.add_argument('--shuts', type=lambda s: {int(i): float(t) for i, t in (x.split('=') for x in s.split(','))}, default={}, metavar='I=T,...', help='when it is shut again')
    ap.add_argument('--ignition-off', type=float, default=1e9, metavar='T')
    ap.add_argument('--ignition-on', type=float, default=1e9, metavar='T', help='when it is on again')
    ap.add_argument('--climate-off', type=float, default=1e9, metavar='T')
    ap.add_argument('--climate-on', type=float, default=1e9, metavar='T', help='when it is on again; its air is zero for two seconds more')
    ap.add_argument('--choose', action='append', default=[], type=lambda s: s.split(','), metavar='T,NAME,N', help='from then on the function NAME of AppSettingLib.dll gives N')
    ap.add_argument('--vehicle', type=lambda s: [(float(t), *([None, 0] if v == 'none' else [int(n) for n in v.split('/')])) for t, v in (x.split('=') for x in s.split(','))], metavar='T=OIL/LOW,...', help="the unit's VehicleFunction.exe runs, and from T on has this oil level and this warning; none: no table yet")
    ap.add_argument('--list', action='append', default=[], type=lambda s: (float(s.split(',')[0]), s.split(',')[1]), metavar='T,NAME', help='from T on Home Assistant has this one of LISTS')
    ap.add_argument('--service', type=lambda s: [(float(t), *([None, 0] if v == 'none' else [int(n) for n in v.split('/')])) for t, v in (x.split('=') for x in s.split(','))], metavar='T=DAYS/DISTANCE,...', help='the same for Telematics.exe and the next service; none: it has no booking')
    ap.add_argument('--service-other', action='store_true')
    ap.add_argument('--service-astray', action='store_true', help='one of its objects is of another class')
    ap.add_argument('--service-refused', action='store_true')
    ap.add_argument('--service-crash', action='store_true')
    ap.add_argument('--vehicle-other', action='store_true', help='it is another version of it')
    ap.add_argument('--vehicle-refused', action='store_true', help='the unit does not let it be opened')
    ap.add_argument('--vehicle-crash', action='store_true', help='looking into it ends the program')
    ap.add_argument('--unit', type=lambda s: [int(s.split(',')[0]), int(s.split(',')[1]), float(s.split(',')[2])], metavar='POWER,MILEAGE,DISTANCE', help='the library for apps answers with these, and with a movement; DISTANCE 0: no route')
    ap.add_argument('--nav-speed', action='append', default=[], type=nums(2), metavar='T,KMH', help="with --unit: from T on this is the speed that comes with the mileage, also while the car stands, in place of the car's")
    ap.add_argument('--nav-quiet', type=float, default=1e9, metavar='T', help='with --unit: from T on no mileage comes until the app lets go of it and asks anew')
    ap.add_argument('--says', action='store_true', help='the library has the driver display, speech and the short sounds')
    ap.add_argument('--says-refuse', action='append', default=[], choices=('text', 'message', 'sound'), help='the unit does not take this one')
    ap.add_argument('--says-crash', action='append', default=[], choices=('text', 'message', 'sound'), help='this one ends the program')
    or_never = lambda s: None if s == 'never' else int(s)
    ap.add_argument('--speech-language', type=int, default=0, metavar='N', help='255: there is none')
    ap.add_argument('--speech-started', type=or_never, default=SPEECH_GOES, metavar='N|never', help='what the callback of the start says')
    ap.add_argument('--speech-read', type=or_never, default=0, metavar='N|never', help='the same for the text')
    ap.add_argument('--speech-taken', type=float, metavar='SECONDS', help='so long after the text the unit takes the sound away')
    def say(s):
        at, line = s.split(',', 1)
        kind, what = line.split('|')[0], line.split('|', 3)[3]
        if kind not in ('text', 'message', 'sound') and not (kind == 'climate' and what in CLIMATE): raise ValueError(line)
        int(line.split('|', 3)[2])
        return float(at), line
    ap.add_argument('--say', action='append', default=[], type=say, metavar="'T,text|message|sound|climate|KEY|AGE|WHAT'", help='from T on Home Assistant has this press of a button, which is AGE seconds old then; a later one takes the place of one before. WHAT of climate is one of CLIMATE')
    ap.add_argument('--say-answer', action='append', default=[], type=lambda s: (float(s.split(',')[0]), s.split(',')[1]), metavar='T,NAME', help='from T on it answers with this one of SAY_ANSWERS, until a later --say')
    ap.add_argument('--unit-other', action='store_true', help='it is another version of it: its functions lie elsewhere')
    ap.add_argument('--unit-crash', metavar='WHAT', help='asking for the power, the movement, the arrival or the mileage, or letting go of that (speed), ends the program')
    ap.add_argument('--sender', action='store_true', help='the unit has NDeviceLib.dll')
    ap.add_argument('--obeys', action='store_true', help="what was sent can be read as set afterwards. Without this the car's readings stay as they are, as in the car: they follow its own buttons only, which is --choose")
    ap.add_argument('--send-refused-from', type=int, default=1 << 30, metavar='N', help='the unit does not take the Nth command to the car, nor any after it')
    ap.add_argument('--send-crash', action='store_true', help='the first command to the car ends the program')
    ap.add_argument('--more-crash', metavar='FUNCTION', help='asking for this one of AppSettingLib.dll ends the program')
    ap.add_argument('--choice-crash', action='store_true', help='asking for such a one ends the program')
    ap.add_argument('--services', type=int, default=0, help='what an action of Home Assistant is answered with; 1: not at all')
    ap.add_argument('--set-temperature', type=int, default=-5, metavar='N', help="the driver's, as the library gives it")
    ap.add_argument('--settings', action='store_true', help='the unit has AppSettingLib.dll')
    ap.add_argument('--fuel', type=lambda s: tuple(map(int, s.split(','))), default=(78, -1, 2, 10), metavar='AVERAGE,NOW,UNIT,TYRE', help='what it tells')
    ap.add_argument('--log-status', type=int, default=200, help='what the log is answered with')
    ap.add_argument('--settings-crash', action='store_true', help='asking it ends the program')
    ap.add_argument('--car-size', type=int, default=40, help='bytes that its GetInfo writes')
    ap.add_argument('--car-crash', action='store_true', help='it ends the program')
    ap.add_argument('--no-export', action='append', default=[], metavar='NAME', help='a function it does not have')
    ap.add_argument('--http', type=int, default=200, help='what every request is answered with')
    ap.add_argument('--tls', metavar='CERTIFICATE.pem', help='the server speaks https, with this')
    ap.add_argument('--no-clock', action='store_true', help='the unit thinks it is 1970')
    ap.add_argument('--firewall', type=int, default=0, metavar='1|2|3', help='which way of host/permit.cpp opens the network')
    ap.add_argument('--late', action='store_true', help='a failed connection is only told by select')
    ap.add_argument('--net-error', type=int, default=0, help='every connection fails with this')
    ap.add_argument('--exit-after', type=float)
    ap.add_argument('--root', default=HERE / 'root')
    ap.add_argument('--sdk', default=HERE.parent / 'OpenIHU/sdk')
    ap.add_argument('--cpu', choices=('a9', 'a15'), default='a9', help='a9 is the IHU 3.0 and the stricter one, a15 the 3.2')
    ap.add_argument('--trace', action='store_true')
    o = ap.parse_args()
    o.screen, o.args = (S.W, S.H), f'0x00000004 0x{o.id:08x} "" "" 0:3:1:0:0x0a:2'
    (Path(o.root) / f'HDD3/Qt/0x{o.id:08X}').mkdir(parents=True, exist_ok=True)
    try:
        sim = TileSim(o)
    except S.SimError as e:
        sys.exit(f'sim: {e}')
    real_alloc = sim.alloc
    def first(n):                                                 # run() asks for the command line first: give it a real one
        sim.alloc = real_alloc
        p = real_alloc(2 * len(o.args) + 2)
        sim.wr(p, o.args.encode('utf-16-le'))
        return p
    sim.alloc = first
    rc = sim.run()
    sys.stdout.flush(); sys.stderr.flush()
    S.os._exit(rc & 0xFF)


if __name__ == '__main__':
    main()
