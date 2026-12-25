//! Windows Server 2012 R2 RNG compatibility shim.
//!
//! Rust 1.78+ `std` imports `bcryptprimitives.dll!ProcessPrng` (Win10+) for
//! `HashMap` random seeds, and `getrandom 0.3/0.4` defaults to the same symbol.
//! Server 2012 R2 does not export `ProcessPrng`, so a binary with that import
//! fails to load with "entry point not found".
//!
//! Defining `__imp_ProcessPrng` + `ProcessPrng` here (with
//! `/FORCE:MULTIPLE` on the legacy channel) overrides the raw-dylib import and
//! routes calls to `advapi32.dll!SystemFunction036` (RtlGenRandom), which has
//! the same `BOOL (PVOID, ULONG)` ABI and is available since Windows XP.

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    type RtlGenRandomFn = unsafe extern "system" fn(*mut c_void, u32) -> u8;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(lpLibFileName: *const u8) -> usize;
        fn GetProcAddress(hModule: usize, lpProcName: *const u8) -> usize;
    }

    fn rtl_gen_random() -> RtlGenRandomFn {
        static FN: OnceLock<RtlGenRandomFn> = OnceLock::new();
        *FN.get_or_init(|| unsafe {
            let dll = LoadLibraryA(b"advapi32.dll\0".as_ptr());
            assert!(dll != 0, "advapi32.dll unavailable");
            let proc = GetProcAddress(dll, b"SystemFunction036\0".as_ptr());
            assert!(proc != 0, "RtlGenRandom unavailable");
            std::mem::transmute::<usize, RtlGenRandomFn>(proc)
        })
    }

    #[no_mangle]
    pub unsafe extern "system" fn ProcessPrng(pbdata: *mut u8, cbdata: usize) -> i32 {
        let f = rtl_gen_random();
        let mut done = 0usize;
        while done < cbdata {
            let chunk = (cbdata - done).min(u32::MAX as usize) as u32;
            if f(pbdata.add(done) as *mut c_void, chunk) != 1 {
                return 0;
            }
            done += chunk as usize;
        }
        1
    }

    #[no_mangle]
    pub static mut __imp_ProcessPrng: usize = 0;

    pub fn install() {
        // Set before any HashMap/Tauri random state is initialized.
        unsafe { __imp_ProcessPrng = ProcessPrng as *const () as usize; }
    }
}

pub fn install() {
    #[cfg(target_os = "windows")]
    imp::install();
}
