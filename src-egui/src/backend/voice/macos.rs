//! Apple Speech dictation through the Swift bridge (`native/LiveSpeech.swift`,
//! compiled by `build.rs`): `AVAudioEngine` capture into
//! `SFSpeechRecognizer` with partial results.

use std::ffi::{CStr, c_char, c_void};

use super::engine::{Availability, EngineEvent, Sink, SpeechEngine};

const STATUS_READY: i32 = 0;
const STATUS_NEEDS_PERMISSION: i32 = 1;

const EVENT_PARTIAL: i32 = 0;
const EVENT_FINAL: i32 = 1;

type Callback = extern "C" fn(*mut c_void, i32, *const c_char);
type LevelCallback = extern "C" fn(*mut c_void, f32);

unsafe extern "C" {
    fn claudette_egui_speech_status(message: *mut *mut c_char) -> i32;
    fn claudette_egui_speech_prepare(message: *mut *mut c_char) -> i32;
    fn claudette_egui_speech_start(
        context: *mut c_void,
        callback: Callback,
        level: LevelCallback,
        message: *mut *mut c_char,
    ) -> i32;
    fn claudette_egui_speech_stop();
    fn claudette_egui_speech_free_string(pointer: *mut c_char);
}

/// Stateless: the Swift side owns the session. Constructing it touches
/// nothing.
pub struct PlatformEngine;

impl PlatformEngine {
    pub const fn new() -> Self {
        Self
    }
}

/// Take ownership of a `strdup`ed string from Swift.
pub(super) fn take(pointer: *mut c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: Swift hands over a NUL-terminated `strdup` copy we now own.
    let text = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: allocated by `strdup` in the bridge; freed exactly once here.
    unsafe { claudette_egui_speech_free_string(pointer) };
    text
}

pub(super) fn availability(code: i32, message: String) -> Availability {
    match code {
        STATUS_READY => Availability::Ready,
        STATUS_NEEDS_PERMISSION => Availability::NeedsPermission(message),
        _ => Availability::Unavailable(message),
    }
}

extern "C" fn on_event(context: *mut c_void, kind: i32, text: *const c_char) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the `Box<Sink>` leaked in `start`; Swift stops
    // calling after the terminal event, where it is reclaimed below.
    let sink = unsafe { &*(context as *const Sink) };
    let text = if text.is_null() {
        String::new()
    } else {
        // SAFETY: a NUL-terminated string valid for this call.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    };
    match kind {
        EVENT_PARTIAL => sink(EngineEvent::Partial(text)),
        EVENT_FINAL => sink(EngineEvent::Final(text)),
        _ => sink(EngineEvent::Error(text)),
    }
    if kind != EVENT_PARTIAL {
        // SAFETY: the terminal event; Swift never uses `context` again.
        drop(unsafe { Box::from_raw(context as *mut Sink) });
    }
}

extern "C" fn on_level(context: *mut c_void, level: f32) {
    if context.is_null() {
        return;
    }
    // SAFETY: the `Box<Sink>` leaked in `start`. Swift holds its session lock
    // for this call and makes none after the terminal event frees it.
    let sink = unsafe { &*(context as *const Sink) };
    sink(EngineEvent::Level(level));
}

impl SpeechEngine for PlatformEngine {
    fn availability(&self) -> Availability {
        let mut message = std::ptr::null_mut();
        // SAFETY: an out-pointer the bridge fills with an owned string.
        let code = unsafe { claudette_egui_speech_status(&mut message) };
        availability(code, take(message))
    }

    fn prepare(&self) -> Availability {
        let mut message = std::ptr::null_mut();
        // SAFETY: as above; may block on the permission prompts.
        let code = unsafe { claudette_egui_speech_prepare(&mut message) };
        availability(code, take(message))
    }

    fn start(&self, sink: Sink) -> Result<(), String> {
        let context = Box::into_raw(Box::new(sink)) as *mut c_void;
        let mut message = std::ptr::null_mut();
        // SAFETY: `context` stays valid until the terminal callback frees it;
        // on failure the bridge never calls back, so it is freed here.
        let code =
            unsafe { claudette_egui_speech_start(context, on_event, on_level, &mut message) };
        let message = take(message);
        if code == STATUS_READY {
            Ok(())
        } else {
            // SAFETY: the bridge refused the session and kept no reference.
            drop(unsafe { Box::from_raw(context as *mut Sink) });
            Err(message)
        }
    }

    fn stop(&self) {
        // SAFETY: no arguments; a no-op without an active session.
        unsafe { claudette_egui_speech_stop() };
    }
}
