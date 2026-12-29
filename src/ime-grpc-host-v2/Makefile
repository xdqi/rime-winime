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

# Native-only builds do not need an allocator source checkout.
HEAP_FEATURE := $(if $(MIMALLOC_SRC),--features heap-routing)
PE_CC := $(firstword $(subst -, ,$(PE)))-w64-mingw32-gcc
APP := $(CARGO_TARGET_DIR)/winelib/$(SUBDIR)release/ime_winelib/app
OUT := $(CARGO_TARGET_DIR)/host$(BITS)
CONTROL := $(CARGO_TARGET_DIR)/heap-control$(BITS)

.PHONY: host exe
host:
	cargo build --release --frozen --manifest-path companion/Cargo.toml $(HEAP_FEATURE) --target $(PE)
	cargo winelib build --release --frozen --manifest-path winelib/Cargo.toml --target $(ELF)
	install -d "$(OUT)"
	install -m 755 "$(APP)/ime_winelib.exe" "$(APP)/ime_winelib.exe.so" scripts/ime-host "$(OUT)/"
	install -m 644 "$(CARGO_TARGET_DIR)/$(PE)/release/ime_companion.dll" "$(OUT)/"

ifneq ($(HEAP_FEATURE),)
	install -m 644 "$(MIMALLOC_SRC)/LICENSE" "$(OUT)/LICENSE-mimalloc"
endif

# Explicit TCP-only rollback. Never switch engines after a startup failure.
exe:
	cargo build --release --frozen --target $(PE) --bin ime-grpc-host-v2

# Check both roots of the shared Windows modules without running Wine.
.PHONY: lint-windows
lint-windows:
	cargo clippy --frozen --target $(PE) --all-targets -- -D warnings
	cargo clippy --frozen --target $(PE) --no-default-features --lib -- -D warnings
	cargo clippy --frozen --target $(PE) --manifest-path companion/Cargo.toml $(HEAP_FEATURE) --workspace --all-targets -- -D warnings

# Build only. Run inside a disposable Wine sandbox, never on a live prefix.
.PHONY: heap-control
heap-control: host
	test -n "$(HEAP_FEATURE)"
	install -d "$(CONTROL)"
	install -m 644 "$(OUT)/ime_companion.dll" "$(CONTROL)/"
	$(PE_CC) -O2 -Werror -shared -Wl,--kill-at companion/tests/heap/producer.c -o "$(CONTROL)/producer.dll"
	$(PE_CC) -O2 -Werror -shared -Wl,--kill-at companion/tests/heap/consumer.c -lntdll -o "$(CONTROL)/consumer.dll"
	$(PE_CC) -O2 -Werror companion/tests/heap/control.c -o "$(CONTROL)/control.exe"
