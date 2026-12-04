#!/usr/bin/env bash
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
python3 scripts/license-headers.py --check
python3 scripts/check-file-size.py --max-lines 400
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
