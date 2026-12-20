#!/bin/bash
set -e

SCRIPT_DIR=$(cd $(dirname "$0") && pwd -P)
WPT_ROOT=$SCRIPT_DIR/../..
cd $WPT_ROOT

main() {
    git fetch --quiet --unshallow https://github.com/web-platform-tests/wpt.git +refs/heads/*:refs/remotes/origin/*

    # wpt commands integration tests
    # Run tox from the root, not tools/wpt: for py39, tox runs the
    # virtualenv set in virtualenv_spec as `python -m virtualenv` in the
    # current directory, where tools/wpt/virtualenv.py would shadow it.
    cd $WPT_ROOT
    pip install -U tox
    tox -c tools/wpt

    # WMAS test runner integration tests
    cd $WPT_ROOT/tools/wave
    pip install -U tox
    tox
}

main
