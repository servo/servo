#!/usr/bin/env bash

# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Runs the docker image `WPT_IMAGE` with the current directory mounted into the container
# and all arguments passed through.
# Note: This image is for CI use. docker and permissions of mounted directory is tricky
# (docker vs podman, root vs rootless) and the script currently assumes CI (docker in root mode).

set -o errexit
set -o nounset
set -o pipefail

exec docker run --rm --network host --shm-size 2g -m 500M \
    --volume "${PWD}:${PWD}" --workdir "${PWD}" \
    --env GIT_CONFIG_COUNT=1 --env GIT_CONFIG_KEY_0=safe.directory --env GIT_CONFIG_VALUE_0='*' \
    --env GH_TOKEN --env RUST_BACKTRACE --env SHELL --env GST_PLUGIN_FEATURE_RANK \
    "${WPT_IMAGE}" "$@"
