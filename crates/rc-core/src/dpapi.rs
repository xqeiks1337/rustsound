use anyhow::{Result, anyhow};
use std::ptr;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

const ENTROPY: &[u8] = b"Rustsound.Windows.DPAPI.Session.v1";
const LEGACY_ENTROPY: &[u8] = b"RustCloud.Windows.DPAPI.Session.v1";

/// Шифрует произвольные байты (например `oauth_token`) через нативный Windows DPAPI
/// с привязкой к текущему пользователю Windows.
pub fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    if plain.is_empty() {
        return Ok(Vec::new());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            ptr::null(),
            &entropy_blob,
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI CryptProtectData failed"));
    }

    let protected = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        LocalFree(out_blob.pbData as _);
        vec
    };
    Ok(protected)
}

/// Расшифровывает байты, ранее защищённые через `protect_bytes` (с поддержкой legacy entropy).
pub fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    if cipher.is_empty() {
        return Ok(Vec::new());
    }
    unprotect_with_entropy(cipher, ENTROPY)
        .or_else(|_| unprotect_with_entropy(cipher, LEGACY_ENTROPY))
}

fn unprotect_with_entropy(cipher: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            &entropy_blob,
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI CryptUnprotectData failed"));
    }

    let plain = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        LocalFree(out_blob.pbData as _);
        vec
    };
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_encrypts_and_decrypts_token() {
        let secret = b"2-298471-123456789-AbCdEfGhIjKlMn";
        let enc = protect_bytes(secret).expect("protect_bytes must succeed");
        assert_ne!(enc.as_slice(), secret);
        let dec = unprotect_bytes(&enc).expect("unprotect_bytes must succeed");
        assert_eq!(dec.as_slice(), secret);
    }
}
