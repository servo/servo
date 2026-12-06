# Minimal image for running WPT tests with servoshell. This only includes runtime dependencies.
# Base images should be pinned by hash, and dependabot can take care of updating the image hashes.
# **ATTENTION**: If you add any new input files to this Dockerfile, e.g. a new file that is `COPY`ed into
# this image, then you must add it to the list in `tag.sh` AND to `wpt-image-paths` in wpt-image.yml, so
# that the image will be rebuilt if the newly added input is updated in the future.

# Keep in sync with `.github/actions/setup-python`.
FROM ghcr.io/astral-sh/uv:0.11.16 AS uv

# 22.04 is what wpt.fyi currently uses. dependabot should be able to update the sha.
FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb

ENV DEBIAN_FRONTEND=noninteractive \
    UV_PYTHON_INSTALL_DIR=/opt/uv/python

# Both the github azure mirror and the default ubuntu mirror have head issues in the past, so we allow
# overriding this here via an input arg.
ARG UBUNTU_MIRROR

COPY python/servo/platform/linux_packages/generate_pkg_list.sh \
     python/servo/platform/linux_packages/apt/apt_wpt.txt \
     /tmp/linux_packages/
RUN if [ -n "${UBUNTU_MIRROR}" ]; then \
        sed -i -e "s|http://archive.ubuntu.com/ubuntu/|${UBUNTU_MIRROR}|" \
            -e "s|http://security.ubuntu.com/ubuntu/|${UBUNTU_MIRROR}|" /etc/apt/sources.list; \
    fi \
    && echo 'Acquire::Retries "3";' > /etc/apt/apt.conf.d/80-retries \
    && packages=$(/tmp/linux_packages/generate_pkg_list.sh /tmp/linux_packages/apt_wpt.txt) \
    && apt-get update \
    && apt-get install -y --no-install-recommends curl earlyoom ${packages} \
    && rm -rf /var/lib/apt/lists/* /tmp/linux_packages

# `gh` is used by `mach test-wpt --filter-intermittents`.
ARG GH_VERSION=2.105.0
ARG GH_SHA256=79e7ab5db738c48777b696e374f8b428f0647debfb424f44d2f426370407fe2f
RUN curl -fsSL -o /tmp/gh.tar.gz \
        "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_amd64.tar.gz" \
    && echo "${GH_SHA256}  /tmp/gh.tar.gz" | sha256sum --check \
    && tar -xzf /tmp/gh.tar.gz -C /usr/local --strip-components=1 "gh_${GH_VERSION}_linux_amd64/bin/gh" \
    && rm /tmp/gh.tar.gz

COPY --from=uv /uv /uvx /usr/local/bin/

COPY .python-version /tmp/python-version
RUN uv python install "$(cat /tmp/python-version)" && rm /tmp/python-version
