//! Native Windows DPAPI (`CryptProtectData` / `CryptUnprotectData`) helper.
//!
//! Byte-for-byte compatible with .NET `ProtectedData.Protect/Unprotect` using
//! `DataProtectionScope.CurrentUser` and null entropy, without spawning
//! `powershell.exe` (sub-millisecond latency, zero timeout/AV flakiness).

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    pub fn protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = plaintext.to_vec();
        let data_in = DataBlob {
            cb_data: u32::try_from(input.len()).map_err(|_| "DPAPI input too large".to_string())?,
            pb_data: input.as_mut_ptr(),
        };
        let mut data_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &data_in,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("CryptProtectData failed (Win32 error 0x{code:08X})"));
        }
        let result = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pb_data, data_out.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(data_out.pb_data as *mut c_void);
            out
        };
        Ok(result)
    }

    pub fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = ciphertext.to_vec();
        let data_in = DataBlob {
            cb_data: u32::try_from(input.len()).map_err(|_| "DPAPI input too large".to_string())?,
            pb_data: input.as_mut_ptr(),
        };
        let mut data_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &data_in,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("CryptUnprotectData failed (Win32 error 0x{code:08X})"));
        }
        let result = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pb_data, data_out.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(data_out.pb_data as *mut c_void);
            out
        };
        Ok(result)
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    pub fn protect(_plaintext: &[u8]) -> Result<Vec<u8>, String> {
        Err("Windows DPAPI is only available on Windows.".to_string())
    }
    pub fn unprotect(_ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        Err("Windows DPAPI is only available on Windows.".to_string())
    }
}

pub fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    win::unprotect(ciphertext)
}

#[cfg(test)]
pub fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    win::protect(plaintext)
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { B64_TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("Invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let val = |c: u8| -> Result<u8, String> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("Invalid base64 character".to_string()),
        }
    };
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

pub fn protect_base64(input_b64: &str) -> Result<String, String> {
    let plain = decode_base64(input_b64)?;
    let cipher = win::protect(&plain)?;
    Ok(encode_base64(&cipher))
}

pub fn unprotect_base64(input_b64: &str) -> Result<String, String> {
    let cipher = decode_base64(input_b64)?;
    let plain = win::unprotect(&cipher)?;
    Ok(encode_base64(&plain))
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_works() {
        let sample = encode_base64(b"{\"hello\":\"db-studio\"}");
        let encrypted = protect_base64(&sample).expect("protect");
        assert_ne!(encrypted, sample);
        let decrypted = unprotect_base64(&encrypted).expect("unprotect");
        assert_eq!(decrypted, sample);
    }
}
