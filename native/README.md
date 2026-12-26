<!-- Documents checked-in MATSim JNI deployment binaries and their provenance. -->
# Prebuilt MATSim JNI libraries

These are deployment inputs; Rust is not required to load them. Each platform's
`build.properties` records the exact source commit and SHA-256. Both implement the
relocated `ch_cmdp.routing.rustRouting.NativePtRouter` entry points, including the
bounded retained-workspace fix. Both binaries now use source commit
7e756da0088b30afd0a2523a4619b87091f9dbe5 with scheduled-arrival profiles.
The Eqasim host selects compact profiles and unrestricted coordinate searches by
default. The standalone Rust configuration retains its own explicit options.
Profiles add shared index memory and are not a hard query-memory limit.

The Windows x64 MSVC library was exercised with the Eqasim JNI routing and
adaptive timetable tests. The Linux x64 library was cross-compiled for glibc
2.17 and checked for architecture, symbol versions and JNI exports on Windows.
It has not been executed on Linux. Both libraries use the existing numeric ABI.

## Rebuilding

This build used stable Rust 1.99.1 and locked dependencies. The Linux build used
Zig 0.17.1 and cargo-zigbuild 0.24.1.

```shell
cargo build --release --locked -p matsim-pt-router-jni --target x86_64-pc-windows-msvc
cargo zigbuild --release --locked -p matsim-pt-router-jni --target x86_64-unknown-linux-gnu.2.17
```

Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features
-- -D warnings` and `cargo test --workspace` before refreshing the libraries. Verify
all eight relocated JNI exports, the Linux glibc versions and Windows DLL imports,
then record the source commit and checksums of the actual binary files. Keep
runtime memory headroom beyond Java's `-Xmx` for native workspaces and JVM overhead.
