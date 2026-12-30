# Both IME widths use an ELF64 Linux process. Nothing is deployed.
BITS ?= 64
export CARGO_TARGET_DIR ?= $(CURDIR)/target
ifeq ($(BITS),64)
PE := x86_64-pc-windows-gnu
ELF := x86_64
MEMORY := native
SUBDIR :=
else ifeq ($(BITS),32)
PE := i686-pc-windows-gnu
ELF := wow64
MEMORY := mixed
SUBDIR := wow64/
else
$(error BITS must be 32 or 64)
endif

# Native-only builds do not need an allocator source checkout.
HEAP_FEATURE := $(if $(MIMALLOC_SRC),--features heap-routing)
PE_CC := $(firstword $(subst -, ,$(PE)))-w64-mingw32-gcc
APP := $(CARGO_TARGET_DIR)/winelib/$(SUBDIR)release/ime_winelib/app
OUT := $(CARGO_TARGET_DIR)/host$(BITS)
CONTROL := $(CARGO_TARGET_DIR)/heap-control$(BITS)

CLI_DIR ?= $(CARGO_TARGET_DIR)/winelib-cli
.PHONY: host exe prepare
host: prepare
	cargo build --frozen --manifest-path target/winelib-rs/Cargo.toml -p cargo-winelib --target-dir "$(CLI_DIR)"
	"$(CLI_DIR)/debug/cargo-winelib" build --release --frozen --manifest-path winelib/Cargo.toml --target $(ELF) --memory $(MEMORY)
	@test ! -e "$(OUT)/ime_companion.dll" || { echo "Refusing to mix old and direct bundles in $(OUT)" >&2; exit 1; }
	install -d "$(OUT)"
ifeq ($(BITS),64)
	install -m 755 "$(APP)/ime_winelib.exe" "$(APP)/ime_winelib.exe.so" "$(OUT)/"
else
	install -d "$(OUT)/i386-windows" "$(OUT)/x86_64-unix"
	install -m 755 "$(APP)/i386-windows/ime_winelib.exe" "$(APP)/i386-windows/winelib_bridge.dll" "$(OUT)/i386-windows/"
	install -m 755 "$(APP)/x86_64-unix/winelib_bridge.so" "$(OUT)/x86_64-unix/"
	install -m 644 "$(APP)/.winelib-files" "$(OUT)/"
endif
	install -m 755 scripts/ime-host "$(OUT)/"

prepare:
	scripts/prepare-winelib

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
heap-control:
	test -n "$(HEAP_FEATURE)"
	cargo build --release --frozen --manifest-path companion/Cargo.toml $(HEAP_FEATURE) --target $(PE)
	install -d "$(CONTROL)"
	install -m 644 "$(CARGO_TARGET_DIR)/$(PE)/release/ime_companion.dll" "$(CONTROL)/"
	$(PE_CC) -O2 -Werror -shared -Wl,--kill-at companion/tests/heap/producer.c -o "$(CONTROL)/producer.dll"
	$(PE_CC) -O2 -Werror -shared -Wl,--kill-at companion/tests/heap/consumer.c -lntdll -o "$(CONTROL)/consumer.dll"
	$(PE_CC) -O2 -Werror companion/tests/heap/control.c -o "$(CONTROL)/control.exe"
