use std::env;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    AllocateAndInitializeSid, CheckTokenMembership, FreeSid, GetTokenInformation,
    SECURITY_NT_AUTHORITY, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevation,
    TokenElevationType, TokenElevationTypeFull, TokenElevationTypeLimited,
};
#[cfg(not(debug_assertions))]
use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const SECURITY_BUILTIN_DOMAIN_RID: u32 = 0x0000_0020;
const DOMAIN_ALIAS_RID_ADMINS: u32 = 0x0000_0220;

pub fn is_user_admin() -> bool {
    // SAFETY: Win32 token and SID queries on the current process; all handles and SIDs are freed before returning.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0 {
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut returned_len: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned_len,
            );
            if ok != 0 && elevation.TokenIsElevated != 0 {
                CloseHandle(token);
                return true;
            }

            // On UAC-enabled Windows, an administrator running a non-elevated process has
            // a split token (`TokenElevationTypeLimited`).
            let mut elev_type: TOKEN_ELEVATION_TYPE = 0;
            let ok_type = GetTokenInformation(
                token,
                TokenElevationType,
                (&mut elev_type as *mut TOKEN_ELEVATION_TYPE).cast(),
                std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
                &mut returned_len,
            );
            CloseHandle(token);
            if ok_type != 0
                && (elev_type == TokenElevationTypeFull || elev_type == TokenElevationTypeLimited)
            {
                return true;
            }
        }

        let mut admin_sid = std::ptr::null_mut();
        let nt_auth = SECURITY_NT_AUTHORITY;
        if AllocateAndInitializeSid(
            &nt_auth,
            2,
            SECURITY_BUILTIN_DOMAIN_RID,
            DOMAIN_ALIAS_RID_ADMINS,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut admin_sid,
        ) != 0
        {
            let mut is_member: i32 = 0;
            let ok = CheckTokenMembership(std::ptr::null_mut(), admin_sid, &mut is_member);
            FreeSid(admin_sid);
            if ok != 0 && is_member != 0 {
                return true;
            }
        }
        false
    }
}

/// Default Qt installation root on Windows:
/// - `$env:SystemDrive\Qt\` when running with administrator privileges
/// - `$env:USERPROFILE\Qt\` otherwise
pub fn default_qt_install_dir() -> PathBuf {
    if is_user_admin() {
        let sys_drive = env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let drive = sys_drive.trim_end_matches(['\\', '/']);
        PathBuf::from(format!("{drive}\\Qt"))
    } else if let Ok(profile) = env::var("USERPROFILE") {
        PathBuf::from(profile).join("Qt")
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("Qt")
    }
}

pub fn nproc() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

/// Detaches from the console if this process is the sole process attached to it
/// (e.g., when launched directly by clicking the executable icon).
/// In debug builds this is a no-op so the console remains available for debugging.
pub fn detach_console_if_owned() {
    #[cfg(not(debug_assertions))]
    // SAFETY: Win32 console queries on the current process; `pids` has capacity 2 matching `lpdwProcessCount`.
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        if count == 1 {
            FreeConsole();
        }
    }
}
