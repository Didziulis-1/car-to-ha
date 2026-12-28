# make          the package folder, build/pkg
# make run      in the simulator
# make test     scripted run of the package in the simulator, screenshots in build/test
# make dist     dist/: the package as a zip and the source code as a zip
# make usb VER=AB   dist/: a VBF for a USB stick (Homebrew: Repositories > Install from USB)
ROOT    := .
IHU_SDK := sdk
APP     := build/unused
EXE     := build/cartoha.exe
RUST    := target/armv7-ihu-ce7/release/sensusha.lib
QT      := build/lib
PKG     := build/pkg
VERSION := $(shell sed -n 's/^VersionName *= *\([^ ;]*\).*/\1/p' app.conf)
include $(IHU_SDK)/sdk.mk
.DEFAULT_GOAL := pkg
# The IHU 3.0 has a Cortex-A9: no divide instruction, no fused multiply-add. A program for the 3.2's A15 crashes there.
IHU_CFLAGS := $(subst cortex-a15,cortex-a9,$(subst vfpv4-d16,vfpv3-d16,$(IHU_CFLAGS)))
OBJ     := $(addprefix build/,host.o victoria.o permit.o screen.o rt64.o start.o ihulib.o entry.o tls.o tls_ihu.o)
BEAR    := third_party/bearssl
BEAR_O  := $(patsubst $(BEAR)/src/%.c,build/bearssl/%.o,$(wildcard $(BEAR)/src/*.c $(BEAR)/src/*/*.c))
# plain C for any 32-bit processor: nothing of the system it is built on, nothing that is quicker on another one. A frame of
# more than a page would jump over the stack's guard page on Windows CE.
BEAR_CFLAGS := $(IHU_CFLAGS) -Ithird_party/include -I$(BEAR)/inc -I$(BEAR)/src -w -Werror=frame-larger-than -Wframe-larger-than=3600 \
  $(addprefix -DBR_,$(addsuffix =0,64 INT128 UMUL128 AES_X86NI SSE2 RDRAND POWER8 USE_URANDOM USE_GETENTROPY USE_WIN32_RAND USE_UNIX_TIME USE_WIN32_TIME LE_UNALIGNED BE_UNALIGNED ARMEL_CORTEXM_GCC))

