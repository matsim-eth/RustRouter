<!-- Documents checked-in MATSim JNI deployment binaries and their provenance. -->
# Prebuilt MATSim JNI libraries

These are deployment inputs; Rust is not required to load them. Each platform's
build.properties records the exact source commit and SHA-256. Both implement the
relocated ch_cmdp.routing.rustRouting.NativePtRouter entry points.

Windows x64 is execution-tested. Linux x64 is cross-compiled for glibc 2.17;
its ELF architecture, exported JNI symbols and glibc versions are verified, but
Linux execution is not claimed. The standalone Java client API remains unchanged.

Rebuild the Windows library with cargo build --release --locked -p matsim-pt-router-jni.
Cross-build Linux with cargo zigbuild --release --locked -p matsim-pt-router-jni
--target x86_64-unknown-linux-gnu.2.17 (using the target's Rust standard library and Zig).
Run cargo fmt, cargo clippy --workspace --all-targets -- -D warnings and cargo test
--workspace -- --test-threads=12 before refreshing these libraries. Verify all eight
relocated JNI exports and refresh checksums from the actual binary files.
