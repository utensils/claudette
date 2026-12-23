//! macOS Bonjour through `dns_sd` (part of libSystem, so no extra crate or
//! link flag): browse and resolve `_claudette._tcp`, and register the
//! share's advertisement.

use std::ffi::{CStr, CString, c_char, c_int, c_uchar, c_void};
use std::ptr;

use super::super::Discovered;

type ServiceRef = *mut c_void;

const FLAGS_ADD: u32 = 0x2;
const NO_ERROR: i32 = 0;
/// How long one resolve may wait for its answer.
const RESOLVE_TIMEOUT_MS: c_int = 5_000;

type BrowseReply = extern "C" fn(
    sd_ref: ServiceRef,
    flags: u32,
    interface_index: u32,
    error: i32,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
);

type ResolveReply = extern "C" fn(
    sd_ref: ServiceRef,
    flags: u32,
    interface_index: u32,
    error: i32,
    fullname: *const c_char,
    hosttarget: *const c_char,
    port: u16,
    txt_len: u16,
    txt_record: *const c_uchar,
    context: *mut c_void,
);

type RegisterReply = extern "C" fn(
    sd_ref: ServiceRef,
    flags: u32,
    error: i32,
    name: *const c_char,
    regtype: *const c_char,
    domain: *const c_char,
    context: *mut c_void,
);

