#![cfg(target_os = "macos")]

use crate::cache::{
    is_self_app_identity, resolve_dictation_target, ActiveWindowObservationCache,
    CachedStaticPermissions, FrontmostWindowProbe,
};
use crate::media::{parse_media_conversion, MediaConversion};
use crate::traits::*;
use anyhow::Result;
use async_trait::async_trait;
use backtext_core::{ExtractionMethod, ScreenShareState};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::ffi::{c_char, c_void, CStr};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;

// ============================================================================
// In-Process macOS CoreFoundation / ApplicationServices / CoreGraphics FFI
// Critical: macOS TCC grants Accessibility (`Bedienungshilfen`) per main binary
// (`backtext.app` -> `backtext-desktop`), NOT to spawned helper CLIs.
// ============================================================================

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[repr(C)]
struct OpaqueCallbacks {
    _opaque: [u8; 64],
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: OpaqueCallbacks;
    static kCFTypeDictionaryValueCallBacks: OpaqueCallbacks;

    fn CFRelease(cf: *const c_void);
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> u8;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> *const c_void;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: *const c_void;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    fn AXUIElementCreateSystemWide() -> *const c_void;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> u8;
    fn CGRequestScreenCaptureAccess() -> u8;
    fn CGPreflightPostEventAccess() -> u8;
    fn CGRequestPostEventAccess() -> u8;
    fn CGEventSourceCreate(state_id: i32) -> *const c_void;
    fn CGEventSourceSecondsSinceLastEventType(state_id: i32, event_type: u32) -> f64;
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: u8,
    ) -> *const c_void;
    fn CGEventKeyboardSetUnicodeString(
        event: *const c_void,
        string_length: usize,
        unicode_string: *const u16,
    );
    fn CGEventSetFlags(event: *const c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *const c_void);
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[repr(C)]
struct DispatchQueueS {
    _private: [u8; 0],
}

extern "C" {
    fn pthread_main_np() -> std::ffi::c_int;
    static mut _dispatch_main_q: DispatchQueueS;
    fn dispatch_async_f(
        queue: *mut DispatchQueueS,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: i32 = 0;
const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: i32 = 1;
const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
const K_VK_ANSI_V: u16 = 9;
const K_VK_RETURN: u16 = 36;
const K_CG_INPUT_EVENT_TYPES: [u32; 6] = [
    1,  // kCGEventLeftMouseDown
    3,  // kCGEventRightMouseDown
    5,  // kCGEventMouseMoved
    10, // kCGEventKeyDown
    12, // kCGEventFlagsChanged
    22, // kCGEventScrollWheel
];

fn in_process_idle_seconds() -> u64 {
    let mut min_idle = f64::INFINITY;
    unsafe {
        for ev_type in K_CG_INPUT_EVENT_TYPES {
            let secs = CGEventSourceSecondsSinceLastEventType(
                K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE,
                ev_type,
            );
            if secs.is_finite() && secs >= 0.0 && secs < min_idle {
                min_idle = secs;
            }
        }
    }
    if !min_idle.is_finite() || min_idle > 86_400.0 {
        0
    } else {
        min_idle as u64
    }
}

fn in_process_screen_locked() -> bool {
    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            return false;
        }
        let key = cfstring_new("CGSSessionScreenIsLocked");
        let mut locked = false;
        if !key.is_null() {
            let val = CFDictionaryGetValue(dict, key);
            if !val.is_null() && CFGetTypeID(val) == CFBooleanGetTypeID() {
                locked = CFBooleanGetValue(val) != 0;
            }
            CFRelease(key);
        }
        CFRelease(dict);
        locked
    }
}

unsafe fn nsstring_to_rust(ns_str: *mut objc2::runtime::AnyObject) -> Option<String> {
    if ns_str.is_null() {
        return None;
    }
    let ptr: *const c_char = objc2::msg_send![ns_str, UTF8String];
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_string())
}

fn in_process_pasteboard_change_count() -> Option<i64> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let cls = objc2::runtime::AnyClass::get(c"NSPasteboard")?;
        let pb: *mut objc2::runtime::AnyObject = objc2::msg_send![cls, generalPasteboard];
        if pb.is_null() {
            return None;
        }
        let count: isize = objc2::msg_send![pb, changeCount];
        Some(count as i64)
    })
}

fn in_process_low_power_mode() -> bool {
    objc2::rc::autoreleasepool(|_| unsafe {
        let Some(cls) = objc2::runtime::AnyClass::get(c"NSProcessInfo") else {
            return false;
        };
        let info: *mut objc2::runtime::AnyObject = objc2::msg_send![cls, processInfo];
        if info.is_null() {
            return false;
        }
        let sel = objc2::sel!(isLowPowerModeEnabled);
        let responds: bool = objc2::msg_send![info, respondsToSelector: sel];
        if !responds {
            return false;
        }
        let enabled: bool = objc2::msg_send![info, isLowPowerModeEnabled];
        enabled
    })
}

fn in_process_frontmost_app_identity_on_main() -> Option<(i32, String, String)> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let ws_cls = objc2::runtime::AnyClass::get(c"NSWorkspace")?;
        let ws: *mut objc2::runtime::AnyObject = objc2::msg_send![ws_cls, sharedWorkspace];
        if ws.is_null() {
            return None;
        }
        let front_app: *mut objc2::runtime::AnyObject = objc2::msg_send![ws, frontmostApplication];
        if front_app.is_null() {
            return None;
        }
        let pid: i32 = objc2::msg_send![front_app, processIdentifier];
        let bid_obj: *mut objc2::runtime::AnyObject = objc2::msg_send![front_app, bundleIdentifier];
        let name_obj: *mut objc2::runtime::AnyObject = objc2::msg_send![front_app, localizedName];
        let bundle_id = nsstring_to_rust(bid_obj).unwrap_or_else(|| "unknown".to_string());
        let app_name = nsstring_to_rust(name_obj).unwrap_or_default();
        Some((pid, bundle_id, app_name))
    })
}

extern "C" fn frontmost_identity_main_trampoline(ctx: *mut c_void) {
    let tx = unsafe {
        *Box::from_raw(ctx.cast::<std::sync::mpsc::SyncSender<Option<(i32, String, String)>>>())
    };
    let _ = tx.send(in_process_frontmost_app_identity_on_main());
}

fn in_process_frontmost_app_identity() -> Option<(i32, String, String)> {
    if unsafe { pthread_main_np() } != 0 {
        return in_process_frontmost_app_identity_on_main();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<Option<(i32, String, String)>>(1);
    let ctx = Box::into_raw(Box::new(tx));
    unsafe {
        dispatch_async_f(
            std::ptr::addr_of_mut!(_dispatch_main_q),
            ctx.cast(),
            frontmost_identity_main_trampoline,
        );
    }
    rx.recv_timeout(Duration::from_millis(150)).ok().flatten()
}

fn in_process_restore_app_focus_on_main(target_pid: i32) -> bool {
    objc2::rc::autoreleasepool(|_| unsafe {
        let Some(ws_cls) = objc2::runtime::AnyClass::get(c"NSWorkspace") else {
            return false;
        };
        let ws: *mut objc2::runtime::AnyObject = objc2::msg_send![ws_cls, sharedWorkspace];
        if ws.is_null() {
            return false;
        }
        let front_app: *mut objc2::runtime::AnyObject = objc2::msg_send![ws, frontmostApplication];
        let front_pid: i32 = if !front_app.is_null() {
            objc2::msg_send![front_app, processIdentifier]
        } else {
            -1
        };
        if front_pid == target_pid {
            return false;
        }

        let Some(running_cls) = objc2::runtime::AnyClass::get(c"NSRunningApplication") else {
            return false;
        };
        let target_app: *mut objc2::runtime::AnyObject =
            objc2::msg_send![running_cls, runningApplicationWithProcessIdentifier: target_pid];
        if target_app.is_null() {
            return false;
        }
        let is_terminated: bool = objc2::msg_send![target_app, isTerminated];
        if is_terminated {
            return false;
        }

        // macOS 14+ Cooperative Activation: if backtext is currently active, explicitly yield
        // activation to the original target app before requesting activation.
        if front_pid == std::process::id() as i32 {
            if let Some(app_cls) = objc2::runtime::AnyClass::get(c"NSApplication") {
                let ns_app: *mut objc2::runtime::AnyObject =
                    objc2::msg_send![app_cls, sharedApplication];
                if !ns_app.is_null() {
                    let yield_sel = objc2::sel!(yieldActivationToApplication:);
                    let responds_yield: bool =
                        objc2::msg_send![ns_app, respondsToSelector: yield_sel];
                    if responds_yield {
                        let _: () =
                            objc2::msg_send![ns_app, yieldActivationToApplication: target_app];
                    }
                }
            }
        }

        // NSApplicationActivateIgnoringOtherApps = 1 << 1 (2)
        let activated: bool = objc2::msg_send![target_app, activateWithOptions: 2usize];
        activated
    })
}

extern "C" fn restore_focus_main_trampoline(ctx: *mut c_void) {
    let (target_pid, tx) =
        unsafe { *Box::from_raw(ctx.cast::<(i32, std::sync::mpsc::SyncSender<bool>)>()) };
    let ok = in_process_restore_app_focus_on_main(target_pid);
    let _ = tx.send(ok);
}

/// Restores macOS keyboard focus to `target_pid` ONLY if another application (e.g. backtext)
/// currently holds frontmost focus. Dispatches AppKit/NSApplication calls onto the main queue
/// when invoked from a worker thread. Returns `true` if focus was actively switched back, or
/// `false` if `target_pid` was already frontmost or is no longer running.
fn in_process_restore_app_focus(target_pid: i32) -> bool {
    if target_pid <= 0 || target_pid == std::process::id() as i32 {
        return false;
    }
    if unsafe { pthread_main_np() } != 0 {
        return in_process_restore_app_focus_on_main(target_pid);
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);
    let ctx = Box::into_raw(Box::new((target_pid, tx)));
    unsafe {
        dispatch_async_f(
            std::ptr::addr_of_mut!(_dispatch_main_q),
            ctx.cast(),
            restore_focus_main_trampoline,
        );
    }
    rx.recv_timeout(std::time::Duration::from_millis(150))
        .unwrap_or(false)
}

fn in_process_post_cmd_v() -> bool {
    unsafe {
        let src = CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE);
        let key_down = CGEventCreateKeyboardEvent(src, K_VK_ANSI_V, 1);
        let key_up = CGEventCreateKeyboardEvent(src, K_VK_ANSI_V, 0);
        let mut ok = false;
        if !key_down.is_null() && !key_up.is_null() {
            CGEventSetFlags(key_down, K_CG_EVENT_FLAG_MASK_COMMAND);
            CGEventSetFlags(key_up, K_CG_EVENT_FLAG_MASK_COMMAND);
            CGEventPost(K_CG_HID_EVENT_TAP, key_down);
            std::thread::sleep(std::time::Duration::from_millis(14));
            CGEventPost(K_CG_HID_EVENT_TAP, key_up);
            ok = true;
        }
        if !key_down.is_null() {
            CFRelease(key_down);
        }
        if !key_up.is_null() {
            CFRelease(key_up);
        }
        if !src.is_null() {
            CFRelease(src);
        }
        ok
    }
}

