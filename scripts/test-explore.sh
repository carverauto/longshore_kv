#!/usr/bin/env bash
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
#
# Run stateright model explorations and verify each deliberate mutant fails.
set -euo pipefail

cargo test -p keeldb_format --release --test model

MUTANTS=(
    "superblock_pick_older_epoch"
    "wal_skip_prev_checksum"
)

for mutant in "${MUTANTS[@]}"; do
    echo "=== Checking deliberate mutant: $mutant (must fail) ==="
    if RUSTFLAGS="--cfg keeldb_mutant=\"$mutant\"" \
        cargo test -p keeldb_format --release --test model -- --nocapture >/dev/null 2>&1; then
        echo "ERROR: mutant '$mutant' survived the model check!" >&2
        exit 1
    fi
    echo "OK: mutant '$mutant' caught by stateright."
done
