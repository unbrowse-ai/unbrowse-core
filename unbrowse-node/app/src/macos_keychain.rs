//! A macOS Keychain item that only named programs read without asking: the owner's token (`owner_token`).
//!
//! The item is a generic password made with an access list (`SecAccessCreate`) that names the programs trusted to
//! read it: the node and the window, by path, each pinned to its code signature as it is when the item is made. Any
//! other program of the same user that asks for it gets the Keychain's own prompt ("… wants to use your confidential
//! information"), never the item, until the owner allows it there. The item is made in one call with its access list
//! (`SecKeychainItemCreateFromContent`), so it never exists without one.
//!
//! These are the Keychain's file-based ("legacy") calls: only they take a list of trusted programs. The data-protection
//! keychain's access groups need an app signed with a team's entitlements, which the node isn't.

#![allow(non_upper_case_globals, non_snake_case)]

use std::ffi::{c_char, c_void, CString};
use std::path::Path;

type OSStatus = i32;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFAllocatorRef = *const c_void;
type SecAccessRef = *mut c_void;
type SecTrustedApplicationRef = *mut c_void;
type SecKeychainItemRef = *mut c_void;
type SecKeychainRef = *mut c_void;

#[repr(C)]
struct SecKeychainAttribute {
    tag: u32,
    length: u32,
    data: *mut c_void,
}

#[repr(C)]
struct SecKeychainAttributeList {
    count: u32,
    attr: *mut SecKeychainAttribute,
}

#[repr(C)]
struct CFArrayCallBacks {
    _private: [u8; 0],
}

