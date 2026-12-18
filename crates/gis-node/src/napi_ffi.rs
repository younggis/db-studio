//! Minimal, zero-dependency Node-API v8 C ABI shim.
//!
//! Resolves `napi_*` functions dynamically from the host `node.exe` process
//! (Windows `GetModuleHandleA(NULL)` + `GetProcAddress`, Unix `dlsym(RTLD_DEFAULT, ...)`).
//! This guarantees:
//! - Single binary ABI compatibility across Node 18.20.8 (Windows Server 2012 R2)
//!   and Node 20/22/24/26 (Modern Windows / Linux).
//! - Zero compile-time `node.lib` dependency and zero Windows 10+ API imports.

#![allow(non_camel_case_types, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::OnceLock;

pub type napi_env = *mut c_void;
pub type napi_value = *mut c_void;
pub type napi_callback_info = *mut c_void;
pub type napi_deferred = *mut c_void;
pub type napi_async_work = *mut c_void;

pub type napi_status = i32;
pub const napi_ok: napi_status = 0;

pub type napi_callback =
    unsafe extern "C" fn(env: napi_env, info: napi_callback_info) -> napi_value;
pub type napi_async_execute_callback = unsafe extern "C" fn(env: napi_env, data: *mut c_void);
pub type napi_async_complete_callback =
    unsafe extern "C" fn(env: napi_env, status: napi_status, data: *mut c_void);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleA(lpModuleName: *const c_char) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
}

unsafe fn lookup_symbol(name: &[u8]) -> *mut c_void {
    #[cfg(windows)]
    {
        let module = GetModuleHandleA(ptr::null());
        if module.is_null() {
            return ptr::null_mut();
        }
        GetProcAddress(module, name.as_ptr() as *const c_char)
    }
    #[cfg(not(windows))]
    {
        libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr() as *const c_char)
    }
}

pub struct NapiApi {
    pub create_function: unsafe extern "C" fn(
        env: napi_env,
        utf8name: *const c_char,
        length: usize,
        cb: napi_callback,
        data: *mut c_void,
        result: *mut napi_value,
    ) -> napi_status,
    pub set_named_property: unsafe extern "C" fn(
        env: napi_env,
        object: napi_value,
        utf8name: *const c_char,
        value: napi_value,
    ) -> napi_status,
    pub get_cb_info: unsafe extern "C" fn(
        env: napi_env,
        cbinfo: napi_callback_info,
        argc: *mut usize,
        argv: *mut napi_value,
        this_arg: *mut napi_value,
        data: *mut *mut c_void,
    ) -> napi_status,
    pub create_string_utf8: unsafe extern "C" fn(
        env: napi_env,
        str_: *const c_char,
        length: usize,
        result: *mut napi_value,
    ) -> napi_status,
    pub get_value_string_utf8: unsafe extern "C" fn(
        env: napi_env,
        value: napi_value,
        buf: *mut c_char,
        bufsize: usize,
        result: *mut usize,
    ) -> napi_status,
    pub create_buffer_copy: unsafe extern "C" fn(
        env: napi_env,
        length: usize,
        data: *const c_void,
        result_data: *mut *mut c_void,
        result: *mut napi_value,
    ) -> napi_status,
    pub get_buffer_info: unsafe extern "C" fn(
        env: napi_env,
        value: napi_value,
        data: *mut *mut c_void,
        length: *mut usize,
    ) -> napi_status,
    pub create_error: unsafe extern "C" fn(
        env: napi_env,
        code: napi_value,
        msg: napi_value,
        result: *mut napi_value,
    ) -> napi_status,
    pub throw_error: unsafe extern "C" fn(
        env: napi_env,
        code: *const c_char,
        msg: *const c_char,
    ) -> napi_status,
    pub get_undefined: unsafe extern "C" fn(env: napi_env, result: *mut napi_value) -> napi_status,
    pub create_promise: unsafe extern "C" fn(
        env: napi_env,
        deferred: *mut napi_deferred,
        promise: *mut napi_value,
    ) -> napi_status,
    pub resolve_deferred: unsafe extern "C" fn(
        env: napi_env,
        deferred: napi_deferred,
        resolution: napi_value,
    ) -> napi_status,
    pub reject_deferred: unsafe extern "C" fn(
        env: napi_env,
        deferred: napi_deferred,
        rejection: napi_value,
    ) -> napi_status,
    pub create_async_work: unsafe extern "C" fn(
        env: napi_env,
        async_resource: napi_value,
        async_resource_name: napi_value,
        execute: napi_async_execute_callback,
        complete: napi_async_complete_callback,
        data: *mut c_void,
        result: *mut napi_async_work,
    ) -> napi_status,
    pub queue_async_work:
        unsafe extern "C" fn(env: napi_env, work: napi_async_work) -> napi_status,
    pub delete_async_work:
        unsafe extern "C" fn(env: napi_env, work: napi_async_work) -> napi_status,
}

