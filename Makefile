# make          the package folder, build/pkg
# make run      in the simulator
# make test     scripted run of the package in the simulator, screenshots in build/test
# make dist     dist/: the package as a zip and the source code as a zip
# make usb VER=AB   dist/: a VBF for a USB stick (docs/packaging.md: letters go up every time; not the shape for an IHU 3.2)
ROOT    := .
IHU_SDK := sdk
APP     := build/unused
EXE     := build/sensusha.exe
RUST    := target/armv7-ihu-ce7/release/sensusha.lib
QT      := build/lib
PKG     := build/pkg
VERSION := $(shell sed -n 's/^VersionName *= *\([^ ;]*\).*/\1/p' app.conf)
include $(IHU_SDK)/sdk.mk
.DEFAULT_GOAL := pkg
# The IHU 3.0 has a Cortex-A9: no divide instruction, no fused multiply-add. A program for the 3.2's A15 crashes there.
IHU_CFLAGS := $(subst cortex-a15,cortex-a9,$(subst vfpv4-d16,vfpv3-d16,$(IHU_CFLAGS)))
OBJ     := $(addprefix build/,host.o victoria.o screen.o rt64.o start.o ihulib.o entry.o)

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
$(RUST): rustflags.py $(wildcard src/*.rs) $(wildcard ui/*.slint ui/icons/*.svg) Cargo.toml Cargo.lock build.rs armv7-ihu-ce7.json .cargo/config.toml
	CARGO_ENCODED_RUSTFLAGS="$$(python3 rustflags.py)" cargo build --release
$(EXE): $(OBJ) $(RUST) $(QT)/libihu_qt.a $(IHU_SDK)/lib/coredll.lib $(IHU_SDK)/lib/ws2.lib
	$(LD) /machine:arm /filealign:0x1000 /subsystem:windows /entry:ihu_arm_entry /nodefaultlib /base:0x10000 /Brepro \
	  /merge:.rdata=.data /out:$@ $(OBJ) $(RUST) $(QT)/libihu_qt.a $(QT)/Qt5Core.lib $(QT)/Qt5Gui.lib $(QT)/Qt5Quick.lib \
	  $(IHU_SDK)/lib/libihu_coredll.a $(IHU_SDK)/lib/coredll.lib $(IHU_SDK)/lib/libihu_ws2.a $(IHU_SDK)/lib/ws2.lib
	python3 $(IHU_SDK)/tools/ihu-cefix.py $@
	python3 $(IHU_SDK)/tools/ihu-check.py $@
	@llvm-objdump -d --triple=thumbv7-windows-msvc --mcpu=cortex-a15 $(OBJ) $(RUST) 2>/dev/null | \
	  awk '/^[0-9a-f]+ </ { data = /\.L(CPI|JTI)/ } !data && /[ \t](sdiv|udiv|vfn?m[as])[. \t]/ { print; bad = 1 } END { exit bad }' || \
	  { echo "not for a Cortex-A9 (IHU 3.0)"; rm $@; exit 1; }
run: pkg
	$(ROOT)/sim/ihu-tile-sim.py $(PKG)/sensusha.exe --sdk $(IHU_SDK) --without qtvictoriaif.dll
test: pkg
	uv run --no-project --python 3.13 --with PySide6-Essentials --with pillow tests/run.py $(PKG) build/test
THIRD-PARTY.md: Cargo.lock licences.py ; python3 licences.py
# the source zip holds all that a build needs besides the Rust crates, which Cargo.lock names
SRC := sensus-ha-$(VERSION)-source
FILES := src ui host tests icons app build.rs rustflags.py licences.py Makefile Cargo.toml Cargo.lock \
         app.conf armv7-ihu-ce7.json rust-toolchain.toml .cargo README.md LICENSE sdk tools sim docs
dist: pkg
	mkdir -p dist && rm -rf dist/$(SRC)* dist/sensus-ha-$(VERSION).zip
	cd $(PKG) && zip -qrX $(CURDIR)/dist/sensus-ha-$(VERSION).zip .
	mkdir dist/$(SRC) && tar --exclude=target --exclude=build --exclude=dist --exclude=__pycache__ \
	  --exclude='*.o' --exclude='*.exe' --exclude='sdk/lib' -cf - $(FILES) | tar -C dist/$(SRC) -xf -
	cd dist && zip -qrX $(SRC).zip $(SRC) && rm -rf $(SRC) && ls -l
VER ?= AA
usb: pkg
	mkdir -p dist && python3 $(ROOT)/tools/ihu-usb-pack.py $(PKG) dist/sensus-ha-$(VER).vbf --version $(VER)
.PHONY: pkg run test dist usb
