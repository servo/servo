#!/usr/bin/env bash

# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Prints the tag of the WPT docker image for a commit (default: HEAD).
# This is done by hashing all dockerfile inputs, so that we know when we need to rebuild.

set -o errexit
set -o nounset
set -o pipefail

COMMIT="${1:-HEAD}"
if ! git cat-file -e "${COMMIT}:etc/ci/wpt-image/Dockerfile" 2> /dev/null; then
    echo "${COMMIT} has no WPT image" >&2
    exit 1
fi
git ls-tree "${COMMIT}" -- \
    .python-version \
    etc/ci/wpt-image/Dockerfile \
    etc/ci/wpt-image/Dockerfile.dockerignore \
    python/servo/platform/linux_packages/generate_pkg_list.sh \
    python/servo/platform/linux_packages/apt/apt_wpt.txt \
    | sha256sum | cut -c1-16
