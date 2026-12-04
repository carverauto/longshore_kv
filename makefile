# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

SHELL := /usr/bin/env bash

.PHONY: help build test check format fix explore mutants count
help:
	@echo ''
	@echo '    make build    Builds the workspace.'
	@echo '    make test     Runs unit, Hegel, Ephyra, and alloc_guard tests.'
	@echo '    make check    Runs license, file-size, format, clippy, and openspec checks.'
	@echo '    make format   Formats all Rust sources with cargo fmt.'
	@echo '    make fix      Applies clippy suggestions.'
	@echo '    make explore  Runs stateright models and deliberate mutant checks.'
	@echo '    make mutants  Runs cargo-mutants against KeelDB crates.'
	@echo '    make count    Counts lines of code across crates/.'

build:
	@./scripts/build.sh

test:
	@./scripts/test.sh

check:
	@python3 scripts/license-headers.py --check
	@python3 scripts/check-file-size.py --max-lines 400
	@cargo fmt --all --check
	@cargo clippy --workspace --all-targets -- -D warnings
	@openspec validate --all --strict --no-interactive

format:
	@./scripts/format.sh

fix:
	@./scripts/fix.sh

explore:
	@./scripts/test-explore.sh

mutants:
	@./scripts/test-mutants.sh

count:
	@./scripts/count.sh
