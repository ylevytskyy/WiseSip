//! The JNI binding of the C ABI (`wisesip-abi`) for the Kotlin SDK: `org.wisesip.internal.Native`
//! is one `external fun` for each function exported here, and `NativeListener` is what the Core's
//! callbacks call. Phones and frames cross as the C ABI's pointers in a `Long`.
//!
//! The Core calls back on threads of its own. Such a thread is attached to the JVM as a daemon
//! thread (jni 0.22 has no daemon attachment of its own, so the attachment is made with the JNI
//! invocation interface first; the crate then finds the thread attached), and a Java exception
//! thrown by the listener is cleared and logged, never left pending.

#[cfg(target_os = "android")]
mod android_roots;

use jni::{
    Env, EnvUnowned, JValue, JavaVM,
    errors::{Error, Result, ThrowRuntimeExAndDefault},
    jni_mangle, jni_sig, jni_str,
    objects::{
        JByteArray, JByteBuffer, JIntArray, JLongArray, JObject, JObjectArray, JShortArray,
        JString, JThrowable,
    },
    refs::Global,
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{LazyLock, RwLock},
};
use wisesip::types::{
    WS_ERR_INVALID_ARGUMENT, WS_ERR_STOPPED, WS_OK, WS_PIXEL_BGRA, WS_PIXEL_I420, WS_PIXEL_NV12,
    WS_PIXEL_NV21, WS_PIXEL_RGBA, WsBridge, WsBridgeCallbacks, WsBridgeConfig, WsCallId,
    WsCallbacks, WsEvent, WsFrame, WsIceServer, WsPhone, WsPhoneConfig, WsPicture, WsStats,
};
use wisesip::{
    ws_abi_version, ws_bridge_focus_call, ws_bridge_hold_call, ws_bridge_merge_calls,
    ws_bridge_push_audio, ws_bridge_split_call, ws_bridge_start, ws_bridge_stop, ws_call_answer,
    ws_call_decline, ws_call_hang_up, ws_call_hold, ws_call_resume, ws_call_send_dtmf,
    ws_call_stats, ws_e2e_accept_identity, ws_e2e_export, ws_e2e_reject_identity,
    ws_e2e_safety_number, ws_e2e_send_text, ws_frame_copy, ws_frame_height, ws_frame_release,
    ws_frame_retain, ws_frame_width, ws_phone_dial, ws_phone_network_changed, ws_phone_push_audio,
    ws_phone_push_video, ws_phone_send_message, ws_phone_set_camera_enabled,
    ws_phone_set_ice_servers, ws_phone_set_inputs, ws_phone_set_muted, ws_phone_start,
    ws_phone_stop, ws_status_text,
};

/// What a phone's callbacks need: the Kotlin listener. Its address is the callbacks' context, so
/// it is boxed, and it lives until `ws_phone_stop` has returned (no callback arrives after that);
/// `phone_stop` holds it itself meanwhile, so no stop can take another phone's listener out.
struct Listener {
    object: Global<JObject<'static>>,
}

/// The live phones by pointer, to refuse a pointer that is not (or no longer) one instead of
/// handing it to the Core.
static PHONES: LazyLock<RwLock<HashMap<usize, Box<Listener>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// What a bridge's callbacks need: the Kotlin `NativeBridgeListener`; kept like a phone's
/// [`Listener`] until `ws_bridge_stop` has returned.
struct BridgeListener {
    object: Global<JObject<'static>>,
}

/// The live bridges by pointer, as [`PHONES`] is for phones.
static BRIDGES: LazyLock<RwLock<HashMap<usize, Box<BridgeListener>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn log(message: &str) {
    #[cfg(target_os = "android")]
    {
        #[link(name = "log")]
        unsafe extern "C" {
            fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
        }
        const ANDROID_LOG_ERROR: i32 = 6;
        if let Ok(text) = CString::new(message) {
            unsafe { __android_log_write(ANDROID_LOG_ERROR, c"wisesip".as_ptr(), text.as_ptr()) };
        }
    }
    #[cfg(not(target_os = "android"))]
    eprintln!("wisesip: {message}");
}

/// The phone behind a handle the Kotlin side holds, or the status that refuses it.
fn live_phone(handle: i64) -> std::result::Result<*mut WsPhone, i32> {
    if handle == 0 {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    let key = handle as usize;
    match PHONES.read() {
        Ok(phones) if phones.contains_key(&key) => Ok(key as *mut WsPhone),
        _ => Err(WS_ERR_STOPPED),
    }
}

/// The bridge behind a handle the Kotlin side holds, or the status that refuses it.
fn live_bridge(handle: i64) -> std::result::Result<*mut WsBridge, i32> {
    if handle == 0 {
        return Err(WS_ERR_INVALID_ARGUMENT);
    }
    let key = handle as usize;
    match BRIDGES.read() {
        Ok(bridges) if bridges.contains_key(&key) => Ok(key as *mut WsBridge),
        _ => Err(WS_ERR_STOPPED),
    }
}

fn bridge_command(handle: i64, run: impl FnOnce(*mut WsBridge) -> i32) -> i32 {
    live_bridge(handle).map_or_else(|status| status, run)
}

fn command(handle: i64, run: impl FnOnce(*mut WsPhone) -> i32) -> i32 {
    live_phone(handle).map_or_else(|status| status, run)
}

/// Throws `NativeException(status)` and returns the error that makes the native method return.
fn throw_native(env: &mut Env, status: i32) -> Error {
    let thrown = (|| -> Result<()> {
        let class = env.find_class(jni_str!("org/wisesip/internal/NativeException"))?;
        let exception = env.new_object(
            &class,
            jni_sig!((status: jint) -> void),
            &[JValue::Int(status)],
        )?;
        let throwable = env.cast_local::<JThrowable>(exception)?;
        env.throw(&throwable)
    })();
    thrown.err().unwrap_or(Error::JavaException)
}

fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

/// Runs `body` on the current thread attached to the JVM; whatever goes wrong (an exception of
/// the listener, a panic) is logged and ends there.
fn in_jvm(what: &str, body: impl FnOnce(&mut Env) -> Result<()>) {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
        let vm = JavaVM::singleton()?;
        if !vm.is_thread_attached()? {
            attach_as_daemon(&vm)?;
        }
        vm.attach_current_thread(body)
    }));
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => log(&format!("{what}: {error}")),
        Err(_) => log(&format!("{what}: panic")),
    }
}

