//! Android's roots. They are in a key store that only Java can read, so the library that has the
//! JVM (`wisesip-jni`) says how, and this crate stays free of JNI (ADR 0013).

use std::sync::OnceLock;

/// Reads the certificates the system trusts, DER, or says why it cannot.
pub type RootReader = fn() -> Result<Vec<Vec<u8>>, String>;

static READER: OnceLock<RootReader> = OnceLock::new();

/// How to read the roots, from now on; the first reader stays.
pub fn read_roots_with(reader: RootReader) {
    READER.get_or_init(|| reader);
}

/// Read for every connection: the owner of the phone can stop trusting a root while the app runs.
pub(crate) fn read() -> Result<Vec<Vec<u8>>, String> {
    let reader = READER.get().ok_or("nothing in this app reads them")?;
    reader()
}