/// Clipboard-free fallback text insertion via CoreGraphics Unicode key events.
fn in_process_type_unicode(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    unsafe {
        let src = CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE);
        let mut posted_any = false;
        let parts: Vec<&str> = text.split('\n').collect();
        for (idx, part) in parts.iter().enumerate() {
            let utf16: Vec<u16> = part.encode_utf16().collect();
            for chunk in utf16.chunks(16) {
                let kd = CGEventCreateKeyboardEvent(src, 0, 1);
                let ku = CGEventCreateKeyboardEvent(src, 0, 0);
                if !kd.is_null() && !ku.is_null() {
                    CGEventSetFlags(kd, 0);
                    CGEventSetFlags(ku, 0);
                    CGEventKeyboardSetUnicodeString(kd, chunk.len(), chunk.as_ptr());
                    CGEventKeyboardSetUnicodeString(ku, chunk.len(), chunk.as_ptr());
                    CGEventPost(K_CG_HID_EVENT_TAP, kd);
                    CGEventPost(K_CG_HID_EVENT_TAP, ku);
                    posted_any = true;
                }
                if !kd.is_null() {
                    CFRelease(kd);
                }
                if !ku.is_null() {
                    CFRelease(ku);
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if idx + 1 < parts.len() {
                let rd = CGEventCreateKeyboardEvent(src, K_VK_RETURN, 1);
                let ru = CGEventCreateKeyboardEvent(src, K_VK_RETURN, 0);
                if !rd.is_null() && !ru.is_null() {
                    CGEventSetFlags(rd, 0);
                    CGEventSetFlags(ru, 0);
                    CGEventPost(K_CG_HID_EVENT_TAP, rd);
                    CGEventPost(K_CG_HID_EVENT_TAP, ru);
                    posted_any = true;
                }
                if !rd.is_null() {
                    CFRelease(rd);
                }
                if !ru.is_null() {
                    CFRelease(ru);
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        }
        if !src.is_null() {
            CFRelease(src);
        }
        posted_any
    }
}

fn in_process_ax_trusted_no_prompt_options() -> bool {
    unsafe {
        let key = kAXTrustedCheckOptionPrompt;
        let val = kCFBooleanFalse;
        if key.is_null() || val.is_null() {
            return false;
        }
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            &key as *const *const c_void,
            &val as *const *const c_void,
            1,
            std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks) as *const c_void,
            std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks) as *const c_void,
        );
        if dict.is_null() {
            return false;
        }
        let trusted = AXIsProcessTrustedWithOptions(dict) != 0;
        CFRelease(dict);
        trusted
    }
}

fn in_process_ax_live_probe() -> bool {
    unsafe {
        let system_wide = AXUIElementCreateSystemWide();
        if system_wide.is_null() {
            return false;
        }
        let attr = cfstring_new("AXFocusedApplication");
        if attr.is_null() {
            CFRelease(system_wide);
            return false;
        }
        let mut out: *const c_void = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(system_wide, attr, &mut out);
        CFRelease(attr);
        CFRelease(system_wide);
        let ok = err == 0 && !out.is_null();
        if !out.is_null() {
            CFRelease(out);
        }
        ok
    }
}

fn in_process_ax_trusted() -> bool {
    unsafe {
        AXIsProcessTrusted() != 0
            || in_process_ax_trusted_no_prompt_options()
            || CGPreflightPostEventAccess() != 0
            || in_process_ax_live_probe()
    }
}

fn in_process_request_ax_prompt_on_main() -> bool {
    unsafe {
        let _ = CGRequestPostEventAccess();
        let key = kAXTrustedCheckOptionPrompt;
        let val = kCFBooleanTrue;
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            &key as *const *const c_void,
            &val as *const *const c_void,
            1,
            std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks) as *const c_void,
            std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks) as *const c_void,
        );
        if dict.is_null() {
            return AXIsProcessTrusted() != 0;
        }
        let trusted = AXIsProcessTrustedWithOptions(dict) != 0;
        CFRelease(dict);
        trusted || in_process_ax_trusted()
    }
}

extern "C" fn request_ax_prompt_main_trampoline(ctx: *mut c_void) {
    let tx = unsafe { *Box::from_raw(ctx.cast::<std::sync::mpsc::SyncSender<bool>>()) };
    let ok = in_process_request_ax_prompt_on_main();
    let _ = tx.send(ok);
}

fn in_process_request_ax_prompt() -> bool {
    if unsafe { pthread_main_np() } != 0 {
        return in_process_request_ax_prompt_on_main();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);
    let ctx = Box::into_raw(Box::new(tx));
    unsafe {
        dispatch_async_f(
            std::ptr::addr_of_mut!(_dispatch_main_q),
            ctx.cast(),
            request_ax_prompt_main_trampoline,
        );
    }
    rx.recv_timeout(std::time::Duration::from_millis(250))
        .unwrap_or_else(|_| in_process_ax_trusted())
}

fn macos_product_version() -> (u32, u32) {
    static VERSION: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        let Ok(out) = std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
        else {
            return (0, 0);
        };
        if !out.status.success() {
            return (0, 0);
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        let mut parts = raw.trim().split('.');
        let major = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let minor = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        (major, minor)
    })
}

fn in_process_screen_capture_granted() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() != 0 }
}

unsafe fn cfstring_new(s: &str) -> *const c_void {
    CFStringCreateWithBytes(
        std::ptr::null(),
        s.as_ptr(),
        s.len() as isize,
        K_CF_STRING_ENCODING_UTF8,
        0,
    )
}

unsafe fn cfstring_to_rust(cf: *const c_void) -> Option<String> {
    if cf.is_null() || CFGetTypeID(cf) != CFStringGetTypeID() {
        return None;
    }
    let len = CFStringGetLength(cf);
    if len < 0 {
        return None;
    }
    let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
    if max_size <= 0 || max_size > 1_000_000 {
        return None;
    }
    let mut buf = vec![0u8; max_size as usize];
    if CFStringGetCString(
        cf,
        buf.as_mut_ptr() as *mut c_char,
        max_size,
        K_CF_STRING_ENCODING_UTF8,
    ) != 0
    {
        let cstr = CStr::from_ptr(buf.as_ptr() as *const c_char);
        return cstr.to_str().ok().map(|s| s.to_string());
    }
    None
}

unsafe fn ax_copy_string_attr(el: *const c_void, attr_name: &str) -> Option<String> {
    let key = cfstring_new(attr_name);
    if key.is_null() {
        return None;
    }
    let mut out: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, key, &mut out);
    CFRelease(key);
    if err != 0 || out.is_null() {
        return None;
    }
    let res = cfstring_to_rust(out);
    CFRelease(out);
    res
}

unsafe fn collect_ax_text_in_process(
    el: *const c_void,
    depth: usize,
    max_depth: usize,
    chunks: &mut Vec<String>,
    seen_chars: &mut usize,
    secure_detected: &mut bool,
) {
    if el.is_null() || depth > max_depth || *seen_chars > 3600 {
        return;
    }
    if let Some(role) = ax_copy_string_attr(el, "AXRole") {
        if role == "AXSecureTextField" {
            *secure_detected = true;
            return;
        }
    }
    for attr in ["AXValue", "AXTitle", "AXDescription"] {
        if let Some(txt) = ax_copy_string_attr(el, attr) {
            let trimmed = txt.trim();
            if trimmed.len() >= 2 && trimmed.len() <= 800 {
                if chunks.last().map(|s| s.as_str()) != Some(trimmed) {
                    *seen_chars += trimmed.len();
                    chunks.push(trimmed.to_string());
                }
            }
        }
    }

    let children_key = cfstring_new("AXChildren");
    if children_key.is_null() {
        return;
    }
    let mut children_ref: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, children_key, &mut children_ref);
    CFRelease(children_key);
    if err == 0 && !children_ref.is_null() {
        if CFGetTypeID(children_ref) == CFArrayGetTypeID() {
            let count = CFArrayGetCount(children_ref).min(30);
            for i in 0..count {
                if *seen_chars > 3600 {
                    break;
                }
                let child = CFArrayGetValueAtIndex(children_ref, i);
                collect_ax_text_in_process(
                    child,
                    depth + 1,
                    max_depth,
                    chunks,
                    seen_chars,
                    secure_detected,
                );
            }
        }
        CFRelease(children_ref);
    }
}

/// Reads the focused window title, visible AX text, and secure-field flag directly
/// inside the main `backtext-desktop` process so macOS TCC Accessibility grants always apply.
fn read_frontmost_ax_in_process(pid: i32) -> (String, String, bool) {
    if pid <= 0 || !in_process_ax_trusted() {
        return (String::new(), String::new(), false);
    }
    unsafe {
        let app_el = AXUIElementCreateApplication(pid);
        if app_el.is_null() {
            return (String::new(), String::new(), false);
        }
        let mut title = String::new();
        let mut chunks: Vec<String> = Vec::new();
        let mut seen_chars = 0usize;
        let mut secure_focused = false;

        let win_key = cfstring_new("AXFocusedWindow");
        if !win_key.is_null() {
            let mut win_ref: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(app_el, win_key, &mut win_ref) == 0
                && !win_ref.is_null()
            {
                title = ax_copy_string_attr(win_ref, "AXTitle").unwrap_or_default();
                collect_ax_text_in_process(
                    win_ref,
                    0,
                    5,
                    &mut chunks,
                    &mut seen_chars,
                    &mut secure_focused,
                );
                CFRelease(win_ref);
            }
            CFRelease(win_key);
        }

        let foc_key = cfstring_new("AXFocusedUIElement");
        if !foc_key.is_null() {
            let mut foc_ref: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(app_el, foc_key, &mut foc_ref) == 0
                && !foc_ref.is_null()
            {
                if ax_copy_string_attr(foc_ref, "AXRole").as_deref() == Some("AXSecureTextField") {
                    secure_focused = true;
                }
                CFRelease(foc_ref);
            }
            CFRelease(foc_key);
        }

        CFRelease(app_el);
        (title, chunks.join(" · "), secure_focused)
    }
}

/// Lightweight 2-attribute AX check (`AXFocusedWindow -> AXTitle` and `AXFocusedUIElement -> AXRole`)
/// used to detect window/tab switches or focused password fields without traversing the full AX tree.
fn read_frontmost_title_and_secure_fast(pid: i32) -> (String, bool) {
    if pid <= 0 || !in_process_ax_trusted() {
        return (String::new(), false);
    }
    unsafe {
        let app_el = AXUIElementCreateApplication(pid);
        if app_el.is_null() {
            return (String::new(), false);
        }
        let mut title = String::new();
        let mut secure_focused = false;

        let win_key = cfstring_new("AXFocusedWindow");
        if !win_key.is_null() {
            let mut win_ref: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(app_el, win_key, &mut win_ref) == 0
                && !win_ref.is_null()
            {
                title = ax_copy_string_attr(win_ref, "AXTitle").unwrap_or_default();
                CFRelease(win_ref);
            }
            CFRelease(win_key);
        }

        let foc_key = cfstring_new("AXFocusedUIElement");
        if !foc_key.is_null() {
            let mut foc_ref: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(app_el, foc_key, &mut foc_ref) == 0
                && !foc_ref.is_null()
            {
                let role = ax_copy_string_attr(foc_ref, "AXRole");
                if role.as_deref() == Some("AXSecureTextField")
                    || (role.as_deref() == Some("AXTextField")
                        && ax_copy_string_attr(foc_ref, "AXSubrole").as_deref()
                            == Some("AXSecureTextField"))
                {
                    secure_focused = true;
                }
                CFRelease(foc_ref);
            }
            CFRelease(foc_key);
        }

        CFRelease(app_el);
        (title, secure_focused)
    }
}

struct InProcessFocusedField {
    window_title: String,
    field_role: String,
    field_subrole: String,
    is_secure_field: bool,
    is_private_browsing: bool,
    value: Option<String>,
}

