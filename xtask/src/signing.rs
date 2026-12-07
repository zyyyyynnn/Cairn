// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Authenticode signing for release packaging through signtool.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) const DEFAULT_TIMESTAMP_URL: &str = "http://timestamp.digicert.com";

const TEST_SUBJECT: &str = "CN=Cairn Test Signing";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SigningMode {
    Off,
    Test,
    Required,
}

impl SigningMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Test => "test",
            Self::Required => "required",
        }
    }

    pub(crate) fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SigningConfig {
    pub(crate) mode: SigningMode,
    pub(crate) signtool: PathBuf,
    pub(crate) timestamp_url: String,
    pub(crate) thumbprint: Option<String>,
}

impl SigningConfig {
    #[cfg(test)]
    pub(crate) fn off() -> Self {
        Self {
            mode: SigningMode::Off,
            signtool: PathBuf::from("signtool.exe"),
            timestamp_url: DEFAULT_TIMESTAMP_URL.to_string(),
            thumbprint: None,
        }
    }

    pub(crate) fn summary(&self) -> Vec<(&'static str, String)> {
        let credential = match self.mode {
            SigningMode::Off => "none",
            SigningMode::Test => "test certificate (created for this run)",
            SigningMode::Required => {
                if self.thumbprint.is_some() {
                    "thumbprint configured"
                } else {
                    "missing"
                }
            }
        };
        vec![
            ("Signing", self.mode.as_str().to_string()),
            ("Signtool", self.signtool.display().to_string()),
            ("Timestamp", self.timestamp_url.clone()),
            ("Credential", credential.to_string()),
        ]
    }

    pub(crate) fn validate(&self) -> Result<(), Box<dyn Error>> {
        if matches!(self.mode, SigningMode::Off) {
            return Ok(());
        }
        if self.timestamp_url.trim().is_empty()
            || !(self.timestamp_url.starts_with("http://")
                || self.timestamp_url.starts_with("https://"))
        {
            return Err(
                "CAIRN_SIGN_TIMESTAMP_URL must be an http or https RFC3161 timestamp URL".into(),
            );
        }
        if !self.signtool.is_file() {
            return Err(format!(
                "signing mode {} requires signtool.exe at {} (set CAIRN_SIGNTOOL)",
                self.mode.as_str(),
                self.signtool.display()
            )
            .into());
        }
        match self.mode {
            SigningMode::Off | SigningMode::Test => Ok(()),
            SigningMode::Required => {
                if let Some(thumbprint) = self.thumbprint.as_deref() {
                    if is_thumbprint(thumbprint) {
                        return Ok(());
                    }
                    return Err(
                        "CAIRN_SIGN_THUMBPRINT must be a 40-character hexadecimal certificate thumbprint"
                            .into(),
                    );
                }
                Err("required signing mode needs CAIRN_SIGN_THUMBPRINT naming a certificate already imported into the local certificate store".into())
            }
        }
    }
}

fn is_thumbprint(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn normalize_thumbprint(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .collect()
}

pub(crate) fn mode_from_raw(raw: Option<&str>, is_tag: bool) -> Result<SigningMode, String> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(SigningMode::Off);
    };
    match raw.to_ascii_lowercase().as_str() {
        "off" => Ok(SigningMode::Off),
        "required" => Ok(SigningMode::Required),
        "test" => {
            if is_tag {
                Err("CAIRN_SIGNING=test is not allowed in a release tag context".to_string())
            } else {
                Ok(SigningMode::Test)
            }
        }
        _ => Err(format!(
            "invalid CAIRN_SIGNING value '{raw}' (expected off, test, or required)"
        )),
    }
}

fn env_string(name: &str) -> Result<Option<String>, Box<dyn Error>> {
    match std::env::var_os(name) {
        None => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| -> Box<dyn Error> { format!("{name} must be valid UTF-8").into() }),
    }
}

