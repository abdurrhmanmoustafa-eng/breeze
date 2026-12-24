//! API keys in Windows Credential Manager, one entry per endpoint. They are
//! never written to the settings file or to an error message.

use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

fn target(endpoint: &str) -> HSTRING {
    HSTRING::from(format!("{}/{endpoint}", crate::config::space()))
}

pub fn set(endpoint: &str, key: &str) -> Result<(), String> {
    let name = target(endpoint);
    let user = HSTRING::from("api-key");
    let mut blob = key.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr() as *mut _),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_ptr() as *mut _),
    };
    // SAFETY: every pointer in `cred` outlives the call, which copies them.
    let done = unsafe { CredWriteW(&cred, 0) };
    blob.fill(0);
    done.map_err(|e| format!("Windows Credential Manager could not save the key: {}", e.message()))
}

pub fn get(endpoint: &str) -> Option<String> {
    let name = target(endpoint);
    let mut out: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `out` is only read after success and freed once.
    unsafe {
        CredReadW(&name, CRED_TYPE_GENERIC, None, &mut out).ok()?;
        let c = &*out;
        let bytes = if c.CredentialBlob.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
        };
        let key = String::from_utf8(bytes.to_vec()).ok();
        CredFree(out as *const _);
        key.filter(|k| !k.is_empty())
    }
}

pub fn delete(endpoint: &str) -> Result<(), String> {
    // SAFETY: a plain call with a valid string.
    match unsafe { CredDeleteW(&target(endpoint), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() != ERROR_NOT_FOUND.to_hresult() => Err(format!("the key was not removed: {}", e.message())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_saved_read_and_removed() {
        let id = format!("test-{}", std::process::id());
        assert_eq!(get(&id), None);
        set(&id, "not-a-real-key-ü").unwrap();
        assert_eq!(get(&id).as_deref(), Some("not-a-real-key-ü"));
        delete(&id).unwrap();
        assert_eq!(get(&id), None);
        delete(&id).unwrap();
    }
}
