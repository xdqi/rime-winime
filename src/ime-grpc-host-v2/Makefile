# Build a matching Linux launcher and Windows engine. Nothing is installed.
BITS ?= 64
export CARGO_TARGET_DIR ?= $(CURDIR)/target
ifeq ($(BITS),64)
PE := x86_64-pc-windows-gnu
ELF := x86_64
SUBDIR :=
else ifeq ($(BITS),32)
PE := i686-pc-windows-gnu
ELF := i386
SUBDIR := i386/
else
$(error BITS must be 32 or 64)
endif

APP := $(CARGO_TARGET_DIR)/winelib/$(SUBDIR)release/ime_winelib/app
OUT := $(CARGO_TARGET_DIR)/host$(BITS)

.PHONY: host exe
host:
	cargo build --release --frozen --manifest-path companion/Cargo.toml --target $(PE)
	cargo winelib build --release --frozen --manifest-path winelib/Cargo.toml --target $(ELF)
	install -d "$(OUT)"
	install -m 755 "$(APP)/ime_winelib.exe" "$(APP)/ime_winelib.exe.so" scripts/ime-host "$(OUT)/"
	install -m 644 "$(CARGO_TARGET_DIR)/$(PE)/release/ime_companion.dll" "$(OUT)/"

# Explicit TCP-only rollback. Never switch engines after a startup failure.
exe:
	cargo build --release --frozen --target $(PE) --bin ime-grpc-host-v2

# Check both roots of the shared Windows modules without running Wine.
.PHONY: lint-windows
lint-windows:
	cargo clippy --frozen --target $(PE) --all-targets -- -D warnings
	cargo clippy --frozen --target $(PE) --no-default-features --lib -- -D warnings
	cargo clippy --frozen --target $(PE) --manifest-path companion/Cargo.toml --workspace --all-targets -- -D warnings
