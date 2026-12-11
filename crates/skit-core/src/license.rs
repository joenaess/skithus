use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::DEFAULT_LICENSE_SPDX;
use crate::error::Result;
use crate::git::BareRepo;
use crate::models::AuditStatus;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseFinding {
    pub severity: FindingSeverity,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseAuditReport {
    pub expected_spdx: String,
    pub detected_license_spdx: Option<String>,
    pub has_notice: bool,
    pub status: AuditStatus,
    pub findings: Vec<LicenseFinding>,
}

/// Run `bajs-check` against a bare Git repository at `reference` (e.g. `refs/heads/main`).
pub fn audit_bare_repo(
    bare: &BareRepo,
    reference: &str,
    expected_spdx: Option<&str>,
) -> Result<LicenseAuditReport> {
    let expected = expected_spdx.unwrap_or(DEFAULT_LICENSE_SPDX);
    let tree = bare.list_tree(reference)?;
    let mut findings = Vec::new();

    let license_text = bare
        .read_file_at_ref(reference, "LICENSE")?
        .or(bare.read_file_at_ref(reference, "LICENSE-APACHE")?);
    let has_notice = bare.read_file_at_ref(reference, "NOTICE")?.is_some();

    let detected_license_spdx = license_text.as_deref().and_then(detect_license_spdx);
    evaluate_license_and_notice(
        expected,
        license_text.is_some(),
        detected_license_spdx.as_deref(),
        has_notice,
        &mut findings,
    );

    if let Some(cargo) = bare.read_file_at_ref(reference, "Cargo.toml")? {
        check_manifest_license("Cargo.toml", &cargo, expected, &mut findings);
    }
    if let Some(pyproject) = bare.read_file_at_ref(reference, "pyproject.toml")? {
        check_manifest_license("pyproject.toml", &pyproject, expected, &mut findings);
    }

    for path in tree {
        if is_source_file(&path)
            && let Some(content) = bare.read_file_at_ref(reference, &path)?
        {
            check_source_spdx_header(&path, &content, expected, &mut findings);
        }
    }

    Ok(finalize_report(
        expected,
        detected_license_spdx,
        has_notice,
        findings,
    ))
}

/// Run `bajs-check` against a local working directory.
pub fn audit_local_dir(dir: &Path, expected_spdx: Option<&str>) -> Result<LicenseAuditReport> {
    let expected = expected_spdx.unwrap_or(DEFAULT_LICENSE_SPDX);
    let mut findings = Vec::new();

    let license_text =
        read_if_exists(&dir.join("LICENSE"))?.or(read_if_exists(&dir.join("LICENSE-APACHE"))?);
    let has_notice = dir.join("NOTICE").is_file();

    let detected_license_spdx = license_text.as_deref().and_then(detect_license_spdx);
    evaluate_license_and_notice(
        expected,
        license_text.is_some(),
        detected_license_spdx.as_deref(),
        has_notice,
        &mut findings,
    );

    if let Some(cargo) = read_if_exists(&dir.join("Cargo.toml"))? {
        check_manifest_license("Cargo.toml", &cargo, expected, &mut findings);
    }
    if let Some(pyproject) = read_if_exists(&dir.join("pyproject.toml"))? {
        check_manifest_license("pyproject.toml", &pyproject, expected, &mut findings);
    }

    scan_dir_sources(dir, dir, expected, &mut findings)?;

    Ok(finalize_report(
        expected,
        detected_license_spdx,
        has_notice,
        findings,
    ))
}

fn evaluate_license_and_notice(
    expected: &str,
    has_license: bool,
    detected: Option<&str>,
    has_notice: bool,
    findings: &mut Vec<LicenseFinding>,
) {
    if !has_license {
        findings.push(LicenseFinding {
            severity: FindingSeverity::Fail,
            path: "LICENSE".to_string(),
            message: format!("missing LICENSE file (expected {expected})"),
        });
    } else if let Some(spdx) = detected {
        if !spdx.eq_ignore_ascii_case(expected) {
            findings.push(LicenseFinding {
                severity: FindingSeverity::Fail,
                path: "LICENSE".to_string(),
                message: format!("LICENSE detected as '{spdx}', expected '{expected}'"),
            });
        }
    } else {
        findings.push(LicenseFinding {
            severity: FindingSeverity::Warn,
            path: "LICENSE".to_string(),
            message: "could not identify SPDX license from LICENSE text".to_string(),
        });
    }

    if expected.eq_ignore_ascii_case("Apache-2.0") && !has_notice {
        findings.push(LicenseFinding {
            severity: FindingSeverity::Warn,
            path: "NOTICE".to_string(),
            message: "Apache-2.0 repo is missing recommended NOTICE attribution file".to_string(),
        });
    }
}

fn check_manifest_license(
    path: &str,
    content: &str,
    expected: &str,
    findings: &mut Vec<LicenseFinding>,
) {
    if !content.contains(expected) {
        findings.push(LicenseFinding {
            severity: FindingSeverity::Fail,
            path: path.to_string(),
            message: format!("{path} does not declare expected license '{expected}'"),
        });
    }
}

fn check_source_spdx_header(
    path: &str,
    content: &str,
    expected: &str,
    findings: &mut Vec<LicenseFinding>,
) {
    for line in content.lines().take(20) {
        if let Some((_, rhs)) = line.split_once("SPDX-License-Identifier:") {
            let found = rhs.trim().trim_end_matches("*/").trim();
            if !found.eq_ignore_ascii_case(expected) {
                findings.push(LicenseFinding {
                    severity: FindingSeverity::Fail,
                    path: path.to_string(),
                    message: format!(
                        "source file declares SPDX '{found}', which conflicts with deed '{expected}'"
                    ),
                });
            }
        }
    }
}

fn detect_license_spdx(text: &str) -> Option<String> {
    if text.contains("Apache License") && text.contains("Version 2.0") {
        return Some("Apache-2.0".to_string());
    }
    if text.contains("Permission is hereby granted, free of charge") {
        return Some("MIT".to_string());
    }
    if text.contains("GNU GENERAL PUBLIC LICENSE") {
        return Some("GPL-3.0-only".to_string());
    }
    for line in text.lines().take(5) {
        if let Some((_, rhs)) = line.split_once("SPDX-License-Identifier:") {
            let id = rhs.trim();
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn finalize_report(
    expected: &str,
    detected_license_spdx: Option<String>,
    has_notice: bool,
    findings: Vec<LicenseFinding>,
) -> LicenseAuditReport {
    let status = if findings.iter().any(|f| f.severity == FindingSeverity::Fail) {
        AuditStatus::Fail
    } else if findings.iter().any(|f| f.severity == FindingSeverity::Warn) {
        AuditStatus::Warn
    } else {
        AuditStatus::Pass
    };
    LicenseAuditReport {
        expected_spdx: expected.to_string(),
        detected_license_spdx,
        has_notice,
        status,
        findings,
    }
}

fn is_source_file(path: &str) -> bool {
    matches!(
        Path::new(path).extension().and_then(|e| e.to_str()),
        Some("rs" | "py" | "sh" | "js" | "ts" | "go" | "c" | "h")
    )
}

fn read_if_exists(path: &Path) -> Result<Option<String>> {
    if path.is_file() {
        Ok(Some(std::fs::read_to_string(path)?))
    } else {
        Ok(None)
    }
}

fn scan_dir_sources(
    root: &Path,
    current: &Path,
    expected: &str,
    findings: &mut Vec<LicenseFinding>,
) -> Result<()> {
    for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | ".venv" | "target" | ".pixi" | "__pycache__"
        ) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            scan_dir_sources(root, &path, expected, findings)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            if is_source_file(&rel)
                && let Ok(content) = std::fs::read_to_string(&path)
            {
                check_source_spdx_header(&rel, &content, expected, findings);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::git::init_local_repo_with_files;
    use crate::scaffold::{RepoStack, ScaffoldOptions, render_repo_scaffold};

    #[test]
    fn bajs_check_passes_for_default_apache2_scaffold() {
        let dir = TempDir::new().expect("tempdir");
        let repo_dir = dir.path().join("clean-repo");
        let opts = ScaffoldOptions::new("jonas", "clean-repo", RepoStack::PythonRust);
        let files = render_repo_scaffold(&opts).expect("scaffold");
        init_local_repo_with_files(&repo_dir, "main", "Jonas", "jonas@hejai.se", &files)
            .expect("init");

        let report = audit_local_dir(&repo_dir, Some("Apache-2.0")).expect("audit");
        assert_eq!(report.status, AuditStatus::Pass, "{:?}", report.findings);
        assert_eq!(report.detected_license_spdx.as_deref(), Some("Apache-2.0"));
        assert!(report.has_notice);
    }

    #[test]
    fn bajs_check_warns_on_missing_notice_and_fails_on_spdx_conflict() {
        let dir = TempDir::new().expect("tempdir");
        let repo_dir = dir.path().join("dirty-repo");
        let opts = ScaffoldOptions::new("jonas", "dirty-repo", RepoStack::Python);
        let files = render_repo_scaffold(&opts).expect("scaffold");
        init_local_repo_with_files(&repo_dir, "main", "Jonas", "jonas@hejai.se", &files)
            .expect("init");

        // Removing NOTICE yields Warn
        std::fs::remove_file(repo_dir.join("NOTICE")).expect("rm NOTICE");
        let warn_report = audit_local_dir(&repo_dir, Some("Apache-2.0")).expect("audit warn");
        assert_eq!(warn_report.status, AuditStatus::Warn);

        // Adding a conflicting SPDX header yields Fail
        std::fs::write(
            repo_dir.join("src/dirty_repo/rogue.py"),
            "# SPDX-License-Identifier: GPL-3.0-only\n",
        )
        .expect("write rogue");
        let fail_report = audit_local_dir(&repo_dir, Some("Apache-2.0")).expect("audit fail");
        assert_eq!(fail_report.status, AuditStatus::Fail);
        assert!(
            fail_report
                .findings
                .iter()
                .any(|f| f.message.contains("GPL-3.0-only"))
        );
    }
}
