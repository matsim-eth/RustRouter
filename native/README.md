<!-- Documents checked-in MATSim JNI deployment binaries and their provenance. -->
# Prebuilt MATSim JNI libraries

These are deployment inputs; Rust is not required to load them. Each platform's
`build.properties` records the exact source commit and SHA-256. Both implement the
relocated `ch_cmdp.routing.rustRouting.NativePtRouter` entry points, including the
bounded retained-workspace fix.

The refreshed Linux x64 library targets glibc 2.17 and was execution-tested with
eqasim's JNI integration tests on Linux. Windows x64 was cross-compiled and checked
for PE architecture, all eight MATSim JNI exports and runtime imports. The refreshed
Windows binary has not been execution-tested on Windows. Its unwind support is
linked statically, so no separate `libunwind.dll` or Rust installation is needed.
The standalone Java client API remains unchanged.

## Rebuilding

Both libraries use Rust 1.90.0 and locked dependencies. Build Linux with Zig 0.14.1
and cargo-zigbuild 0.20.1:

```shell
cargo zigbuild --release --locked -p matsim-pt-router-jni \
  --target x86_64-unknown-linux-gnu.2.17
```

For Windows cross-compilation, install the `x86_64-pc-windows-gnullvm` Rust standard
library and put LLVM-MinGW's `bin` directory on PATH (the recorded build used
LLVM-MinGW 20261202). Set these child-process build variables:

```shell
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang
export AR_x86_64_pc_windows_gnullvm=llvm-ar
export RUSTFLAGS="-C target-feature=+crt-static"
cargo build --release --locked -p matsim-pt-router-jni \
  --target x86_64-pc-windows-gnullvm
```

Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features
-- -D warnings` and `cargo test --workspace` before refreshing the libraries. Verify
all eight relocated JNI exports, the Linux glibc versions and Windows DLL imports,
then record the source commit and checksums of the actual binary files. Keep
runtime memory headroom beyond Java's `-Xmx` for native workspaces and JVM overhead.