unsafe fn check_safari_private_toolbar_subtree_in_process(
    el: *const c_void,
    depth: usize,
    visited: &mut usize,
) -> bool {
    if el.is_null() || depth > 4 || *visited >= 60 {
        return false;
    }
    *visited += 1;
    for attr in ["AXTitle", "AXDescription", "AXValue", "AXHelp"] {
        if let Some(txt) = ax_copy_string_attr(el, attr) {
            let low = txt.to_lowercase();
            if low.contains("privates surfen") || low.contains("private browsing") {
                return true;
            }
        }
    }
    let children_key = cfstring_new("AXChildren");
    if children_key.is_null() {
        return false;
    }
    let mut children_ref: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, children_key, &mut children_ref);
    CFRelease(children_key);
    let mut found = false;
    if err == 0 && !children_ref.is_null() {
        if CFGetTypeID(children_ref) == CFArrayGetTypeID() {
            let count = CFArrayGetCount(children_ref).min(25);
            for i in 0..count {
                if *visited >= 60 {
                    break;
                }
                let child = CFArrayGetValueAtIndex(children_ref, i);
                if check_safari_private_toolbar_subtree_in_process(child, depth + 1, visited) {
                    found = true;
                    break;
                }
            }
        }
        CFRelease(children_ref);
    }
    found
}

unsafe fn find_safari_private_toolbar_in_process(
    el: *const c_void,
    depth: usize,
    visited: &mut usize,
) -> bool {
    if el.is_null() || depth > 3 || *visited >= 50 {
        return false;
    }
    *visited += 1;
    if ax_copy_string_attr(el, "AXRole").as_deref() == Some("AXToolbar") {
        let mut toolbar_visited = 0usize;
        return check_safari_private_toolbar_subtree_in_process(el, 0, &mut toolbar_visited);
    }
    let children_key = cfstring_new("AXChildren");
    if children_key.is_null() {
        return false;
    }
    let mut children_ref: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, children_key, &mut children_ref);
    CFRelease(children_key);
    let mut found = false;
    if err == 0 && !children_ref.is_null() {
        if CFGetTypeID(children_ref) == CFArrayGetTypeID() {
            let count = CFArrayGetCount(children_ref).min(20);
            for i in 0..count {
                if *visited >= 50 {
                    break;
                }
                let child = CFArrayGetValueAtIndex(children_ref, i);
                if find_safari_private_toolbar_in_process(child, depth + 1, visited) {
                    found = true;
                    break;
                }
            }
        }
        CFRelease(children_ref);
    }
    found
}

/// Lightweight in-process fallback when `backtext-desktop` holds macOS Accessibility TCC
/// trust directly while the spawned `backtext-macos-sensor` helper could not read AX attributes.
/// Strictly fail-closed: never reads `AXValue` when the focused element is `AXSecureTextField`
/// or when the window is in Private Browsing mode.
fn read_focused_field_in_process(pid: i32, bundle_id: &str) -> Option<InProcessFocusedField> {
    if pid <= 0 || !in_process_ax_trusted() {
        return None;
    }
    unsafe {
        let app_el = AXUIElementCreateApplication(pid);
        if app_el.is_null() {
            return None;
        }
        let mut window_title = String::new();
        let mut is_private_browsing = false;
        let is_safari = bundle_id.to_lowercase().contains("com.apple.safari");

        let mut win_ref: *const c_void = std::ptr::null();
        let win_key = cfstring_new("AXFocusedWindow");
        if !win_key.is_null() {
            if AXUIElementCopyAttributeValue(app_el, win_key, &mut win_ref) != 0 {
                win_ref = std::ptr::null();
            }
            CFRelease(win_key);
        }
        if win_ref.is_null() {
            let main_win_key = cfstring_new("AXMainWindow");
            if !main_win_key.is_null() {
                if AXUIElementCopyAttributeValue(app_el, main_win_key, &mut win_ref) != 0 {
                    win_ref = std::ptr::null();
                }
                CFRelease(main_win_key);
            }
        }
        if !win_ref.is_null() {
            window_title = ax_copy_string_attr(win_ref, "AXTitle").unwrap_or_default();
            is_private_browsing = title_indicates_private_browsing(bundle_id, &window_title);
            if !is_private_browsing && is_safari {
                let mut scanned = 0usize;
                is_private_browsing =
                    find_safari_private_toolbar_in_process(win_ref, 0, &mut scanned);
            }
            CFRelease(win_ref);
        }

        let mut field_role = String::new();
        let mut field_subrole = String::new();
        let mut is_secure_field = false;
        let mut value: Option<String> = None;

        let foc_key = cfstring_new("AXFocusedUIElement");
        if !foc_key.is_null() {
            let mut foc_ref: *const c_void = std::ptr::null();
            if AXUIElementCopyAttributeValue(app_el, foc_key, &mut foc_ref) == 0
                && !foc_ref.is_null()
            {
                field_role = ax_copy_string_attr(foc_ref, "AXRole").unwrap_or_default();
                field_subrole = ax_copy_string_attr(foc_ref, "AXSubrole").unwrap_or_default();
                is_secure_field = is_secure_ax_field(&field_role, &field_subrole);
                if !is_secure_field && !is_private_browsing {
                    value = ax_copy_string_attr(foc_ref, "AXValue");
                }
                CFRelease(foc_ref);
            }
            CFRelease(foc_key);
        }

        CFRelease(app_el);
        if field_role.is_empty()
            && window_title.is_empty()
            && !is_secure_field
            && !is_private_browsing
        {
            return None;
        }
        Some(InProcessFocusedField {
            window_title,
            field_role,
            field_subrole,
            is_secure_field,
            is_private_browsing,
            value,
        })
    }
}

#[repr(C)]
struct AudioObjectPropertyAddress {
    m_selector: u32,
    m_scope: u32,
    m_element: u32,
}

#[repr(C)]
struct AudioBufferC {
    m_number_channels: u32,
    _m_data_byte_size: u32,
    _m_data: *mut c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct AudioBufferListHeader {
    m_number_buffers: u32,
    m_first_buffer: AudioBufferC,
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        in_object_id: u32,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        in_object_id: u32,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> i32;
}

const K_AUDIO_OBJECT_SYSTEM_OBJECT: u32 = 1;
const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: u32 = u32::from_be_bytes(*b"dIn ");
const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = u32::from_be_bytes(*b"dev#");
const K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION: u32 = u32::from_be_bytes(*b"slay");
const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING_SOMEWHERE: u32 = u32::from_be_bytes(*b"gone");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_DEVICE_PROPERTY_SCOPE_INPUT: u32 = u32::from_be_bytes(*b"inpt");
const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

fn is_macos_audio_device_running(device_id: u32) -> bool {
    if device_id == 0 {
        return false;
    }
    unsafe {
        let mut is_running: u32 = 0;
        let mut run_size = std::mem::size_of::<u32>() as u32;
        let addr_run = AudioObjectPropertyAddress {
            m_selector: K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING_SOMEWHERE,
            m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let run_status = AudioObjectGetPropertyData(
            device_id,
            &addr_run,
            0,
            std::ptr::null(),
            &mut run_size,
            (&mut is_running as *mut u32).cast(),
        );
        run_status == 0 && is_running != 0
    }
}

fn is_macos_default_mic_running() -> bool {
    unsafe {
        let mut device_id: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let addr_dev = AudioObjectPropertyAddress {
            m_selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
            m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let status = AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr_dev,
            0,
            std::ptr::null(),
            &mut size,
            (&mut device_id as *mut u32).cast(),
        );
        if status != 0 || device_id == 0 {
            return false;
        }
        is_macos_audio_device_running(device_id)
    }
}

fn macos_device_has_input_channels(device_id: u32) -> bool {
    if device_id == 0 {
        return false;
    }
    unsafe {
        let addr = AudioObjectPropertyAddress {
            m_selector: K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
            m_scope: K_AUDIO_DEVICE_PROPERTY_SCOPE_INPUT,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut data_size: u32 = 0;
        let size_status =
            AudioObjectGetPropertyDataSize(device_id, &addr, 0, std::ptr::null(), &mut data_size);
        let header_size = std::mem::size_of::<AudioBufferListHeader>() as u32;
        if size_status != 0 || data_size < header_size {
            return false;
        }
        let words = (data_size as usize).div_ceil(std::mem::size_of::<u64>());
        let mut aligned_buf = vec![0u64; words];
        let mut read_size = data_size;
        let read_status = AudioObjectGetPropertyData(
            device_id,
            &addr,
            0,
            std::ptr::null(),
            &mut read_size,
            aligned_buf.as_mut_ptr().cast(),
        );
        if read_status != 0 || (read_size as usize) < std::mem::size_of::<AudioBufferListHeader>() {
            return false;
        }
        let base_ptr = aligned_buf.as_ptr().cast::<u8>();
        let header = &*base_ptr.cast::<AudioBufferListHeader>();
        let buffers_offset = std::mem::offset_of!(AudioBufferListHeader, m_first_buffer);
        let max_fit = (read_size as usize).saturating_sub(buffers_offset)
            / std::mem::size_of::<AudioBufferC>();
        let count = (header.m_number_buffers as usize).min(max_fit);
        let first_ptr = base_ptr.add(buffers_offset).cast::<AudioBufferC>();
        for i in 0..count {
            if (*first_ptr.add(i)).m_number_channels > 0 {
                return true;
            }
        }
        false
    }
}

fn is_any_macos_input_device_running() -> bool {
    if is_macos_default_mic_running() {
        return true;
    }
    unsafe {
        let addr = AudioObjectPropertyAddress {
            m_selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
            m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut data_size: u32 = 0;
        let size_status = AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut data_size,
        );
        if size_status != 0 || data_size == 0 {
            return false;
        }
        let count = (data_size as usize) / std::mem::size_of::<u32>();
        let mut devices = vec![0u32; count];
        let status = AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut data_size,
            devices.as_mut_ptr().cast(),
        );
        if status != 0 {
            return false;
        }
        let returned = (data_size as usize) / std::mem::size_of::<u32>();
        for &dev in devices.iter().take(returned) {
            if dev != 0
                && macos_device_has_input_channels(dev)
                && is_macos_audio_device_running(dev)
            {
                return true;
            }
        }
        false
    }
}

struct WarmDictationWorker {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl WarmDictationWorker {
    async fn spawn(bin: &PathBuf) -> Result<Self> {
        let mut child = Command::new(bin)
            .args(["dictation-daemon"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to open dictation-daemon stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to open dictation-daemon stdout"))?;
        let mut lines = BufReader::new(stdout).lines();

        // Wait briefly for `{"type":"daemon_ready"}`
        let ready = tokio::time::timeout(std::time::Duration::from_millis(2200), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                    if v["type"].as_str() == Some("daemon_ready") {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap_or(false);

        if !ready {
            let _ = child.kill().await;
            anyhow::bail!("dictation-daemon did not report daemon_ready in time");
        }

        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

const PERMISSIONS_CACHE_TTL: Duration = Duration::from_secs(300);
const LOW_POWER_CACHE_TTL: Duration = Duration::from_secs(15);
const ACTIVE_WINDOW_STEADY_REFRESH: Duration = Duration::from_secs(16);
const ACTIVE_WINDOW_LOW_POWER_REFRESH: Duration = Duration::from_secs(24);
const ACTIVE_WINDOW_IDLE_REUSE_SECS: u64 = 8;

pub struct MacOsPlatformSensors {
    sensor_bin: Option<PathBuf>,
    dictation_worker: Arc<AsyncMutex<Option<WarmDictationWorker>>>,
    ocr_custom_words: Arc<parking_lot::Mutex<Vec<String>>>,
    static_perms_cache: Arc<parking_lot::Mutex<Option<CachedStaticPermissions>>>,
    last_pasteboard_change_count: Arc<AtomicI64>,
    active_window_cache: Arc<parking_lot::Mutex<Option<ActiveWindowObservationCache>>>,
    low_power_cache: Arc<parking_lot::Mutex<Option<(Instant, bool)>>>,
}

impl Default for MacOsPlatformSensors {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOsPlatformSensors {
    pub fn new() -> Self {
        let sensor_bin = Self::locate_sensor_binary();
        Self {
            sensor_bin,
            dictation_worker: Arc::new(AsyncMutex::new(None)),
            ocr_custom_words: Arc::new(parking_lot::Mutex::new(Vec::new())),
            static_perms_cache: Arc::new(parking_lot::Mutex::new(None)),
            last_pasteboard_change_count: Arc::new(AtomicI64::new(i64::MIN)),
            active_window_cache: Arc::new(parking_lot::Mutex::new(None)),
            low_power_cache: Arc::new(parking_lot::Mutex::new(None)),
        }
    }

    fn custom_words_csv(&self) -> Option<String> {
        let guard = self.ocr_custom_words.lock();
        if guard.is_empty() {
            return None;
        }
        let cleaned: Vec<String> = guard
            .iter()
            .map(|w| w.trim().replace('\n', " "))
            .filter(|w| w.chars().count() >= 2 && !w.contains(','))
            .take(64)
            .collect();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned.join(","))
        }
    }

    fn locate_sensor_binary() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("backtext-macos-sensor"));
            }
        }
        candidates.push(PathBuf::from(
            "/Applications/backtext.app/Contents/MacOS/backtext-macos-sensor",
        ));
        candidates.push(PathBuf::from("macos-sensor/backtext-macos-sensor"));
        candidates.into_iter().find(|p| p.exists())
    }

    async fn run_sensor_json(&self, args: &[&str]) -> Option<serde_json::Value> {
        let bin = self.sensor_bin.as_ref()?;
        let subcmd = args.first().copied().unwrap_or("unknown");
        let timeout_secs = match subcmd {
            "record-dual-audio" | "record-mic" => 45,
            "capture-window-ocr" => 15,
            _ => 12,
        };
        let out = match tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs),
            Command::new(bin).args(args).kill_on_drop(true).output(),
        )
        .await
        {
            Ok(Ok(o)) => o,
            Ok(Err(err)) => {
                tracing::warn!("backtext-macos-sensor `{subcmd}` spawn failed: {err}");
                return None;
            }
            Err(_) => {
                tracing::warn!("backtext-macos-sensor `{subcmd}` timed out after {timeout_secs}s");
                return None;
            }
        };
        if !out.status.success() {
            let stderr_snippet: String = String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(240)
                .collect();
            tracing::warn!(
                "backtext-macos-sensor `{subcmd}` exited with {:?}: {stderr_snippet}",
                out.status.code()
            );
            return None;
        }
        match serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            Ok(v) => Some(v),
            Err(err) => {
                tracing::warn!("backtext-macos-sensor `{subcmd}` emitted invalid JSON: {err}");
                None
            }
        }
    }
    async fn check_permissions_internal(&self, force_fresh: bool) -> PermissionStatus {
        // Always trust in-process `AXIsProcessTrusted()`, `CGPreflightScreenCaptureAccess()`,
        // CoreGraphics idle-time, and session screen-lock queries (zero subprocesses, <0.1ms).
        let ax_in_proc = in_process_ax_trusted();
        let sck_in_proc = in_process_screen_capture_granted();
        let idle_in_proc = in_process_idle_seconds();
        let locked_in_proc = in_process_screen_locked();

        if !force_fresh {
            if let Some(cached) = self.static_perms_cache.lock().clone() {
                if cached.is_fresh(Instant::now(), PERMISSIONS_CACHE_TTL) {
                    return cached.combine(
                        "macos",
                        sck_in_proc,
                        ax_in_proc,
                        idle_in_proc,
                        locked_in_proc,
                    );
                }
            }
        }

        if let Some(v) = self.run_sensor_json(&["permissions"]).await {
            let mic = v["microphone_granted"].as_bool().unwrap_or(false);
            let cal = v["calendar_granted"].as_bool().unwrap_or(false);
            *self.static_perms_cache.lock() = Some(CachedStaticPermissions {
                microphone_granted: mic,
                calendar_granted: cal,
                refreshed_at: Instant::now(),
            });
            return PermissionStatus {
                platform: "macos".into(),
                screen_capture_granted: sck_in_proc
                    || v["screen_capture_granted"].as_bool().unwrap_or(false),
                microphone_granted: mic,
                accessibility_granted: ax_in_proc
                    || v["accessibility_granted"].as_bool().unwrap_or(false),
                calendar_granted: cal,
                idle_seconds: v["idle_seconds"].as_u64().unwrap_or(idle_in_proc),
                screen_locked: v["screen_locked"].as_bool().unwrap_or(locked_in_proc),
            };
        }
        PermissionStatus {
            platform: "macos".into(),
            screen_capture_granted: sck_in_proc,
            microphone_granted: true,
            accessibility_granted: ax_in_proc,
            calendar_granted: false,
            idle_seconds: idle_in_proc,
            screen_locked: locked_in_proc,
        }
    }
}

#[async_trait]
impl PlatformSensors for MacOsPlatformSensors {
    async fn check_permissions(&self) -> PermissionStatus {
        self.check_permissions_internal(false).await
    }

