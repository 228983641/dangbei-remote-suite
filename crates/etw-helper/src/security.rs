use std::ffi::c_void;
use windows::core::{PCWSTR, Result as WinResult};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
    TokenElevation,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Owns a Windows `PSECURITY_DESCRIPTOR` allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`
/// and frees it via `LocalFree` on drop.
pub struct PipeSecurity {
    sd: PSECURITY_DESCRIPTOR,
    sa: SECURITY_ATTRIBUTES,
}

unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    pub fn from_sddl(sddl: &str) -> WinResult<Self> {
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        Ok(Self { sd, sa })
    }

    pub fn as_security_attributes(&mut self) -> *const SECURITY_ATTRIBUTES {
        &self.sa as *const SECURITY_ATTRIBUTES
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        if !self.sd.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.sd.0));
            }
            self.sd = PSECURITY_DESCRIPTOR::default();
        }
    }
}

/// Checks whether the current process token is elevated (Administrator / SYSTEM).
pub fn is_process_elevated() -> WinResult<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let result = (|| {
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret_len = 0u32;
            GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )?;
            Ok(elevation.TokenIsElevated != 0)
        })();
        let _ = CloseHandle(token);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_proto::ipc::ETW_PIPE_SDDL;

    #[test]
    fn parses_etw_pipe_sddl_cleanly() {
        let mut sec = PipeSecurity::from_sddl(ETW_PIPE_SDDL).expect("valid SDDL");
        assert!(!sec.as_security_attributes().is_null());
        unsafe {
            assert!(!(*sec.as_security_attributes()).lpSecurityDescriptor.is_null());
        }
    }

    #[test]
    fn queries_process_elevation_without_error() {
        let elevated = is_process_elevated().expect("TokenElevation query should succeed");
        let _ = elevated;
    }
}
