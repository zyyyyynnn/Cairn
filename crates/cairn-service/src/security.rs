// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Win32 security descriptors: the named pipe DACL and the access control of the service data
//! locations.

#[cfg(windows)]
use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
#[cfg(windows)]
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
#[cfg(windows)]
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES};

/// SDDL string granting Generic All to SYSTEM and Administrators, and Read/Write to Interactive Users:
/// `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)`
pub const DEFAULT_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";
pub const ADMIN_ONLY_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)";

/// Owner SYSTEM, group SYSTEM, and a protected DACL granting Generic All to SYSTEM and to the
/// built-in Administrators and to nobody else.
///
/// The DACL is protected so that nothing inherited from `%ProgramData%` — which grants
/// `BUILTIN\Users:(CI)(WD,AD,WEA,WA)` — survives inside the service data locations.
pub const RESTRICTED_SDDL: &str = "O:SYG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)";

#[cfg(windows)]
/// # Safety
/// A non-null SID must remain valid for the duration of the call.
pub(crate) unsafe fn sid_to_string(sid: PSID) -> String {
    let mut wide = std::ptr::null_mut();
    // SAFETY: The caller keeps the SID alive. On success Windows returns a null-terminated
    // UTF-16 buffer owned by this call, released with LocalFree after copying.
    unsafe {
        if sid.is_null() || ConvertSidToStringSidW(sid, &raw mut wide) == 0 || wide.is_null() {
            return "<unrenderable-sid>".to_string();
        }
        let mut len = 0;
        while *wide.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        let _ = LocalFree(wide.cast());
        text
    }
}

#[cfg(windows)]
pub struct SafeSecurityDescriptor {
    pub sa: SECURITY_ATTRIBUTES,
    sd_ptr: PSECURITY_DESCRIPTOR,
}

#[cfg(windows)]
impl SafeSecurityDescriptor {
    pub fn create(admin_only: bool) -> Result<Self, std::io::Error> {
        let sddl = if admin_only {
            ADMIN_ONLY_SDDL
        } else {
            DEFAULT_SDDL
        };

        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd_ptr: PSECURITY_DESCRIPTOR = std::ptr::null_mut();

        // SAFETY: `wide_sddl` is a null-terminated SDDL string and `sd_ptr` is a writable out
        // pointer; the optional size out-parameter is explicitly null.
        let created = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut sd_ptr,
                std::ptr::null_mut(),
            )
        };
        if created == 0 {
            // SAFETY: the failed conversion set the thread-local last-error value.
            let code = unsafe { GetLastError() };
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }

        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd_ptr,
            bInheritHandle: 0,
        };

        Ok(Self { sa, sd_ptr })
    }
}

#[cfg(windows)]
impl Drop for SafeSecurityDescriptor {
    fn drop(&mut self) {
        if !self.sd_ptr.is_null() {
            // SAFETY: the pointer was allocated by
            // `ConvertStringSecurityDescriptorToSecurityDescriptorW` and is freed exactly once.
            unsafe {
                let _ = LocalFree(self.sd_ptr);
            }
        }
    }
}

/// The service data locations, with their access control enforced.
#[derive(Clone, Debug)]
pub struct ServiceDataLayout {
    pub root: std::path::PathBuf,
    pub index_dir: std::path::PathBuf,
    pub content_dir: std::path::PathBuf,
    pub logs_dir: std::path::PathBuf,
    pub config_path: std::path::PathBuf,
    /// `service.toml` existed but was not owned and controlled by SYSTEM/Administrators. Its ACL has
    /// been repaired and its contents are not applied by this startup: because a standard account may
    /// create files in `%ProgramData%`, an unverified configuration file can have been planted for the
    /// `LocalSystem` service to hot-apply.
    pub config_untrusted: bool,
}

impl ServiceDataLayout {
    pub fn new(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            index_dir: root.join("index"),
            content_dir: root.join("content"),
            logs_dir: root.join("logs"),
            config_path: root.join("service.toml"),
            config_untrusted: false,
        }
    }

    /// Every location the service writes to, used for startup checks.
    pub fn writable_locations(&self) -> [std::path::PathBuf; 4] {
        [
            self.root.clone(),
            self.index_dir.clone(),
            self.content_dir.clone(),
            self.logs_dir.clone(),
        ]
    }
}

