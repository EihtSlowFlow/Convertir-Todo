use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::pdf_forms::OverlayField;

/// Reusable JSON coordinate map for recurring flat PDF forms.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormTemplate {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub doc_hash: Option<String>,
    pub fields: Vec<OverlayField>,
}

/// Validates that a template identifier is safe against path traversal (`..`, `/`, `\`, control chars).
pub fn sanitize_template_id(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return Err(AppError::BadRequest(
            "template id must be between 1 and 80 characters".to_string(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(AppError::BadRequest(
            "template id may only contain ASCII letters, digits, '-' and '_'".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Filesystem store persisting reusable form coordinate templates as JSON files.
#[derive(Debug, Clone)]
pub struct TemplateStore {
    root_dir: PathBuf,
}

impl TemplateStore {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    pub fn default_dir() -> PathBuf {
        if let Ok(explicit) = std::env::var("FORM_TEMPLATES_DIR")
            && !explicit.trim().is_empty()
        {
            return PathBuf::from(explicit.trim());
        }
        #[cfg(windows)]
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && !local_app_data.trim().is_empty()
        {
            return PathBuf::from(local_app_data.trim())
                .join("text-converter")
                .join("templates");
        }
        PathBuf::from("data/form-templates")
    }

    fn path_for(&self, safe_id: &str) -> PathBuf {
        self.root_dir.join(format!("{safe_id}.json"))
    }

    pub fn list(&self) -> Result<Vec<FormTemplate>, AppError> {
        if !self.root_dir.exists() {
            return Ok(Vec::new());
        }
        let entries = std::fs::read_dir(&self.root_dir).map_err(|err| {
            AppError::Internal(format!("failed reading templates directory: {err}"))
        })?;

        let mut templates = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Ok(bytes) = std::fs::read(&path)
                && let Ok(tpl) = serde_json::from_slice::<FormTemplate>(&bytes)
            {
                templates.push(tpl);
            }
        }
        templates.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(templates)
    }

    pub fn get(&self, id: &str) -> Result<Option<FormTemplate>, AppError> {
        let safe_id = sanitize_template_id(id)?;
        let path = self.path_for(&safe_id);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path)
            .map_err(|err| AppError::Internal(format!("failed reading template: {err}")))?;
        let tpl = serde_json::from_slice::<FormTemplate>(&bytes)
            .map_err(|err| AppError::InvalidDocument(format!("corrupt template JSON: {err}")))?;
        Ok(Some(tpl))
    }

    pub fn save(&self, mut template: FormTemplate) -> Result<FormTemplate, AppError> {
        let safe_id = sanitize_template_id(&template.id)?;
        template.id = safe_id.clone();

        std::fs::create_dir_all(&self.root_dir).map_err(|err| {
            AppError::Internal(format!("failed creating templates directory: {err}"))
        })?;
        let path = self.path_for(&safe_id);
        ensure_within_root(&self.root_dir, &path)?;

        let json = serde_json::to_vec_pretty(&template)
            .map_err(|err| AppError::Internal(format!("failed serializing template: {err}")))?;
        std::fs::write(&path, json)
            .map_err(|err| AppError::Internal(format!("failed saving template: {err}")))?;
        Ok(template)
    }

    pub fn delete(&self, id: &str) -> Result<bool, AppError> {
        let safe_id = sanitize_template_id(id)?;
        let path = self.path_for(&safe_id);
        if !path.exists() {
            return Ok(false);
        }
        ensure_within_root(&self.root_dir, &path)?;
        std::fs::remove_file(&path)
            .map_err(|err| AppError::Internal(format!("failed deleting template: {err}")))?;
        Ok(true)
    }
}

fn ensure_within_root(root: &Path, candidate: &Path) -> Result<(), AppError> {
    let canonical_root = root
        .canonicalize()
        .map_err(|err| AppError::Internal(format!("failed canonicalizing template root: {err}")))?;
    let parent = candidate
        .parent()
        .ok_or_else(|| AppError::BadRequest("invalid template path".to_string()))?
        .canonicalize()
        .map_err(|err| AppError::Internal(format!("failed canonicalizing parent: {err}")))?;
    if !parent.starts_with(&canonical_root) {
        return Err(AppError::BadRequest(
            "path traversal outside template directory rejected".to_string(),
        ));
    }
    Ok(())
}