fn attach_as_daemon(vm: &JavaVM) -> Result<()> {
    let raw = vm.get_raw();
    let mut env: *mut c_void = ptr::null_mut();
    // SAFETY: `raw` is the live JavaVM; AttachCurrentThreadAsDaemon is a JNI 1.4 function.
    let code =
        unsafe { ((**raw).v1_4.AttachCurrentThreadAsDaemon)(raw, &mut env, ptr::null_mut()) };
    if code == jni::sys::JNI_OK {
        Ok(())
    } else {
        Err(Error::JniCall(jni::errors::JniError::Unknown))
    }
}

/// A Java string of `value`, or null.
fn optional_string<'local>(env: &mut Env<'local>, value: Option<&str>) -> Result<JObject<'local>> {
    value.map_or(Ok(JObject::null()), |v| {
        env.new_string(v).map(JObject::from)
    })
}

unsafe extern "C" fn on_event(context: *mut c_void, event: *const WsEvent) {
    let (Some(listener), Some(event)) =
        (unsafe { (context as *const Listener).as_ref() }, unsafe {
            event.as_ref()
        })
    else {
        return;
    };
    let registration = unsafe { event.registration.as_ref() };
    let call = unsafe { event.call.as_ref() };
    let (reg_state, reg_status, reg_expires, reg_reason) = registration
        .map_or((0, 0, 0, String::new()), |r| {
            (r.state, r.sip_status, r.expires_s as i32, text(r.reason))
        });
    // The message part: its pointers are valid during this callback only, so it is copied here.
    let optional = |pointer: *const c_char| (!pointer.is_null()).then(|| text(pointer));
    let display_name = optional(event.display_name);
    let date = optional(event.date);
    let safety_number = optional(event.safety_number);
    let body = (!event.body.is_null() && event.body_len > 0)
        .then(|| unsafe { std::slice::from_raw_parts(event.body, event.body_len) });
    in_jvm("onEvent", |env| {
        let reg_reason = env.new_string(&reg_reason)?;
        let from = env.new_string(text(event.from))?;
        let content_type = env.new_string(text(event.content_type))?;
        let message_reason = env.new_string(text(event.message_reason))?;
        let display_name = optional_string(env, display_name.as_deref())?;
        let date = optional_string(env, date.as_deref())?;
        let safety_number = optional_string(env, safety_number.as_deref())?;
        let body = match body {
            Some(bytes) => JObject::from(env.byte_array_from_slice(bytes)?),
            None => JObject::null(),
        };
        let remote = env.new_string(call.map_or(String::new(), |c| text(c.remote)))?;
        let reason = env.new_string(call.map_or(String::new(), |c| text(c.reason)))?;
        let report = env.new_string(call.map_or(String::new(), |c| text(c.report)))?;
        let sip_call_id = env.new_string(call.map_or(String::new(), |c| text(c.sip_call_id)))?;
        let flag =
            |value: fn(&wisesip::types::WsCallInfo) -> i32| call.is_some_and(|c| value(c) != 0);
        env.call_method(
            listener.object.as_ref(),
            jni_str!("onEvent"),
            jni_sig!(
                (kind: jint, change: jint, reg_state: jint, reg_status: jint, reg_expires: jint,
                 reg_reason: JString, call_id: jlong, direction: jint, state: jint, video: jboolean,
                 held: jboolean, remote_held: jboolean, answered: jboolean, end: jint, sip_status: jint,
                 remote: JString, reason: JString, report: JString, sip_call_id: JString,
                 message_id: jlong, from: JString, display_name: JString, content_type: JString,
                 body: jbyte[], date: JString, message_status: jint, message_reason: JString,
                 safety_number: JString, ice_stream: jint) -> void
            ),
            &[
                JValue::Int(event.kind),
                JValue::Int(event.change),
                JValue::Int(reg_state),
                JValue::Int(reg_status),
                JValue::Int(reg_expires),
                JValue::Object(&reg_reason),
                JValue::Long(call.map_or(0, |c| c.id as i64)),
                JValue::Int(call.map_or(0, |c| c.direction)),
                JValue::Int(call.map_or(0, |c| c.state)),
                JValue::Bool(flag(|c| c.video)),
                JValue::Bool(flag(|c| c.held)),
                JValue::Bool(flag(|c| c.remote_held)),
                JValue::Bool(flag(|c| c.answered)),
                JValue::Int(call.map_or(0, |c| c.end)),
                JValue::Int(call.map_or(0, |c| c.sip_status)),
                JValue::Object(&remote),
                JValue::Object(&reason),
                JValue::Object(&report),
                JValue::Object(&sip_call_id),
                JValue::Long(event.message_id as i64),
                JValue::Object(&from),
                JValue::Object(&display_name),
                JValue::Object(&content_type),
                JValue::Object(&body),
                JValue::Object(&date),
                JValue::Int(event.message_status),
                JValue::Object(&message_reason),
                JValue::Object(&safety_number),
                JValue::Int(event.ice_stream),
            ],
        )?;
        Ok(())
    });
}

