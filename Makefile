# Needs Rust with the x86_64-pc-windows-gnu target and mingw-w64 gcc. With TOOLCHAIN set to a directory that holds its
# own rustup/, cargo/ and mingw/ (as .tools/rust on the author's PC), that one is used instead.
TOOLCHAIN    ?= $(CURDIR)/.tools/rust
ifneq ($(wildcard $(TOOLCHAIN)/cargo/bin/cargo),)
export RUSTUP_HOME := $(TOOLCHAIN)/rustup
export CARGO_HOME  := $(TOOLCHAIN)/cargo
export PATH  := $(TOOLCHAIN)/mingw/usr/bin:$(PATH)
CARGO        := $(CARGO_HOME)/bin/cargo
else
CARGO        := cargo
endif
HOST         := $(shell rustc -vV 2>/dev/null | sed -n 's/^host: //p')

# Where `make install` puts the DLLs.
INSTALL_DIR  ?= $(HOME)/games/elden-ring/elden
MODS         := ERPF ERQL ERSF
# What ERQL loads from its own folder: the DLLs of AMD's FidelityFX SDK and of Microsoft's DirectX Shader Compiler.
FFX          ?= $(CURDIR)/.tools/ffx/Kits/FidelityFX/signedbin
DXC_WIN      ?= $(CURDIR)/.tools/dxc-win
PARTS        := $(FFX)/amd_fidelityfx_loader_dx12.dll $(FFX)/amd_fidelityfx_upscaler_dx12.dll \
                $(FFX)/amd_fidelityfx_framegeneration_dx12.dll $(DXC_WIN)/dxcompiler.dll

.PHONY: all build rig shaders tools textures test install package clean

all: build

build: shaders
	RUSTFLAGS="-C link-arg=-static --remap-path-prefix=$(HOME)=~" $(CARGO) build --release

# For the test rig: builds faster and keeps the function names.
rig: shaders
	$(CARGO) build --profile rig --features ERQL/rig,ERSF/rig

# Compiles what changed in ERQL/shaders. The results are in the repository, so a build works without dxc.
shaders:
	@if [ -x .tools/dxc/bin/dxc ] || command -v dxc > /dev/null; then ERQL/shaders/build.sh; fi

# The helper of tools/archive.py for files that are packed with Oodle.
tools:
	$(CARGO) build --release -p elden-oodle

# Makes texture sets, see tools/textures/README.md.
textures:
	$(CARGO) build --release --target $(HOST) -p elden-textures

# What needs no game is tested on this machine.
test:
	$(CARGO) test --release --target $(HOST) -p elden-common -p erpf-core -p elden-motion -p ersf-core -p elden-textures

install: build
	mkdir -p "$(INSTALL_DIR)"
	for m in $(MODS); do cp "target/x86_64-pc-windows-gnu/release/$$m.dll" "$(INSTALL_DIR)/"; done
	cp $(PARTS) "$(INSTALL_DIR)/"

# The archives for a release, one per mod, in nexus/.
package: build
	FFX="$(FFX)" DXC_WIN="$(DXC_WIN)" CARGO="$(CARGO)" tools/package.sh

clean:
	$(CARGO) clean