pkg: $(EXE) app/qml/main.qml app.conf $(wildcard icons/*.png) LICENSE THIRD-PARTY.md
	rm -rf $(PKG) && mkdir -p $(PKG)/qml
	cp $(EXE) icons/*.png LICENSE THIRD-PARTY.md $(PKG)/
	cp app/qml/main.qml $(PKG)/qml/
	python3 $(ROOT)/tools/ihu-manifest.py app.conf $(PKG)
build/%.o: host/%.c host/host.h Makefile | build
	$(CC) $(IHU_CFLAGS) -c $< -o $@
build/%.o: host/%.cpp host/host.h host/qt51.h Makefile | build
	clang++ $(IHU_CFLAGS) -std=c++17 -fno-exceptions -fno-rtti -fno-threadsafe-statics -c $< -o $@
build/%.o: $(IHU_SDK)/crt/%.c Makefile | build
	$(CC) $(IHU_CFLAGS) -c $< -o $@
build/tls.o: host/tls.c host/tls.h host/roots.h Makefile | build
	$(CC) $(BEAR_CFLAGS) -c $< -o $@
build/bearssl/%.o: $(BEAR)/src/%.c Makefile
	@mkdir -p $(@D) && $(CC) $(BEAR_CFLAGS) -c $< -o $@
build/bearssl.lib: $(BEAR_O)
	@rm -f $@ && llvm-ar rcs $@ $^
build/entry.o: $(IHU_SDK)/crt/entry.s | build
	$(CC) --target=thumbv7-pc-windows-msvc -c $< -o $@
build: ; mkdir -p build
# the vendored OpenIHU SDK ships its sources; build its import libs on demand (once per clone)
$(IHU_SDK)/lib/coredll.lib $(IHU_SDK)/lib/libihu_coredll.a:
	$(MAKE) -C $(IHU_SDK) libs
# winsock import + thunk libs, generated from our ws2.spec (the app's own platform addition)
$(IHU_SDK)/lib/ws2.lib $(IHU_SDK)/lib/libihu_ws2.a: ws2.spec $(IHU_SDK)/tools/ihu-genimports.py | build
	python3 $(IHU_SDK)/tools/ihu-genimports.py ws2.spec --inc build --lib $(IHU_SDK)/lib --tmp build/imports
$(QT)/libihu_qt.a: host/qt.imports | build
	python3 $(IHU_SDK)/tools/ihu-cxximports.py $< --lib $(QT) --tmp build/imports
$(RUST): rustflags.py $(wildcard src/*.rs src/sys/*.rs) $(wildcard ui/*.slint ui/icons/*.svg) Cargo.toml Cargo.lock build.rs armv7-ihu-ce7.json .cargo/config.toml
	CARGO_ENCODED_RUSTFLAGS="$$(python3 rustflags.py)" cargo build --release
$(EXE): $(OBJ) build/bearssl.lib $(RUST) $(QT)/libihu_qt.a $(IHU_SDK)/lib/coredll.lib $(IHU_SDK)/lib/ws2.lib
	$(LD) /machine:arm /filealign:0x1000 /subsystem:windows /entry:ihu_arm_entry /nodefaultlib /base:0x10000 /Brepro \
	  /merge:.rdata=.data /out:$@ $(OBJ) $(RUST) build/bearssl.lib $(QT)/libihu_qt.a $(QT)/Qt5Core.lib $(QT)/Qt5Gui.lib $(QT)/Qt5Quick.lib \
	  $(IHU_SDK)/lib/libihu_coredll.a $(IHU_SDK)/lib/coredll.lib $(IHU_SDK)/lib/libihu_ws2.a $(IHU_SDK)/lib/ws2.lib
	python3 $(IHU_SDK)/tools/ihu-cefix.py $@
	python3 $(IHU_SDK)/tools/ihu-check.py $@
	@llvm-objdump -d --triple=thumbv7-windows-msvc --mcpu=cortex-a15 $(OBJ) $(BEAR_O) $(RUST) 2>/dev/null | \
	  awk '/^[0-9a-f]+ </ { data = /\.L(CPI|JTI)/ } !data && /[ \t](sdiv|udiv|vfn?m[as])[. \t]/ { print; bad = 1 } END { exit bad || NR < 1000 }' || \
	  { echo "not for a Cortex-A9 (IHU 3.0), or not to be checked"; rm $@; exit 1; }
run: pkg
	$(ROOT)/sim/ihu-tile-sim.py $(PKG)/cartoha.exe --sdk $(IHU_SDK) --without qtvictoriaif.dll
test: pkg
	uv run --no-project --python 3.13 --with PySide6-Essentials --with pillow --with cryptography tests/run.py $(PKG) build/test
# the trip and the calendar, on the PC itself
trip-test: | build
	printf 'pub fn cos(x: f64) -> f64 { x.cos() }\npub fn sqrt(x: f64) -> f64 { x.sqrt() }\n' > build/libm.rs
	rustc --edition 2021 --crate-type rlib --crate-name libm -o build/liblibm.rlib build/libm.rs
	rustc --edition 2021 --test --extern libm=build/liblibm.rlib -o build/trip-test tests/trip.rs && build/trip-test
THIRD-PARTY.md: Cargo.lock licences.py ; python3 licences.py
# the source zip holds all that a build needs besides the Rust crates, which Cargo.lock names
SRC := car-to-ha-$(VERSION)-source
FILES := src ui host tests icons app build.rs rustflags.py licences.py Makefile Cargo.toml Cargo.lock \
         app.conf armv7-ihu-ce7.json rust-toolchain.toml .cargo README.md LICENSE third_party sdk tools sim docs
dist: pkg
	mkdir -p dist && rm -rf dist/$(SRC)* dist/car-to-ha-$(VERSION).zip
	cd $(PKG) && zip -qrX $(CURDIR)/dist/car-to-ha-$(VERSION).zip .
	mkdir dist/$(SRC) && tar --exclude=target --exclude=build --exclude=dist --exclude=__pycache__ \
	  --exclude='*.o' --exclude='*.exe' --exclude='sdk/lib' -cf - $(FILES) | tar -C dist/$(SRC) -xf -
	cd dist && zip -qrX $(SRC).zip $(SRC) && rm -rf $(SRC) && ls -l
VER ?= AA
usb: pkg
	mkdir -p dist && python3 $(ROOT)/tools/ihu-usb-pack.py $(PKG) dist/car-to-ha-$(VER).vbf --version $(VER)
.PHONY: pkg run test trip-test dist usb