    async fn check_permissions_fresh(&self) -> PermissionStatus {
        self.check_permissions_internal(true).await
    }

    fn is_low_power_mode(&self) -> bool {
        let now = Instant::now();
        {
            let guard = self.low_power_cache.lock();
            if let Some((checked_at, enabled)) = *guard {
                if now.saturating_duration_since(checked_at) < LOW_POWER_CACHE_TTL {
                    return enabled;
                }
            }
        }
        let enabled = in_process_low_power_mode();
        *self.low_power_cache.lock() = Some((now, enabled));
        enabled
    }

    async fn request_permission(&self, kind: &str) -> Result<PermissionStatus> {
        *self.static_perms_cache.lock() = None;
        match kind {
            "accessibility" => {
                // Trigger TCC prompt directly from `backtext-desktop` (so `backtext.app` is registered)
                let _ = in_process_request_ax_prompt();
                let _ = self.open_permission_settings("accessibility").await;
            }
            "screen" => {
                unsafe {
                    let _ = CGRequestScreenCaptureAccess();
                }
                let _ = self.open_permission_settings("screen").await;
            }
            _ => {
                let _ = self.run_sensor_json(&["request-permission", kind]).await;
            }
        }
        Ok(self.check_permissions_fresh().await)
    }

    async fn open_permission_settings(&self, kind: &str) -> Result<()> {
        let pane = match kind {
            "screen" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            "microphone" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            "accessibility" => {
                if macos_product_version() >= (27, 3) {
                    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension"
                } else {
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                }
            }
            "calendar" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
            }
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        };
        if !pane.starts_with("x-apple.systempreferences:") {
            anyhow::bail!("Refusing to open non-System-Settings URI");
        }
        let status = Command::new("/usr/bin/open")
            .arg(pane)
            .kill_on_drop(true)
            .status()
            .await;
        if kind == "accessibility"
            && !status.map(|s| s.success()).unwrap_or(false)
            && pane != "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension"
        {
            let _ = Command::new("/usr/bin/open")
                .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension")
                .kill_on_drop(true)
                .status()
                .await;
        }
        Ok(())
    }

    async fn observe_active_window(&self) -> Result<ActiveWindowObservation> {
        // Fast in-process frontmost identity & lightweight 2-attribute AX check:
        // - Skips spawning `backtext-macos-sensor active-window` completely when backtext itself is focused
        // - Reuses the cached observation in steady state (same pid + bundle + title, non-secure focus)
        //   without waking the Swift runtime, traversing 550 AX nodes, or running AppleScript every 4s.
        let low_power = self.is_low_power_mode();
        let precheck = tokio::task::spawn_blocking(|| {
            let (pid, bid, app_name) = in_process_frontmost_app_identity()?;
            if is_self_app_identity(&bid, &app_name) {
                return Some((pid, bid, app_name, String::new(), false, 0u64, true));
            }
            let (quick_title, secure_focused) = read_frontmost_title_and_secure_fast(pid);
            let idle_secs = in_process_idle_seconds();
            Some((
                pid,
                bid,
                app_name,
                quick_title,
                secure_focused,
                idle_secs,
                false,
            ))
        })
        .await
        .ok()
        .flatten();

        if let Some((pid, bid, app_name, quick_title, secure_focused, idle_secs, is_self)) =
            precheck
        {
            if is_self {
                return Ok(ActiveWindowObservation {
                    window_id: pid.max(1) as u32,
                    app_bundle_id: bid,
                    app_name,
                    window_title: String::new(),
                    browser_url: None,
                    visible_text: String::new(),
                    extraction_method: ExtractionMethod::Accessibility,
                    dhash_u64: 0,
                    is_private_browsing: false,
                    is_secure_field_focused: false,
                    detected_screen_share_presenter: None,
                    detected_active_speaker_tile: None,
                });
            }
            if !secure_focused {
                let refresh_interval = if low_power {
                    ACTIVE_WINDOW_LOW_POWER_REFRESH
                } else {
                    ACTIVE_WINDOW_STEADY_REFRESH
                };
                let guard = self.active_window_cache.lock();
                if let Some(ref cached) = *guard {
                    if !cached.observation.is_secure_field_focused
                        && !cached.observation.is_private_browsing
                        && cached.should_reuse(
                            &FrontmostWindowProbe {
                                now: Instant::now(),
                                pid,
                                bundle_id: &bid,
                                quick_title: &quick_title,
                                idle_seconds: idle_secs,
                            },
                            refresh_interval,
                            ACTIVE_WINDOW_IDLE_REUSE_SECS,
                        )
                    {
                        return Ok(cached.observation.clone());
                    }
                }
            }
        }

        if let Some(v) = self.run_sensor_json(&["active-window"]).await {
            let pid = v["window_id"].as_u64().unwrap_or(0) as i32;
            let app_bundle_id = v["app_bundle_id"].as_str().unwrap_or("unknown").to_string();
            let app_name = v["app_name"].as_str().unwrap_or("macOS App").to_string();
            let mut window_title = v["window_title"].as_str().unwrap_or("").to_string();
            let browser_url = v["browser_url"].as_str().map(|s| s.to_string());
            let mut visible_text = v["visible_text"].as_str().unwrap_or("").to_string();
            let mut is_private_browsing = v["is_private_browsing"].as_bool().unwrap_or(false);
            let mut is_secure_field_focused =
                v["is_secure_field_focused"].as_bool().unwrap_or(false);
            let mut detected_screen_share_presenter = v["detected_screen_share_presenter"]
                .as_str()
                .map(|s| s.to_string());
            let mut detected_active_speaker_tile = v["detected_active_speaker_tile"]
                .as_str()
                .map(|s| s.to_string());

            // Enrich directly in-process via AXUIElement when main app holds Accessibility TCC grant
            if (window_title.is_empty() || visible_text.len() < 24) && in_process_ax_trusted() {
                let (ax_title, ax_text, ax_secure) =
                    tokio::task::spawn_blocking(move || read_frontmost_ax_in_process(pid))
                        .await
                        .unwrap_or_default();
                if !ax_title.is_empty() {
                    window_title = ax_title;
                }
                if ax_secure {
                    is_secure_field_focused = true;
                }
                let low_title = window_title.to_lowercase();
                if low_title.contains("private")
                    || low_title.contains("inkognito")
                    || low_title.contains("incognito")
                    || low_title.contains("privat")
                {
                    is_private_browsing = true;
                }
                if !is_secure_field_focused && !is_private_browsing && !ax_text.is_empty() {
                    if low_title.contains("zoom")
                        || low_title.contains("meet")
                        || low_title.contains("teams")
                    {
                        for chunk in ax_text.split(" · ") {
                            let low_c = chunk.to_lowercase();
                            if detected_screen_share_presenter.is_none()
                                && (low_c.contains("is presenting")
                                    || low_c.contains("präsentiert"))
                            {
                                detected_screen_share_presenter = Some(chunk.trim().to_string());
                            } else if detected_active_speaker_tile.is_none()
                                && (low_c.contains("speaking:") || low_c.contains("spricht"))
                            {
                                detected_active_speaker_tile = Some(
                                    chunk
                                        .replace("Speaking:", "")
                                        .replace("spricht", "")
                                        .trim()
                                        .to_string(),
                                );
                            }
                        }
                    }
                    visible_text = ax_text;
                }
            }

            if is_secure_field_focused || is_private_browsing {
                visible_text.clear();
            } else if visible_text.is_empty() && !window_title.is_empty() {
                visible_text = format!("{app_name} — {window_title}");
            }

            let digest = Sha256::digest(
                format!("{app_bundle_id}:{window_title}:{browser_url:?}:{visible_text}").as_bytes(),
            );
            let dhash_u64 = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));

