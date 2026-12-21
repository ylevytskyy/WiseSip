# 0007 — One C ABI serves every platform

Every Platform SDK sits on one hand-written C ABI (`crates/wisesip-abi`, header `wisesip.h`): Swift imports the header, Kotlin goes through a small JNI crate, C# uses `LibraryImport` and Python uses `ctypes`. The generators of ADR 0005 lost because uniffi and cbindgen are MPL-2.0, which `deny.toml` does not allow, and because one ABI for all platforms means one binding path to test instead of three. A layout check compares the header with the Rust structs. This supersedes ADR 0005.