pub(crate) fn signtool_path() -> Result<PathBuf, Box<dyn Error>> {
    if let Some(path) = std::env::var_os("CAIRN_SIGNTOOL")
        && !path.is_empty()
    {
        let candidate = PathBuf::from(path);
        if !candidate.is_file() {
            return Err(format!(
                "CAIRN_SIGNTOOL does not name a file: {}",
                candidate.display()
            )
            .into());
        }
        return Ok(candidate);
    }
    if let Ok(output) = Command::new("where.exe").arg("signtool.exe").output()
        && output.status.success()
        && let Some(line) = String::from_utf8_lossy(&output.stdout).lines().next()
    {
        let candidate = PathBuf::from(line.trim());
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Some(kits) = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .map(|root| root.join("Windows Kits").join("10").join("bin"))
    {
        let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        versions.sort();
        for version in versions.iter().rev() {
            let candidate = version.join("x64").join("signtool.exe");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err("signtool.exe not found (set CAIRN_SIGNTOOL or install the Windows SDK)".into())
}

pub(crate) fn config_from_env() -> Result<SigningConfig, Box<dyn Error>> {
    let is_tag = crate::versioning::release_tag_from_env()
        .map_err(|err| -> Box<dyn Error> { err.into() })?
        .is_some();
    let raw_mode = env_string("CAIRN_SIGNING")?;
    let mode = mode_from_raw(raw_mode.as_deref(), is_tag)?;
    let timestamp_url = env_string("CAIRN_SIGN_TIMESTAMP_URL")?
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TIMESTAMP_URL.to_string());
    let thumbprint = env_string("CAIRN_SIGN_THUMBPRINT")?
        .map(|value| normalize_thumbprint(&value))
        .filter(|value| !value.is_empty());
    if matches!(mode, SigningMode::Test) && thumbprint.is_some() {
        return Err(
            "CAIRN_SIGN_THUMBPRINT must not be set when CAIRN_SIGNING=test; test mode creates a one-run certificate"
                .into(),
        );
    }
    let signtool = if mode.enabled() {
        signtool_path()?
    } else {
        signtool_path().unwrap_or_else(|_| PathBuf::from("signtool.exe"))
    };
    let config = SigningConfig {
        mode,
        signtool,
        timestamp_url,
        thumbprint,
    };
    config.validate()?;
    Ok(config)
}

struct TestSigningCertificate {
    thumbprint: String,
}

impl TestSigningCertificate {
    fn create() -> Result<Self, Box<dyn Error>> {
        let script = format!(
            "$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject '{TEST_SUBJECT}' -CertStoreLocation 'Cert:\\CurrentUser\\My' -HashAlgorithm SHA256 -KeyAlgorithm RSA -KeyLength 2048 -NotAfter (Get-Date).AddYears(1) -ErrorAction Stop; $cert.Thumbprint"
        );
        let output = Command::new("pwsh.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map_err(|err| {
                format!("could not start pwsh.exe to create a test signing certificate: {err}")
            })?;
        if !output.status.success() {
            return Err(format!(
                "pwsh could not create a test signing certificate: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        let thumbprint = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .rfind(|line| is_thumbprint(line))
            .ok_or("pwsh did not return a test certificate thumbprint")?
            .to_string();
        Ok(Self { thumbprint })
    }
}

impl Drop for TestSigningCertificate {
    fn drop(&mut self) {
        let script = "Remove-Item -LiteralPath (Join-Path 'Cert:\\CurrentUser\\My' $env:CAIRN_TEST_CERT_THUMBPRINT) -Force -ErrorAction SilentlyContinue";
        let _ = Command::new("pwsh.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("CAIRN_TEST_CERT_THUMBPRINT", &self.thumbprint)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub(crate) struct Signer {
    config: SigningConfig,
    test_certificate: Option<TestSigningCertificate>,
}

impl Signer {
    pub(crate) fn new(config: SigningConfig) -> Self {
        Self {
            config,
            test_certificate: None,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.config.mode.enabled()
    }

    pub(crate) fn summary(&self) -> Vec<(&'static str, String)> {
        self.config.summary()
    }

    pub(crate) fn validate(&self) -> Result<(), Box<dyn Error>> {
        self.config.validate()
    }

    pub(crate) fn prepare(&mut self) -> Result<(), Box<dyn Error>> {
        if matches!(self.config.mode, SigningMode::Test) && self.config.thumbprint.is_none() {
            let certificate = TestSigningCertificate::create()?;
            self.config.thumbprint = Some(certificate.thumbprint.clone());
            self.test_certificate = Some(certificate);
        }
        Ok(())
    }

    fn credential_args(&self) -> Result<Vec<String>, Box<dyn Error>> {
        if let Some(thumbprint) = self.config.thumbprint.as_deref() {
            return Ok(vec!["/sha1".to_string(), thumbprint.to_string()]);
        }
        Err("signing requires a certificate thumbprint".into())
    }

    pub(crate) fn sign(&self, file: &Path) -> Result<(), Box<dyn Error>> {
        if !self.enabled() {
            return Ok(());
        }
        let mut command = Command::new(&self.config.signtool);
        command
            .arg("sign")
            .args([
                "/fd",
                "SHA256",
                "/tr",
                &self.config.timestamp_url,
                "/td",
                "SHA256",
            ])
            .args(self.credential_args()?)
            .args(["/v"])
            .arg(file);
        super::run_command(&mut command, &format!("sign {}", file.display()))?;
        self.verify(file)
    }

    pub(crate) fn verify(&self, file: &Path) -> Result<(), Box<dyn Error>> {
        if !self.enabled() {
            return Ok(());
        }
        if matches!(self.config.mode, SigningMode::Test) {
            return self.verify_test(file);
        }
        let mut command = Command::new(&self.config.signtool);
        command.arg("verify").arg("/pa").args(["/v"]).arg(file);
        super::run_command(&mut command, &format!("verify {}", file.display()))
    }

    fn verify_test(&self, file: &Path) -> Result<(), Box<dyn Error>> {
        let expected = self
            .config
            .thumbprint
            .as_deref()
            .ok_or("test signing requires a certificate thumbprint")?;
        let script = "$sig = Get-AuthenticodeSignature -LiteralPath $env:CAIRN_SIGN_VERIFY_PATH; $sig.Status; if ($sig.SignerCertificate) { $sig.SignerCertificate.Thumbprint }";
        let output = Command::new("pwsh.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("CAIRN_SIGN_VERIFY_PATH", file)
            .output()
            .map_err(|err| {
                format!(
                    "could not start pwsh.exe to verify {}: {err}",
                    file.display()
                )
            })?;
        if !output.status.success() {
            return Err(format!(
                "verify {} failed: {}",
                file.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let status_ok = matches!(lines.first().copied(), Some("Valid" | "UnknownError"));
        let signer_ok = lines
            .get(1)
            .is_some_and(|thumbprint| thumbprint.eq_ignore_ascii_case(expected));
        if status_ok && signer_ok {
            return Ok(());
        }
        Err(format!(
            "verify {} failed Authenticode self-check (status {})",
            file.display(),
            lines.first().copied().unwrap_or("missing")
        )
        .into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(mode: SigningMode) -> SigningConfig {
        SigningConfig {
            mode,
            signtool: std::env::current_exe().expect("test executable path"),
            timestamp_url: DEFAULT_TIMESTAMP_URL.to_string(),
            thumbprint: None,
        }
    }

    #[test]
    fn an_unset_mode_defaults_to_off_including_tag_contexts() {
        assert_eq!(mode_from_raw(None, false).expect("unset"), SigningMode::Off);
        assert_eq!(mode_from_raw(None, true).expect("unset"), SigningMode::Off);
        assert_eq!(
            mode_from_raw(Some("  "), true).expect("blank"),
            SigningMode::Off
        );
        assert_eq!(
            mode_from_raw(Some("off"), true).expect("explicit off"),
            SigningMode::Off
        );
    }

    #[test]
    fn required_mode_is_accepted_and_test_mode_is_rejected_for_tags() {
        assert_eq!(
            mode_from_raw(Some("REQUIRED"), true).expect("required"),
            SigningMode::Required
        );
        assert_eq!(
            mode_from_raw(Some("test"), false).expect("test"),
            SigningMode::Test
        );
        let error = mode_from_raw(Some("test"), true).expect_err("tag test mode must fail");
        assert!(
            error.contains("CAIRN_SIGNING=test"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn an_unknown_mode_is_rejected() {
        let error = mode_from_raw(Some("sometimes"), false).expect_err("unknown mode must fail");
        assert!(error.contains("CAIRN_SIGNING"), "unexpected error: {error}");
    }

    #[test]
    fn required_mode_without_credentials_fails_validation() {
        let config = test_config(SigningMode::Required);
        let error = config
            .validate()
            .expect_err("missing credentials must fail");
        assert!(
            error.to_string().contains("CAIRN_SIGN_THUMBPRINT"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_complete_thumbprint_configuration_validates() {
        let mut config = test_config(SigningMode::Required);
        config.thumbprint = Some("0123456789ABCDEF0123456789ABCDEF01234567".to_string());
        config.validate().expect("complete configuration");
    }

    #[test]
    fn summary_never_contains_credential_values() {
        let mut config = test_config(SigningMode::Required);
        config.thumbprint = Some("0123456789ABCDEF0123456789ABCDEF01234567".to_string());
        let joined = config
            .summary()
            .iter()
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !joined.contains("0123456789ABCDEF0123456789ABCDEF01234567"),
            "summary leaked a thumbprint: {joined}"
        );
    }

    #[test]
    fn thumbprint_normalization_removes_separators() {
        assert_eq!(
            normalize_thumbprint("0123 4567-89AB cdef"),
            "0123456789ABcdef"
        );
        assert!(is_thumbprint("0123456789ABCDEF0123456789ABCDEF01234567"));
        assert!(!is_thumbprint("0123456789"));
    }
}