unsafe extern "C" fn on_audio(
    context: *mut c_void,
    call: WsCallId,
    samples: *const i16,
    count: usize,
    sample_rate: u32,
) {
    let Some(listener) = (unsafe { (context as *const Listener).as_ref() }) else {
        return;
    };
    if samples.is_null() {
        return;
    }
    let samples = unsafe { std::slice::from_raw_parts(samples, count) };
    in_jvm("onAudio", |env| {
        let array = env.new_short_array(samples.len())?;
        array.set_region(env, 0, samples)?;
        env.call_method(
            listener.object.as_ref(),
            jni_str!("onAudio"),
            jni_sig!((call_id: jlong, samples: jshort[], sample_rate: jint) -> void),
            &[
                JValue::Long(call as i64),
                JValue::Object(&array),
                JValue::Int(sample_rate as i32),
            ],
        )?;
        Ok(())
    });
}

unsafe extern "C" fn on_video(context: *mut c_void, call: WsCallId, frame: *const WsFrame) {
    let Some(listener) = (unsafe { (context as *const Listener).as_ref() }) else {
        return;
    };
    in_jvm("onVideo", |env| {
        env.call_method(
            listener.object.as_ref(),
            jni_str!("onVideo"),
            jni_sig!((call_id: jlong, frame: jlong) -> void),
            &[
                JValue::Long(call as i64),
                JValue::Long(frame as usize as i64),
            ],
        )?;
        Ok(())
    });
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn abi_version<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>) -> i32 {
    env.with_env::<_, _, Error>(|_| Ok(unsafe { ws_abi_version() } as i32))
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn phone_start<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    user: JString<'l>,
    password: JString<'l>,
    domain: JString<'l>,
    port: i32,
    transport: i32,
    playback_rate: i32,
    outbound_proxy: JString<'l>,
    tone_hz: i32,
    bridge: i64,
    message_types: JString<'l>,
    ca_file: JString<'l>,
    e2e_key: JByteArray<'l>,
    e2e_state: JByteArray<'l>,
    media_encryption: i32,
    key_exchange: i32,
    ice: i32,
    ice_kinds: JIntArray<'l>,
    ice_hosts: JObjectArray<'l, JString<'l>>,
    ice_ports: JIntArray<'l>,
    ice_users: JObjectArray<'l, JString<'l>>,
    ice_passwords: JObjectArray<'l, JString<'l>>,
    network_changes: i32,
    listener: JObject<'l>,
) -> i64 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let strings = (
                CString::new(user.try_to_string(env)?),
                CString::new(password.try_to_string(env)?),
                CString::new(domain.try_to_string(env)?),
            );
            let (Ok(user), Ok(password), Ok(domain)) = strings else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            let (Ok(port), Ok(playback_rate)) = (u16::try_from(port), u32::try_from(playback_rate))
            else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            // A null proxy is none; an empty one is none too (the Core's rule).
            let proxy = if outbound_proxy.is_null() {
                None
            } else {
                match CString::new(outbound_proxy.try_to_string(env)?) {
                    Ok(proxy) => Some(proxy),
                    Err(_) => return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT)),
                }
            };
            // Null is the Core's default ("text/plain"), as an empty list is.
            let message_types = if message_types.is_null() {
                None
            } else {
                match CString::new(message_types.try_to_string(env)?) {
                    Ok(types) => Some(types),
                    Err(_) => return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT)),
                }
            };
            // Null is the OS roots alone, as an empty path is (the Core's rule).
            let ca_file = if ca_file.is_null() {
                None
            } else {
                match CString::new(ca_file.try_to_string(env)?) {
                    Ok(path) => Some(path),
                    Err(_) => return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT)),
                }
            };
            let Ok(tone_hz) = u32::try_from(tone_hz) else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            // A null key is no E2E (the state is ignored then). The Core reads exactly 32 bytes of
            // the key, so another length is refused here; a state that is empty has no bytes to
            // point at (the Core would read it as none), so it is refused too.
            let e2e_key = if e2e_key.is_null() {
                None
            } else {
                Some(env.convert_byte_array(&e2e_key)?)
            };
            let e2e_state = if e2e_key.is_none() || e2e_state.is_null() {
                None
            } else {
                Some(env.convert_byte_array(&e2e_state)?)
            };
            if e2e_key.as_ref().is_some_and(|key| key.len() != 32)
                || e2e_state.as_ref().is_some_and(Vec::is_empty)
            {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            }
            // 0 is no bridge; a handle that is not live is refused here, not handed to the Core.
            let bridge = if bridge == 0 {
                ptr::null_mut()
            } else {
                live_bridge(bridge).map_err(|_| throw_native(env, WS_ERR_INVALID_ARGUMENT))?
            };
            let servers = IceServers::read(
                env,
                &ice_kinds,
                &ice_hosts,
                &ice_ports,
                &ice_users,
                &ice_passwords,
            )?
            .map_err(|status| throw_native(env, status))?;
            let structs = servers.structs();
            let ice_servers: Vec<*const WsIceServer> = structs.iter().map(ptr::from_ref).collect();
            let object = env.new_global_ref(&listener)?;
            let listener = Box::new(Listener { object });
            let config = WsPhoneConfig {
                struct_size: size_of::<WsPhoneConfig>() as u32,
                transport,
                user: user.as_ptr(),
                password: password.as_ptr(),
                domain: domain.as_ptr(),
                port,
                reserved: 0,
                playback_rate,
                outbound_proxy: proxy.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
                ca_file: ca_file.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
                bridge,
                tone_hz,
                message_types: message_types.as_ref().map_or(ptr::null(), |t| t.as_ptr()),
                e2e_key: e2e_key.as_ref().map_or(ptr::null(), |k| k.as_ptr()),
                e2e_state: e2e_state.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                e2e_state_len: e2e_state.as_ref().map_or(0, Vec::len),
                media_encryption,
                key_exchange,
                ice,
                ice_reserved: 0,
                ice_servers: ice_servers.as_ptr(),
                ice_server_count: ice_servers.len(),
                network_changes,
                network_reserved: 0,
            };
            let callbacks = WsCallbacks {
                struct_size: size_of::<WsCallbacks>() as u32,
                reserved: 0,
                context: &*listener as *const Listener as *mut c_void,
                on_event: Some(on_event),
                on_audio: Some(on_audio),
                on_video: Some(on_video),
            };
            #[cfg(target_os = "android")]
            wisesip_tls_rustls::android::read_roots_with(android_roots::read);
            let mut phone: *mut WsPhone = ptr::null_mut();
            // SAFETY: the config and callbacks are filled as the header says (the Core copies the
            // key, the state and the ICE servers before it returns); the listener the callbacks
            // point to is kept in PHONES until ws_phone_stop has returned.
            let status = unsafe { ws_phone_start(&config, &callbacks, &mut phone) };
            if status != WS_OK {
                return Err(throw_native(env, status));
            }
            PHONES
                .write()
                .map_err(|_| Error::JniCall(jni::errors::JniError::Unknown))?
                .insert(phone as usize, listener);
            Ok(phone as usize as i64)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn phone_stop<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, phone: i64) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        let key = phone as usize;
        if phone == 0 {
            return Ok(WS_ERR_INVALID_ARGUMENT);
        }
        // The listener leaves the registry before the Core stops: once the phone is freed its
        // address may be given to a phone another thread starts, and a late `remove` by address
        // would take that phone's listener. A command that arrives meanwhile is refused as stopped.
        let Some(listener) = PHONES
            .write()
            .ok()
            .and_then(|mut phones| phones.remove(&key))
        else {
            return Ok(WS_ERR_STOPPED);
        };
        // SAFETY: the pointer was a live phone a moment ago and this call is the only one that
        // took it out of the registry; the call returns after the stopped event was delivered.
        let status = unsafe { ws_phone_stop(key as *mut WsPhone) };
        if status == WS_OK {
            // No callback arrives any more: the listener may go (and its global reference with it).
            drop(listener);
        } else if let Ok(mut phones) = PHONES.write() {
            // The phone still runs (a refused stop), and the listener is still its context.
            phones.insert(key, listener);
        } else {
            // Without the registry the listener cannot be handed back; keep it for good rather
            // than free what the running phone's callbacks point to.
            std::mem::forget(listener);
        }
        Ok(status)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