unsafe impl Send for NapiApi {}
unsafe impl Sync for NapiApi {}

static NAPI: OnceLock<NapiApi> = OnceLock::new();

macro_rules! load_fn {
    ($name:literal) => {{
        let sym = lookup_symbol(concat!($name, "\0").as_bytes());
        assert!(!sym.is_null(), concat!("Missing Node-API symbol: ", $name));
        std::mem::transmute(sym)
    }};
}

pub fn api() -> &'static NapiApi {
    NAPI.get_or_init(|| unsafe {
        NapiApi {
            create_function: load_fn!("napi_create_function"),
            set_named_property: load_fn!("napi_set_named_property"),
            get_cb_info: load_fn!("napi_get_cb_info"),
            create_string_utf8: load_fn!("napi_create_string_utf8"),
            get_value_string_utf8: load_fn!("napi_get_value_string_utf8"),
            create_buffer_copy: load_fn!("napi_create_buffer_copy"),
            get_buffer_info: load_fn!("napi_get_buffer_info"),
            create_error: load_fn!("napi_create_error"),
            throw_error: load_fn!("napi_throw_error"),
            get_undefined: load_fn!("napi_get_undefined"),
            create_promise: load_fn!("napi_create_promise"),
            resolve_deferred: load_fn!("napi_resolve_deferred"),
            reject_deferred: load_fn!("napi_reject_deferred"),
            create_async_work: load_fn!("napi_create_async_work"),
            queue_async_work: load_fn!("napi_queue_async_work"),
            delete_async_work: load_fn!("napi_delete_async_work"),
        }
    })
}

pub unsafe fn export_fn(env: napi_env, exports: napi_value, name: &str, cb: napi_callback) {
    let cname = CString::new(name).expect("valid function name");
    let mut func: napi_value = ptr::null_mut();
    let status = (api().create_function)(
        env,
        cname.as_ptr(),
        name.len(),
        cb,
        ptr::null_mut(),
        &mut func,
    );
    if status == napi_ok {
        let _ = (api().set_named_property)(env, exports, cname.as_ptr(), func);
    }
}

pub unsafe fn read_string_arg(env: napi_env, value: napi_value) -> Result<String, String> {
    let mut len: usize = 0;
    let status = (api().get_value_string_utf8)(env, value, ptr::null_mut(), 0, &mut len);
    if status != napi_ok {
        return Err("Expected UTF-8 string argument".to_string());
    }
    let mut buf = vec![0u8; len + 1];
    let mut written: usize = 0;
    let status = (api().get_value_string_utf8)(
        env,
        value,
        buf.as_mut_ptr() as *mut c_char,
        buf.len(),
        &mut written,
    );
    if status != napi_ok {
        return Err("Failed to read UTF-8 string argument".to_string());
    }
    buf.truncate(written);
    String::from_utf8(buf).map_err(|e| format!("Invalid UTF-8 string: {e}"))
}

pub unsafe fn get_single_string_arg(
    env: napi_env,
    info: napi_callback_info,
) -> Result<String, String> {
    let mut argc: usize = 1;
    let mut argv: [napi_value; 1] = [ptr::null_mut()];
    let status = (api().get_cb_info)(
        env,
        info,
        &mut argc,
        argv.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
    );
    if status != napi_ok || argc < 1 {
        return Err("Expected 1 string argument".to_string());
    }
    read_string_arg(env, argv[0])
}

