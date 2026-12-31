//! The certificates that Android trusts, for the TLS of the Core (ADR 0013). They are in the key
//! store "AndroidCAStore", which leaves out the ones the owner of the phone has switched off. Only
//! classes of the system are used, so any thread can find them and no shrinker renames them.

use jni::{
    Env, JValue, JavaVM,
    errors::Result,
    jni_sig, jni_str,
    objects::{JByteArray, JObject, JString},
};

/// The roots Android came with. Those that the owner of the phone added are under "user:", and an
/// app does not trust them unless it says so (Android's own rule since API 24).
const SYSTEM: &str = "system:";

/// The certificates, DER, or why they cannot be read. A thread that was not attached to the JVM is
/// so only meanwhile: Android can end an app in which an attached thread ends.
pub(crate) fn read() -> std::result::Result<Vec<Vec<u8>>, String> {
    JavaVM::singleton()
        .and_then(|vm| vm.attach_current_thread_for_scope(certificates))
        .map_err(|error| error.to_string())
}

fn certificates(env: &mut Env) -> Result<Vec<Vec<u8>>> {
    let kind = env.new_string("AndroidCAStore")?;
    let store = env
        .call_static_method(
            jni_str!("java/security/KeyStore"),
            jni_str!("getInstance"),
            jni_sig!((kind: JString) -> java.security.KeyStore),
            &[JValue::Object(&kind)],
        )?
        .l()?;
    env.call_method(
        &store,
        jni_str!("load"),
        jni_sig!((from: java.io.InputStream, password: jchar[]) -> void),
        &[
            JValue::Object(&JObject::null()),
            JValue::Object(&JObject::null()),
        ],
    )?;
    let aliases = env
        .call_method(
            &store,
            jni_str!("aliases"),
            jni_sig!(() -> java.util.Enumeration),
            &[],
        )?
        .l()?;
    let mut found = Vec::new();
    while env
        .call_method(
            &aliases,
            jni_str!("hasMoreElements"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()?
    {
        // A frame for each: a thread has room for few local references.
        found.extend(env.with_local_frame(8, |env| next(env, &store, &aliases))?);
    }
    Ok(found)
}

/// The next certificate of `aliases`; `None` if it is not one of the system's, or has gone since.
fn next(env: &mut Env, store: &JObject, aliases: &JObject) -> Result<Option<Vec<u8>>> {
    let alias = env
        .call_method(
            aliases,
            jni_str!("nextElement"),
            jni_sig!(() -> java.lang.Object),
            &[],
        )?
        .l()?;
    let alias = env.cast_local::<JString>(alias)?;
    if !alias.try_to_string(env)?.starts_with(SYSTEM) {
        return Ok(None);
    }
    let certificate = env
        .call_method(
            store,
            jni_str!("getCertificate"),
            jni_sig!((alias: JString) -> java.security.cert.Certificate),
            &[JValue::Object(&alias)],
        )?
        .l()?;
    if certificate.is_null() {
        return Ok(None);
    }
    let der = env
        .call_method(
            &certificate,
            jni_str!("getEncoded"),
            jni_sig!(() -> jbyte[]),
            &[],
        )?
        .l()?;
    let der = env.cast_local::<JByteArray>(der)?;
    env.convert_byte_array(&der).map(Some)
}