unsafe extern "C" fn on_bridge_audio(
    context: *mut c_void,
    samples: *const i16,
    count: usize,
    sample_rate: u32,
) {
    let Some(listener) = (unsafe { (context as *const BridgeListener).as_ref() }) else {
        return;
    };
    if samples.is_null() {
        return;
    }
    let samples = unsafe { std::slice::from_raw_parts(samples, count) };
    in_jvm("bridge onAudio", |env| {
        let array = env.new_short_array(samples.len())?;
        array.set_region(env, 0, samples)?;
        env.call_method(
            listener.object.as_ref(),
            jni_str!("onAudio"),
            jni_sig!((samples: jshort[], sample_rate: jint) -> void),
            &[JValue::Object(&array), JValue::Int(sample_rate as i32)],
        )?;
        Ok(())
    });
}

unsafe extern "C" fn on_bridge_mode(context: *mut c_void, phone: *mut WsPhone, mode: i32) {
    let Some(listener) = (unsafe { (context as *const BridgeListener).as_ref() }) else {
        return;
    };
    in_jvm("bridge onMode", |env| {
        env.call_method(
            listener.object.as_ref(),
            jni_str!("onMode"),
            jni_sig!((phone: jlong, mode: jint) -> void),
            &[JValue::Long(phone as usize as i64), JValue::Int(mode)],
        )?;
        Ok(())
    });
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn bridge_start<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    playback_rate: i32,
    tone_hz: i32,
    listener: JObject<'l>,
) -> i64 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let (Ok(playback_rate), Ok(tone_hz)) =
                (u32::try_from(playback_rate), u32::try_from(tone_hz))
            else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            let object = env.new_global_ref(&listener)?;
            let listener = Box::new(BridgeListener { object });
            let config = WsBridgeConfig {
                struct_size: size_of::<WsBridgeConfig>() as u32,
                playback_rate,
                tone_hz,
            };
            let callbacks = WsBridgeCallbacks {
                struct_size: size_of::<WsBridgeCallbacks>() as u32,
                reserved: 0,
                context: &*listener as *const BridgeListener as *mut c_void,
                on_audio: Some(on_bridge_audio),
                on_mode: Some(on_bridge_mode),
            };
            let mut bridge: *mut WsBridge = ptr::null_mut();
            // SAFETY: the config and callbacks are filled as the header says; the listener the
            // callbacks point to is kept in BRIDGES until ws_bridge_stop has returned.
            let status = unsafe { ws_bridge_start(&config, &callbacks, &mut bridge) };
            if status != WS_OK {
                return Err(throw_native(env, status));
            }
            BRIDGES
                .write()
                .map_err(|_| Error::JniCall(jni::errors::JniError::Unknown))?
                .insert(bridge as usize, listener);
            Ok(bridge as usize as i64)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn bridge_stop<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, bridge: i64) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        let key = bridge as usize;
        if bridge == 0 {
            return Ok(WS_ERR_INVALID_ARGUMENT);
        }
        // The listener leaves the registry before the Core stops, for the reason phone_stop gives.
        let Some(listener) = BRIDGES
            .write()
            .ok()
            .and_then(|mut bridges| bridges.remove(&key))
        else {
            return Ok(WS_ERR_STOPPED);
        };
        // SAFETY: the pointer was a live bridge a moment ago and this call is the only one that
        // took it out of the registry.
        let status = unsafe { ws_bridge_stop(key as *mut WsBridge) };
        if status == WS_OK {
            drop(listener);
        } else if let Ok(mut bridges) = BRIDGES.write() {
            // The bridge still runs (a phone names it): its listener is still the context.
            bridges.insert(key, listener);
        } else {
            std::mem::forget(listener);
        }
        Ok(status)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn bridge_push_audio<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    bridge: i64,
    samples: JShortArray<'l>,
    frames: i32,
    sample_rate: i32,
    channels: i32,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let (Ok(frames), Ok(sample_rate), Ok(channels)) = (
                usize::try_from(frames),
                u32::try_from(sample_rate),
                u32::try_from(channels),
            ) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            let wanted = frames.saturating_mul(channels as usize);
            if samples.is_null() || samples.len(env)? < wanted {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            }
            let mut copy = vec![0i16; wanted];
            samples.get_region(env, 0, &mut copy)?;
            Ok(bridge_command(bridge, |b| unsafe {
                ws_bridge_push_audio(b, copy.as_ptr(), frames, sample_rate, channels)
            }))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The commands that name one call of a phone of a bridge: both handles must be live.
