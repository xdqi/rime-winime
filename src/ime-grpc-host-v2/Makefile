# Default Linux host uses winelib-rs single-ELF packaging. Nothing is deployed.
# BITS=all (default) builds one unified directory with both x64 and WoW64 ELFs.
# BITS=64 or BITS=32 builds a single-architecture bundle in host64/ or host32/.
BITS ?= all
export CARGO_TARGET_DIR ?= $(CURDIR)/target

ifeq ($(BITS),all)
PE := x86_64-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host
CONTROL := $(CARGO_TARGET_DIR)/heap-control64
else ifeq ($(BITS),64)
PE := x86_64-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host64
CONTROL := $(CARGO_TARGET_DIR)/heap-control64
else ifeq ($(BITS),32)
PE := i686-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host32
CONTROL := $(CARGO_TARGET_DIR)/heap-control32
else
$(error BITS must be all, 64 or 32)
endif

# Native-only builds do not need an allocator source checkout.
HEAP_FEATURE := $(if $(MIMALLOC_SRC),--features heap-routing)
PE_CC := $(firstword $(subst -, ,$(PE)))-w64-mingw32-gcc
APP64 := $(CARGO_TARGET_DIR)/winelib/release/ime_winelib/single/app/ime_winelib.dll
APP32 := $(CARGO_TARGET_DIR)/winelib/wow64/release/ime_winelib/single/app/ime_winelib.dll

CLI_DIR ?= $(CARGO_TARGET_DIR)/winelib-cli
CLI := $(CLI_DIR)/debug/cargo-winelib

.PHONY: host host-cli exe prepare
host: host-cli
ifneq ($(filter all 64,$(BITS)),)
	"$(CLI)" build --single-elf --release --frozen --manifest-path winelib/Cargo.toml --target x86_64 --memory native
endif
ifneq ($(filter all 32,$(BITS)),)
	"$(CLI)" build --single-elf --release --frozen --manifest-path winelib/Cargo.toml --target wow64 --memory mixed
endif
	@for stale in ime_companion.dll ime_winelib.exe ime_winelib.exe.so .winelib-files \
		i386-windows/ime_winelib.exe i386-windows/winelib_bridge.dll x86_64-unix/winelib_bridge.so; do \
		if [ -e "$(OUT)/$$stale" ]; then \
			echo "Refusing to mix legacy and single-ELF bundles in $(OUT) (found $$stale)" >&2; \
			exit 1; \
		fi; \
	done
ifeq ($(BITS),64)
	@test ! -e "$(OUT)/ime_winelib_wow64.dll" || { echo "Refusing to mix WoW64 into $(OUT)" >&2; exit 1; }
else ifeq ($(BITS),32)
	@test ! -e "$(OUT)/ime_winelib_x64.dll" || { echo "Refusing to mix x64 into $(OUT)" >&2; exit 1; }
endif
	install -d "$(OUT)"
ifneq ($(filter all 64,$(BITS)),)
	install -m 755 "$(APP64)" "$(OUT)/ime_winelib_x64.dll"
endif
ifneq ($(filter all 32,$(BITS)),)
	install -m 755 "$(APP32)" "$(OUT)/ime_winelib_wow64.dll"
endif
	install -m 755 scripts/ime-host "$(OUT)/"

host-cli: prepare
	cargo build --frozen --manifest-path target/winelib-rs/Cargo.toml -p cargo-winelib --target-dir "$(CLI_DIR)"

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
