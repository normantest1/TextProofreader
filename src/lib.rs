pub mod ai_client;
pub mod docx_io;
pub mod models;
pub mod storage;
pub mod text_ops;

use models::{
    infer_thinking_hint_for_model, AppSettings, BatchCheckMode, BatchProgressEvent, CheckStatus,
    FormatStyle, GrammarIssue, ModelCatalogItem, ThinkingHint, TypoIssue, WorkspaceState,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

pub struct SharedState {
    pub settings: Mutex<AppSettings>,
    pub workspace: Mutex<WorkspaceState>,
    pub batch_cancel: Arc<AtomicBool>,
    pub single_cancel: Arc<AtomicBool>,
}

#[derive(Debug, Serialize)]
pub struct InitialData {
    pub settings: AppSettings,
    pub workspace: WorkspaceState,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SplitChapterResult {
    pub title: String,
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct ImportResult {
    pub filename: String,
    pub chapters: Vec<SplitChapterResult>,
}

#[derive(Debug, Serialize)]
pub struct CheckChapterResult {
    pub typos: Option<Vec<TypoIssue>>,
    pub grammars: Option<Vec<GrammarIssue>>,
}

#[derive(Debug, Deserialize)]
pub struct BatchChapterInput {
    pub id: String,
    pub title: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchChapterDoneEvent {
    pub chapter_id: String,
    pub typos: Option<Vec<TypoIssue>>,
    pub grammars: Option<Vec<GrammarIssue>>,
    pub error: Option<String>,
}

#[tauri::command]
fn get_initial_state(state: State<'_, SharedState>) -> InitialData {
    let settings = state.settings.lock().unwrap().clone();
    let workspace = state.workspace.lock().unwrap().clone();
    InitialData {
        settings,
        workspace,
    }
}

#[tauri::command]
fn save_settings_cmd(
    state: State<'_, SharedState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    storage::save_settings(&settings)?;
    *state.settings.lock().unwrap() = settings.clone();
    Ok(settings)
}

#[tauri::command]
fn save_workspace_cmd(
    state: State<'_, SharedState>,
    workspace: WorkspaceState,
) -> Result<(), String> {
    storage::save_workspace(&workspace)?;
    *state.workspace.lock().unwrap() = workspace;
    Ok(())
}

#[tauri::command]
async fn fetch_models_cmd(
    is_opencode_go: bool,
    base_url: String,
    api_key: String,
) -> Result<Vec<ModelCatalogItem>, String> {
    ai_client::fetch_models(is_opencode_go, &base_url, &api_key).await
}

#[tauri::command]
fn get_thinking_hint_cmd(model_id: String) -> ThinkingHint {
    infer_thinking_hint_for_model(&model_id, None, None)
}

#[tauri::command]
fn format_text_cmd(text: String, style: FormatStyle) -> String {
    text_ops::format_text(&text, style)
}

#[tauri::command]
fn split_chapters_cmd(text: String, fallback_title: String) -> Vec<SplitChapterResult> {
    text_ops::split_chapters(&text, &fallback_title)
        .into_iter()
        .map(|(title, content)| SplitChapterResult { title, content })
        .collect()
}

#[tauri::command]
async fn import_file_cmd(window: tauri::Window) -> Result<Option<ImportResult>, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("选择要导入的文章文件（TXT / Word）")
        .add_filter("支持的文件 (*.txt, *.docx)", &["txt", "docx"])
        .add_filter("纯文本文件 (*.txt)", &["txt"])
        .add_filter("Word 文档 (*.docx)", &["docx"])
        .set_parent(&window)
        .pick_file()
        .await;

    let Some(file_handle) = picked else {
        return Ok(None);
    };

    let path = file_handle.path().to_path_buf();
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("导入文章")
        .to_string();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("导入文章")
        .to_string();

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let raw_text = tokio::task::spawn_blocking(move || match ext.as_str() {
        "docx" => docx_io::read_docx_file(&path),
        "doc" => Err("暂不支持旧版 .doc 二进制格式，请在 Word 中另存为 .docx 后再导入".to_string()),
        _ => docx_io::read_txt_file(&path),
    })
    .await
    .map_err(|e| format!("后台读取任务失败: {}", e))??;

    let chapters = text_ops::split_chapters(&raw_text, &stem)
        .into_iter()
        .map(|(title, content)| SplitChapterResult { title, content })
        .collect();

    Ok(Some(ImportResult { filename, chapters }))
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "导出文章".to_string()
    } else {
        trimmed.to_string()
    }
}

#[tauri::command]
async fn export_file_cmd(
    window: tauri::Window,
    scope: String,
    format: String,
    active_chapter_id: String,
    workspace: WorkspaceState,
) -> Result<Option<String>, String> {
    let is_docx = format.eq_ignore_ascii_case("docx");
    let ext = if is_docx { "docx" } else { "txt" };

    let default_name = if scope == "all" {
        format!("全书导出（共{}章）.{}", workspace.chapters.len(), ext)
    } else {
        let title = workspace
            .chapters
            .iter()
            .find(|c| c.id == active_chapter_id)
            .map(|c| sanitize_filename(&c.title))
            .unwrap_or_else(|| "正文".to_string());
        format!("{}.{}", title, ext)
    };

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("导出文章")
        .set_file_name(&default_name)
        .set_parent(&window);

    if is_docx {
        dialog = dialog.add_filter("Word 文档 (*.docx)", &["docx"]);
    } else {
        dialog = dialog.add_filter("纯文本文件 (*.txt)", &["txt"]);
    }

    let Some(save_handle) = dialog.save_file().await else {
        return Ok(None);
    };

    let mut out_path = save_handle.path().to_path_buf();
    if out_path.extension().is_none() {
        out_path.set_extension(ext);
    }

    let sections: Vec<(Option<String>, String)> = if scope == "all" {
        workspace
            .chapters
            .iter()
            .map(|c| (Some(c.title.clone()), c.content.clone()))
            .collect()
    } else {
        let ch = workspace
            .chapters
            .iter()
            .find(|c| c.id == active_chapter_id)
            .ok_or_else(|| "未找到当前章节".to_string())?;
        vec![(Some(ch.title.clone()), ch.content.clone())]
    };

    let out_path_clone = out_path.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if is_docx {
            docx_io::write_docx_file(&out_path_clone, &sections)
        } else {
            let mut combined = String::new();
            for (idx, (heading, body)) in sections.iter().enumerate() {
                if idx > 0 {
                    combined.push_str("\n\n\n");
                }
                if sections.len() > 1 {
                    if let Some(h) = heading {
                        combined.push_str(h);
                        combined.push_str("\n\n");
                    }
                }
                combined.push_str(body);
            }
            docx_io::write_txt_file(Path::new(&out_path_clone), &combined)
        }
    })
    .await
    .map_err(|e| format!("后台导出任务失败: {}", e))??;

    Ok(Some(out_path.display().to_string()))
}

