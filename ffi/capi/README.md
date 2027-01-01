# servo-capi

This crate provides a C FFI wrapper for Servo's native Rust API. 

The goal is to allow Servo to be consumed by embedders in other languages and eventually also provide a stable ABI for Servo by wrapping this crate again in a Rust API.

### Prebuilt library
Each Servo release includes a prebuilt `servo_capi` shared library for Linux (`servo-capi-x86_64-linux-gnu.tar.gz`) and Windows (`servo-capi-x86_64-windows-msvc.zip`).
The archives contain the library, its header and the licenses of its dependencies. On Windows they also contain the import library and the ANGLE DLLs that `servo_capi.dll` needs at runtime.

The archives can be extracted anywhere. To use the included pkg-config file from the extracted directory, pass `--define-prefix` to `pkg-config`.

### Testing
The tests for the C API exposed by this crate live in the `servo-capi-tests` crate that lives in `tests/capi`.
Refer to that crate's README.md for the rationale and how to run the tests.
