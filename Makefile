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
# The community CI test phase must not recompile: on Windows it runs in a
# fresh shell that never enters the MSVC vcvars environment (only the build
# phase calls vcvars64.bat), so a `cargo test` there cannot build C
# dependencies.  Use the standard test targets like s2raster / orc: they
# only load the already built extension and run test/sql.  The suite is not
# populated yet, so SKIP_TESTS=1 (declared before the include, as in
# s2raster / orc) makes the community test phase a no-op on every platform.
# Local dev still runs the full Rust suite via `make check` and the SQL e2e
# suite via `make e2e`.
SKIP_TESTS=1

include extension-ci-tools/makefiles/c_api_extensions/base.Makefile
include extension-ci-tools/makefiles/c_api_extensions/rust.Makefile
TARGET_PATH = $(CARGO_TARGET_DIR)$(if $(TARGET_INFO),/$(TARGET))
CARGO_OVERRIDE_DUCKDB_RS_FLAG += --locked
# Native builds use only the standard library in the upstream metadata tool.
.PHONY: configure release debug test check e2e smoke test_release test_debug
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
test_release: test_extension_release
test_debug: test_extension_debug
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
	rustc --edition=2021 tools/base_write.rs -o build/base_write$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/base_write
	rustc --edition=2021 tools/complex_write.rs -o build/complex_write$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/complex_write
	rustc --edition=2021 tools/upsert.rs -o build/upsert$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/upsert
	rustc --edition=2021 tools/attachment.rs -o build/attachment$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/attachment
	rustc --edition=2021 tools/checkpoint.rs -o build/checkpoint$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/checkpoint
	rustc --edition=2021 tools/wiki.rs -o build/wiki$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/wiki
	rustc --edition=2021 tools/docs.rs -o build/docs$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/docs
	rustc --edition=2021 tools/wiki_tree.rs -o build/wiki_tree$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/wiki_tree
	rustc --edition=2021 --cfg 'feature="fixtures"'  examples/wiki_mirror.rs -o build/mirror_fixture$(if $(filter Windows_NT,$(OS)),.exe)
	rustc --edition=2021 tools/wiki_mirror.rs -o build/wiki_mirror_test$(if $(filter Windows_NT,$(OS)),.exe)
	DUCKDB=$(DUCKDB) build/wiki_mirror_test