const fn four(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}
const kSecGenericPasswordItemClass: u32 = four(b"genp");
const kSecServiceItemAttr: u32 = four(b"svce");
const kSecAccountItemAttr: u32 = four(b"acct");
const kSecLabelItemAttr: u32 = four(b"labl");
const kCFStringEncodingUTF8: u32 = 0x0800_0100;
const errSecItemNotFound: OSStatus = -25300;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeArrayCallBacks: CFArrayCallBacks;
    fn CFStringCreateWithCString(alloc: CFAllocatorRef, s: *const c_char, encoding: u32) -> CFStringRef;
    fn CFArrayCreate(alloc: CFAllocatorRef, values: *const CFTypeRef, n: isize, callbacks: *const CFArrayCallBacks) -> CFArrayRef;
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecTrustedApplicationCreateFromPath(path: *const c_char, app: *mut SecTrustedApplicationRef) -> OSStatus;
    fn SecAccessCreate(descriptor: CFStringRef, trusted: CFArrayRef, access: *mut SecAccessRef) -> OSStatus;
    fn SecKeychainItemCreateFromContent(
        class: u32,
        attrs: *mut SecKeychainAttributeList,
        length: u32,
        data: *const c_void,
        keychain: SecKeychainRef,
        access: SecAccessRef,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    fn SecKeychainFindGenericPassword(
        keychain: CFTypeRef,
        service_len: u32,
        service: *const c_char,
        account_len: u32,
        account: *const c_char,
        password_len: *mut u32,
        password: *mut *mut c_void,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    fn SecKeychainItemFreeContent(attrs: *mut c_void, data: *mut c_void) -> OSStatus;
    fn SecKeychainItemDelete(item: SecKeychainItemRef) -> OSStatus;
    fn SecCopyErrorMessageString(status: OSStatus, reserved: *mut c_void) -> CFStringRef;
}

fn failed(what: &str, status: OSStatus) -> String {
    // SAFETY: SecCopyErrorMessageString takes any status and returns a CFString we own, or null.
    let msg = unsafe { SecCopyErrorMessageString(status, std::ptr::null_mut()) };
    if !msg.is_null() {
        // SAFETY: msg is a live CFString we own; released once.
        unsafe { CFRelease(msg) };
    }
    format!("the Keychain refused to {what} (OSStatus {status})")
}

/// Deletes the item `service`/`account`, if there is one.
pub fn delete(service: &str, account: &str) -> Result<(), String> {
    let mut item: SecKeychainItemRef = std::ptr::null_mut();
    // SAFETY: the strings are valid for their lengths; item is written only on success.
    let found = unsafe {
        SecKeychainFindGenericPassword(
            std::ptr::null(),
            service.len() as u32,
            service.as_ptr().cast(),
            account.len() as u32,
            account.as_ptr().cast(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut item,
        )
    };
    if found == errSecItemNotFound {
        return Ok(());
    }
    if found != 0 {
        return Err(failed("find the item to replace it", found));
    }
    // SAFETY: item is a live item ref from the call above; released once.
    let deleted = unsafe { SecKeychainItemDelete(item) };
    unsafe { CFRelease(item as CFTypeRef) };
    if deleted != 0 {
        return Err(failed("delete the old item", deleted));
    }
    Ok(())
}

/// Puts `secret` in the item `service`/`account`, replacing any there, readable without asking only by the programs
/// at `trusted` (each pinned to its code signature now). A path that isn't there is left out of the list.
pub fn replace(service: &str, account: &str, label: &str, secret: &[u8], trusted: &[&Path]) -> Result<(), String> {
    delete(service, account)?;
    let mut apps: Vec<SecTrustedApplicationRef> = Vec::new();
    for p in trusted.iter().filter(|p| p.exists()) {
        let Ok(c) = CString::new(p.to_string_lossy().as_bytes()) else { continue };
        let mut app: SecTrustedApplicationRef = std::ptr::null_mut();
        // SAFETY: c is a valid C string; app is written only on success.
        let st = unsafe { SecTrustedApplicationCreateFromPath(c.as_ptr(), &mut app) };
        if st != 0 {
            for a in &apps {
                unsafe { CFRelease(*a as CFTypeRef) };
            }
            return Err(failed(&format!("trust {}", p.display()), st));
        }
        apps.push(app);
    }
    if apps.is_empty() {
        return Err("no program to trust with the item".into());
    }
    let descriptor = CString::new(label).map_err(|e| e.to_string())?;
    // SAFETY: every ref below is created here and released once at the end; the arrays outlive the calls that read them.
    unsafe {
        let desc = CFStringCreateWithCString(std::ptr::null(), descriptor.as_ptr(), kCFStringEncodingUTF8);
        let list = CFArrayCreate(std::ptr::null(), apps.as_ptr() as *const CFTypeRef, apps.len() as isize, &kCFTypeArrayCallBacks);
        let mut access: SecAccessRef = std::ptr::null_mut();
        let made = SecAccessCreate(desc, list, &mut access);
        let mut done = if made != 0 { Err(failed("make the item's access list", made)) } else { Ok(()) };
        if done.is_ok() {
            let mut attrs = [
                SecKeychainAttribute { tag: kSecServiceItemAttr, length: service.len() as u32, data: service.as_ptr() as *mut c_void },
                SecKeychainAttribute { tag: kSecAccountItemAttr, length: account.len() as u32, data: account.as_ptr() as *mut c_void },
                SecKeychainAttribute { tag: kSecLabelItemAttr, length: label.len() as u32, data: label.as_ptr() as *mut c_void },
            ];
            let mut list_of = SecKeychainAttributeList { count: attrs.len() as u32, attr: attrs.as_mut_ptr() };
            let mut item: SecKeychainItemRef = std::ptr::null_mut();
            let st = SecKeychainItemCreateFromContent(
                kSecGenericPasswordItemClass,
                &mut list_of,
                secret.len() as u32,
                secret.as_ptr().cast(),
                std::ptr::null_mut(),
                access,
                &mut item,
            );
            if st != 0 {
                done = Err(failed("make the item", st));
            } else {
                CFRelease(item as CFTypeRef);
            }
        }
        if !access.is_null() {
            CFRelease(access as CFTypeRef);
        }
        CFRelease(list);
        CFRelease(desc);
        for a in &apps {
            CFRelease(*a as CFTypeRef);
        }
        done
    }
}

/// The item `service`/`account`'s secret, or `None` when there is none. A program the item's list doesn't trust gets
/// the Keychain's prompt here, or a refusal where it can't show one.
pub fn find(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
    let mut len: u32 = 0;
    let mut data: *mut c_void = std::ptr::null_mut();
    // SAFETY: the strings are valid for their lengths; data and len are written only on success, and data is freed
    // with SecKeychainItemFreeContent once copied.
    let st = unsafe {
        SecKeychainFindGenericPassword(
            std::ptr::null(),
            service.len() as u32,
            service.as_ptr().cast(),
            account.len() as u32,
            account.as_ptr().cast(),
            &mut len,
            &mut data,
            std::ptr::null_mut(),
        )
    };
    if st == errSecItemNotFound {
        return Ok(None);
    }
    if st != 0 {
        return Err(failed("read the item", st));
    }
    let out = unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) }.to_vec();
    unsafe { SecKeychainItemFreeContent(std::ptr::null_mut(), data) };
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// External security review round 2, 2026-11-04, item 4 (Lewis: keep the owner's token in the Keychain, with an
    /// access list naming the node and the window). The program the item trusts reads it back; another program of the
    /// same user (`security`, not on the list) doesn't get it without the owner's yes in the Keychain's prompt, which a
    /// test machine has no one to answer.
    #[test]
    fn only_the_programs_the_item_names_read_it_without_asking() {
        let service = format!("network.unbrowse.test.{}", std::process::id());
        let me = std::env::current_exe().unwrap();
        let secret = format!("tok-{}", std::process::id());
        replace(&service, "owner", "Unbrowse test item", secret.as_bytes(), &[&me, Path::new("/nonexistent/unbrowse-window")]).unwrap();
        assert_eq!(find(&service, "owner").unwrap().as_deref(), Some(secret.as_bytes()), "the trusted program reads it");
        // Another program: no answer within 15 seconds, or a refusal, and never the secret.
        let mut other = std::process::Command::new("security")
            .args(["find-generic-password", "-s", &service, "-a", "owner", "-w"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        let got = loop {
            if let Some(_status) = other.try_wait().unwrap() {
                break other.wait_with_output().unwrap();
            }
            if started.elapsed().as_secs() > 15 {
                let _ = other.kill();
                break other.wait_with_output().unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        assert!(!String::from_utf8_lossy(&got.stdout).contains(&secret), "a program the item doesn't name read it");
        // Replacing it keeps one item, with the new secret.
        replace(&service, "owner", "Unbrowse test item", b"second", &[&me]).unwrap();
        assert_eq!(find(&service, "owner").unwrap().as_deref(), Some(&b"second"[..]));
        delete(&service, "owner").unwrap();
        assert_eq!(find(&service, "owner").unwrap(), None);
    }
}
