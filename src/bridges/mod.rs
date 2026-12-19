use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::pipeline::ConversionError;

/// Maximum wall-clock duration allowed for an isolated external converter subprocess.
pub const BRIDGE_TIMEOUT_SECS: u64 = 30;

/// Lazily probed optional native CLI tools.
#[derive(Debug, Clone, Copy)]
pub struct ExternalToolStatus {
    pub pandoc: bool,
    pub libreoffice: bool,
    pub tesseract: bool,
}

/// Probes optional external binaries once without failing when absent.
pub fn external_tool_status() -> ExternalToolStatus {
    static STATUS: OnceLock<ExternalToolStatus> = OnceLock::new();
    *STATUS.get_or_init(|| ExternalToolStatus {
        pandoc: command_succeeds("pandoc", &["--version"]),
        libreoffice: command_succeeds("libreoffice", &["--version"])
            || command_succeeds("soffice", &["--version"]),
        tesseract: command_succeeds("tesseract", &["--version"]),
    })
}

fn command_succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn libreoffice_bin() -> Option<&'static str> {
    if command_succeeds("libreoffice", &["--version"]) {
        Some("libreoffice")
    } else if command_succeeds("soffice", &["--version"]) {
        Some("soffice")
    } else {
        None
    }
}

/// Runs a subprocess with `shell = false`, isolated `HOME`, and a strict kill-on-timeout guard.
fn run_isolated_command(
    program: &str,
    args: &[&str],
    work_dir: &Path,
    timeout: Duration,
) -> Result<Vec<u8>, ConversionError> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(work_dir)
        .env("HOME", work_dir)
        .env("XDG_CONFIG_HOME", work_dir)
        .env("XDG_CACHE_HOME", work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            ConversionError::ToolUnavailable(format!("failed launching '{program}': {err}"))
        })?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ConversionError::Timeout {
                        seconds: timeout.as_secs(),
                    });
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                return Err(ConversionError::Engine(format!(
                    "error waiting for '{program}': {err}"
                )));
            }
        }
    }

    let output = child.wait_with_output().map_err(|err| {
        ConversionError::Engine(format!("failed collecting output from '{program}': {err}"))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ConversionError::Engine(format!(
            "'{program}' failed with status {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    Ok(output.stdout)
}

/// Converts a document between formats using an isolated `pandoc` subprocess (`shell = false`).
pub fn convert_via_pandoc(
    input: &[u8],
    from_format: &str,
    to_format: &str,
    input_ext: &str,
    output_ext: &str,
) -> Result<Vec<u8>, ConversionError> {
    if !external_tool_status().pandoc {
        return Err(ConversionError::ToolUnavailable(format!(
            "optional external binary 'pandoc' is not installed (needed for {from_format} -> {to_format})"
        )));
    }

    let tmp = TempDir::new().map_err(|err| {
        ConversionError::Engine(format!("failed creating isolated temp directory: {err}"))
    })?;
    let in_path = tmp.path().join(format!("input.{input_ext}"));
    let out_path = tmp.path().join(format!("output.{output_ext}"));
    std::fs::write(&in_path, input).map_err(|err| {
        ConversionError::Engine(format!("failed writing temp input for pandoc: {err}"))
    })?;

    let in_str = in_path.to_string_lossy().into_owned();
    let out_str = out_path.to_string_lossy().into_owned();
    let resource_path = tmp.path().to_string_lossy().into_owned();

    let mut args: Vec<&str> = Vec::with_capacity(12);
    // Ubuntu's distro pandoc loads ODT/DOCX container templates from `/usr/share/pandoc/data/*`,
    // which `--sandbox` blocks; keep `--sandbox` everywhere else and restrict `--resource-path`
    // strictly to the isolated temporary directory.
    if !matches!(to_format, "odt" | "docx") {
        args.push("--sandbox");
    }
    if matches!(to_format, "odt" | "rtf" | "docx" | "html") {
        args.push("--standalone");
    }
    if to_format.starts_with("markdown") || to_format.starts_with("gfm") {
        args.push("--wrap=none");
    }
    args.extend([
        "--resource-path",
        &resource_path,
        "--from",
        from_format,
        "--to",
        to_format,
        "--output",
        &out_str,
        &in_str,
    ]);

    let _ = run_isolated_command(
        "pandoc",
        &args,
        tmp.path(),
        Duration::from_secs(BRIDGE_TIMEOUT_SECS),
    )?;

    std::fs::read(&out_path).map_err(|err| {
        ConversionError::Engine(format!("failed reading pandoc output artifact: {err}"))
    })
}

/// Converts a document via isolated headless `libreoffice` with a unique per-request user profile.
pub fn convert_via_libreoffice(
    input: &[u8],
    input_ext: &str,
    target_ext: &str,
) -> Result<Vec<u8>, ConversionError> {
    let Some(lo_bin) = libreoffice_bin() else {
        return Err(ConversionError::ToolUnavailable(format!(
            "neither 'pandoc' nor 'libreoffice' is installed (needed for {input_ext} -> {target_ext})"
        )));
    };

    let tmp = TempDir::new().map_err(|err| {
        ConversionError::Engine(format!("failed creating isolated temp directory: {err}"))
    })?;
    let profile_dir = tmp.path().join("lo-profile");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&profile_dir).map_err(|err| {
        ConversionError::Engine(format!("failed creating LibreOffice profile dir: {err}"))
    })?;
    std::fs::create_dir_all(&out_dir).map_err(|err| {
        ConversionError::Engine(format!("failed creating LibreOffice output dir: {err}"))
    })?;

    let in_path = tmp.path().join(format!("input.{input_ext}"));
    std::fs::write(&in_path, input).map_err(|err| {
        ConversionError::Engine(format!("failed writing temp input for LibreOffice: {err}"))
    })?;

    let profile_arg = format!("-env:UserInstallation=file://{}", profile_dir.display());
    let out_dir_str = out_dir.to_string_lossy().into_owned();
    let in_str = in_path.to_string_lossy().into_owned();

    let args = [
        "--headless",
        "--nologo",
        "--nodefault",
        "--nofirststartwizard",
        "--norestore",
        &profile_arg,
        "--convert-to",
        target_ext,
        "--outdir",
        &out_dir_str,
        &in_str,
    ];

    let _ = run_isolated_command(
        lo_bin,
        &args,
        tmp.path(),
        Duration::from_secs(BRIDGE_TIMEOUT_SECS),
    )?;

    let expected_out = out_dir.join(format!("input.{target_ext}"));
    std::fs::read(&expected_out).map_err(|err| {
        ConversionError::Engine(format!("failed reading LibreOffice output file: {err}"))
    })
}

