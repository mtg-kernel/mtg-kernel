//! Shared WASI request envelope for the spectator and the interactive player.
use super::Engine;
use serde_json::json;
use std::cell::RefCell;

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
}

#[no_mangle]
pub extern "C" fn engine_alloc(len: u32) -> *mut u8 {
    Box::into_raw(vec![0; len as usize].into_boxed_slice()).cast()
}

/// Releases a request or response buffer allocated by this module.
///
/// # Safety
/// The caller must provide its original length, and release it exactly once.
#[no_mangle]
pub unsafe extern "C" fn engine_free(ptr: *mut u8, len: u32) {
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
        ptr,
        len as usize,
    )));
}

/// Borrows an input buffer and returns an owned response as (len << 32 | ptr).
///
/// # Safety
/// The caller must provide a live request buffer of the stated length.
#[no_mangle]
pub unsafe extern "C" fn engine_call(ptr: *const u8, len: u32) -> u64 {
    let input = std::slice::from_raw_parts(ptr, len as usize);
    let result = serde_json::from_slice(input)
        .map_err(|error| error.to_string())
        .and_then(|request| ENGINE.with(|engine| engine.borrow_mut().call(request)));
    let value = match result {
        Ok(value) => json!({"ok": value}),
        Err(message) => json!({"error": message}),
    };
    let bytes = serde_json::to_vec(&value)
        .expect("JSON value serializes")
        .into_boxed_slice();
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes).cast::<u8>() as usize as u32;
    (len << 32) | u64::from(ptr)
}