unsafe extern "C" {
    fn DNSServiceBrowse(
        sd_ref: *mut ServiceRef,
        flags: u32,
        interface_index: u32,
        regtype: *const c_char,
        domain: *const c_char,
        callback: BrowseReply,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceResolve(
        sd_ref: *mut ServiceRef,
        flags: u32,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        callback: ResolveReply,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceRegister(
        sd_ref: *mut ServiceRef,
        flags: u32,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt_record: *const c_void,
        callback: Option<RegisterReply>,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceProcessResult(sd_ref: ServiceRef) -> i32;
    fn DNSServiceRefSockFD(sd_ref: ServiceRef) -> c_int;
    fn DNSServiceRefDeallocate(sd_ref: ServiceRef);
}

/// An owned `DNSServiceRef`, deallocated on drop (which also withdraws a
/// registration).
struct Ref(ServiceRef);

impl Drop for Ref {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` came from a successful `DNSService*` call
            // and is deallocated exactly once, here.
            unsafe { DNSServiceRefDeallocate(self.0) };
        }
    }
}

/// The share's advertisement; dropping it withdraws it.
pub struct Advert(#[allow(dead_code)] Ref);

// SAFETY: the ref is never used again after registration except to be
// deallocated, which `dns_sd` allows from any thread.
unsafe impl Send for Advert {}
unsafe impl Sync for Advert {}

/// Wait until `r`'s socket is readable (or `timeout_ms`, -1 = forever).
/// `Err` when the socket is gone.
fn readable(r: &Ref, timeout_ms: c_int) -> Result<bool, ()> {
    // SAFETY: `r.0` is a live ref; the fd is owned by it.
    let fd = unsafe { DNSServiceRefSockFD(r.0) };
    if fd < 0 {
        return Err(());
    }
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid `pollfd` for the duration of the call.
    match unsafe { libc::poll(&mut pfd, 1, timeout_ms) } {
        n if n > 0 => Ok(true),
        0 => Ok(false),
        _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => Ok(false),
        _ => Err(()),
    }
}

/// Encode a TXT record (`<len>key=value`…); entries over 255 bytes are
/// skipped, as the format can't carry them.
pub fn encode_txt(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in entries {
        let entry = format!("{k}={v}");
        if let Ok(len) = u8::try_from(entry.len()) {
            out.push(len);
            out.extend_from_slice(entry.as_bytes());
        }
    }
    out
}

/// One value from a TXT record.
pub fn txt_value(record: &[u8], key: &str) -> Option<String> {
    let mut rest = record;
    while let Some((&len, tail)) = rest.split_first() {
        let len = usize::from(len).min(tail.len());
        let (entry, next) = tail.split_at(len);
        rest = next;
        let entry = String::from_utf8_lossy(entry);
        if let Some((k, v)) = entry.split_once('=')
            && k.eq_ignore_ascii_case(key)
        {
            return Some(v.to_string());
        }
    }
    None
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `dns_sd` passes NUL-terminated strings valid for the callback.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// A browse result waiting to be resolved (or dropped).
struct Found {
    add: bool,
    interface: u32,
    name: String,
    regtype: String,
    domain: String,
}

extern "C" fn on_browse(
    _sd_ref: ServiceRef,
    flags: u32,
    interface_index: u32,
    error: i32,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
) {
    if error != NO_ERROR || context.is_null() {
        return;
    }
    // SAFETY: `context` is the `Vec<Found>` `browse` owns for the life of
    // the browse ref, only touched on this thread.
    let found = unsafe { &mut *context.cast::<Vec<Found>>() };
    found.push(Found {
        add: flags & FLAGS_ADD != 0,
        interface: interface_index,
        name: cstr(service_name),
        regtype: cstr(regtype),
        domain: cstr(reply_domain),
    });
}

extern "C" fn on_resolve(
    _sd_ref: ServiceRef,
    _flags: u32,
    _interface_index: u32,
    error: i32,
    _fullname: *const c_char,
    hosttarget: *const c_char,
    port: u16,
    txt_len: u16,
    txt_record: *const c_uchar,
    context: *mut c_void,
) {
    if error != NO_ERROR || context.is_null() {
        return;
    }
    let txt = if txt_record.is_null() {
        &[][..]
    } else {
        // SAFETY: `dns_sd` passes `txt_len` readable bytes.
        unsafe { std::slice::from_raw_parts(txt_record, usize::from(txt_len)) }
    };
    // SAFETY: `context` is the `Option<Discovered>` on `resolve`'s stack.
    let out = unsafe { &mut *context.cast::<Option<Discovered>>() };
    *out = Some(Discovered {
        name: txt_value(txt, "name").unwrap_or_default(),
        host: cstr(hosttarget).trim_end_matches('.').to_string(),
        port: u16::from_be(port),
        cert_fingerprint_prefix: txt_value(txt, "fingerprint").unwrap_or_default(),
        is_paired: false,
    });
}

fn resolve(f: &Found) -> Option<Discovered> {
    let (name, regtype, domain) = (
        CString::new(f.name.as_str()).ok()?,
        CString::new(f.regtype.as_str()).ok()?,
        CString::new(f.domain.as_str()).ok()?,
    );
    let mut out: Option<Discovered> = None;
    let mut raw: ServiceRef = ptr::null_mut();
    // SAFETY: valid C strings, a callback with the declared signature, and
    // a context pointer that outlives the ref (dropped before `out`).
    let err = unsafe {
        DNSServiceResolve(
            &mut raw,
            0,
            f.interface,
            name.as_ptr(),
            regtype.as_ptr(),
            domain.as_ptr(),
            on_resolve,
            (&mut out as *mut Option<Discovered>).cast(),
        )
    };
    if err != NO_ERROR {
        return None;
    }
    let r = Ref(raw);
    if readable(&r, RESOLVE_TIMEOUT_MS) == Ok(true) {
        // SAFETY: a live ref with a reply pending.
        unsafe { DNSServiceProcessResult(r.0) };
    }
    drop(r);
    out
}

/// Browse `service` until the daemon connection fails, calling
/// `on_change(fullname, Some(server))` on each resolution and
/// `on_change(fullname, None)` on each removal. Blocks the calling thread.
pub fn browse(
    service: &str,
    mut on_change: impl FnMut(&str, Option<Discovered>),
) -> Result<(), String> {
    let regtype = CString::new(service).map_err(|e| e.to_string())?;
    let mut found: Box<Vec<Found>> = Box::default();
    let mut raw: ServiceRef = ptr::null_mut();
    // SAFETY: valid C string; `found` lives (boxed, not moved) until after
    // the ref is deallocated at the end of this function.
    let err = unsafe {
        DNSServiceBrowse(
            &mut raw,
            0,
            0,
            regtype.as_ptr(),
            ptr::null(),
            on_browse,
            (&mut *found as *mut Vec<Found>).cast(),
        )
    };
    if err != NO_ERROR {
        return Err(format!("DNSServiceBrowse failed ({err})"));
    }
    let r = Ref(raw);
    loop {
        match readable(&r, -1) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(()) => return Err("the Bonjour connection closed".into()),
        }
        // SAFETY: a live ref; callbacks run on this thread, inside the call.
        let err = unsafe { DNSServiceProcessResult(r.0) };
        if err != NO_ERROR {
            drop(r);
            return Err(format!("DNSServiceProcessResult failed ({err})"));
        }
        for f in found.drain(..) {
            let fullname = format!("{}.{}{}", f.name, f.regtype, f.domain);
            if f.add {
                if let Some(server) = resolve(&f) {
                    on_change(&fullname, Some(server));
                }
            } else {
                on_change(&fullname, None);
            }
        }
    }
}

/// Register `instance` on `port` with a TXT record.
pub fn advertise(instance: &str, port: u16, txt: &[(&str, &str)]) -> Result<Advert, String> {
    let name = CString::new(instance).map_err(|e| e.to_string())?;
    let regtype = CString::new(super::SERVICE).map_err(|e| e.to_string())?;
    let record = encode_txt(txt);
    let txt_len = u16::try_from(record.len()).map_err(|_| "TXT record too long".to_string())?;
    let mut raw: ServiceRef = ptr::null_mut();
    // SAFETY: valid C strings and TXT buffer for the duration of the call
    // (`dns_sd` copies them); no callback, so no context is retained.
    let err = unsafe {
        DNSServiceRegister(
            &mut raw,
            0,
            0,
            name.as_ptr(),
            regtype.as_ptr(),
            ptr::null(),
            ptr::null(),
            port.to_be(),
            txt_len,
            record.as_ptr().cast(),
            None,
            ptr::null_mut(),
        )
    };
    if err != NO_ERROR {
        return Err(format!("DNSServiceRegister failed ({err})"));
    }
    Ok(Advert(Ref(raw)))
}
