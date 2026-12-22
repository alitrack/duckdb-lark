EXTENSION_NAME := lark
TARGET_DUCKDB_VERSION := v1.2.0
EXTENSION_VERSION ?= v0.1.0
DUCKDB ?= duckdb
CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR
.DEFAULT_GOAL := release
ifndef DUCKDB_PLATFORM
DUCKDB_PLATFORM := $(shell $(DUCKDB) -csv -noheader -c 'PRAGMA platform;')
endif
include extension-ci-tools/makefiles/c_api_extensions/base.Makefile
include extension-ci-tools/makefiles/c_api_extensions/rust.Makefile
TARGET_PATH = $(CARGO_TARGET_DIR)$(if $(TARGET_INFO),/$(TARGET))
CARGO_OVERRIDE_DUCKDB_RS_FLAG += --locked
# Native builds use only the standard library in the upstream metadata tool.
.PHONY: configure release debug test check e2e smoke
configure:
	$(PYTHON_BIN) -m venv --without-pip configure/venv
	$(MAKE) -B platform extension_version DUCKDB_PLATFORM=$(DUCKDB_PLATFORM)
release: build_extension_with_metadata_release
	$(PYTHON_VENV_BIN) -c "import shutil; shutil.copyfile('build/release/lark.duckdb_extension','build/lark.duckdb_extension')"
debug: build_extension_with_metadata_debug
check:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --all-targets --features fixtures -- -D warnings
	cargo test --locked
	rustfmt --edition 2021 --check tools/*.rs
smoke: release
	rustc --edition=2021 tools/smoke.rs -o build/smoke$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/smoke
.PHONY: live-feishu live-lark
live-feishu live-lark: smoke
	DUCKDB=$(DUCKDB) build/smoke $@
# Community CI provides Rust and Python, without requiring a DuckDB CLI.
.PHONY: test_release test_debug
# Community CI runs this twice, first in Docker and then on the host.
# Keep Cargo locks and build outputs private to each invocation.
test_release test_debug:
	$(PYTHON_BIN) tools/ci_test.py

test: e2e
e2e: smoke
	cargo build --locked --features fixtures
	mkdir -p build/fixtures
	$(PYTHON_VENV_BIN) extension-ci-tools/scripts/append_extension_metadata.py -l $(CARGO_TARGET_DIR)/debug/$(RUST_LIBNAME) -o build/fixtures/lark.duckdb_extension -n lark -dv $(TARGET_DUCKDB_VERSION) -evf configure/extension_version.txt -pf configure/platform.txt
	rustc --edition=2021 tools/e2e.rs -o build/e2e$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/e2e
	rustc --edition=2021 tools/oauth.rs -o build/oauth$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/oauth
	rustc --edition=2021 tools/writeback.rs -o build/writeback$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/writeback