macro_rules! bridge_call_command {
    ($name:ident, $function:ident) => {
        #[jni_mangle("org.wisesip.internal.Native")]
        pub fn $name<'l>(
            mut env: EnvUnowned<'l>,
            _this: JObject<'l>,
            bridge: i64,
            phone: i64,
            call: i64,
        ) -> i32 {
            env.with_env::<_, _, Error>(|_| {
                Ok(bridge_command(bridge, |b| {
                    command(phone, |p| unsafe { $function(b, p, call as WsCallId) })
                }))
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    };
}
bridge_call_command!(bridge_focus_call, ws_bridge_focus_call);
bridge_call_command!(bridge_split_call, ws_bridge_split_call);
bridge_call_command!(bridge_hold_call, ws_bridge_hold_call);

/// `calls[i]` is the call of `phones[i]`; every phone must be live.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn bridge_merge_calls<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    bridge: i64,
    phones: JLongArray<'l>,
    calls: JLongArray<'l>,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            if phones.is_null() || calls.is_null() {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            }
            let count = phones.len(env)?;
            // The Core reads as many calls as phones.
            if calls.len(env)? != count {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            }
            let mut handles = vec![0i64; count];
            phones.get_region(env, 0, &mut handles)?;
            let mut named = vec![0i64; count];
            calls.get_region(env, 0, &mut named)?;
            let named: Vec<WsCallId> = named.into_iter().map(|call| call as WsCallId).collect();
            Ok(bridge_command(bridge, |b| {
                let mut pointers = Vec::with_capacity(count);
                for handle in &handles {
                    match live_phone(*handle) {
                        Ok(p) => pointers.push(p),
                        Err(status) => return status,
                    }
                }
                unsafe { ws_bridge_merge_calls(b, pointers.as_ptr(), named.as_ptr(), count) }
            }))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn dial<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    target: JString<'l>,
    video: bool,
) -> i64 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let pointer = live_phone(phone).map_err(|status| throw_native(env, status))?;
            let Ok(target) = CString::new(target.try_to_string(env)?) else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            let mut call: WsCallId = 0;
            // SAFETY: a live phone and a NUL-terminated target.
            let status = unsafe { ws_phone_dial(pointer, target.as_ptr(), video, &mut call) };
            if status == WS_OK {
                Ok(call as i64)
            } else {
                Err(throw_native(env, status))
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// Sends a SIP MESSAGE; returns its id, or throws `NativeException` when the Core refuses it.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn send_message<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    target: JString<'l>,
    content_type: JString<'l>,
    body: JByteArray<'l>,
) -> i64 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let pointer = live_phone(phone).map_err(|status| throw_native(env, status))?;
            if target.is_null() || content_type.is_null() || body.is_null() {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            }
            let (Ok(target), Ok(content_type)) = (
                CString::new(target.try_to_string(env)?),
                CString::new(content_type.try_to_string(env)?),
            ) else {
                return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
            };
            let body = env.convert_byte_array(&body)?;
            let mut id: u64 = 0;
            // SAFETY: a live phone, NUL-terminated strings and `body.len()` bytes at `body`; the
            // Core copies the body before it returns.
            let status = unsafe {
                ws_phone_send_message(
                    pointer,
                    target.as_ptr(),
                    content_type.as_ptr(),
                    body.as_ptr(),
                    body.len(),
                    &mut id,
                )
            };
            if status == WS_OK {
                Ok(id as i64)
            } else {
                Err(throw_native(env, status))
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The servers for ICE as Kotlin gives them: arrays with one element of each for a server.
struct IceServers {
    kinds: Vec<i32>,
    hosts: Vec<CString>,
    ports: Vec<u16>,
    users: Vec<CString>,
    passwords: Vec<CString>,
}

impl IceServers {
    /// Refuses with `WS_ERR_INVALID_ARGUMENT` what no `WsIceServer` can hold: arrays that are not
    /// there or of different lengths, a port outside 0 to 65535, a string with a NUL.
    fn read(
        env: &mut Env,
        kinds: &JIntArray,
        hosts: &JObjectArray<JString>,
        ports: &JIntArray,
        users: &JObjectArray<JString>,
        passwords: &JObjectArray<JString>,
    ) -> Result<std::result::Result<IceServers, i32>> {
        if kinds.is_null() || ports.is_null() {
            return Ok(Err(WS_ERR_INVALID_ARGUMENT));
        }
        let count = kinds.len(env)?;
        if ports.len(env)? != count {
            return Ok(Err(WS_ERR_INVALID_ARGUMENT));
        }
        let (mut kind, mut port) = (vec![0; count], vec![0; count]);
        kinds.get_region(env, 0, &mut kind)?;
        ports.get_region(env, 0, &mut port)?;
        let Ok(ports) = port.into_iter().map(u16::try_from).collect() else {
            return Ok(Err(WS_ERR_INVALID_ARGUMENT));
        };
        let mut texts = [hosts, users, passwords].map(|array| (array, Vec::new()));
        for (array, read) in &mut texts {
            if array.is_null() || array.len(env)? != count {
                return Ok(Err(WS_ERR_INVALID_ARGUMENT));
            }
            for index in 0..count {
                let text = array.get_element(env, index)?;
                if text.is_null() {
                    return Ok(Err(WS_ERR_INVALID_ARGUMENT));
                }
                let text = text.try_to_string(env)?;
                let Ok(text) = CString::new(text) else {
                    return Ok(Err(WS_ERR_INVALID_ARGUMENT));
                };
                read.push(text);
            }
        }
        let [hosts, users, passwords] = texts.map(|(_, read)| read);
        Ok(Ok(IceServers {
            kinds: kind,
            hosts,
            ports,
            users,
            passwords,
        }))
    }

    /// The servers of the C ABI, whose strings are those of `self`.
    fn structs(&self) -> Vec<WsIceServer> {
        (0..self.kinds.len())
            .map(|at| WsIceServer {
                struct_size: size_of::<WsIceServer>() as u32,
                kind: self.kinds[at],
                host: self.hosts[at].as_ptr(),
                port: self.ports[at],
                reserved: 0,
                username: self.users[at].as_ptr(),
                password: self.passwords[at].as_ptr(),
            })
            .collect()
    }
}

/// The device is on another network: the phone goes on from there.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn network_changed<'l>(_env: EnvUnowned<'l>, _this: JObject<'l>, phone: i64) -> i32 {
    // SAFETY: a live phone.
    command(phone, |p| unsafe { ws_phone_network_changed(p) })
}

/// Another list of servers for ICE, for the calls that begin after it.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn set_ice_servers<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    kinds: JIntArray<'l>,
    hosts: JObjectArray<'l, JString<'l>>,
    ports: JIntArray<'l>,
    users: JObjectArray<'l, JString<'l>>,
    passwords: JObjectArray<'l, JString<'l>>,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let servers = match IceServers::read(env, &kinds, &hosts, &ports, &users, &passwords)? {
                Ok(servers) => servers,
                Err(status) => return Ok(status),
            };
            let structs = servers.structs();
            let list: Vec<*const WsIceServer> = structs.iter().map(ptr::from_ref).collect();
            Ok(command(phone, |p| {
                // SAFETY: a live phone; the list, its structs and their strings outlive the call.
                unsafe { ws_phone_set_ice_servers(p, list.as_ptr(), list.len()) }
            }))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// A Java string as a C string; null, or one with a NUL, is refused with `WS_ERR_INVALID_ARGUMENT`.
fn c_string(env: &mut Env, value: &JString) -> Result<CString> {
    if value.is_null() {
        return Err(throw_native(env, WS_ERR_INVALID_ARGUMENT));
    }
    let value = value.try_to_string(env)?;
    CString::new(value).map_err(|_| throw_native(env, WS_ERR_INVALID_ARGUMENT))
}

/// Sends an end-to-end text; returns its id, or throws `NativeException` when the Core refuses.
/// Waits for the `E2E_STATE_CHANGED` callback that the send makes, so never on a callback thread.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn e2e_send_text<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    to: JString<'l>,
    text: JString<'l>,
) -> i64 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let pointer = live_phone(phone).map_err(|status| throw_native(env, status))?;
            let to = c_string(env, &to)?;
            let text = c_string(env, &text)?;
            let mut id: u64 = 0;
            // SAFETY: a live phone and NUL-terminated strings.
            let status = unsafe { ws_e2e_send_text(pointer, to.as_ptr(), text.as_ptr(), &mut id) };
            if status == WS_OK {
                Ok(id as i64)
            } else {
                Err(throw_native(env, status))
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// A decision on an identity: `ws_e2e_accept_identity` or `ws_e2e_reject_identity`.
macro_rules! identity_command {
    ($name:ident, $function:ident) => {
        #[jni_mangle("org.wisesip.internal.Native")]
        pub fn $name<'l>(
            mut env: EnvUnowned<'l>,
            _this: JObject<'l>,
            phone: i64,
            peer: JString<'l>,
            safety_number: JString<'l>,
        ) -> i32 {
            env.with_env::<_, _, Error>(|env| {
                let strings = (
                    CString::new(peer.try_to_string(env)?),
                    CString::new(safety_number.try_to_string(env)?),
                );
                let (Ok(peer), Ok(safety_number)) = strings else {
                    return Ok(WS_ERR_INVALID_ARGUMENT);
                };
                // SAFETY: a live phone and NUL-terminated strings.
                Ok(command(phone, |p| unsafe {
                    $function(p, peer.as_ptr(), safety_number.as_ptr())
                }))
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    };
}
identity_command!(e2e_accept_identity, ws_e2e_accept_identity);
identity_command!(e2e_reject_identity, ws_e2e_reject_identity);

/// The safety number trusted for `peer`; throws `NativeException` when the Core refuses.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn e2e_safety_number<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    peer: JString<'l>,
) -> JString<'l> {
    unowned
        .with_env::<_, _, Error>(|env| {
            let pointer = live_phone(phone).map_err(|status| throw_native(env, status))?;
            let peer = c_string(env, &peer)?;
            // 60 digits, 11 spaces and a NUL are 72 bytes; the buffer has room to spare.
            let mut buffer = [0 as c_char; 128];
            // SAFETY: a live phone, a NUL-terminated peer and `buffer.len()` bytes at `buffer`.
            let status = unsafe {
                ws_e2e_safety_number(pointer, peer.as_ptr(), buffer.as_mut_ptr(), buffer.len())
            };
            if status != WS_OK {
                return Err(throw_native(env, status));
            }
            env.new_string(text(buffer.as_ptr()))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The E2E state now, sealed with the key of the start; throws `NativeException` when the Core
/// refuses. The Core says how many bytes it needs when the buffer is too small, and the state can
/// grow between two calls, so it asks again with room to spare, a few times.
#[jni_mangle("org.wisesip.internal.Native")]
pub fn e2e_export<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
) -> JByteArray<'l> {
    unowned
        .with_env::<_, _, Error>(|env| {
            let mut capacity = 8192;
            for _ in 0..8 {
                let mut buffer = vec![0u8; capacity];
                let mut size = capacity;
                // SAFETY: a live phone and `size` bytes at `buffer`.
                let status = command(phone, |p| unsafe {
                    ws_e2e_export(p, buffer.as_mut_ptr(), &mut size)
                });
                if status == WS_OK {
                    return env.byte_array_from_slice(&buffer[..size.min(capacity)]);
                }
                if status != WS_ERR_INVALID_ARGUMENT || size <= capacity {
                    return Err(throw_native(env, status));
                }
                capacity = size * 2;
            }
            Err(throw_native(env, WS_ERR_INVALID_ARGUMENT))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// A command of the form `ws_call_x(phone, call)`.
macro_rules! call_command {
    ($name:ident, $function:ident) => {
        #[jni_mangle("org.wisesip.internal.Native")]
        pub fn $name<'l>(
            mut env: EnvUnowned<'l>,
            _this: JObject<'l>,
            phone: i64,
            call: i64,
        ) -> i32 {
            env.with_env::<_, _, Error>(|_| {
                Ok(command(phone, |p| unsafe {
                    $function(p, call as WsCallId)
                }))
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    };
}
call_command!(decline, ws_call_decline);
call_command!(hang_up, ws_call_hang_up);
call_command!(hold, ws_call_hold);
call_command!(resume, ws_call_resume);

#[jni_mangle("org.wisesip.internal.Native")]
pub fn answer<'l>(
    mut env: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    call: i64,
    video: bool,
) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        Ok(command(phone, |p| unsafe {
            ws_call_answer(p, call as WsCallId, video)
        }))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn send_dtmf<'l>(
    mut env: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    call: i64,
    digits: JString<'l>,
) -> i32 {
    env.with_env::<_, _, Error>(|env| {
        let Ok(digits) = CString::new(digits.try_to_string(env)?) else {
            return Ok(WS_ERR_INVALID_ARGUMENT);
        };
        Ok(command(phone, |p| unsafe {
            ws_call_send_dtmf(p, call as WsCallId, digits.as_ptr())
        }))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn set_muted<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, phone: i64, muted: bool) -> i32 {
    env.with_env::<_, _, Error>(|_| Ok(command(phone, |p| unsafe { ws_phone_set_muted(p, muted) })))
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn set_camera_enabled<'l>(
    mut env: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    enabled: bool,
) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        Ok(command(phone, |p| unsafe {
            ws_phone_set_camera_enabled(p, enabled)
        }))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn set_inputs<'l>(
    mut env: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    audio: i32,
    video: i32,
) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        Ok(command(phone, |p| unsafe {
            ws_phone_set_inputs(p, audio, video)
        }))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn stats<'l>(
    mut env: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    call: i64,
) -> JLongArray<'l> {
    env.with_env::<_, _, Error>(|env| {
        let Ok(pointer) = live_phone(phone) else {
            return Ok(JLongArray::null());
        };
        let mut stats = WsStats {
            struct_size: size_of::<WsStats>() as u32,
            has_video: 0,
            duration_ms: 0,
            audio_rtp_sent: 0,
            audio_rtp_received: 0,
            audio_rtp_lost: 0,
            video_rtp_sent: 0,
            video_rtp_received: 0,
            video_frames_encoded: 0,
            video_frames_decoded: 0,
            video_keyframes_sent: 0,
            video_pli_sent: 0,
            video_pli_received: 0,
            video_bytes_sent: 0,
        };
        // SAFETY: a live phone and a struct of the size it says.
        if unsafe { ws_call_stats(pointer, call as WsCallId, &mut stats) } != WS_OK {
            return Ok(JLongArray::null());
        }
        let values = [
            i64::from(stats.has_video),
            stats.duration_ms as i64,
            stats.audio_rtp_sent as i64,
            stats.audio_rtp_received as i64,
            stats.audio_rtp_lost as i64,
            stats.video_rtp_sent as i64,
            stats.video_rtp_received as i64,
            stats.video_frames_encoded as i64,
            stats.video_frames_decoded as i64,
            stats.video_keyframes_sent as i64,
            stats.video_pli_sent as i64,
            stats.video_pli_received as i64,
            stats.video_bytes_sent as i64,
        ];
        let array = env.new_long_array(values.len())?;
        array.set_region(env, 0, &values)?;
        Ok(array)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn push_audio<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    samples: JShortArray<'l>,
    frames: i32,
    sample_rate: i32,
    channels: i32,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let (Ok(frames), Ok(sample_rate), Ok(channels)) = (
                usize::try_from(frames),
                u32::try_from(sample_rate),
                u32::try_from(channels),
            ) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            // The array must hold what the Core will read.
            let wanted = frames.saturating_mul(channels as usize);
            if samples.is_null() || samples.len(env)? < wanted {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            }
            let mut copy = vec![0i16; wanted];
            samples.get_region(env, 0, &mut copy)?;
            Ok(command(phone, |p| unsafe {
                ws_phone_push_audio(p, copy.as_ptr(), frames, sample_rate, channels)
            }))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The start of a direct buffer (its address, whatever its position), or null for a null or
/// non-direct buffer.
fn buffer_address(env: &Env, buffer: &JByteBuffer) -> *const u8 {
    if buffer.is_null() {
        return ptr::null();
    }
    env.get_direct_buffer_address(buffer)
        .map_or(ptr::null(), |p| p as *const u8)
}

/// The bytes of each plane the Core reads of a picture, or `None` where the Core refuses the
/// picture before it reads any (an unknown format, a side it does not take, a stride below the
/// row). This is `wisesip-abi`'s rule: `stride * (rows - 1)` plus one row of picture bytes, so the
/// last row's padding is not needed. The planes a format does not use are 0.
fn plane_lengths(format: i32, width: u32, height: u32, strides: [usize; 3]) -> Option<[usize; 3]> {
    let side_ok = |side: u32| (16..=4096).contains(&side) && side.is_multiple_of(2);
    if !side_ok(width) || !side_ok(height) {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let shapes: &[(usize, usize)] = match format {
        WS_PIXEL_I420 => &[(w, h), (w / 2, h / 2), (w / 2, h / 2)],
        WS_PIXEL_NV12 | WS_PIXEL_NV21 => &[(w, h), (w, h / 2)],
        WS_PIXEL_BGRA | WS_PIXEL_RGBA => &[(4 * w, h)],
        _ => return None,
    };
    let mut lengths = [0usize; 3];
    for (i, &(row, rows)) in shapes.iter().enumerate() {
        lengths[i] = if strides[i] < row {
            return None;
        } else {
            strides[i].checked_mul(rows - 1)?.checked_add(row)?
        };
    }
    Some(lengths)
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn push_video<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    phone: i64,
    format: i32,
    width: i32,
    height: i32,
    rotation: i32,
    plane0: JByteBuffer<'l>,
    stride0: i32,
    plane1: JByteBuffer<'l>,
    stride1: i32,
    plane2: JByteBuffer<'l>,
    stride2: i32,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            let (Ok(s0), Ok(s1), Ok(s2)) = (
                usize::try_from(stride0),
                usize::try_from(stride1),
                usize::try_from(stride2),
            ) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            // The Core reads from the planes' addresses without knowing how long they are: a
            // plane shorter than what it will read is refused here. A picture the Core refuses
            // before it reads (see `plane_lengths`) goes to the Core, which says why.
            let buffers = [&plane0, &plane1, &plane2];
            let rotation_ok = matches!(rotation, 0 | 90 | 180 | 270);
            let lengths =
                plane_lengths(format, width, height, [s0, s1, s2]).filter(|_| rotation_ok);
            if let Some(lengths) = lengths {
                for (buffer, length) in buffers.into_iter().zip(lengths) {
                    if length == 0 || buffer.is_null() {
                        continue;
                    }
                    match env.get_direct_buffer_capacity(buffer) {
                        Ok(capacity) if capacity >= length => {}
                        _ => return Ok(WS_ERR_INVALID_ARGUMENT),
                    }
                }
            }
            let picture = WsPicture {
                struct_size: size_of::<WsPicture>() as u32,
                format,
                width,
                height,
                rotation,
                reserved: 0,
                planes: [
                    buffer_address(env, &plane0),
                    buffer_address(env, &plane1),
                    buffer_address(env, &plane2),
                ],
                strides: [s0, s1, s2],
            };
            Ok(command(phone, |p| unsafe {
                ws_phone_push_video(p, &picture)
            }))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn frame_retain<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, frame: i64) -> i64 {
    env.with_env::<_, _, Error>(|_| {
        Ok(unsafe { ws_frame_retain(frame as usize as *const WsFrame) } as usize as i64)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn frame_release<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, frame: i64) {
    env.with_env::<_, _, Error>(|_| {
        unsafe { ws_frame_release(frame as usize as *mut WsFrame) };
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn frame_width<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, frame: i64) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        Ok(unsafe { ws_frame_width(frame as usize as *const WsFrame) } as i32)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn frame_height<'l>(mut env: EnvUnowned<'l>, _this: JObject<'l>, frame: i64) -> i32 {
    env.with_env::<_, _, Error>(|_| {
        Ok(unsafe { ws_frame_height(frame as usize as *const WsFrame) } as i32)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn frame_copy<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    frame: i64,
    format: i32,
    dst: JByteBuffer<'l>,
    stride: i32,
) -> i32 {
    unowned
        .with_env::<_, _, Error>(|env| {
            let (Ok(stride), false) = (usize::try_from(stride), dst.is_null()) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            let (Ok(address), Ok(capacity)) = (
                env.get_direct_buffer_address(&dst),
                env.get_direct_buffer_capacity(&dst),
            ) else {
                return Ok(WS_ERR_INVALID_ARGUMENT);
            };
            // SAFETY: the buffer is `capacity` bytes at `address`; the Core checks the rest.
            Ok(unsafe {
                ws_frame_copy(
                    frame as usize as *const WsFrame,
                    format,
                    address,
                    capacity,
                    stride,
                )
            })
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[jni_mangle("org.wisesip.internal.Native")]
pub fn status_text<'l>(
    mut unowned: EnvUnowned<'l>,
    _this: JObject<'l>,
    status: i32,
) -> JString<'l> {
    unowned
        .with_env::<_, _, Error>(|env| env.new_string(text(unsafe { ws_status_text(status) })))
        .resolve::<ThrowRuntimeExAndDefault>()
}
