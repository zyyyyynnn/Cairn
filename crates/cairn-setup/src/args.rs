// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed command lines for `CairnSetup.exe` and `CairnUninstall.exe`.
//!
//! A bare launch opens the window; the updater passes `/quiet /restart-app /expected-sha256
//! <hash>`. Any other token is refused instead of ignored: silently dropping a mistyped
//! `--expected-sha256` would turn a verified silent update into an unverified install.

const QUIET_FLAGS: [&str; 5] = ["--quiet", "/quiet", "-quiet", "/s", "-s"];
const RESTART_FLAGS: [&str; 3] = ["--restart-app", "/restart-app", "-restart-app"];
const RESTART_FLAG_NAME: &str = "--restart-app";
const SHA256_FLAGS: [&str; 3] = ["--expected-sha256", "/expected-sha256", "-expected-sha256"];
const SHA256_FLAG_NAME: &str = "--expected-sha256";
const SHA256_HEX_LENGTH: usize = 64;
const INSTALL_DIR_FLAG: &str = "--install-dir";
const PROGRAM_FILES_FLAG: &str = "--program-files";

/// Presentation of an accepted setup command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupMode {
    /// Open the GPUI installer window.
    Window,
    /// Run the unattended path used by the updater and by `QuietUninstallString`.
    Quiet,
}

/// A parsed `CairnSetup` command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupArguments {
    pub mode: SetupMode,
    pub restart_app: bool,
    pub expected_sha256: Option<String>,
}

/// A parsed `CairnUninstall` command line. The uninstaller takes no update-specific flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UninstallArguments {
    pub mode: SetupMode,
}

/// A parsed `CairnInstallGuard` command line. Both folder arguments are mandatory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardArguments {
    /// The install folder the MSI received.
    pub install_dir: String,
    /// The Program Files root the folder must live under.
    pub program_files: String,
}