pub unsafe fn get_optional_string_arg(
    env: napi_env,
    info: napi_callback_info,
) -> Result<Option<String>, String> {
    let mut argc: usize = 1;
    let mut argv: [napi_value; 1] = [ptr::null_mut()];
    let status = (api().get_cb_info)(
        env,
        info,
        &mut argc,
        argv.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
    );
    if status != napi_ok {
        return Err("Failed to read callback arguments".to_string());
    }
    if argc == 0 {
        return Ok(None);
    }
    read_string_arg(env, argv[0]).map(Some)
}

pub unsafe fn create_js_string(env: napi_env, text: &str) -> napi_value {
    let mut result: napi_value = ptr::null_mut();
    let _ = (api().create_string_utf8)(env, text.as_ptr() as *const c_char, text.len(), &mut result);
    result
}

pub unsafe fn throw_js_error(env: napi_env, msg: &str) -> napi_value {
    let clean = msg.replace('\0', " ");
    let cmsg = CString::new(clean).unwrap_or_else(|_| {
        CStr::from_bytes_with_nul(b"Native GIS error\0")
            .unwrap()
            .to_owned()
    });
    let _ = (api().throw_error)(env, ptr::null(), cmsg.as_ptr());
    ptr::null_mut()
}

pub unsafe fn js_undefined(env: napi_env) -> napi_value {
    let mut result: napi_value = ptr::null_mut();
    let _ = (api().get_undefined)(env, &mut result);
    result
}

/// Runs a blocking Rust closure on libuv's worker threadpool and resolves/rejects
/// a JS Promise with a UTF-8 JSON string result.
pub unsafe fn spawn_async_json<F>(env: napi_env, resource_name: &str, task: F) -> napi_value
where
    F: FnOnce() -> Result<String, String> + Send + 'static,
{
    struct AsyncPayload {
        deferred: napi_deferred,
        work: napi_async_work,
        task: Option<Box<dyn FnOnce() -> Result<String, String> + Send>>,
        outcome: Option<Result<String, String>>,
    }

    unsafe extern "C" fn execute(_env: napi_env, data: *mut c_void) {
        let payload = &mut *(data as *mut AsyncPayload);
        if let Some(task) = payload.task.take() {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
                .unwrap_or_else(|_| Err("Native GIS task panicked".to_string()));
            payload.outcome = Some(outcome);
        }
    }

    unsafe extern "C" fn complete(env: napi_env, _status: napi_status, data: *mut c_void) {
        let payload = Box::from_raw(data as *mut AsyncPayload);
        let outcome = payload
            .outcome
            .unwrap_or_else(|| Err("Native GIS task produced no result".to_string()));
        match outcome {
            Ok(json) => {
                let value = create_js_string(env, &json);
                let _ = (api().resolve_deferred)(env, payload.deferred, value);
            }
            Err(err_msg) => {
                let msg_val = create_js_string(env, &err_msg);
                let mut err_obj: napi_value = ptr::null_mut();
                let _ = (api().create_error)(env, ptr::null_mut(), msg_val, &mut err_obj);
                let _ = (api().reject_deferred)(env, payload.deferred, err_obj);
            }
        }
        let _ = (api().delete_async_work)(env, payload.work);
    }

    let mut deferred: napi_deferred = ptr::null_mut();
    let mut promise: napi_value = ptr::null_mut();
    if (api().create_promise)(env, &mut deferred, &mut promise) != napi_ok {
        return throw_js_error(env, "Failed to create Promise in native GIS addon");
    }

    let payload = Box::new(AsyncPayload {
        deferred,
        work: ptr::null_mut(),
        task: Some(Box::new(task)),
        outcome: None,
    });
    let payload_ptr = Box::into_raw(payload);
    let name_val = create_js_string(env, resource_name);
    let mut work: napi_async_work = ptr::null_mut();
    let status = (api().create_async_work)(
        env,
        ptr::null_mut(),
        name_val,
        execute,
        complete,
        payload_ptr as *mut c_void,
        &mut work,
    );
    if status != napi_ok {
        let _ = Box::from_raw(payload_ptr);
        return throw_js_error(env, "Failed to create async work in native GIS addon");
    }
    (*payload_ptr).work = work;
    if (api().queue_async_work)(env, work) != napi_ok {
        let _ = (api().delete_async_work)(env, work);
        let _ = Box::from_raw(payload_ptr);
        return throw_js_error(env, "Failed to queue async work in native GIS addon");
    }
    promise
}
