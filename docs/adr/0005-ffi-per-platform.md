Superseded by ADR 0007.

# 0005 — Each platform uses its best-supported FFI generator

uniffi generates the Swift (iOS, macOS) and Kotlin (Android) bindings, a cbindgen C ABI serves C# (Windows) and C++ (Linux, Windows), and wasm-bindgen serves the Web. Hand-written idiomatic Platform SDKs sit on top of each. One C ABI for every platform lost because the hand-written JNI and Swift glue for six platforms costs more than keeping three generators in sync; uniffi everywhere lost because C# and C++ would depend on community generators.