#[tauri::command]
async fn check_chapter_cmd(
    state: State<'_, SharedState>,
    chapter_id: String,
    content: String,
    mode: String,
) -> Result<CheckChapterResult, String> {
    let settings = state.settings.lock().unwrap().clone();
    state.single_cancel.store(false, Ordering::SeqCst);
    let cancel_flag = state.single_cancel.clone();

    let fut = async {
        match mode.as_str() {
            "typos" => {
                let typos = ai_client::run_typo_check(&settings, &chapter_id, &content).await?;
                Ok::<CheckChapterResult, String>(CheckChapterResult {
                    typos: Some(typos),
                    grammars: None,
                })
            }
            "grammar" => {
                let grammars =
                    ai_client::run_grammar_check(&settings, &chapter_id, &content).await?;
                Ok(CheckChapterResult {
                    typos: None,
                    grammars: Some(grammars),
                })
            }
            _ => {
                if settings.batch_check_mode == BatchCheckMode::BothCombined {
                    let (typos, grammars) =
                        ai_client::run_both_checks(&settings, &chapter_id, &content).await?;
                    Ok(CheckChapterResult {
                        typos: Some(typos),
                        grammars: Some(grammars),
                    })
                } else {
                    let (typo_res, gram_res) = tokio::join!(
                        ai_client::run_typo_check(&settings, &chapter_id, &content),
                        ai_client::run_grammar_check(&settings, &chapter_id, &content)
                    );
                    Ok(CheckChapterResult {
                        typos: Some(typo_res?),
                        grammars: Some(gram_res?),
                    })
                }
            }
        }
    };

    let result = tokio::select! {
        res = fut => res?,
        _ = async {
            loop {
                if cancel_flag.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        } => {
            return Err("已手动取消检测".to_string());
        }
    };

    // Persist check results cleanly in backend workspace snapshot if chapter still matches
    {
        let mut ws = state.workspace.lock().unwrap();
        if let Some(ch) = ws.chapters.iter_mut().find(|c| c.id == chapter_id) {
            if ch.content == content {
                if let Some(ref t) = result.typos {
                    ch.typos = t.clone();
                    ch.typo_status = CheckStatus::Done;
                    ch.typo_error = None;
                }
                if let Some(ref g) = result.grammars {
                    ch.grammars = g.clone();
                    ch.grammar_status = CheckStatus::Done;
                    ch.grammar_error = None;
                }
                let _ = storage::save_workspace(&ws);
            }
        }
    }

    Ok(result)
}

#[tauri::command]
async fn batch_check_all_cmd(
    app: tauri::AppHandle,
    state: State<'_, SharedState>,
    chapters: Vec<BatchChapterInput>,
) -> Result<(), String> {
    let settings = state.settings.lock().unwrap().clone();
    state.batch_cancel.store(false, Ordering::SeqCst);

    let concurrency = settings.batch_concurrency.clamp(1, 10);
    let mode = settings.batch_check_mode;
    let total = chapters.len();
    let sem = Arc::new(Semaphore::new(concurrency));
    let completed = Arc::new(AtomicUsize::new(0));

    let mut join_set = JoinSet::new();

    for ch in chapters {
        let permit_sem = sem.clone();
        let cancel_flag = state.batch_cancel.clone();
        let settings_cl = settings.clone();
        let app_cl = app.clone();
        let completed_cl = completed.clone();
        let ws_mutex = &state.workspace;
        // Note: State<'_> borrows SharedState across await if captured; snapshot or access via app.state::<SharedState>() inside task!
        let _ = ws_mutex;

        join_set.spawn(async move {
            let permit = tokio::select! {
                p = permit_sem.acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => return,
                },
                _ = wait_until_cancelled(cancel_flag.clone()) => return,
            };

            if cancel_flag.load(Ordering::SeqCst) {
                drop(permit);
                return;
            }

            let cur_done = completed_cl.load(Ordering::SeqCst);
            let _ = app_cl.emit(
                "batch-progress",
                BatchProgressEvent {
                    current_index: cur_done,
                    total,
                    chapter_id: ch.id.clone(),
                    chapter_title: ch.title.clone(),
                    stage: "started".to_string(),
                },
            );

            let check_fut = run_batch_single_chapter(&settings_cl, mode, &ch.id, &ch.content);
            let (typos, grammars, error) = tokio::select! {
                res = check_fut => res,
                _ = wait_until_cancelled(cancel_flag.clone()) => {
                    drop(permit);
                    return;
                }
            };

            drop(permit);

            if cancel_flag.load(Ordering::SeqCst) {
                return;
            }

            let done_now = completed_cl.fetch_add(1, Ordering::SeqCst) + 1;

            let _ = app_cl.emit(
                "batch-chapter-done",
                BatchChapterDoneEvent {
                    chapter_id: ch.id.clone(),
                    typos: typos.clone(),
                    grammars: grammars.clone(),
                    error: error.clone(),
                },
            );

            let _ = app_cl.emit(
                "batch-progress",
                BatchProgressEvent {
                    current_index: done_now,
                    total,
                    chapter_id: ch.id.clone(),
                    chapter_title: ch.title.clone(),
                    stage: "progress".to_string(),
                },
            );

            let shared = app_cl.state::<SharedState>();
            let mut ws = shared.workspace.lock().unwrap();
            if let Some(saved_ch) = ws.chapters.iter_mut().find(|c| c.id == ch.id) {
                if saved_ch.content == ch.content {
                    if let Some(ref err_msg) = error {
                        match mode {
                            BatchCheckMode::TyposOnly => {
                                saved_ch.typo_status = CheckStatus::Error;
                                saved_ch.typo_error = Some(err_msg.clone());
                            }
                            BatchCheckMode::GrammarOnly => {
                                saved_ch.grammar_status = CheckStatus::Error;
                                saved_ch.grammar_error = Some(err_msg.clone());
                            }
                            BatchCheckMode::BothConcurrent | BatchCheckMode::BothCombined => {
                                if let Some(ref t) = typos {
                                    saved_ch.typos = t.clone();
                                    saved_ch.typo_status = CheckStatus::Done;
                                    saved_ch.typo_error = None;
                                } else {
                                    saved_ch.typo_status = CheckStatus::Error;
                                    saved_ch.typo_error = Some(err_msg.clone());
                                }
                                if let Some(ref g) = grammars {
                                    saved_ch.grammars = g.clone();
                                    saved_ch.grammar_status = CheckStatus::Done;
                                    saved_ch.grammar_error = None;
                                } else {
                                    saved_ch.grammar_status = CheckStatus::Error;
                                    saved_ch.grammar_error = Some(err_msg.clone());
                                }
                            }
                        }
                    } else {
                        if let Some(t) = typos {
                            saved_ch.typos = t;
                            saved_ch.typo_status = CheckStatus::Done;
                            saved_ch.typo_error = None;
                        }
                        if let Some(g) = grammars {
                            saved_ch.grammars = g;
                            saved_ch.grammar_status = CheckStatus::Done;
                            saved_ch.grammar_error = None;
                        }
                    }
                    let _ = storage::save_workspace(&ws);
                }
            }
        });
    }

    while join_set.join_next().await.is_some() {}

    if state.batch_cancel.load(Ordering::SeqCst) {
        let _ = app.emit(
            "batch-progress",
            BatchProgressEvent {
                current_index: completed.load(Ordering::SeqCst),
                total,
                chapter_id: String::new(),
                chapter_title: String::new(),
                stage: "cancelled".to_string(),
            },
        );
    } else {
        let _ = app.emit(
            "batch-progress",
            BatchProgressEvent {
                current_index: total,
                total,
                chapter_id: String::new(),
                chapter_title: String::new(),
                stage: "done".to_string(),
            },
        );
    }

    Ok(())
}

