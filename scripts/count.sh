#!/usr/bin/env bash
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
find crates -name '*.rs' -print0 | xargs -0 wc -l | sort -n