            let obs = ActiveWindowObservation {
                window_id: pid.max(1) as u32,
                app_bundle_id: app_bundle_id.clone(),
                app_name,
                window_title: window_title.clone(),
                browser_url,
                visible_text,
                extraction_method: ExtractionMethod::Accessibility,
                dhash_u64,
                is_private_browsing,
                is_secure_field_focused,
                detected_screen_share_presenter,
                detected_active_speaker_tile,
            };
            if !obs.is_secure_field_focused && !obs.is_private_browsing {
                *self.active_window_cache.lock() = Some(ActiveWindowObservationCache {
                    pid,
                    bundle_id: app_bundle_id,
                    window_title,
                    observation: obs.clone(),
                    captured_at: Instant::now(),
                });
            } else {
                *self.active_window_cache.lock() = None;
            }
            return Ok(obs);
        }

        // Lightweight JXA fallback if compiled Swift helper isn't beside binary
        let jxa = r#"
ObjC.import('AppKit');
const ws = $.NSWorkspace.sharedWorkspace;
const front = ws.frontmostApplication;
const bundleId = front ? ObjC.unwrap(front.bundleIdentifier) || '' : '';
const appName = front ? ObjC.unwrap(front.localizedName) || '' : '';
const pid = front ? front.processIdentifier : 0;
JSON.stringify({ bundleId, appName, pid, winTitle: appName });
"#;
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            Command::new("/usr/bin/osascript")
                .args(["-l", "JavaScript", "-e", jxa])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("JXA frontmost app query timed out"))??;
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        let app_bundle_id = parsed["bundleId"].as_str().unwrap_or("unknown").to_string();
        let app_name = parsed["appName"]
            .as_str()
            .unwrap_or("macOS App")
            .to_string();
        let pid = parsed["pid"].as_i64().unwrap_or(0) as i32;
        let (ax_title, ax_text, ax_secure) =
            tokio::task::spawn_blocking(move || read_frontmost_ax_in_process(pid))
                .await
                .unwrap_or_default();
        let window_title = if !ax_title.is_empty() {
            ax_title
        } else {
            parsed["winTitle"].as_str().unwrap_or("").to_string()
        };
        let visible_text = if ax_secure {
            String::new()
        } else if !ax_text.is_empty() {
            ax_text
        } else {
            format!("{app_name} — {window_title}")
        };
        let digest = Sha256::digest(format!("{app_bundle_id}:{window_title}").as_bytes());
        let dhash_u64 = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));

        Ok(ActiveWindowObservation {
            window_id: pid.max(1) as u32,
            app_bundle_id,
            app_name,
            window_title,
            browser_url: None,
            visible_text,
            extraction_method: ExtractionMethod::Accessibility,
            dhash_u64,
            is_private_browsing: false,
            is_secure_field_focused: ax_secure,
            detected_screen_share_presenter: None,
            detected_active_speaker_tile: None,
        })
    }

    async fn capture_window_screenshot_ocr(
        &self,
        include_image: bool,
    ) -> Result<WindowScreenshotOcr> {
        let mut args: Vec<String> = vec!["capture-window-ocr".into()];
        if include_image {
            args.push("--image".into());
        }
        if let Some(csv) = self.custom_words_csv() {
            args.push("--custom-words".into());
            args.push(csv);
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Some(v) = self.run_sensor_json(&arg_refs).await {
            let ok = v["ok"].as_bool().unwrap_or(false);
            if !ok {
                if let Some(err) = v["error"].as_str().filter(|s| !s.is_empty()) {
                    tracing::warn!("capture-window-ocr failed: {err}");
                }
            }
            let dhash_hex = v["dhash_hex"]
                .as_str()
                .unwrap_or("0000000000000000")
                .to_string();
            let dhash_u64 = v["dhash_u64"]
                .as_u64()
                .or_else(|| u64::from_str_radix(dhash_hex.trim(), 16).ok())
                .unwrap_or(0);
            return Ok(WindowScreenshotOcr {
                ok,
                dhash_u64,
                dhash_hex,
                ocr_text: v["ocr_text"].as_str().unwrap_or("").to_string(),
                image_data_url: v["image_data_url"].as_str().map(|s| s.to_string()),
                app_name: v["app_name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                window_title: v["window_title"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                share_mode: v["share_mode"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                presenter_hint: v["presenter_hint"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
            });
        }
        Ok(WindowScreenshotOcr {
            ok: false,
            dhash_u64: 0,
            dhash_hex: "0000000000000000".into(),
            ocr_text: String::new(),
            image_data_url: None,
            app_name: None,
            window_title: None,
            share_mode: None,
            presenter_hint: None,
        })
    }

    async fn capture_meeting_screenshot_ocr(
        &self,
        include_image: bool,
        preferred_app: Option<&str>,
        allow_fallback: bool,
    ) -> Result<WindowScreenshotOcr> {
        self.capture_meeting_screenshot_ocr_with_dhash(
            include_image,
            preferred_app,
            allow_fallback,
            None,
        )
        .await
    }

    async fn capture_meeting_screenshot_ocr_with_dhash(
        &self,
        include_image: bool,
        preferred_app: Option<&str>,
        allow_fallback: bool,
        last_dhash: Option<u64>,
    ) -> Result<WindowScreenshotOcr> {
        let mut args: Vec<String> = vec!["capture-window-ocr".into(), "--meeting".into()];
        if include_image {
            args.push("--image".into());
        }
        if allow_fallback {
            args.push("--allow-fallback".into());
        } else if let Some(h) = last_dhash.filter(|&v| v != 0) {
            args.push("--last-dhash".into());
            args.push(format!("{h:016x}"));
        }
        if let Some(app) = preferred_app.filter(|s| !s.trim().is_empty()) {
            args.push("--preferred-app".into());
            args.push(app.to_string());
        }
        if let Some(csv) = self.custom_words_csv() {
            args.push("--custom-words".into());
            args.push(csv);
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Some(v) = self.run_sensor_json(&arg_refs).await {
            let ok = v["ok"].as_bool().unwrap_or(false);
            if !ok {
                if let Some(err) = v["error"].as_str().filter(|s| !s.is_empty()) {
                    if err == "no_active_screenshare" || err == "unchanged_frame" {
                        tracing::debug!("capture-window-ocr --meeting skipped: {err}");
                    } else {
                        tracing::warn!("capture-window-ocr --meeting failed: {err}");
                    }
                }
            }
            let dhash_hex = v["dhash_hex"]
                .as_str()
                .unwrap_or("0000000000000000")
                .to_string();
            let dhash_u64 = v["dhash_u64"]
                .as_u64()
                .or_else(|| u64::from_str_radix(dhash_hex.trim(), 16).ok())
                .unwrap_or(0);
            return Ok(WindowScreenshotOcr {
                ok,
                dhash_u64,
                dhash_hex,
                ocr_text: v["ocr_text"].as_str().unwrap_or("").to_string(),
                image_data_url: v["image_data_url"].as_str().map(|s| s.to_string()),
                app_name: v["app_name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                window_title: v["window_title"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                share_mode: v["share_mode"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                presenter_hint: v["presenter_hint"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
            });
        }
        Ok(WindowScreenshotOcr {
            ok: false,
            dhash_u64: 0,
            dhash_hex: "0000000000000000".into(),
            ocr_text: String::new(),
            image_data_url: None,
            app_name: None,
            window_title: None,
            share_mode: None,
            presenter_hint: None,
        })
    }

    fn set_ocr_custom_words(&self, words: Vec<String>) {
        *self.ocr_custom_words.lock() = words;
    }

    async fn observe_audio_environment(&self) -> Result<AudioEnvironmentSignal> {
        // Fast in-process CoreAudio gate on macOS 14.2+: if NO audio input device is active
        // anywhere on the system, no external app can hold a microphone — return immediately
        // (<0.05ms, zero Swift subprocesses, zero CGWindowList/osascript work).
        if macos_product_version() >= (14, 2) && !is_any_macos_input_device_running() {
            return Ok(AudioEnvironmentSignal {
                microphone_in_use: false,
                system_audio_active: false,
                has_call_controls_ui: false,
                detected_meeting_app: None,
                detected_meeting_title: None,
            });
        }

        if let Some(v) = self.run_sensor_json(&["audio-env"]).await {
            // IMPORTANT: Trust `audio-env`'s per-process CoreAudio external-mic check directly!
            // Never OR with `is_macos_default_mic_running()` here, because backtext's own
            // `stream-dual-audio` recorder keeps the default mic running for the entire meeting,
            // which would otherwise permanently block automatic meeting-end detection.
            let mic_active = v["microphone_in_use"].as_bool().unwrap_or(false);
            let detected_meeting_app = v["detected_meeting_app"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let detected_meeting_title = v["detected_meeting_title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let has_call_controls_ui = v["has_call_controls_ui"]
                .as_bool()
                .unwrap_or(detected_meeting_app.is_some());
            let system_audio_active = v["system_audio_active"]
                .as_bool()
                .unwrap_or(mic_active && detected_meeting_app.is_some());
            return Ok(AudioEnvironmentSignal {
                microphone_in_use: mic_active,
                system_audio_active,
                has_call_controls_ui,
                detected_meeting_app,
                detected_meeting_title,
            });
        }

        let mic_active = is_macos_default_mic_running();
        let win = self.observe_active_window().await.ok();
        let mut meeting_app = None;
        let mut meeting_title = None;
        if let Some(ref w) = win {
            let low = format!(
                "{} {} {} {:?}",
                w.app_bundle_id, w.app_name, w.window_title, w.browser_url
            )
            .to_lowercase();
            if low.contains("zoom.us")
                || low.contains("us.zoom.xos")
                || low.contains("zoom workplace")
            {
                meeting_app = Some("Zoom".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("meet.google.com") || low.contains("google meet") {
                meeting_app = Some("Google Meet".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("teams.microsoft")
                || low.contains("teams.live")
                || low.contains("teams.cloud.microsoft")
                || low.contains("com.microsoft.teams")
                || low.contains("microsoft teams")
            {
                meeting_app = Some("Microsoft Teams".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("slack") && low.contains("huddle") {
                meeting_app = Some("Slack Huddle".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("facetime") {
                meeting_app = Some("FaceTime".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("webex") {
                meeting_app = Some("Cisco Webex".into());
                meeting_title = Some(w.window_title.clone());
            } else if low.contains("whereby.com") || low.contains("meet.jit.si") {
                meeting_app = Some("Browser Meeting".into());
                meeting_title = Some(w.window_title.clone());
            }
        }
        Ok(AudioEnvironmentSignal {
            microphone_in_use: mic_active,
            system_audio_active: mic_active && meeting_app.is_some(),
            has_call_controls_ui: meeting_app.is_some(),
            detected_meeting_app: meeting_app,
            detected_meeting_title: meeting_title,
        })
    }

    async fn record_dual_audio_chunk(
        &self,
        out_dir: &str,
        duration_secs: u64,
    ) -> Result<DualAudioCaptureChunk> {
        let dur_str = duration_secs.to_string();
        if let Some(v) = self
            .run_sensor_json(&["record-dual-audio", out_dir, &dur_str])
            .await
        {
            return Ok(DualAudioCaptureChunk {
                mic_wav_path: v["mic_wav_path"].as_str().map(|s| s.to_string()),
                mic_samples: v["mic_samples"].as_u64().unwrap_or(0) as usize,
                system_wav_path: v["system_wav_path"].as_str().map(|s| s.to_string()),
                system_samples: v["system_samples"].as_u64().unwrap_or(0) as usize,
            });
        }
        Ok(DualAudioCaptureChunk {
            mic_wav_path: None,
            mic_samples: 0,
            system_wav_path: None,
            system_samples: 0,
        })
    }

    async fn screen_share_state(&self) -> ScreenShareState {
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            self.run_sensor_json(&["share-state"]),
        )
        .await
        .ok()
        .flatten();
        match answer.and_then(|v| v["sharing"].as_bool()) {
            Some(true) => ScreenShareState::Sharing,
            Some(false) => ScreenShareState::NotSharing,
            None => ScreenShareState::Unknown,
        }
    }

    async fn start_dual_audio_stream(
        &self,
        out_dir: &str,
        chunk_secs: u64,
    ) -> Result<DualAudioStreamSession> {
        let Some(bin) = self.sensor_bin.clone() else {
            anyhow::bail!("backtext-macos-sensor binary not found inside app bundle");
        };
        let out_dir_owned = out_dir.to_string();
        let chunk_str = chunk_secs.clamp(4, 20).to_string();

        let mut child = Command::new(bin)
            .args(["stream-dual-audio", &out_dir_owned, &chunk_str])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        let mut child_stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to open sensor stdout"))?;

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (flush_tx, mut flush_rx) = tokio::sync::mpsc::unbounded_channel::<()>();

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();

            loop {
                tokio::select! {
                    Some(()) = flush_rx.recv() => {
                        if let Some(stdin) = child_stdin.as_mut() {
                            let _ = stdin.write_all(b"flush\n").await;
                            let _ = stdin.flush().await;
                        }
                    }
                    _ = &mut stop_rx => {
                        if let Some(mut stdin) = child_stdin.take() {
                            let _ = stdin.write_all(b"stop\n").await;
                            let _ = stdin.shutdown().await;
                        }
                        // Allow up to 2.5s for the final WAV chunk to be flushed
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(2500), async {
                            while let Ok(Some(line)) = lines.next_line().await {
                                if let Some(ev) = parse_stream_json_line(&line) {
                                    let _ = tx.send(ev);
                                }
                            }
                        }).await;
                        break;
                    }
                    next = lines.next_line() => {
                        match next {
                            Ok(Some(line)) => {
                                if let Some(ev) = parse_stream_json_line(&line) {
                                    if tx.send(ev).is_err() {
                                        break;
                                    }
                                }
                            }
                            _ => break,
                        }
                    }
                }
            }

            let _ = child.kill().await;
        });

        Ok(DualAudioStreamSession::new(rx, stop_tx).with_flush(flush_tx))
    }

    async fn warmup_dictation(&self) {
        let Some(bin) = self.sensor_bin.clone() else {
            return;
        };
        let mut guard = self.dictation_worker.lock().await;
        if let Some(ref mut w) = *guard {
            if w.is_alive() {
                return;
            }
            *guard = None;
        }
        if let Ok(worker) = WarmDictationWorker::spawn(&bin).await {
            *guard = Some(worker);
        }
    }

    async fn start_dictation_capture(&self, out_wav_path: &str) -> Result<DictationCaptureSession> {
        let Some(bin) = self.sensor_bin.clone() else {
            anyhow::bail!("backtext-macos-sensor binary not found inside app bundle");
        };
        let wav_owned = out_wav_path.to_string();
        // Ask in parallel, so the microphone start never waits for it.
        let frontmost = tokio::task::spawn_blocking(|| {
            in_process_frontmost_app_identity().map(|(pid, _, name)| (pid, name))
        });

        // Fast path: reuse the pre-warmed persistent `dictation-daemon` (~20-45ms mic startup,
        // zero process spawn / dyld overhead, instant frontmost target_app without AX/AppleScript!).
        // Never block indefinitely if the previous dictation is still draining WAV on `dictation-daemon`:
        // fall through promptly to the one-shot subprocess instead.
        if let Ok(mut worker_guard) = tokio::time::timeout(
            std::time::Duration::from_millis(250),
            self.dictation_worker.clone().lock_owned(),
        )
        .await
        {
            let need_spawn = match worker_guard.as_mut() {
                Some(w) => !w.is_alive(),
                None => true,
            };
            if need_spawn {
                *worker_guard = WarmDictationWorker::spawn(&bin).await.ok();
            }

            if let Some(worker) = worker_guard.as_mut() {
                let start_cmd = format!(
                    "{}\n",
                    serde_json::json!({ "cmd": "start", "wav_path": wav_owned })
                );
                if worker.stdin.write_all(start_cmd.as_bytes()).await.is_ok()
                    && worker.stdin.flush().await.is_ok()
                {
                    let mut target_app: Option<String> = None;
                    let mut target_pid: Option<i32> = None;
                    // Opening the microphone on a fresh engine can take over a second when macOS
                    // has not used it for a while; killing the daemon then would only start over.
                    let started_ok =
                        tokio::time::timeout(std::time::Duration::from_millis(2500), async {
                            while let Ok(Some(line)) = worker.lines.next_line().await {
                                if let Ok(v) =
                                    serde_json::from_str::<serde_json::Value>(line.trim())
                                {
                                    if v["type"].as_str() == Some("started") {
                                        target_app = v["target_app"]
                                            .as_str()
                                            .map(|s| s.trim().to_string())
                                            .filter(|s| !s.is_empty());
                                        target_pid = v["target_pid"]
                                            .as_i64()
                                            .and_then(|p| i32::try_from(p).ok())
                                            .filter(|&p| p > 0);
                                        return true;
                                    }
                                }
                            }
                            false
                        })
                        .await
                        .unwrap_or(false);

                    if started_ok {
                        let (target_app, target_pid) = resolve_dictation_target(
                            frontmost.await.ok().flatten(),
                            target_app,
                            target_pid,
                        );
                        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
                        let (done_tx, done_rx) =
                            tokio::sync::oneshot::channel::<DictationCaptureResult>();
                        let (preview_tx, preview_rx) = tokio::sync::mpsc::unbounded_channel();
                        let (level_tx, level_rx) = tokio::sync::mpsc::unbounded_channel::<f32>();

                        tokio::spawn(async move {
                            let started = std::time::Instant::now();
                            let mut worker_healthy = true;
                            let mut was_cancelled = false;

                            if let Some(worker) = worker_guard.as_mut() {
                                loop {
                                    tokio::select! {
                                        stop_res = &mut stop_rx => {
                                            let cmd = match stop_res {
                                                Ok(()) => "{\"cmd\":\"stop\"}\n",
                                                Err(_) => {
                                                    was_cancelled = true;
                                                    "{\"cmd\":\"cancel\"}\n"
                                                }
                                            };
                                            if worker.stdin.write_all(cmd.as_bytes()).await.is_err()
                                                || worker.stdin.flush().await.is_err()
                                            {
                                                worker_healthy = false;
                                            }
                                            break;
                                        }
                                        line_res = worker.lines.next_line() => {
                                            match line_res {
                                                Ok(Some(line)) => {
                                                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                                                        match v["type"].as_str() {
                                                            Some("level") => {
                                                                if let Some(rms) = v["rms"].as_f64() {
                                                                    if rms.is_finite() {
                                                                        let _ = level_tx.send((rms as f32).clamp(0.0, 1.0));
                                                                    }
                                                                }
                                                            }
                                                            Some("preview") => {
                                                                if let Some(wp) = v["wav_path"].as_str() {
                                                                    let elapsed_ms = v["elapsed_ms"]
                                                                        .as_u64()
                                                                        .unwrap_or(started.elapsed().as_millis() as u64);
                                                                    let _ = preview_tx.send(
                                                                        DictationPreviewEvent::AudioSnapshot {
                                                                            wav_path: wp.to_string(),
                                                                            elapsed_ms,
                                                                        },
                                                                    );
                                                                }
                                                            }
                                                            Some("done") => {
                                                                let ok = v["ok"].as_bool().unwrap_or(false);
                                                                let res = DictationCaptureResult {
                                                                    wav_path: if ok {
                                                                        v["wav_path"].as_str().map(|s| s.to_string())
                                                                    } else {
                                                                        None
                                                                    },
                                                                    duration_ms: v["duration_ms"]
                                                                        .as_u64()
                                                                        .unwrap_or(started.elapsed().as_millis() as u64),
                                                                    simulated_text: None,
                                                                    error: v["error"].as_str().map(|s| s.to_string()),
                                                                };
                                                                drop(level_tx);
                                                                drop(preview_tx);
                                                                let _ = done_tx.send(res);
                                                                return;
                                                            }
                                                            _ => {}
                                                        }
                                                    }
                                                }
                                                Ok(None) | Err(_) => {
                                                    worker_healthy = false;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            drop(level_tx);
                            drop(preview_tx);
                            let mut final_res = DictationCaptureResult {
                                wav_path: None,
                                duration_ms: started.elapsed().as_millis() as u64,
                                simulated_text: None,
                                error: None,
                            };
                            if worker_healthy {
                                if let Some(worker) = worker_guard.as_mut() {
                                    let got_done = tokio::time::timeout(
                                        std::time::Duration::from_millis(3200),
                                        async {
                                            while let Ok(Some(line)) =
                                                worker.lines.next_line().await
                                            {
                                                if let Ok(v) =
                                                    serde_json::from_str::<serde_json::Value>(
                                                        line.trim(),
                                                    )
                                                {
                                                    if v["type"].as_str() == Some("done") {
                                                        let ok = !was_cancelled
                                                            && v["ok"].as_bool().unwrap_or(false);
                                                        final_res.wav_path = if ok {
                                                            v["wav_path"]
                                                                .as_str()
                                                                .map(|s| s.to_string())
                                                        } else {
                                                            None
                                                        };
                                                        final_res.duration_ms = v["duration_ms"]
                                                            .as_u64()
                                                            .unwrap_or(final_res.duration_ms);
                                                        final_res.error = v["error"]
                                                            .as_str()
                                                            .map(|s| s.to_string());
                                                        return true;
                                                    }
                                                }
                                            }
                                            false
                                        },
                                    )
                                    .await
                                    .unwrap_or(false);
                                    if !got_done {
                                        worker_healthy = false;
                                    }
                                }
                            }
                            if !worker_healthy {
                                if let Some(mut dead) = worker_guard.take() {
                                    let _ = dead.child.kill().await;
                                }
                            }
                            let _ = done_tx.send(final_res);
                        });

                        return Ok(DictationCaptureSession::new(stop_tx, done_rx)
                            .with_preview(preview_rx)
                            .with_levels(level_rx)
                            .with_target_app(target_app)
                            .with_target_pid(target_pid));
                    }
                }
                // Reset broken worker before falling back to one-shot `record-dictation`
                if let Some(mut dead) = worker_guard.take() {
                    let _ = dead.child.kill().await;
                }
            }
            drop(worker_guard);
        }

        // Fallback: one-shot `record-dictation` subprocess
        let mut child = Command::new(bin)
            .args(["record-dictation", &wav_owned])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        let mut child_stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Failed to open dictation stdout"))?;
        let mut lines = BufReader::new(stdout).lines();

        let mut fallback_target_app: Option<String> = None;
        let mut fallback_target_pid: Option<i32> = None;
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                    if v["type"].as_str() == Some("started") {
                        fallback_target_app = v["target_app"]
                            .as_str()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        fallback_target_pid = v["target_pid"]
                            .as_i64()
                            .and_then(|p| i32::try_from(p).ok())
                            .filter(|&p| p > 0);
                        break;
                    }
                }
            }
        })
        .await;
        let (fallback_target_app, fallback_target_pid) = resolve_dictation_target(
            frontmost.await.ok().flatten(),
            fallback_target_app,
            fallback_target_pid,
        );

        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<DictationCaptureResult>();
        let (preview_tx, preview_rx) = tokio::sync::mpsc::unbounded_channel();
        let (level_tx, level_rx) = tokio::sync::mpsc::unbounded_channel::<f32>();

        tokio::spawn(async move {
            let started = std::time::Instant::now();
            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        if let Some(mut stdin) = child_stdin.take() {
                            let _ = stdin.write_all(b"stop\n").await;
                            let _ = stdin.shutdown().await;
                        }
                        break;
                    }
                    line_res = lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                                    match v["type"].as_str() {
                                        Some("level") => {
                                            if let Some(rms) = v["rms"].as_f64() {
                                                if rms.is_finite() {
                                                    let _ = level_tx.send((rms as f32).clamp(0.0, 1.0));
                                                }
                                            }
                                        }
                                        Some("preview") => {
                                            if let Some(wp) = v["wav_path"].as_str() {
                                                let elapsed_ms = v["elapsed_ms"]
                                                    .as_u64()
                                                    .unwrap_or(started.elapsed().as_millis() as u64);
                                                let _ = preview_tx.send(
                                                    DictationPreviewEvent::AudioSnapshot {
                                                        wav_path: wp.to_string(),
                                                        elapsed_ms,
                                                    },
                                                );
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
            drop(level_tx);
            drop(preview_tx);
            let mut final_res = DictationCaptureResult {
                wav_path: None,
                duration_ms: started.elapsed().as_millis() as u64,
                simulated_text: None,
                error: None,
            };
            let _ = tokio::time::timeout(std::time::Duration::from_millis(3200), async {
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                        if v["type"].as_str() == Some("done") {
                            let ok = v["ok"].as_bool().unwrap_or(false);
                            final_res.wav_path = if ok {
                                v["wav_path"].as_str().map(|s| s.to_string())
                            } else {
                                None
                            };
                            final_res.duration_ms =
                                v["duration_ms"].as_u64().unwrap_or(final_res.duration_ms);
                            final_res.error = v["error"].as_str().map(|s| s.to_string());
                            break;
                        }
                    }
                }
            })
            .await;
            let _ = child.kill().await;
            let _ = done_tx.send(final_res);
        });

        Ok(DictationCaptureSession::new(stop_tx, done_rx)
            .with_preview(preview_rx)
            .with_levels(level_rx)
            .with_target_app(fallback_target_app)
            .with_target_pid(fallback_target_pid))
    }

    async fn observe_dictation_context(
        &self,
        target_pid: Option<i32>,
    ) -> Result<Option<DictationTargetContext>> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        let mut args: Vec<String> = vec!["observe-dictation-context".into()];
        if let Some(pid) = target_pid.filter(|&p| p > 0) {
            args.push("--pid".into());
            args.push(pid.to_string());
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let raw = match tokio::time::timeout_at(deadline, self.run_sensor_json(&arg_refs)).await {
            Ok(Some(v)) => v,
            Ok(None) => return Ok(None),
            Err(_) => {
                tracing::debug!("observe-dictation-context timed out after 500ms");
                return Ok(None);
            }
        };
        let mut ctx = match parse_dictation_target_context(raw) {
            Ok(c) => c,
            Err(err) => {
                tracing::warn!("observe-dictation-context JSON parse failed: {err}");
                return Ok(None);
            }
        };

        // If backtext-desktop holds Accessibility trust while the spawned helper lacked it,
        // enrich focused-field metadata in-process within the same shared 500ms deadline
        // (fail-closed on secure/private windows).
        if ctx.field_role.is_empty()
            && !ctx.is_secure_field
            && !ctx.is_private_browsing
            && ctx.pid > 0
            && has_remaining_budget(deadline, Duration::from_millis(20))
            && in_process_ax_trusted()
        {
            let pid = ctx.pid;
            let bundle_id = ctx.app_bundle_id.clone();
            if let Ok(Ok(Some(in_proc))) = tokio::time::timeout_at(
                deadline,
                tokio::task::spawn_blocking(move || read_focused_field_in_process(pid, &bundle_id)),
            )
            .await
            {
                if ctx.window_title.is_empty() && !in_proc.window_title.is_empty() {
                    ctx.window_title = in_proc.window_title;
                }
                if in_proc.is_secure_field {
                    ctx.is_secure_field = true;
                }
                if in_proc.is_private_browsing {
                    ctx.is_private_browsing = true;
                }
                ctx.field_role = in_proc.field_role;
                ctx.field_subrole = in_proc.field_subrole;
                ctx.is_single_line = is_single_line_ax_role(&ctx.field_role, &ctx.field_subrole);
                if !ctx.is_secure_field
                    && !ctx.is_private_browsing
                    && ctx.text_before_cursor.is_empty()
                {
                    if let Some(val) = in_proc.value.filter(|s| !s.is_empty()) {
                        ctx.text_before_cursor = take_last_chars(&val, 300);
                    }
                }
                ctx.sanitize_fail_closed();
            }
        }

        Ok(Some(ctx))
    }

    async fn read_focused_field_text(
        &self,
        expected_pid: i32,
    ) -> Result<Option<FocusedFieldSnapshot>> {
        if expected_pid <= 0 {
            return Ok(None);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        let pid_str = expected_pid.to_string();
        let raw = match tokio::time::timeout_at(
            deadline,
            self.run_sensor_json(&["read-focused-text", "--pid", &pid_str]),
        )
        .await
        {
            Ok(Some(v)) => v,
            Ok(None) => return Ok(None),
            Err(_) => {
                tracing::debug!("read-focused-text timed out after 500ms");
                return Ok(None);
            }
        };
        let mut snap = match parse_focused_field_snapshot(raw) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("read-focused-text JSON parse failed: {err}");
                return Ok(None);
            }
        };

        // If backtext-desktop holds Accessibility trust while the spawned helper lacked it,
        // attempt an in-process focused-field read ONLY while focus still belongs to expected_pid
        // and within the same shared 500ms deadline.
        if !snap.ok
            && !snap.focus_changed
            && !snap.is_secure_field
            && !snap.is_private_browsing
            && snap.field_role.is_empty()
            && snap.pid == expected_pid
            && has_remaining_budget(deadline, Duration::from_millis(20))
            && in_process_ax_trusted()
        {
            let bundle_id = snap.app_bundle_id.clone();
            if let Ok(Ok(Some(in_proc))) = tokio::time::timeout_at(
                deadline,
                tokio::task::spawn_blocking(move || {
                    let (front_pid, _, _) = in_process_frontmost_app_identity()?;
                    if front_pid != expected_pid {
                        return None;
                    }
                    read_focused_field_in_process(expected_pid, &bundle_id)
                }),
            )
            .await
            {
                if snap.window_title.is_empty() && !in_proc.window_title.is_empty() {
                    snap.window_title = in_proc.window_title;
                }
                if in_proc.is_secure_field {
                    snap.is_secure_field = true;
                }
                if in_proc.is_private_browsing {
                    snap.is_private_browsing = true;
                }
                snap.field_role = in_proc.field_role;
                if !snap.is_secure_field && !snap.is_private_browsing && !snap.field_role.is_empty()
                {
                    if let Some(val) = in_proc.value {
                        snap.text = take_first_chars(&val, 8000);
                        snap.ok = true;
                    }
                }
                snap.sanitize_fail_closed();
            }
        }

        Ok(Some(snap))
    }

    async fn read_selection(
        &self,
        pid: i32,
    ) -> Result<Option<crate::selection::SelectionSnapshot>> {
        if pid <= 0 {
            return Ok(None);
        }
        let pid_str = pid.to_string();
        let args = ["read-selection", "--pid", &pid_str];
        let read = self.run_sensor_json(&args);
        let Ok(raw) = tokio::time::timeout(Duration::from_millis(900), read).await else {
            tracing::debug!("read-selection timed out after 900ms");
            return Ok(None);
        };
        Ok(raw.and_then(crate::selection::parse_selection_snapshot))
    }

    async fn frontmost_app_pid(&self) -> Option<i32> {
        tokio::task::spawn_blocking(in_process_frontmost_app_identity)
            .await
            .ok()
            .flatten()
            .map(|(pid, _, _)| pid)
            .filter(|&pid| pid > 0)
    }

    async fn restore_app_focus(&self, pid: i32) -> Result<bool> {
        let switched = tokio::task::spawn_blocking(move || in_process_restore_app_focus(pid))
            .await
            .unwrap_or(false);
        Ok(switched)
    }

    async fn paste_text_at_cursor(&self, text: &str) -> Result<bool> {
        if text.is_empty() {
            return Ok(false);
        }

        // macOS TCC only allows CGEventPost(kCGHIDEventTap) into external apps (Word, Safari, etc.)
        // when the posting process itself holds Accessibility trust (`AXIsProcessTrusted()`).
        // CRITICAL: Never touch or overwrite the user's clipboard if Accessibility isn't granted!
        let ax_in_proc = in_process_ax_trusted();
        if !ax_in_proc {
            let ax_via_sensor = self
                .run_sensor_json(&["permissions"])
                .await
                .and_then(|v| v["accessibility_granted"].as_bool())
                .unwrap_or(false);
            if !ax_via_sensor {
                return Ok(false);
            }
            // Per-process TCC cache in backtext-desktop can remain stale on macOS 26/27 beta
            // after a mid-session grant; delegate paste to a freshly spawned sensor process.
            if let Some(bin) = self.sensor_bin.clone() {
                let mut child = Command::new(bin)
                    .args(["paste-text"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()?;
                if let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) {
                    let _ = stdin.write_all(text.as_bytes()).await;
                    let _ = stdin.flush().await;
                    let _ = stdin.shutdown().await;
                    drop(stdin);
                    let mut lines = BufReader::new(stdout).lines();
                    let ok =
                        tokio::time::timeout(std::time::Duration::from_secs(4), lines.next_line())
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .flatten()
                            .and_then(|line| {
                                serde_json::from_str::<serde_json::Value>(line.trim()).ok()
                            })
                            .and_then(|v| v["ok"].as_bool())
                            .unwrap_or(false);
                    let _ = child.wait().await;
                    return Ok(ok);
                }
                let _ = child.kill().await;
            }
            return Ok(false);
        }

        // Preferred path: `clipboard-guard` snapshots EVERY NSPasteboardItem and EVERY data type
        // (text, PNG/TIFF images, files, RTF, HTML, or empty!) in RAM, writes our temporary text
        // tagged with TransientType/AutoGeneratedType/ConcealedType so clipboard managers ignore it,
        // and restores the exact original clipboard after Cmd+V completes (or on stdin EOF!).
        if let Some(bin) = self.sensor_bin.clone() {
            let mut guard_child = Command::new(bin)
                .args(["clipboard-guard"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;

            if let (Some(mut stdin), Some(stdout)) =
                (guard_child.stdin.take(), guard_child.stdout.take())
            {
                let mut lines = BufReader::new(stdout).lines();
                let payload = format!("{}\n", serde_json::json!({ "text": text }));
                if stdin.write_all(payload.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
                {
                    let ready =
                        tokio::time::timeout(std::time::Duration::from_millis(1200), async {
                            while let Ok(Some(line)) = lines.next_line().await {
                                if let Ok(v) =
                                    serde_json::from_str::<serde_json::Value>(line.trim())
                                {
                                    if v["ready"].as_bool() == Some(true) {
                                        return true;
                                    }
                                }
                            }
                            false
                        })
                        .await
                        .unwrap_or(false);

                    if ready {
                        // Brief settle for clipboard propagation and any released global-hotkey modifiers
                        tokio::time::sleep(std::time::Duration::from_millis(45)).await;

                        let posted = tokio::task::spawn_blocking(in_process_post_cmd_v)
                            .await
                            .unwrap_or(false);

                        if posted {
                            // Word, Safari, and Electron apps can take ~250-320ms to read NSPasteboard on Cmd+V
                            tokio::time::sleep(std::time::Duration::from_millis(340)).await;
                        }

                        // Always trigger exact original clipboard restoration!
                        let _ = stdin.write_all(b"restore\n").await;
                        let _ = stdin.flush().await;
                        let _ = stdin.shutdown().await;
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_millis(1000),
                            lines.next_line(),
                        )
                        .await;
                        let _ = guard_child.wait().await;
                        return Ok(posted);
                    }
                }
                let _ = stdin.shutdown().await;
            }
            let _ = guard_child.kill().await;
        }

        // Clipboard-free fallback when sensor binary is unavailable: direct CoreGraphics Unicode typing
        let owned = text.to_string();
        let typed = tokio::task::spawn_blocking(move || in_process_type_unicode(&owned))
            .await
            .unwrap_or(false);
        Ok(typed)
    }

    async fn record_mic_wav(&self, out_path: &str, duration_secs: u64) -> Result<bool> {
        let dur_str = duration_secs.to_string();
        if let Some(v) = self
            .run_sensor_json(&["record-mic", out_path, &dur_str])
            .await
        {
            return Ok(v["ok"].as_bool().unwrap_or(false));
        }
        Ok(false)
    }

    async fn convert_media_to_wav(
        &self,
        input: &std::path::Path,
        output: &std::path::Path,
    ) -> Result<MediaConversion> {
        // A 4 h video on a slow disk; also ends the sensor if AVFoundation never answers.
        const CONVERT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
        let bin = self
            .sensor_bin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Die Datei konnte nicht umgewandelt werden."))?;
        let run = Command::new(bin)
            .arg("convert-media")
            .arg("--in")
            .arg(input)
            .arg("--out")
            .arg(output)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(CONVERT_TIMEOUT, run)
            .await
            .map_err(|_| anyhow::anyhow!("Das Umwandeln der Datei hat zu lange gedauert."))??;
        if !out.stderr.is_empty() {
            tracing::warn!(
                "backtext-macos-sensor `convert-media`: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        parse_media_conversion(&out.stdout)
    }

    async fn upcoming_calendar_events(&self) -> Result<Vec<CalendarMeetingEvent>> {
        let Some(v) = self.run_sensor_json(&["calendar"]).await else {
            return Ok(Vec::new());
        };
        let Some(arr) = v["events"].as_array() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for ev in arr {
            let Some(starts_str) = ev["starts_at"].as_str() else {
                continue;
            };
            let Some(ends_str) = ev["ends_at"].as_str() else {
                continue;
            };
            let Ok(starts_at) = DateTime::parse_from_rfc3339(starts_str) else {
                continue;
            };
            let Ok(ends_at) = DateTime::parse_from_rfc3339(ends_str) else {
                continue;
            };
            let attendees = ev["attendees"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|a| CalendarAttendee {
                            name: a["name"].as_str().unwrap_or("").to_string(),
                            email: a["email"].as_str().unwrap_or("").to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();

            let description = ev["description"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let location = ev["location"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());

            out.push(CalendarMeetingEvent {
                event_id: ev["event_id"].as_str().unwrap_or("").to_string(),
                title: ev["title"].as_str().unwrap_or("Meeting").to_string(),
                starts_at: starts_at.with_timezone(&Utc),
                ends_at: ends_at.with_timezone(&Utc),
                conference_url: ev["conference_url"].as_str().map(|s| s.to_string()),
                attendees,
                description,
                location,
            });
        }
        Ok(out)
    }

    async fn read_safe_clipboard(&self) -> Result<Option<SafeClipboardObservation>> {
        let live_cc = in_process_pasteboard_change_count();
        if let Some(cc) = live_cc {
            if self.last_pasteboard_change_count.load(Ordering::Relaxed) == cc {
                return Ok(None);
            }
        }
        if let Some(v) = self.run_sensor_json(&["clipboard"]).await {
            let reported_cc = v["change_count"].as_i64().or(live_cc);
            if let Some(cc) = reported_cc {
                self.last_pasteboard_change_count
                    .store(cc, Ordering::Relaxed);
            }
            let text = v["text"].as_str().unwrap_or("").to_string();
            let is_concealed = v["is_concealed"].as_bool().unwrap_or(false);
            if text.is_empty() && !is_concealed {
                return Ok(None);
            }
            return Ok(Some(SafeClipboardObservation {
                source_app: v["source_app"].as_str().unwrap_or("macOS").to_string(),
                source_bundle_id: v["source_bundle_id"].as_str().unwrap_or("").to_string(),
                text,
                is_concealed,
                change_count: reported_cc,
            }));
        }
        Ok(None)
    }

    async fn run_vision_ocr_on_image_path(&self, image_path: &str) -> Result<String> {
        let swift_ocr = r#"
import Foundation
import Vision
let args = CommandLine.arguments
guard args.count > 1 else { exit(1) }
let url = URL(fileURLWithPath: args[1])
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
if #available(macOS 13.0, *) {
    request.revision = VNRecognizeTextRequestRevision3
    request.automaticallyDetectsLanguage = true
}
request.recognitionLanguages = ["de-DE", "en-US"]
request.usesLanguageCorrection = true
request.minimumTextHeight = 0.0
let handler = VNImageRequestHandler(url: url, options: [:])
try handler.perform([request])
let frags = (request.results ?? []).compactMap { obs -> (String, CGFloat, CGFloat, CGFloat)? in
    guard let c = obs.topCandidates(1).first, c.confidence >= 0.30 else { return nil }
    let t = c.string.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !t.isEmpty else { return nil }
    let b = obs.boundingBox
    return (t, b.minX, b.midY, b.height)
}.sorted { $0.2 > $1.2 }
var rows: [[(String, CGFloat, CGFloat, CGFloat)]] = []
for f in frags {
    if let last = rows.last?.first, abs(f.2 - last.2) <= max(f.3, last.3) * 0.55 {
        rows[rows.count - 1].append(f)
    } else {
        rows.append([f])
    }
}
let lines = rows.map { row in row.sorted { $0.1 < $1.1 }.map { $0.0 }.joined(separator: " ") }
print(lines.joined(separator: "\n"))
"#;
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            Command::new("/usr/bin/swift")
                .args(["-e", swift_ocr, image_path])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Vision OCR timed out"))??;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    async fn duck_system_audio(&self, mode: &str) -> Result<AudioDuckSnapshot> {
        let norm_mode = if mode == "mute" { "mute" } else { "duck" };
        if let Some(v) = self
            .run_sensor_json(&["audio-duck", "--mode", norm_mode])
            .await
        {
            return Ok(AudioDuckSnapshot {
                changed: v["changed"].as_bool().unwrap_or(false),
                device_id: v["device_id"].as_u64().unwrap_or(0) as u32,
                prev_volume: v["prev_volume"].as_f64().unwrap_or(0.0) as f32,
                prev_muted: v["prev_muted"].as_bool().unwrap_or(false),
                applied_mode: v["applied_mode"].as_str().unwrap_or(norm_mode).to_string(),
            });
        }
        Ok(AudioDuckSnapshot::default())
    }

    async fn restore_system_audio(&self, snapshot: &AudioDuckSnapshot) -> Result<bool> {
        if !snapshot.changed {
            return Ok(false);
        }
        let dev_str = snapshot.device_id.to_string();
        let vol_str = format!("{:.4}", snapshot.prev_volume);
        let muted_str = if snapshot.prev_muted { "true" } else { "false" };
        let mode_str = if snapshot.applied_mode.is_empty() {
            "duck"
        } else {
            snapshot.applied_mode.as_str()
        };
        if let Some(v) = self
            .run_sensor_json(&[
                "audio-restore",
                "--device-id",
                &dev_str,
                "--volume",
                &vol_str,
                "--muted",
                muted_str,
                "--mode",
                mode_str,
            ])
            .await
        {
            return Ok(v["ok"].as_bool().unwrap_or(false));
        }
        Ok(false)
    }

    async fn mute_active_meeting(&self) -> Result<MeetingMuteSnapshot> {
        if let Some(v) = self.run_sensor_json(&["meeting-mute"]).await {
            return Ok(MeetingMuteSnapshot {
                changed: v["changed"].as_bool().unwrap_or(false),
                already_muted: v["already_muted"].as_bool().unwrap_or(false),
                pid: v["pid"].as_i64().unwrap_or(0) as i32,
                app_name: v["app"].as_str().unwrap_or("").to_string(),
                method: v["method"].as_str().unwrap_or("").to_string(),
            });
        }
        Ok(MeetingMuteSnapshot::default())
    }

    async fn unmute_active_meeting(&self, snapshot: &MeetingMuteSnapshot) -> Result<bool> {
        if !snapshot.changed || snapshot.pid <= 0 {
            return Ok(false);
        }
        let pid_str = snapshot.pid.to_string();
        if let Some(v) = self
            .run_sensor_json(&[
                "meeting-unmute",
                "--pid",
                &pid_str,
                "--app",
                &snapshot.app_name,
                "--method",
                &snapshot.method,
            ])
            .await
        {
            return Ok(v["changed"].as_bool().unwrap_or(false));
        }
        Ok(false)
    }

    async fn send_native_notification(&self, _title: &str, _body: &str) -> Result<()> {
        // NOTE: Never invoke `osascript -e 'display notification ...'` on macOS — notifications
        // sent via osascript belong to Script Editor, so clicking them launches Script Editor!
        // Native macOS notifications are delivered directly from `backtext.app` (`ai.backtext.desktop`)
        // via `tauri-plugin-notification` in `src-tauri/src/lib.rs` through `BacktextEvent::NativeNotificationRequested`.
        Ok(())
    }
}

fn parse_stream_json_line(line: &str) -> Option<DualAudioStreamEvent> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match v["type"].as_str()? {
        "level" => Some(DualAudioStreamEvent::Level {
            mic_rms: v["mic_rms"].as_f64().unwrap_or(0.0) as f32,
            system_rms: v["system_rms"].as_f64().unwrap_or(0.0) as f32,
            mic_active: v["mic_active"].as_bool().unwrap_or(false),
            system_active: v["system_active"].as_bool().unwrap_or(false),
            elapsed_secs: v["elapsed_secs"].as_u64().unwrap_or(0),
            error: v["error"].as_str().map(|s| s.to_string()),
        }),
        "flush_done" => Some(DualAudioStreamEvent::FlushDone),
        "chunk" => Some(DualAudioStreamEvent::Chunk {
            seq: v["seq"].as_u64().unwrap_or(1),
            mic_wav_path: v["mic_wav_path"].as_str().map(|s| s.to_string()),
            mic_samples: v["mic_samples"].as_u64().unwrap_or(0) as usize,
            system_wav_path: v["system_wav_path"].as_str().map(|s| s.to_string()),
            system_samples: v["system_samples"].as_u64().unwrap_or(0) as usize,
        }),
        _ => None,
    }
}