/// Why a command line was refused. The binaries report these as a usage failure (exit code 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgumentError {
    Unknown(String),
    MissingValue(&'static str),
    MissingFlag(&'static str),
    InvalidValue { flag: &'static str, value: String },
    Duplicate(&'static str),
    UpdateFlagsRequireQuiet(&'static str),
}

impl std::fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(argument) => write!(f, "unknown argument `{argument}`"),
            Self::MissingValue(flag) => write!(f, "`{flag}` requires a value"),
            Self::MissingFlag(flag) => write!(f, "`{flag}` is required"),
            Self::InvalidValue { flag, value } => write!(
                f,
                "`{flag}` expects a {SHA256_HEX_LENGTH}-digit hexadecimal SHA-256, got `{value}`"
            ),
            Self::Duplicate(flag) => write!(f, "`{flag}` may only be given once"),
            Self::UpdateFlagsRequireQuiet(flag) => write!(f, "`{flag}` requires `--quiet`"),
        }
    }
}

impl std::error::Error for ArgumentError {}

/// Parses the `CairnSetup` command line. Flags and aliases are matched case-insensitively on
/// their ASCII spelling; values are matched exactly.
pub fn parse_setup_arguments(args: &[String]) -> Result<SetupArguments, ArgumentError> {
    let mut arguments = SetupArguments {
        mode: SetupMode::Window,
        restart_app: false,
        expected_sha256: None,
    };
    let mut index = 0;
    while let Some(raw) = args.get(index) {
        let flag = raw.to_ascii_lowercase();
        if QUIET_FLAGS.contains(&flag.as_str()) {
            arguments.mode = SetupMode::Quiet;
            index += 1;
        } else if RESTART_FLAGS.contains(&flag.as_str()) {
            arguments.restart_app = true;
            index += 1;
        } else if SHA256_FLAGS.contains(&flag.as_str()) {
            if arguments.expected_sha256.is_some() {
                return Err(ArgumentError::Duplicate(SHA256_FLAG_NAME));
            }
            let value = args
                .get(index + 1)
                .ok_or(ArgumentError::MissingValue(SHA256_FLAG_NAME))?;
            if value.starts_with(['-', '/']) {
                return Err(ArgumentError::MissingValue(SHA256_FLAG_NAME));
            }
            if !is_sha256(value) {
                return Err(ArgumentError::InvalidValue {
                    flag: SHA256_FLAG_NAME,
                    value: value.clone(),
                });
            }
            arguments.expected_sha256 = Some(value.clone());
            index += 2;
        } else {
            return Err(ArgumentError::Unknown(raw.clone()));
        }
    }
    if arguments.mode == SetupMode::Window {
        if arguments.restart_app {
            return Err(ArgumentError::UpdateFlagsRequireQuiet(RESTART_FLAG_NAME));
        }
        if arguments.expected_sha256.is_some() {
            return Err(ArgumentError::UpdateFlagsRequireQuiet(SHA256_FLAG_NAME));
        }
    }
    Ok(arguments)
}

/// Parses the `CairnUninstall` command line; only the quiet aliases are accepted.
pub fn parse_uninstall_arguments(args: &[String]) -> Result<UninstallArguments, ArgumentError> {
    let mut mode = SetupMode::Window;
    for raw in args {
        let flag = raw.to_ascii_lowercase();
        if QUIET_FLAGS.contains(&flag.as_str()) {
            mode = SetupMode::Quiet;
        } else {
            return Err(ArgumentError::Unknown(raw.clone()));
        }
    }
    Ok(UninstallArguments { mode })
}

/// Parses the `CairnInstallGuard` command line. Both paths are required, and any other token is
/// refused instead of ignored.
pub fn parse_guard_arguments(args: &[String]) -> Result<GuardArguments, ArgumentError> {
    let mut install_dir = None;
    let mut program_files = None;
    let mut index = 0;
    while let Some(raw) = args.get(index) {
        let (flag, slot) = match raw.to_ascii_lowercase().as_str() {
            INSTALL_DIR_FLAG => (INSTALL_DIR_FLAG, &mut install_dir),
            PROGRAM_FILES_FLAG => (PROGRAM_FILES_FLAG, &mut program_files),
            _ => return Err(ArgumentError::Unknown(raw.clone())),
        };
        if slot.is_some() {
            return Err(ArgumentError::Duplicate(flag));
        }
        let value = args
            .get(index + 1)
            .filter(|value| !value.is_empty() && !value.starts_with(['-', '/']))
            .ok_or(ArgumentError::MissingValue(flag))?;
        *slot = Some(value.clone());
        index += 2;
    }
    Ok(GuardArguments {
        install_dir: install_dir.ok_or(ArgumentError::MissingFlag(INSTALL_DIR_FLAG))?,
        program_files: program_files.ok_or(ArgumentError::MissingFlag(PROGRAM_FILES_FLAG))?,
    })
}

fn is_sha256(value: &str) -> bool {
    value.len() == SHA256_HEX_LENGTH && value.chars().all(|digit| digit.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::{
        ArgumentError, SetupArguments, SetupMode, parse_guard_arguments, parse_setup_arguments,
        parse_uninstall_arguments,
    };

    fn argv(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    fn sha256(fill: char) -> String {
        std::iter::repeat_n(fill, 64).collect()
    }

    #[test]
    fn every_documented_alias_selects_its_effect() {
        for quiet in ["--quiet", "/quiet", "-quiet", "/s", "-s", "--QUIET", "/S"] {
            let parsed = parse_setup_arguments(&argv(&[quiet])).expect("quiet alias");
            assert_eq!(parsed.mode, SetupMode::Quiet, "{quiet}");
            assert!(!parsed.restart_app, "{quiet}");
            assert_eq!(parsed.expected_sha256, None, "{quiet}");
        }
        for restart in [
            "--restart-app",
            "/restart-app",
            "-restart-app",
            "--RESTART-APP",
        ] {
            let parsed = parse_setup_arguments(&argv(&[restart, "/quiet"])).expect("restart alias");
            assert_eq!(parsed.mode, SetupMode::Quiet, "{restart}");
            assert!(parsed.restart_app, "{restart}");
        }
        for sha_flag in ["--expected-sha256", "/expected-sha256", "-expected-sha256"] {
            let digest = sha256('a');
            let parsed = parse_setup_arguments(&argv(&[sha_flag, digest.as_str(), "/quiet"]))
                .expect("sha alias");
            assert_eq!(parsed.expected_sha256.as_deref(), Some(digest.as_str()));
        }
    }

    #[test]
    fn the_updater_command_line_parses_as_one_quiet_verified_update() {
        let digest = sha256('b');
        let parsed = parse_setup_arguments(&argv(&[
            "/quiet",
            "/restart-app",
            "/expected-sha256",
            digest.as_str(),
        ]))
        .expect("updater command line");
        assert_eq!(
            parsed,
            SetupArguments {
                mode: SetupMode::Quiet,
                restart_app: true,
                expected_sha256: Some(digest),
            }
        );
    }

    #[test]
    fn an_empty_command_line_opens_the_window() {
        let parsed = parse_setup_arguments(&[]).expect("bare launch");
        assert_eq!(parsed.mode, SetupMode::Window);
        assert!(!parsed.restart_app);
        assert_eq!(parsed.expected_sha256, None);

        let uninstall = parse_uninstall_arguments(&[]).expect("bare uninstall");
        assert_eq!(uninstall.mode, SetupMode::Window);
    }

    #[test]
    fn update_flags_without_quiet_are_refused() {
        assert_eq!(
            parse_setup_arguments(&argv(&["/restart-app"])),
            Err(ArgumentError::UpdateFlagsRequireQuiet("--restart-app"))
        );
        let digest = sha256('e');
        assert_eq!(
            parse_setup_arguments(&argv(&["/expected-sha256", digest.as_str()])),
            Err(ArgumentError::UpdateFlagsRequireQuiet("--expected-sha256"))
        );
        let bare = parse_setup_arguments(&argv(&["/restart-app", "/quiet", digest.as_str()]))
            .expect_err("a bare digest is still an unknown argument");
        assert!(matches!(bare, ArgumentError::Unknown(_)));
        assert!(
            parse_setup_arguments(&argv(&[
                "/restart-app",
                "/quiet",
                "/expected-sha256",
                digest.as_str()
            ]))
            .is_ok()
        );
    }

    #[test]
    fn unknown_arguments_are_refused_instead_of_ignored() {
        assert_eq!(
            parse_setup_arguments(&argv(&["--bogus"])),
            Err(ArgumentError::Unknown("--bogus".to_string()))
        );
        assert_eq!(
            parse_setup_arguments(&argv(&["/quiet", "trailing"])),
            Err(ArgumentError::Unknown("trailing".to_string()))
        );
        assert_eq!(
            parse_uninstall_arguments(&argv(&["--restart-app"])),
            Err(ArgumentError::Unknown("--restart-app".to_string()))
        );
    }

    #[test]
    fn a_sha_flag_without_a_usable_value_is_refused() {
        assert_eq!(
            parse_setup_arguments(&argv(&["/expected-sha256"])),
            Err(ArgumentError::MissingValue("--expected-sha256"))
        );
        assert_eq!(
            parse_setup_arguments(&argv(&["/expected-sha256", "/quiet"])),
            Err(ArgumentError::MissingValue("--expected-sha256"))
        );

        for value in [
            "abc123",
            "",
            "z".repeat(64).as_str(),
            "A".repeat(63).as_str(),
        ] {
            assert_eq!(
                parse_setup_arguments(&argv(&["/expected-sha256", value])),
                Err(ArgumentError::InvalidValue {
                    flag: "--expected-sha256",
                    value: value.to_string(),
                }),
                "{value:?}"
            );
        }

        assert_eq!(
            parse_setup_arguments(&argv(&[
                "/expected-sha256",
                sha256('c').as_str(),
                "/expected-sha256",
                sha256('d').as_str(),
            ])),
            Err(ArgumentError::Duplicate("--expected-sha256"))
        );
    }

    #[test]
    fn the_uninstaller_accepts_only_quiet_aliases() {
        for quiet in ["--quiet", "/quiet", "-quiet", "/s", "-s"] {
            let parsed = parse_uninstall_arguments(&argv(&[quiet])).expect("quiet alias");
            assert_eq!(parsed.mode, SetupMode::Quiet, "{quiet}");
        }
    }

    #[test]
    fn the_install_guard_requires_both_paths_in_any_order() {
        let parsed = parse_guard_arguments(&argv(&[
            "--program-files",
            r"C:\Program Files",
            "--install-dir",
            r"C:\Program Files\Cairn\",
        ]))
        .expect("the MSI command line");
        assert_eq!(parsed.install_dir, r"C:\Program Files\Cairn\");
        assert_eq!(parsed.program_files, r"C:\Program Files");

        let flipped = parse_guard_arguments(&argv(&[
            "--INSTALL-DIR",
            r"C:\Program Files\Cairn",
            "--PROGRAM-FILES",
            r"C:\Program Files",
        ]))
        .expect("flag names are case-insensitive");
        assert_eq!(flipped.install_dir, r"C:\Program Files\Cairn");
    }

    #[test]
    fn the_install_guard_fails_closed_on_unknown_missing_and_duplicate_flags() {
        assert_eq!(
            parse_guard_arguments(&argv(&["--install-dir", r"C:\Program Files\Cairn"])),
            Err(ArgumentError::MissingFlag("--program-files"))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&["--program-files", r"C:\Program Files"])),
            Err(ArgumentError::MissingFlag("--install-dir"))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&[
                "--install-dir",
                r"C:\Program Files\Cairn",
                "--program-files",
                r"C:\Program Files",
                "--force",
            ])),
            Err(ArgumentError::Unknown("--force".to_string()))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&["--install-dir"])),
            Err(ArgumentError::MissingValue("--install-dir"))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&[
                "--install-dir",
                "",
                "--program-files",
                r"C:\Program Files",
            ])),
            Err(ArgumentError::MissingValue("--install-dir"))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&[
                "--install-dir",
                r"C:\Program Files\Cairn",
                "--install-dir",
                r"C:\Program Files\Other",
            ])),
            Err(ArgumentError::Duplicate("--install-dir"))
        );
        assert_eq!(
            parse_guard_arguments(&argv(&[
                "C:\\Program Files\\Cairn",
                "--program-files",
                r"C:\Program Files",
            ])),
            Err(ArgumentError::Unknown(
                r"C:\Program Files\Cairn".to_string()
            ))
        );
    }
}
