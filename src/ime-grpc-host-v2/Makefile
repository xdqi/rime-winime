# Default Linux host uses winelib-rs single-ELF packaging. Nothing is deployed.
# BITS=all (default) builds one dual-target ELF (x64 + WoW64 in a single image).
# BITS=64 or BITS=32 builds a single-architecture single-ELF in host64/ or host32/.
# Each output directory holds one payload plus a relative ime-host symlink; never a
# hard link, because the Win64 host resolves its own .dll basename via /proc/self/exe.
BITS ?= all
export CARGO_TARGET_DIR ?= $(CURDIR)/target

ifeq ($(BITS),all)
PE := x86_64-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host
CONTROL := $(CARGO_TARGET_DIR)/heap-control64
PAYLOAD := ime_winelib.dll
APP := $(CARGO_TARGET_DIR)/winelib/dual/release/ime_winelib/single/app/ime_winelib.dll
else ifeq ($(BITS),64)
PE := x86_64-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host64
CONTROL := $(CARGO_TARGET_DIR)/heap-control64
PAYLOAD := ime_winelib_x64.dll
APP := $(CARGO_TARGET_DIR)/winelib/release/ime_winelib/single/app/ime_winelib.dll
else ifeq ($(BITS),32)
PE := i686-pc-windows-gnu
OUT := $(CARGO_TARGET_DIR)/host32
CONTROL := $(CARGO_TARGET_DIR)/heap-control32
PAYLOAD := ime_winelib_wow64.dll
APP := $(CARGO_TARGET_DIR)/winelib/wow64/release/ime_winelib/single/app/ime_winelib.dll
else
$(error BITS must be all, 64 or 32)
endif

# Payloads that must not share $(OUT) with the selected one.
FOREIGN := $(filter-out $(PAYLOAD),ime_winelib.dll ime_winelib_x64.dll ime_winelib_wow64.dll)

# Native-only builds do not need an allocator source checkout.
HEAP_FEATURE := $(if $(MIMALLOC_SRC),--features heap-routing)
PE_CC := $(firstword $(subst -, ,$(PE)))-w64-mingw32-gcc

CLI_DIR ?= $(CARGO_TARGET_DIR)/winelib-cli
CLI := $(CLI_DIR)/debug/cargo-winelib

.PHONY: host host-cli exe prepare
host: host-cli
	@for stale in ime_companion.dll ime_winelib.exe ime_winelib.exe.so .winelib-files \
		i386-windows/ime_winelib.exe i386-windows/winelib_bridge.dll x86_64-unix/winelib_bridge.so \
		$(FOREIGN); do \
		if [ -e "$(OUT)/$$stale" ] || [ -L "$(OUT)/$$stale" ]; then \
			echo "Refusing to mix legacy or mismatched payloads in $(OUT) (found $$stale)" >&2; \
			exit 1; \
		fi; \
	done
ifeq ($(BITS),all)
	"$(CLI)" build --single-elf --release --frozen --manifest-path winelib/Cargo.toml --target dual --memory mixed
endif
ifeq ($(BITS),64)
	"$(CLI)" build --single-elf --release --frozen --manifest-path winelib/Cargo.toml --target x86_64 --memory native
endif
ifeq ($(BITS),32)
	"$(CLI)" build --single-elf --release --frozen --manifest-path winelib/Cargo.toml --target wow64 --memory mixed
endif
	install -d "$(OUT)"
	install -m 755 "$(APP)" "$(OUT)/$(PAYLOAD)"
	ln -sfn $(PAYLOAD) "$(OUT)/ime-host"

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