/// `%ProgramData%\Cairn`.
pub fn default_service_data_root() -> std::path::PathBuf {
    let program_data = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    program_data.join(cairn_protocol::product::PRODUCT_DIR_NAME)
}

struct RestorePrivilege {
    taken_here: bool,
}

impl Drop for RestorePrivilege {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.taken_here
            && let Err(reason) = windows_acl::disable_restore_privilege()
        {
            tracing::warn!(
                "SeRestorePrivilege could not be put back ({reason}); this process keeps the \
                     right to name any SID as an owner until it exits"
            );
        }
    }
}

// See docs/engineering/ipc-security.md#4-权限使用.
fn apply_ownership_privileges() -> RestorePrivilege {
    #[cfg(windows)]
    let taken_here = {
        match windows_acl::enable_take_ownership_privilege() {
            Ok(true) => {
                tracing::debug!("SeTakeOwnershipPrivilege was already enabled on this process");
            }
            Ok(false) => tracing::info!("enabled SeTakeOwnershipPrivilege on this process"),
            Err(reason) => tracing::warn!(
                "SeTakeOwnershipPrivilege is unavailable ({reason}); this process cannot claim \
                 ownership of a %ProgramData%\\Cairn it does not own"
            ),
        }

        match windows_acl::enable_restore_privilege() {
            Ok(true) => {
                tracing::debug!("SeRestorePrivilege was already enabled on this process");
                false
            }
            Ok(false) => {
                tracing::info!(
                    "enabled SeRestorePrivilege for the ownership repair; it is released once the \
                     tree is enforced"
                );
                true
            }
            Err(reason) => {
                tracing::warn!(
                    "SeRestorePrivilege is unavailable ({reason}); a %ProgramData%\\Cairn owned by \
                     another account cannot be restored to SYSTEM from this process. Run \
                     `CairnService --console` from an elevated prompt, or use the installed Windows \
                     service, which runs as LocalSystem and holds the privilege."
                );
                false
            }
        }
    };

    #[cfg(not(windows))]
    let taken_here = false;

    RestorePrivilege { taken_here }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocationPresence {
    Absent,
    Present,
    NotListable,
}

fn location_presence(path: &std::path::Path) -> LocationPresence {
    match std::fs::symlink_metadata(path) {
        Ok(_) => LocationPresence::Present,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => LocationPresence::Absent,
        Err(_) => LocationPresence::NotListable,
    }
}

/// Creates the service data tree and enforces the access control on every component of it.
///
/// An existing tree is never trusted: `%ProgramData%` grants `BUILTIN\Users` the right to create
/// files and directories, so a standard account can pre-empt `%ProgramData%\Cairn` and hand the
/// `LocalSystem` service a configuration it controls. Detection, repair, and — when the repair is not
/// possible from this process — refusal to continue are all part of this call.
/// Locations are handled strictly parent to child: each one is ensured to exist and immediately
/// locked down before the next is created, so a child is never created below an unchecked parent.
/// A root that cannot be locked down stops creation below it: absent children are not created,
/// while existing ones are still enforced in place; a child failure does not stop its siblings,
/// which still sit below the locked root. The first failure is returned instead of a layout, so
/// a partially locked tree is never handed to the service as if it were usable.
///
/// Only a location `location_presence` proves absent is created; one that exists while this process
/// is refused the query for it goes straight to the check, so its failure is the access-control
/// failure it is and not a creation failure.
pub fn prepare_data_layout(
    root: &std::path::Path,
) -> Result<ServiceDataLayout, DataDirectoryError> {
    let _ownership_privileges = apply_ownership_privileges();

    let mut layout = ServiceDataLayout::new(root);

    let mut failure = None;
    let mut root_locked = true;
    for (index, dir) in layout.writable_locations().into_iter().enumerate() {
        let mut may_enforce = true;
        match location_presence(&dir) {
            LocationPresence::Absent if !root_locked => {
                may_enforce = false;
            }
            LocationPresence::Absent => {
                if let Err(source) = std::fs::create_dir_all(&dir) {
                    let error = DataDirectoryError::Create {
                        path: dir.clone(),
                        source,
                    };
                    tracing::error!("could not create {}: {}", dir.display(), error);
                    may_enforce = false;
                    if index == 0 {
                        root_locked = false;
                    }
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
            }
            LocationPresence::Present => {}
            LocationPresence::NotListable => {
                tracing::warn!(
                    "{path} is already present but this process cannot read it, so it is not \
                     created again; its access control is enforced as it stands. If the tree belongs \
                     to another account, run `CairnService --console` from an elevated prompt or use the \
                     installed service, which runs as LocalSystem.",
                    path = dir.display()
                );
            }
        }
        if may_enforce && let Err(error) = enforce_restricted_acl(&dir) {
            tracing::error!("could not lock down {}: {}", dir.display(), error);
            if index == 0 {
                root_locked = false;
            }
            if failure.is_none() {
                failure = Some(error);
            }
        }
    }
    if layout.config_path.exists() {
        match inspect_path_trust(&layout.config_path) {
            Ok(Some(trust)) => {
                if let Err(error) = enforce_restricted_acl(&layout.config_path) {
                    tracing::error!(
                        "could not lock down {}: {}",
                        layout.config_path.display(),
                        error
                    );
                    if failure.is_none() {
                        failure = Some(error);
                    }
                } else {
                    layout.config_untrusted = !(trust.owner_trusted && trust.acl_compliant);
                    if layout.config_untrusted {
                        tracing::error!(
                            "{} was writable outside SYSTEM/Administrators ({}); the ACL was repaired and the \
 file is ignored for this startup. Re-create it through the elevated helper.",
                            layout.config_path.display(),
                            trust.summary()
                        );
                    }
                }
            }
            Ok(None) => {
                if failure.is_none() {
                    failure = Some(DataDirectoryError::Inspect {
                        path: layout.config_path.clone(),
                        reason: "configuration file could not be read".to_string(),
                    });
                }
            }
            Err(error) => {
                if failure.is_none() {
                    failure = Some(error);
                }
            }
        }
    }

    if let Some(error) = failure {
        return Err(error);
    }

    Ok(layout)
}

/// Applies [`RESTRICTED_SDDL`] to one path and verifies the result. Every write of the service
/// configuration goes through this, so the file never exists with an inherited user-writable DACL.
///
/// The protected DACL and the owner are written as two independent operations: a refusal to
/// restore ownership is reported, but it never cancels the DACL lockdown. See
/// `windows_acl::enforce`.
pub fn enforce_restricted_acl(path: &std::path::Path) -> Result<(), DataDirectoryError> {
    #[cfg(windows)]
    {
        windows_acl::enforce(path)
    }
    #[cfg(not(windows))]
    {
        Err(DataDirectoryError::Repair {
            path: path.to_path_buf(),
            reason: "descriptor control is implemented for Windows only".to_string(),
        })
    }
}

/// Ownership and DACL state of one path, enough to decide whether the service may use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathTrust {
    pub path: std::path::PathBuf,
    /// String form of the owner SID.
    pub owner: String,
    /// Owner is SYSTEM or the built-in Administrators group.
    pub owner_trusted: bool,
    /// DACL is protected and grants access to nothing but SYSTEM and Administrators.
    pub acl_compliant: bool,
    /// Everything that makes this path unusable as it stands, for logs and error messages.
    pub untrusted_grants: Vec<String>,
}

impl PathTrust {
    pub fn summary(&self) -> String {
        format!(
            "owner {} (trusted: {}), DACL compliant: {}, unexpected grants: {:?}",
            self.owner, self.owner_trusted, self.acl_compliant, self.untrusted_grants
        )
    }
}

/// Reads the current owner and DACL of `path`. `Ok(None)` when the path does not exist yet.
pub fn inspect_path_trust(path: &std::path::Path) -> Result<Option<PathTrust>, DataDirectoryError> {
    #[cfg(windows)]
    {
        windows_acl::inspect(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(None)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DataDirectoryError {
    #[error("{path} is a reparse point; a LocalSystem process must not follow it")]
    ReparsePoint { path: std::path::PathBuf },
    #[error("could not create {path}: {source}")]
    Create {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("could not read the security descriptor of {path}: {reason}")]
    Inspect {
        path: std::path::PathBuf,
        reason: String,
    },
    #[error("could not apply the SYSTEM/Administrators descriptor on {path}: {reason}")]
    Repair {
        path: std::path::PathBuf,
        reason: String,
    },
    #[error(
        "{path} is owned by {owner}; restoring a trusted owner needs SeRestorePrivilege enabled, which lets this process name any SID as owner ({reason})"
    )]
    Ownership {
        path: std::path::PathBuf,
        owner: String,
        reason: String,
    },
    #[error("{path} still grants access outside SYSTEM/Administrators after repair: {detail}")]
    NotRemediated {
        path: std::path::PathBuf,
        detail: String,
    },
}

#[cfg(windows)]
mod windows_acl;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(windows)]
    fn is_ci() -> bool {
        std::env::var("CI").is_ok_and(|v| {
            let v = v.trim();
            !v.is_empty() && !v.eq_ignore_ascii_case("false") && v != "0"
        })
    }

    #[cfg(windows)]
    fn apply_sddl(path: &std::path::Path, sddl: &str) -> Result<(), DataDirectoryError> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW};
        use windows_sys::Win32::Security::{
            ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
            PROTECTED_DACL_SECURITY_INFORMATION,
        };

        struct DescriptorGuard(PSECURITY_DESCRIPTOR);
        impl Drop for DescriptorGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
                    let _ = unsafe { LocalFree(self.0) };
                }
            }
        }

        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut raw: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `wide_sddl` is a null-terminated SDDL string and `raw` is a writable out pointer;
        // the optional size out-parameter is explicitly null.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut raw,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(DataDirectoryError::Repair {
                path: path.to_path_buf(),
                reason: format!("{sddl} could not be parsed"),
            });
        }
        let guard = DescriptorGuard(raw);

        let mut dacl_present = 0i32;
        let mut dacl_ptr: *mut ACL = std::ptr::null_mut();
        let mut defaulted = 0i32;
        // SAFETY: `guard.0` holds a live security descriptor from the conversion above.
        if unsafe {
            GetSecurityDescriptorDacl(
                guard.0,
                &raw mut dacl_present,
                &raw mut dacl_ptr,
                &raw mut defaulted,
            )
        } == 0
        {
            return Err(DataDirectoryError::Repair {
                path: path.to_path_buf(),
                reason: "descriptor DACL could not be read".to_string(),
            });
        }
        if dacl_present == 0 || dacl_ptr.is_null() {
            return Err(DataDirectoryError::Repair {
                path: path.to_path_buf(),
                reason: format!("{sddl} carries no readable DACL"),
            });
        }

        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide_path` is null-terminated and `dacl_ptr` points inside `guard.0`.
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl_ptr,
                std::ptr::null(),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(DataDirectoryError::Repair {
                path: path.to_path_buf(),
                reason: format!("SetNamedSecurityInfoW failed: {status:#x}"),
            })
        }
    }

    #[cfg(windows)]
    fn take_ownership_privilege_is_effective() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
        use windows_sys::Win32::Security::{
            LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, PRIVILEGE_SET, PrivilegeCheck,
            SE_TAKE_OWNERSHIP_NAME, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        // SAFETY: `luid` is a writable out-parameter that outlives the call.
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), SE_TAKE_OWNERSHIP_NAME, &raw mut luid) }
            == 0
        {
            return false;
        }
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: TOKEN_QUERY queries the current process token without modifying it.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return false;
        }
        let mut required = PRIVILEGE_SET {
            PrivilegeCount: 1,
            Control: 0,
            Privilege: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: 0,
            }],
        };
        let mut result = 0i32;
        // SAFETY: `token` is open and `required`/`result` outlive the call.
        let ok = unsafe { PrivilegeCheck(token, &raw mut required, &raw mut result) } != 0
            && result != 0;
        // SAFETY: `token` was opened above.
        let _ = unsafe { CloseHandle(token) };
        ok
    }

    #[test]
    fn restricted_descriptor_grants_nothing_to_users() {
        let dacl = &RESTRICTED_SDDL[RESTRICTED_SDDL.find("D:").expect("DACL present")..];
        assert!(
            dacl.starts_with("D:P"),
            "inheritance must be disabled: {dacl}"
        );
        assert!(dacl.contains("(A;;GA;;;SY)"), "{dacl}");
        assert!(dacl.contains("(A;;GA;;;BA)"), "{dacl}");
        for forbidden in ["IU", "BU", "WD", "WO", "AU", "S-1-5-32-545", "S-1-1-0"] {
            assert!(
                !RESTRICTED_SDDL.contains(forbidden),
                "{forbidden} must not be granted"
            );
        }
        assert!(
            RESTRICTED_SDDL.starts_with("O:SYG:SY"),
            "owner and group must be SYSTEM"
        );
    }

    #[test]
    fn data_layout_paths_match_set_02() {
        let layout = ServiceDataLayout::new(std::path::Path::new(r"C:\ProgramData\Cairn"));
        assert_eq!(layout.root, PathBuf::from(r"C:\ProgramData\Cairn"));
        assert_eq!(
            layout.index_dir,
            PathBuf::from(r"C:\ProgramData\Cairn\index")
        );
        assert_eq!(
            layout.content_dir,
            PathBuf::from(r"C:\ProgramData\Cairn\content")
        );
        assert_eq!(layout.logs_dir, PathBuf::from(r"C:\ProgramData\Cairn\logs"));
        assert_eq!(
            layout.config_path,
            PathBuf::from(r"C:\ProgramData\Cairn\service.toml")
        );
        assert!(!layout.config_untrusted);
        assert_eq!(layout.writable_locations().len(), 4);
    }

    #[test]
    fn location_presence_only_calls_a_missing_path_absent() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let base = std::env::temp_dir().join(format!(
            "cairn-presence-probe-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&base).expect("probe base");
        let present = base.join("index");
        std::fs::create_dir_all(&present).expect("probe directory");
        let file = base.join("service.toml");
        std::fs::write(&file, "").expect("probe file");

        assert_eq!(location_presence(&present), LocationPresence::Present);
        assert_eq!(
            location_presence(&base.join("logs")),
            LocationPresence::Absent,
            "a location that was never created must still be creatable"
        );
        assert_eq!(location_presence(&file), LocationPresence::Present);
        assert_eq!(
            location_presence(&base.join("absent-parent").join("index")),
            LocationPresence::Absent
        );

        std::fs::remove_dir_all(&base).expect("probe base removable");
    }

    #[test]
    fn pipe_dacl_keeps_standard_users_able_to_connect() {
        assert!(DEFAULT_SDDL.contains("SY"), "{DEFAULT_SDDL}");
        assert!(DEFAULT_SDDL.contains("BA"), "{DEFAULT_SDDL}");
        assert!(DEFAULT_SDDL.contains("(A;;GRGW;;;IU)"), "{DEFAULT_SDDL}");
        assert!(!DEFAULT_SDDL.contains("NU"), "{DEFAULT_SDDL}");
        assert!(!DEFAULT_SDDL.contains("WD"), "{DEFAULT_SDDL}");

        assert!(ADMIN_ONLY_SDDL.contains("SY"), "{ADMIN_ONLY_SDDL}");
        assert!(ADMIN_ONLY_SDDL.contains("BA"), "{ADMIN_ONLY_SDDL}");
        assert!(!ADMIN_ONLY_SDDL.contains("IU"), "{ADMIN_ONLY_SDDL}");
        assert!(!ADMIN_ONLY_SDDL.contains("NU"), "{ADMIN_ONLY_SDDL}");
        assert!(!ADMIN_ONLY_SDDL.contains("WD"), "{ADMIN_ONLY_SDDL}");

        #[cfg(windows)]
        {
            let default_sd = SafeSecurityDescriptor::create(false)
                .expect("default pipe security descriptor builds cleanly");
            assert!(!default_sd.sa.lpSecurityDescriptor.is_null());

            let admin_sd = SafeSecurityDescriptor::create(true)
                .expect("admin-only pipe security descriptor builds cleanly");
            assert!(!admin_sd.sa.lpSecurityDescriptor.is_null());
        }
    }

    #[test]
    fn untrusted_grant_summary_names_the_offender() {
        let trust = PathTrust {
            path: PathBuf::from(r"C:\ProgramData\Cairn"),
            owner: "S-1-5-21-1-1-1-1001".to_string(),
            owner_trusted: false,
            acl_compliant: false,
            untrusted_grants: vec!["S-1-5-32-545 holds 0x1201bf".to_string()],
        };
        let summary = trust.summary();
        assert!(summary.contains("S-1-5-32-545"), "{summary}");
        assert!(summary.contains("trusted: false"), "{summary}");
    }

    #[cfg(windows)]
    fn fresh_probe_root(prefix: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!("cairn-{prefix}-{}-{stamp}", std::process::id()))
    }

    #[cfg(windows)]
    #[test]
    fn enforce_locks_a_real_directory_down_and_reports_ownership_needs() {
        let probe = fresh_probe_root("acl-probe");
        std::fs::create_dir_all(&probe).expect("probe directory");

        let result = enforce_restricted_acl(&probe);
        let trust = inspect_path_trust(&probe)
            .expect("inspection after repair")
            .expect("probe still present");

        let cleanup = apply_sddl(&probe, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)");
        let removed = std::fs::remove_dir(&probe);

        assert!(
            trust.acl_compliant,
            "DACL not locked down: {}",
            trust.summary()
        );
        match result {
            Ok(()) => assert!(trust.owner_trusted, "{}", trust.summary()),
            Err(DataDirectoryError::Ownership { owner, .. }) => {
                assert!(!trust.owner_trusted);
                assert_ne!(owner, "S-1-5-18");
            }
            Err(other) => panic!("unexpected failure: {other}"),
        }
        cleanup.expect("cleanup descriptor");
        removed.expect("probe directory removable after cleanup");
    }

    #[cfg(windows)]
    #[test]
    fn a_partial_grant_is_not_mistaken_for_the_restricted_descriptor() {
        let probe = fresh_probe_root("mask-probe");
        std::fs::create_dir_all(&probe).expect("probe directory");

        apply_sddl(&probe, "D:P(A;;GR;;;SY)(A;;GR;;;BA)")
            .expect("write a partial-grant descriptor");
        let trust = inspect_path_trust(&probe)
            .expect("inspect")
            .expect("present");
        assert!(
            !trust.acl_compliant,
            "a read-only grant passed: {}",
            trust.summary()
        );
        assert!(
            trust
                .untrusted_grants
                .iter()
                .any(|grant| grant.contains("partial mask")),
            "{:?}",
            trust.untrusted_grants
        );

        apply_sddl(&probe, RESTRICTED_SDDL).expect("write the restricted descriptor");
        let trust = inspect_path_trust(&probe)
            .expect("inspect")
            .expect("present");
        assert!(trust.acl_compliant, "{}", trust.summary());

        apply_sddl(&probe, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)").expect("cleanup descriptor");
        std::fs::remove_dir(&probe).expect("probe removable after cleanup");
    }

    fn assert_writable_locations_compliant(layout: &ServiceDataLayout, require_present: bool) {
        for dir in layout.writable_locations() {
            let Some(trust) = inspect_path_trust(&dir).expect("inspect") else {
                assert!(!require_present, "{} must exist", dir.display());
                continue;
            };
            assert!(
                trust.acl_compliant,
                "{}: {}",
                dir.display(),
                trust.summary()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn prepare_data_layout_creates_every_service_location_or_refuses_to_continue() {
        let probe = fresh_probe_root("tree-probe");
        let outcome = prepare_data_layout(&probe);
        let layout = ServiceDataLayout::new(&probe);

        let root_trust = inspect_path_trust(&layout.root)
            .expect("inspect root")
            .unwrap_or_else(|| panic!("{} must exist", layout.root.display()));
        assert!(root_trust.acl_compliant, "{}", root_trust.summary());
        match &outcome {
            Ok(created) => {
                assert_eq!(created.root, probe);
                assert_writable_locations_compliant(&layout, true);
            }
            Err(DataDirectoryError::Create { path, .. }) if path == &layout.index_dir => {}
            Err(
                DataDirectoryError::Ownership { .. } | DataDirectoryError::NotRemediated { .. },
            ) => {
                assert_writable_locations_compliant(&layout, false);
            }
            Err(other) => panic!("unexpected failure: {other}"),
        }

        let _ = apply_sddl(&probe, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)");
        for dir in [&layout.logs_dir, &layout.content_dir, &layout.index_dir] {
            let _ = apply_sddl(dir, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)");
            let _ = std::fs::remove_dir(dir);
        }
        let _ = std::fs::remove_dir(&probe);
    }

    #[cfg(windows)]
    #[test]
    fn an_existing_but_unlistable_tree_is_enforced_rather_than_failed_to_create() {
        let probe = fresh_probe_root("unlistable-tree");
        let layout = ServiceDataLayout::new(&probe);
        for dir in layout.writable_locations() {
            std::fs::create_dir_all(&dir).expect("probe tree");
        }

        apply_sddl(
            &probe,
            "D:P(D;;LCFX;;;WD)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)",
        )
        .expect("lock the probe root down");

        let cleanup = |probe: &std::path::Path| {
            let _ = apply_sddl(probe, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)");
            for dir in ServiceDataLayout::new(probe).writable_locations() {
                let _ = apply_sddl(&dir, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;CO)");
            }
            let _ = std::fs::remove_dir_all(probe);
        };

        assert_eq!(
            location_presence(&layout.index_dir),
            LocationPresence::NotListable,
            "the deny-list ACL must make the probe root unlistable for this token"
        );

        assert_eq!(
            location_presence(&probe.join("never-created")),
            LocationPresence::Absent,
            "a missing location stopped being recognised as creatable behind a locked-down parent"
        );

        match prepare_data_layout(&probe) {
            Ok(created) => assert_eq!(created.root, probe),
            Err(error) => {
                assert!(
                    !matches!(error, DataDirectoryError::Create { .. }),
                    "an existing tree was reported as un-creatable: {error}"
                );
                assert!(
                    matches!(
                        error,
                        DataDirectoryError::Ownership { .. }
                            | DataDirectoryError::Repair { .. }
                            | DataDirectoryError::NotRemediated { .. }
                            | DataDirectoryError::Inspect { .. }
                    ),
                    "unexpected failure category: {error}"
                );
            }
        }

        let trust = inspect_path_trust(&layout.index_dir)
            .expect("inspect index")
            .expect("index still present");
        assert!(
            trust.acl_compliant,
            "index was never locked down: {}",
            trust.summary()
        );

        cleanup(&probe);
    }

    #[cfg(windows)]
    #[test]
    fn reparse_point_is_refused_instead_of_followed() {
        let base = std::env::temp_dir().join(format!("cairn-link-probe-{}", std::process::id()));
        let target = base.join("target");
        let link = base.join("link");
        std::fs::create_dir_all(&target).expect("target directory");

        let junction = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output();
        let made = junction.as_ref().is_ok_and(|out| out.status.success());

        if !made {
            if is_ci() {
                let detail = match &junction {
                    Ok(out) => format!(
                        "status {}; stderr: {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ),
                    Err(err) => format!("spawn error: {err}"),
                };
                panic!(
                    "junction creation failed in CI ({detail}); reparse check cannot be skipped"
                );
            }
            eprintln!("junction could not be created; reparse check not exercised");
            let _ = std::fs::remove_dir(&link);
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        let error = enforce_restricted_acl(&link)
            .expect_err("a junction must never be followed by a privileged process");
        assert!(
            matches!(error, DataDirectoryError::ReparsePoint { .. }),
            "unexpected: {error}"
        );
        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn the_privilege_report_agrees_with_the_token_that_holds_it() {
        let adjusted = windows_acl::enable_take_ownership_privilege();
        let in_effect = take_ownership_privilege_is_effective();

        match adjusted {
            Ok(_) => assert!(
                in_effect,
                "claimed the privilege is usable while the token does not hold it enabled"
            ),
            Err(reason) => assert!(
                !in_effect,
                "reported {reason} while the token does hold the privilege enabled"
            ),
        }
    }
}
