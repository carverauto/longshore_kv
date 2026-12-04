#!/usr/bin/env bash
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
cargo clippy --workspace --all-targets --fix --allow-dirty --allow-staged
