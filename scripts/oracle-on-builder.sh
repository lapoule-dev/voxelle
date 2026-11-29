#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# Runs the oracle (docker/Dockerfile.oracle: the reference library built
# from source and the drivers of oracle/) on a remote BuildKit builder, and
# writes its outputs to target/oracle/<time>/. Copy the outputs over the
# committed fixtures only on purpose: they are what the tests compare with.
#
#   VOXELLE_BUILDER=<buildx builder> scripts/oracle-on-builder.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUILDER="${VOXELLE_BUILDER:-${TUILE_BUILDER:-}}"
if [ -z "$BUILDER" ]; then
    echo "error: VOXELLE_BUILDER is not set — the buildx builder to run on" >&2
    exit 2
fi
OUT="${REPO_ROOT}/target/oracle/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT"
docker buildx build --builder "$BUILDER" --platform linux/amd64 --progress plain \
    -f "${REPO_ROOT}/docker/Dockerfile.oracle" \
    --build-arg "JOBS=${VOXELLE_CARGO_JOBS:-4}" \
    --output "type=local,dest=${OUT}" \
    "${REPO_ROOT}/oracle" > "${OUT}/build.log" 2>&1 || { echo "oracle: build failed (${OUT}/build.log)" >&2; exit 1; }
echo "oracle: outputs in ${OUT}"
ls -la "$OUT"
