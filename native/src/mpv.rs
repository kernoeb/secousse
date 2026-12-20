//! The few libmpv calls the player needs (client.h, render.h, render_gl.h).

use std::ffi::{CStr, CString, c_char, c_int, c_void};

#[repr(C)]
pub struct Handle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RenderContext {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct OpenGlInitParams {
    pub get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct OpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub const PARAM_INVALID: c_int = 0;
pub const PARAM_API_TYPE: c_int = 1;
pub const PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const PARAM_OPENGL_FBO: c_int = 3;
pub const PARAM_FLIP_Y: c_int = 4;
pub const PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const PARAM_RENDERER: c_int = 23;
pub const UPDATE_FRAME: u64 = 1;

unsafe extern "C" {
    pub fn mpv_create() -> *mut Handle;
    pub fn mpv_initialize(ctx: *mut Handle) -> c_int;
    pub fn mpv_terminate_destroy(ctx: *mut Handle);
    pub fn mpv_set_option_string(ctx: *mut Handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_set_property_string(ctx: *mut Handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_get_property_string(ctx: *mut Handle, name: *const c_char) -> *mut c_char;
    pub fn mpv_command(ctx: *mut Handle, args: *mut *const c_char) -> c_int;
    pub fn mpv_free(data: *mut c_void);
    pub fn mpv_error_string(error: c_int) -> *const c_char;
    pub fn mpv_render_context_create(
        res: *mut *mut RenderContext,
        mpv: *mut Handle,
        params: *mut RenderParam,
    ) -> c_int;
    pub fn mpv_render_context_set_update_callback(
        ctx: *mut RenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    pub fn mpv_render_context_update(ctx: *mut RenderContext) -> u64;
    pub fn mpv_render_context_render(ctx: *mut RenderContext, params: *mut RenderParam) -> c_int;
    pub fn mpv_render_context_report_swap(ctx: *mut RenderContext);
    pub fn mpv_render_context_free(ctx: *mut RenderContext);
}

pub fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}

pub fn error(code: c_int) -> String {
    // SAFETY: mpv returns a static string for every error code.
    unsafe { CStr::from_ptr(mpv_error_string(code)) }.to_string_lossy().into_owned()
}

/// # Safety
/// `h` must be a live handle.
pub unsafe fn set_option(h: *mut Handle, name: &str, value: &str) {
    // SAFETY: `h` is live (the caller's contract); both strings outlive the call.
    let code = unsafe { mpv_set_option_string(h, cstr(name).as_ptr(), cstr(value).as_ptr()) };
    if code < 0 {
        log::warn!("mpv option {name}={value}: {}", error(code));
    }
}

/// # Safety
/// `h` must be a live handle.
pub unsafe fn set_property(h: *mut Handle, name: &str, value: &str) {
    // SAFETY: as in `set_option`.
    let code = unsafe { mpv_set_property_string(h, cstr(name).as_ptr(), cstr(value).as_ptr()) };
    if code < 0 {
        log::warn!("mpv property {name}={value}: {}", error(code));
    }
}

/// # Safety
/// `h` must be a live handle.
pub unsafe fn get_property(h: *mut Handle, name: &str) -> Option<String> {
    // SAFETY: as in `set_option`; the result is mpv's to free.
    let raw = unsafe { mpv_get_property_string(h, cstr(name).as_ptr()) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: a non-null, NUL-terminated string from mpv, copied before it is freed.
    let value = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
    // SAFETY: freed once, with mpv's own allocator.
    unsafe { mpv_free(raw.cast()) };
    Some(value)
}

/// # Safety
/// `h` must be a live handle.
pub unsafe fn command(h: *mut Handle, args: &[&str]) {
    let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: a live handle (the caller's contract) and a NULL-terminated
    // array of strings that outlive the call.
    let code = unsafe { mpv_command(h, ptrs.as_mut_ptr()) };
    if code < 0 {
        log::warn!("mpv command {args:?}: {}", error(code));
    }
}
