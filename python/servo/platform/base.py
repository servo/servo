# Copyright 2023 The Servo Project Developers. See the COPYRIGHT
# file at the top-level directory of this distribution.
#
# Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
# http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
# <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
# option. This file may not be copied, modified, or distributed
# except according to those terms.

import os
import shutil
import subprocess
from typing import Optional, Tuple

from .build_target import BuildTarget, OpenHarmonyTarget


def clap_tool_already_installed(name: str, minimum_version: Optional[Tuple[int, int, int]] = None) -> bool:
    """
    Returns true if the tool `name` is already installed and in PATH.
    If `minimum_version` is specified, additionally checks if the version tuple is newer than the minimum version.
    This assumes the CLI uses clap, although other argument parsers that output `name X.Y.Z` for `name --version`
    will also work.
    """
    if not shutil.which(name):
        return False
    result = subprocess.run([name, "--version"], encoding="utf-8", capture_output=True)
    if minimum_version is not None:
        (major, minor, micro) = result.stdout.strip().split(" ")[1].split(".", 2)
        return (int(major), int(minor), int(micro)) >= minimum_version
    else:
        return True


class Base:
    def __init__(self, triple: str) -> None:
        self.environ = os.environ.copy()
        self.triple = triple
        self.is_windows = False
        self.is_linux = False
        self.is_macos = False

    def gstreamer_root(self, target: BuildTarget) -> Optional[str]:
        raise NotImplementedError("Do not know how to get GStreamer path for platform.")

    def executable_suffix(self) -> str:
        return ""

    def _platform_bootstrap(self, force: bool, yes: bool) -> bool:
        raise NotImplementedError("Bootstrap installation detection not yet available.")

    def _platform_bootstrap_gstreamer(self, target: BuildTarget, force: bool, yes: bool) -> bool:
        raise NotImplementedError("GStreamer bootstrap support is not yet available for your OS.")

    def is_gstreamer_installed(self, target: BuildTarget) -> bool:
        gstreamer_root = self.gstreamer_root(target)
        if gstreamer_root:
            pkg_config = os.path.join(gstreamer_root, "bin", "pkg-config")
        else:
            pkg_config = "pkg-config"

        try:
            return (
                subprocess.call(
                    [pkg_config, "--atleast-version=1.18", "gstreamer-1.0"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                == 0
            )
        except FileNotFoundError:
            return False

    def bootstrap(
        self, force: bool, yes: bool, skip_platform: bool, skip_lints: bool, skip_nextest: bool, install_ohos: bool
    ) -> None:
        installed_something = False
        if not skip_platform:
            installed_something |= self._platform_bootstrap(force, yes)
        self.install_rust_toolchain()
        installed_something |= self.install_cargo_binstall(force)
        if not skip_nextest:
            installed_something |= self.install_cargo_nextest(force, yes)
        if not skip_lints:
            installed_something |= self.install_taplo(force, yes)
            installed_something |= self.install_cargo_deny(force, yes)
            installed_something |= self.install_crown(force)
        # Optional and non-default, since most people won't be compiling for OpenHarmony
        if install_ohos:
            installed_something |= self.install_cargo_ohos(force, yes)
            installed_something |= self.install_ohos_test_runner(force, yes)

        if not installed_something:
            print("Dependencies were already installed!")

    def install_rust_toolchain(self) -> None:
        if shutil.which("rustup") is None:
            if shutil.which("rustc") is None or shutil.which("cargo") is None:
                print(" * Warning: rustup, rustc, or cargo not found.")
                print("   Please install rustup or make sure rustc and cargo are in PATH.")
            else:
                print(" * rustup not found. Skipping Rust toolchain installation.")
            return
        # rustup 1.28.0, and rustup 1.28.1+ with RUSTUP_AUTO_INSTALL=0, require us to explicitly
        # install the Rust toolchain before trying to use it.
        print(" * Installing Rust toolchain...")
        if subprocess.call(["rustup", "show", "active-toolchain"]) != 0:
            if subprocess.call(["rustup", "toolchain", "install"]) != 0:
                raise EnvironmentError("Installation of Rust toolchain failed.")

    def install_cargo_binstall(self, force: bool) -> bool:
        if not force and shutil.which("cargo-binstall") is not None:
            return False
        print(" * Installing cargo-binstall...")
        # cargo-binstall@1.28.0 requires rust 1.100
        if subprocess.call(["cargo", "install", "cargo-binstall@1.27.0", "--locked"]) != 0:
            raise EnvironmentError("Installation of cargo-binstall failed.")
        return True

    def _cargo_binstall(
        self, package: str, force: bool, yes: bool, version: Optional[str] = None, name: Optional[str] = None
    ) -> bool:
        display_name = name or package
        print(f" * Installing {display_name}...")
        args = ["cargo", "binstall", "--locked"]
        if yes:
            args.append("--no-confirm")
        if force:
            args.append("--force")
        args.append(f"{package}@{version}" if version else package)
        if subprocess.call(args) != 0:
            raise EnvironmentError(f"Installation of {display_name} failed.")
        return True

    def install_taplo(self, force: bool, yes: bool) -> bool:
        if not force and shutil.which("taplo") is not None:
            return False
        return self._cargo_binstall("taplo-cli", force, yes, name="taplo")

    def install_cargo_ohos(self, force: bool, yes: bool) -> bool:
        (is_installed_and_compatible, _reason) = OpenHarmonyTarget.is_cargo_ohos_compatible()
        if is_installed_and_compatible and not force:
            return False
        requested_version = OpenHarmonyTarget.REQUESTED_CARGO_OHOS_VERSION
        return self._cargo_binstall("cargo-ohos", force, yes, version=f"^{requested_version}")

    def install_ohos_test_runner(self, force: bool, yes: bool) -> bool:
        if not force and clap_tool_already_installed("ohos-test-runner", (0, 1, 6)):
            return False
        return self._cargo_binstall("cargo-ohos", force, yes)

    def install_cargo_deny(self, force: bool, yes: bool) -> bool:
        if not force and clap_tool_already_installed("cargo-deny", (0, 20, 2)):
            return False
        return self._cargo_binstall("cargo-deny", force, yes, version="0.20.2")

    def install_cargo_nextest(self, force: bool, yes: bool) -> bool:
        if not force and shutil.which("cargo-nextest") is not None:
            return False
        return self._cargo_binstall("cargo-nextest", force, yes)

    def install_crown(self, force: bool) -> bool:
        print(" * Installing crown (the Servo linter)...")
        if subprocess.call(["cargo", "install", "--path", "support/crown"]) != 0:
            raise EnvironmentError("Installation of crown failed.")

        return True

    def passive_bootstrap(self) -> bool:
        """A bootstrap method that is called without explicitly invoking `./mach bootstrap`
        but that is executed in the process of other `./mach` commands. This should be
        as fast as possible."""
        return False

    def bootstrap_gstreamer(self, force: bool, yes: bool) -> None:
        target = BuildTarget.from_triple(self.triple)
        if not self._platform_bootstrap_gstreamer(target, force, yes):
            root = self.gstreamer_root(target)
            if root:
                print(f"GStreamer found at: {root}")
            else:
                print("GStreamer already installed system-wide.")
