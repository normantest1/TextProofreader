use crate::models::{AppSettings, CheckStatus, WorkspaceState};
use std::path::PathBuf;

pub fn app_data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("TextProofreader");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn workspace_path() -> PathBuf {
    app_data_dir().join("workspace.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    if let Ok(content) = std::fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<AppSettings>(&content) {
            return parsed;
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let path = settings_path();
    atomic_write_json(&path, settings)
}

fn reset_transient_checking(ws: &mut WorkspaceState) {
    for ch in &mut ws.chapters {
        if ch.typo_status == CheckStatus::Checking {
            ch.typo_status = CheckStatus::Idle;
        }
        if ch.grammar_status == CheckStatus::Checking {
            ch.grammar_status = CheckStatus::Idle;
        }
    }
}

pub fn load_workspace() -> WorkspaceState {
    let path = workspace_path();
    if let Ok(content) = std::fs::read_to_string(&path) {
        if let Ok(mut parsed) = serde_json::from_str::<WorkspaceState>(&content) {
            if parsed.chapters.is_empty() {
                return WorkspaceState::default();
            }
            if !parsed
                .chapters
                .iter()
                .any(|c| c.id == parsed.active_chapter_id)
            {
                parsed.active_chapter_id = parsed.chapters[0].id.clone();
            }
            reset_transient_checking(&mut parsed);
            return parsed;
        }
    }
    WorkspaceState::default()
}

pub fn save_workspace(state: &WorkspaceState) -> Result<(), String> {
    let path = workspace_path();
    let mut sanitized = state.clone();
    reset_transient_checking(&mut sanitized);
    atomic_write_json(&path, &sanitized)
}

fn atomic_write_json<T: serde::Serialize>(path: &PathBuf, data: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建存储目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(data).map_err(|e| format!("序列化失败: {}", e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入临时文件失败: {}", e))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("保存文件失败: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reset_transient_checking_clears_stuck_status() {
        let mut ws = WorkspaceState::default();
        ws.chapters[0].typo_status = CheckStatus::Checking;
        ws.chapters[0].grammar_status = CheckStatus::Checking;
        reset_transient_checking(&mut ws);
        assert_eq!(ws.chapters[0].typo_status, CheckStatus::Idle);
        assert_eq!(ws.chapters[0].grammar_status, CheckStatus::Idle);
    }
}