async fn wait_until_cancelled(flag: Arc<AtomicBool>) {
    loop {
        if flag.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}

async fn run_batch_single_chapter(
    settings: &AppSettings,
    mode: BatchCheckMode,
    chapter_id: &str,
    content: &str,
) -> (Option<Vec<TypoIssue>>, Option<Vec<GrammarIssue>>, Option<String>) {
    if content.trim().is_empty() {
        return match mode {
            BatchCheckMode::TyposOnly => (Some(Vec::new()), None, None),
            BatchCheckMode::GrammarOnly => (None, Some(Vec::new()), None),
            BatchCheckMode::BothConcurrent | BatchCheckMode::BothCombined => {
                (Some(Vec::new()), Some(Vec::new()), None)
            }
        };
    }

    match mode {
        BatchCheckMode::TyposOnly => {
            match ai_client::run_typo_check(settings, chapter_id, content).await {
                Ok(t) => (Some(t), None, None),
                Err(e) => (None, None, Some(e)),
            }
        }
        BatchCheckMode::GrammarOnly => {
            match ai_client::run_grammar_check(settings, chapter_id, content).await {
                Ok(g) => (None, Some(g), None),
                Err(e) => (None, None, Some(e)),
            }
        }
        BatchCheckMode::BothCombined => {
            match ai_client::run_both_checks(settings, chapter_id, content).await {
                Ok((t, g)) => (Some(t), Some(g), None),
                Err(e) => (None, None, Some(e)),
            }
        }
        BatchCheckMode::BothConcurrent => {
            let (typo_res, gram_res) = tokio::join!(
                ai_client::run_typo_check(settings, chapter_id, content),
                ai_client::run_grammar_check(settings, chapter_id, content)
            );
            match (typo_res, gram_res) {
                (Ok(t), Ok(g)) => (Some(t), Some(g), None),
                (Ok(t), Err(e)) => (Some(t), None, Some(e)),
                (Err(e), Ok(g)) => (None, Some(g), Some(e)),
                (Err(e1), Err(_)) => (None, None, Some(e1)),
            }
        }
    }
}

#[tauri::command]
fn cancel_batch_check_cmd(state: State<'_, SharedState>) {
    state.batch_cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn cancel_single_check_cmd(state: State<'_, SharedState>) {
    state.single_cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn win_minimize(window: tauri::Window) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn win_toggle_maximize(window: tauri::Window) -> Result<bool, String> {
    let is_max = window.is_maximized().map_err(|e| e.to_string())?;
    if is_max {
        window.unmaximize().map_err(|e| e.to_string())?;
        Ok(false)
    } else {
        window.maximize().map_err(|e| e.to_string())?;
        Ok(true)
    }
}

#[tauri::command]
fn win_close(window: tauri::Window) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
fn win_set_fullscreen(window: tauri::Window, fullscreen: bool) -> Result<(), String> {
    window.set_fullscreen(fullscreen).map_err(|e| e.to_string())
}

pub fn run() {
    let settings = storage::load_settings();
    let workspace = storage::load_workspace();

    let shared = SharedState {
        settings: Mutex::new(settings),
        workspace: Mutex::new(workspace),
        batch_cancel: Arc::new(AtomicBool::new(false)),
        single_cancel: Arc::new(AtomicBool::new(false)),
    };

    tauri::Builder::default()
        .manage(shared)
        .setup(|app| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_title("文章纠错校对");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_state,
            save_settings_cmd,
            save_workspace_cmd,
            fetch_models_cmd,
            get_thinking_hint_cmd,
            format_text_cmd,
            split_chapters_cmd,
            import_file_cmd,
            export_file_cmd,
            check_chapter_cmd,
            batch_check_all_cmd,
            cancel_batch_check_cmd,
            cancel_single_check_cmd,
            win_minimize,
            win_toggle_maximize,
            win_close,
            win_set_fullscreen,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
