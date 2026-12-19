use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use image::ImageFormat;
use pdfium_render::prelude::*;

use crate::pipeline::ConversionError;

/// Maximum number of PDF pages processed in a single request to bound memory/CPU.
pub const MAX_PDF_PAGES: usize = 500;

/// Process-wide thread-safe PDFium runtime initialized once on first use.
fn shared_pdfium() -> &'static Result<Mutex<Pdfium>, String> {
    static PDFIUM: OnceLock<Result<Mutex<Pdfium>, String>> = OnceLock::new();
    PDFIUM.get_or_init(|| {
        bind_pdfium_library()
            .map(Pdfium::new)
            .map(Mutex::new)
    })
}

fn candidate_library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(explicit) = std::env::var("PDFIUM_LIB_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed));
        }
    }
    // Check beside the running executable first so Windows Task Scheduler / shortcuts
    // always locate `pdfium.dll` regardless of the current working directory.
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        dirs.push(exe_dir.to_path_buf());
        dirs.push(exe_dir.join("lib"));
        dirs.push(exe_dir.join("third_party").join("pdfium").join("lib"));
    }
    dirs.push(PathBuf::from("./third_party/pdfium/lib"));
    dirs.push(PathBuf::from("./lib"));
    dirs.push(PathBuf::from("./"));
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let trimmed = local_app_data.trim();
        if !trimmed.is_empty() {
            let base = PathBuf::from(trimmed).join("text-converter");
            dirs.push(base.clone());
            dirs.push(base.join("pdfium").join("lib"));
            dirs.push(base.join("lib"));
        }
    }
    if let Ok(user_profile) = std::env::var("USERPROFILE") {
        let trimmed = user_profile.trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed).join(".local/lib/pdfium/lib"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(&home).join(".local/lib/pdfium/lib"));
        dirs.push(PathBuf::from(home).join(".local/lib"));
    }
    #[cfg(unix)]
    {
        dirs.push(PathBuf::from("/usr/local/lib"));
        dirs.push(PathBuf::from("/usr/lib"));
    }
    dirs
}

fn bind_pdfium_library() -> Result<Box<dyn PdfiumLibraryBindings>, String> {
    for dir in candidate_library_dirs() {
        let candidate = Pdfium::pdfium_platform_library_name_at_path(&dir);
        if candidate.exists()
            && let Ok(bindings) = Pdfium::bind_to_library(&candidate)
        {
            return Ok(bindings);
        }
    }

    Pdfium::bind_to_system_library().map_err(|err| {
        #[cfg(windows)]
        let lib_hint = "pdfium.dll (place next to text-converter.exe or set PDFIUM_LIB_DIR)";
        #[cfg(not(windows))]
        let lib_hint = "libpdfium (set PDFIUM_LIB_DIR or place in ~/.local/lib/pdfium/lib)";
        format!("{lib_hint} could not be loaded: {err}")
    })
}

/// Returns `true` if `libpdfium` is loaded and ready for PDF extraction/rendering.
pub fn is_pdfium_available() -> bool {
    shared_pdfium().is_ok()
}

/// Executes a closure with exclusive access to the process-wide `Pdfium` instance.
pub fn with_pdfium<T, F>(f: F) -> Result<T, ConversionError>
where
    F: FnOnce(&Pdfium) -> Result<T, ConversionError>,
{
    let mutex = shared_pdfium()
        .as_ref()
        .map_err(|msg| ConversionError::ToolUnavailable(msg.clone()))?;
    let guard = mutex
        .lock()
        .map_err(|_| ConversionError::Engine("PDFium mutex poisoned".to_string()))?;
    f(&guard)
}

/// Renders a single PDF page to PNG bytes at the requested target pixel width.
/// Includes form data and annotations so AcroForm values appear accurately in previews.
pub fn render_page_to_png(
    page: &PdfPage<'_>,
    target_width_px: i32,
) -> Result<Vec<u8>, ConversionError> {
    let clamped_width = target_width_px.clamp(200, 3600);
    let config = PdfRenderConfig::new()
        .set_target_width(clamped_width)
        .set_clear_color(PdfColor::WHITE)
        .clear_before_rendering(true)
        .render_form_data(true)
        .render_annotations(true);

    let bitmap = page
        .render_with_config(&config)
        .map_err(|err| ConversionError::Engine(format!("PDFium page render failed: {err}")))?;
    let dyn_img = bitmap
        .as_image()
        .map_err(|err| ConversionError::Engine(format!("PDFium bitmap conversion failed: {err}")))?;

    let mut png_bytes = Cursor::new(Vec::new());
    dyn_img
        .write_to(&mut png_bytes, ImageFormat::Png)
        .map_err(|err| ConversionError::Engine(format!("PNG encoding failed: {err}")))?;
    Ok(png_bytes.into_inner())
}

