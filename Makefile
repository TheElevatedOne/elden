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
MODS         := EldenOptions

.PHONY: all build rig test install clean

all: build

build:
	RUSTFLAGS="-C link-arg=-static --remap-path-prefix=$(HOME)=~" $(CARGO) build --release

# For the test rig: builds faster and keeps the function names.
rig:
	$(CARGO) build --profile rig

# What needs no game is tested on this machine.
test:
	$(CARGO) test --target $(HOST) -p elden-common -p eldenoptions-core

install: build
	mkdir -p "$(INSTALL_DIR)"
	for m in $(MODS); do cp "target/x86_64-pc-windows-gnu/release/$$m.dll" "$(INSTALL_DIR)/"; done

clean:
	$(CARGO) clean
