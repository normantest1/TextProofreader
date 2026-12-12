const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const appState = {
  settings: null,
  workspace: null,
  draftSettings: null,
  activeIssue: null, // { kind: 'typo' | 'grammar', id: string }
  isCheckingTypos: false,
  isCheckingGrammar: false,
  checkingChapterId: null,
  checkElapsedSec: 0,
  checkTimer: null,
  isBatchChecking: false,
  isFullscreen: false,
  history: {}, // { [chapterId]: { undo: string[], redo: string[] } }
  saveTimer: null,
  pendingImportChapters: null,
  pendingPasteChapters: null,
  findMatches: [],
  findIndex: -1,
};

// ---------------- Code-Point Helpers (matches Rust .chars() offsets) ----------------

function toChars(str) {
  return Array.from(str || "");
}

function charCountWords(str) {
  let count = 0;
  for (const ch of str || "") {
    if (!/\s/.test(ch)) count++;
  }
  return count;
}

function sliceByChars(str, start, end) {
  return toChars(str).slice(start, end).join("");
}

function replaceCharRange(str, start, end, replacement) {
  const chars = toChars(str);
  return chars.slice(0, start).join("") + replacement + chars.slice(end).join("");
}

function utf16ToCharIdx(str, utf16Idx) {
  let chars = 0;
  let u16 = 0;
  for (const ch of str) {
    if (u16 >= utf16Idx) break;
    u16 += ch.length;
    chars += 1;
  }
  return chars;
}

function charIdxToUtf16(str, charIdx) {
  let u16 = 0;
  let i = 0;
  for (const ch of str) {
    if (i >= charIdx) break;
    u16 += ch.length;
    i += 1;
  }
  return u16;
}

function escapeHtml(str) {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

// ---------------- DOM Refs ----------------

const el = (id) => document.getElementById(id);

const titlebarDocName = el("titlebar-doc-name");
const autosaveStatus = el("autosave-status");
const autosaveDot = el("autosave-dot");
const leftSidebar = el("left-sidebar");
const chapterSearch = el("chapter-search");
const chapterList = el("chapter-list");
const chapterCountEl = el("chapter-count");
const centerPane = el("center-pane");
const topAlertBanner = el("top-alert-banner");
const topAlertText = el("top-alert-text");
const topAlertAction = el("top-alert-action");
const pasteSplitBanner = el("paste-split-banner");
const pasteSplitText = el("paste-split-text");
const findReplaceBar = el("find-replace-bar");
const frFindInput = el("fr-find-input");
const frReplaceInput = el("fr-replace-input");
const frMatchCount = el("fr-match-count");
const editorScroll = el("editor-scroll");
const editorStage = el("editor-stage");
const activeChapterTitle = el("active-chapter-title");
const editorBackdrop = el("editor-backdrop");
const editorTextarea = el("editor-textarea");
const suggestionPopup = el("suggestion-popup");
const popupReason = el("popup-reason");
const popupSuggestionText = el("popup-suggestion-text");
const totalWordsLabel = el("total-words-label");
const chapterWordsLabel = el("chapter-words-label");
const rightPanel = el("right-panel");
const btnToggleRightPanel = el("btn-toggle-right-panel");
const typoStatusText = el("typo-status-text");
const typoSummaryText = el("typo-summary-text");
const typoListEl = el("typo-list");
const btnFixAllTypos = el("btn-fix-all-typos");
const btnCheckTypos = el("btn-check-typos");
const grammarStatusText = el("grammar-status-text");
const grammarSummaryText = el("grammar-summary-text");
const grammarNoteText = el("grammar-note-text");
const grammarListEl = el("grammar-list");
const btnCheckGrammar = el("btn-check-grammar");
const btnStartCheck = el("btn-start-check");
const activeModelLabel = el("active-model-label");
const activeModelPill = el("btn-active-model-pill");

// ---------------- Initialization ----------------

async function init() {
  const initial = await invoke("get_initial_state");
  appState.settings = initial.settings;
  appState.workspace = initial.workspace;

  for (const ch of appState.workspace.chapters || []) {
    if (ch.typo_status === "checking") ch.typo_status = "idle";
    if (ch.grammar_status === "checking") ch.grammar_status = "idle";
  }

  applyVisualSettings();
  renderModelPill();
  renderSidebarState();
  renderAll();
  setupEvents();
  setupTauriListeners();
}

function activeChapter() {
  const ws = appState.workspace;
  return ws.chapters.find((c) => c.id === ws.active_chapter_id) || ws.chapters[0];
}

function scheduleSave() {
  autosaveStatus.textContent = "本地保存中...";
  autosaveDot.classList.add("saving");
  if (appState.saveTimer) clearTimeout(appState.saveTimer);
  appState.saveTimer = setTimeout(async () => {
    try {
      await invoke("save_workspace_cmd", { workspace: appState.workspace });
      autosaveStatus.textContent = "本地自动保存中";
    } catch (e) {
      autosaveStatus.textContent = "自动保存失败";
      console.error(e);
    } finally {
      autosaveDot.classList.remove("saving");
    }
  }, 500);
}

async function saveImmediately() {
  if (appState.saveTimer) clearTimeout(appState.saveTimer);
  try {
    await invoke("save_workspace_cmd", { workspace: appState.workspace });
    autosaveStatus.textContent = "本地自动保存中";
  } catch (e) {
    console.error(e);
  }
}

// ---------------- Undo / Redo ----------------

function ensureHistory(chapterId, initialText) {
  if (!appState.history[chapterId]) {
    appState.history[chapterId] = { undo: [initialText], redo: [] };
  }
  return appState.history[chapterId];
}

function pushHistorySnapshot(chapterId, text) {
  const h = ensureHistory(chapterId, text);
  if (h.undo[h.undo.length - 1] !== text) {
    h.undo.push(text);
    if (h.undo.length > 80) h.undo.shift();
    h.redo = [];
  }
  updateUndoRedoButtons();
}

function updateUndoRedoButtons() {
  const ch = activeChapter();
  const h = ensureHistory(ch.id, ch.content);
  el("btn-undo").disabled = h.undo.length <= 1;
  el("btn-redo").disabled = h.redo.length === 0;
}

function doUndo() {
  const ch = activeChapter();
  const h = ensureHistory(ch.id, ch.content);
  if (h.undo.length <= 1) return;
  const current = h.undo.pop();
  h.redo.push(current);
  const prev = h.undo[h.undo.length - 1];
  applyTextChange(prev, false);
  updateUndoRedoButtons();
}

function doRedo() {
  const ch = activeChapter();
  const h = ensureHistory(ch.id, ch.content);
  if (h.redo.length === 0) return;
  const next = h.redo.pop();
  h.undo.push(next);
  applyTextChange(next, false);
  updateUndoRedoButtons();
}

// ---------------- Offset Maintenance on Manual Edit ----------------

function shiftIssuesAfterTextDiff(oldText, newText, chapter) {
  const oldChars = toChars(oldText);
  const newChars = toChars(newText);

  let prefix = 0;
  const minLen = Math.min(oldChars.length, newChars.length);
  while (prefix < minLen && oldChars[prefix] === newChars[prefix]) {
    prefix++;
  }

  let suffix = 0;
  while (
    suffix < oldChars.length - prefix &&
    suffix < newChars.length - prefix &&
    oldChars[oldChars.length - 1 - suffix] === newChars[newChars.length - 1 - suffix]
  ) {
    suffix++;
  }

  const editStart = prefix;
  const editEndOld = oldChars.length - suffix;
  const delta = newChars.length - oldChars.length;

  const adjustList = (list) =>
    list.filter((item) => {
      if (item.end <= editStart) {
        return true;
      }
      if (item.start >= editEndOld) {
        item.start += delta;
        item.end += delta;
        return true;
      }
      // Edited right inside this flagged span -> remove stale issue
      return false;
    });

  chapter.typos = adjustList(chapter.typos);
  chapter.grammars = adjustList(chapter.grammars);

  if (appState.activeIssue) {
    const stillThere =
      appState.activeIssue.kind === "typo"
        ? chapter.typos.some((t) => t.id === appState.activeIssue.id && !t.ignored)
        : chapter.grammars.some((g) => g.id === appState.activeIssue.id && !g.ignored);
    if (!stillThere) {
      hideSuggestionPopup();
    }
  }
}

function applyTextChange(newText, recordHistory = true) {
  const ch = activeChapter();
  const oldText = ch.content;
  if (oldText === newText) return;
  shiftIssuesAfterTextDiff(oldText, newText, ch);
  ch.content = newText;
  if (recordHistory) {
    pushHistorySnapshot(ch.id, newText);
  }
  editorTextarea.value = newText;
  syncEditorHeightAndHighlights();
  renderWordStats();
  renderRightPanel();
  renderChapterList();
  scheduleSave();
}

// ---------------- Rendering ----------------

function applyVisualSettings() {
  const s = appState.settings;
  document.documentElement.style.setProperty(
    "--editor-font",
    `"${s.font_family}", "Microsoft YaHei", "PingFang SC", sans-serif`
  );
  document.documentElement.style.setProperty("--editor-size", `${s.font_size || 16}px`);

  el("select-font-family").value = s.font_family || "Microsoft YaHei";
  el("range-font-size").value = s.font_size || 16;
  el("font-size-label").textContent = `${s.font_size || 16}px`;

  centerPane.classList.remove("theme-white", "theme-soft-gray", "theme-eye-green", "theme-warm-paper");
  centerPane.classList.add(`theme-${s.background_theme || "white"}`);

  document.querySelectorAll(".swatch-btn").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.theme === (s.background_theme || "white"));
  });

  syncEditorHeightAndHighlights();
}

function renderModelPill() {
  const s = appState.settings;
  const isGo = s.active_provider === "opencode_go";
  const prof = isGo ? s.opencode_go : s.custom;
  const providerName = isGo ? "OpenCode Go" : "自定义";
  const modelName = prof.model ? prof.model : "未选模型";
  const hasKey = Boolean(prof.api_key && prof.api_key.trim());
  const hasBase = isGo || Boolean(prof.base_url && prof.base_url.trim());

  activeModelLabel.textContent = `${providerName} · ${modelName}`;
  activeModelPill.classList.toggle("ready", hasKey && hasBase && Boolean(prof.model));
}

function renderSidebarState() {
  const open = Boolean(appState.workspace.sidebar_open);
  leftSidebar.classList.toggle("collapsed", !open);
  el("btn-toggle-sidebar").classList.toggle("active", open);
}

function renderAll() {
  const ch = activeChapter();
  ensureHistory(ch.id, ch.content);

  titlebarDocName.textContent = ch.title || "正文";
  activeChapterTitle.value = ch.title || "";
  if (editorTextarea.value !== ch.content) {
    editorTextarea.value = ch.content;
  }

  hideSuggestionPopup();
  syncEditorHeightAndHighlights();
  renderWordStats();
  renderChapterList();
  renderRightPanel();
  updateUndoRedoButtons();
}

function renderWordStats() {
  const ws = appState.workspace;
  const ch = activeChapter();
  const chWords = charCountWords(ch.content);
  chapterWordsLabel.textContent = `本章：${chWords.toLocaleString()}`;

  if (ws.chapters.length > 1) {
    const total = ws.chapters.reduce((acc, item) => acc + charCountWords(item.content), 0);
    totalWordsLabel.textContent = `全书：${total.toLocaleString()}（共${ws.chapters.length}章）`;
    totalWordsLabel.classList.remove("hidden");
  } else {
    totalWordsLabel.classList.add("hidden");
  }
}

function renderChapterList() {
  const ws = appState.workspace;
  const q = (chapterSearch.value || "").trim().toLowerCase();
  chapterCountEl.textContent = ws.chapters.length;

  chapterList.innerHTML = "";
  for (const ch of ws.chapters) {
    if (q && !ch.title.toLowerCase().includes(q) && !ch.content.toLowerCase().includes(q)) {
      continue;
    }

    const activeTypos = (ch.typos || []).filter((t) => !t.ignored).length;
    const activeGrammars = (ch.grammars || []).filter((g) => !g.ignored).length;
    const totalIssues = activeTypos + activeGrammars;

    const row = document.createElement("div");
    row.className = "chapter-item" + (ch.id === ws.active_chapter_id ? " active" : "");

    let dotClass = "";
    if (ch.typo_status === "checking" || ch.grammar_status === "checking") {
      dotClass = "checking";
    } else if (ch.typo_status === "done" || ch.grammar_status === "done") {
      dotClass = totalIssues > 0 ? "has-issues" : "clean";
    }

    const words = charCountWords(ch.content);
    row.innerHTML = `
      <div class="chapter-item-left">
        <span class="chapter-dot ${dotClass}"></span>
        <span class="chapter-item-title">${escapeHtml(ch.title || "未命名章节")}</span>
      </div>
      <div class="chapter-item-right">
        <span class="chapter-item-words">${words}</span>
        <button class="chapter-del-btn" title="删除章节">×</button>
      </div>
    `;

    row.addEventListener("click", (e) => {
      if (e.target.classList.contains("chapter-del-btn")) {
        e.stopPropagation();
        deleteChapter(ch.id);
        return;
      }
      switchChapter(ch.id);
    });

    chapterList.appendChild(row);
  }
}

function renderRightPanel() {
  const ch = activeChapter();
  const activeTypos = (ch.typos || []).filter((t) => !t.ignored);
  const activeGrammars = (ch.grammars || []).filter((g) => !g.ignored);

  // Typo card status
  const isThisCheckingTypos =
    (appState.isCheckingTypos && appState.checkingChapterId === ch.id) ||
    (appState.isBatchChecking && ch.typo_status === "checking");
  typoStatusText.className = "card-status-val";
  if (isThisCheckingTypos) {
    typoStatusText.textContent = appState.isCheckingTypos
      ? `检测中 (${appState.checkElapsedSec}s)...`
      : "批量检测中...";
  } else if (ch.typo_status === "error") {
    typoStatusText.textContent = "检测失败";
    typoStatusText.classList.add("error");
  } else if (ch.typo_status === "done") {
    typoStatusText.textContent = "检测完成";
    typoStatusText.classList.add("done");
  } else {
    typoStatusText.textContent = "未检测";
  }

  if (ch.typo_status === "done") {
    typoSummaryText.textContent =
      activeTypos.length > 0 ? `发现 ${activeTypos.length} 处疑似错字` : "未发现疑似错别字";
    typoSummaryText.classList.remove("hidden");
  } else {
    typoSummaryText.classList.add("hidden");
  }

  typoListEl.innerHTML = "";
  for (const item of activeTypos) {
    const row = document.createElement("div");
    const isActive =
      appState.activeIssue && appState.activeIssue.kind === "typo" && appState.activeIssue.id === item.id;
    row.className = "typo-row" + (isActive ? " active" : "");

    row.innerHTML = `
      <div class="typo-pair">
        <span class="typo-wrong">${escapeHtml(item.wrong)}</span>
        <span class="typo-arrow">→</span>
        <span class="typo-right">${escapeHtml(item.suggestion)}</span>
      </div>
      <div class="issue-actions">
        <button class="issue-link-btn ignore-btn">忽略</button>
        <button class="issue-link-btn fix fix-btn">修改</button>
      </div>
    `;

    row.addEventListener("click", (e) => {
      e.stopPropagation();
      if (e.target.classList.contains("ignore-btn")) {
        ignoreIssue("typo", item.id);
        return;
      }
      if (e.target.classList.contains("fix-btn")) {
        fixSingleTypo(item.id);
        return;
      }
      focusIssue("typo", item.id);
    });

    typoListEl.appendChild(row);
  }

  btnFixAllTypos.classList.toggle("hidden", activeTypos.length === 0);

  // Grammar card status
  const isThisCheckingGrammar =
    (appState.isCheckingGrammar && appState.checkingChapterId === ch.id) ||
    (appState.isBatchChecking && ch.grammar_status === "checking");
  grammarStatusText.className = "card-status-val";
  if (isThisCheckingGrammar) {
    grammarStatusText.textContent = appState.isCheckingGrammar
      ? `检测中 (${appState.checkElapsedSec}s)...`
      : "批量检测中...";
  } else if (ch.grammar_status === "error") {
    grammarStatusText.textContent = "检测失败";
    grammarStatusText.classList.add("error");
  } else if (ch.grammar_status === "done") {
    grammarStatusText.textContent = "检测完成";
    grammarStatusText.classList.add("done");
  } else {
    grammarStatusText.textContent = "未检测";
  }

  if (ch.grammar_status === "done") {
    grammarSummaryText.textContent =
      activeGrammars.length > 0 ? `发现 ${activeGrammars.length} 处疑似病句` : "未发现疑似病句";
    grammarSummaryText.classList.remove("hidden");
    grammarNoteText.classList.toggle("hidden", activeGrammars.length === 0);
  } else {
    grammarSummaryText.classList.add("hidden");
    grammarNoteText.classList.add("hidden");
  }

  grammarListEl.innerHTML = "";
  for (const item of activeGrammars) {
    const row = document.createElement("div");
    const isActive =
      appState.activeIssue &&
      appState.activeIssue.kind === "grammar" &&
      appState.activeIssue.id === item.id;
    row.className = "grammar-row" + (isActive ? " active" : "");

    row.innerHTML = `
      <div class="grammar-row-text">${escapeHtml(item.original)}</div>
      <div class="issue-actions">
        <button class="issue-link-btn ignore-btn">忽略</button>
      </div>
    `;

    row.addEventListener("click", (e) => {
      e.stopPropagation();
      if (e.target.classList.contains("ignore-btn")) {
        ignoreIssue("grammar", item.id);
        return;
      }
      focusIssue("grammar", item.id);
    });

    grammarListEl.appendChild(row);
  }

  // Buttons state
  const busy = appState.isCheckingTypos || appState.isCheckingGrammar;
  btnCheckTypos.disabled = busy || appState.isBatchChecking;
  btnCheckGrammar.disabled = busy || appState.isBatchChecking;
  btnStartCheck.disabled = appState.isBatchChecking;

  if (busy) {
    btnStartCheck.textContent = `停止检测 (${appState.checkElapsedSec}s)`;
  } else if (ch.typo_status === "done" || ch.grammar_status === "done") {
    btnStartCheck.textContent = "重新检测";
  } else {
    btnStartCheck.textContent = "启动检测";
  }
}

function syncEditorHeightAndHighlights() {
  const ch = activeChapter();
  const text = ch.content || "";
  const chars = toChars(text);
  const len = chars.length;

  const typos = (ch.typos || []).filter((t) => !t.ignored && t.start < t.end && t.end <= len);
  const grammars = (ch.grammars || []).filter((g) => !g.ignored && g.start < g.end && g.end <= len);

  // Build exact non-overlapping intervals
  const points = new Set([0, len]);
  for (const t of typos) {
    points.add(t.start);
    points.add(t.end);
  }
  for (const g of grammars) {
    points.add(g.start);
    points.add(g.end);
  }
  const sortedPoints = Array.from(points).sort((a, b) => a - b);

  let html = "";
  for (let i = 0; i < sortedPoints.length - 1; i++) {
    const a = sortedPoints[i];
    const b = sortedPoints[i + 1];
    if (a === b) continue;

    const segText = escapeHtml(chars.slice(a, b).join(""));
    const typoMatch = typos.find((t) => t.start <= a && t.end >= b);
    const grammarMatch = grammars.find((g) => g.start <= a && g.end >= b);

    if (typoMatch || grammarMatch) {
      const activeTypo =
        typoMatch &&
        appState.activeIssue &&
        appState.activeIssue.kind === "typo" &&
        appState.activeIssue.id === typoMatch.id;
      const activeGrammar =
        grammarMatch &&
        appState.activeIssue &&
        appState.activeIssue.kind === "grammar" &&
        appState.activeIssue.id === grammarMatch.id;

      let cls = "";
      let dataAttrs = "";
      if (typoMatch && grammarMatch) {
        cls = "hl-both" + (activeTypo || activeGrammar ? " active" : "");
        dataAttrs = `data-typo-id="${typoMatch.id}" data-grammar-id="${grammarMatch.id}"`;
      } else if (typoMatch) {
        cls = "hl-typo" + (activeTypo ? " active" : "");
        dataAttrs = `data-typo-id="${typoMatch.id}"`;
      } else {
        cls = "hl-grammar" + (activeGrammar ? " active" : "");
        dataAttrs = `data-grammar-id="${grammarMatch.id}"`;
      }
      html += `<span class="${cls}" ${dataAttrs}>${segText}</span>`;
    } else {
      html += segText;
    }
  }

  // Ensure trailing newline takes same space in mirror div as textarea
  if (text.endsWith("\n") || text.length === 0) {
    html += "\n";
  }

  editorBackdrop.innerHTML = html;

  // Match textarea height to backdrop/scrollHeight
  editorTextarea.style.height = "auto";
  const targetHeight = Math.max(460, editorBackdrop.scrollHeight, editorTextarea.scrollHeight);
  editorBackdrop.style.minHeight = `${targetHeight}px`;
  editorTextarea.style.height = `${targetHeight}px`;
}

// ---------------- Issue Interaction & Floating Popup ----------------

function focusIssue(kind, id, shouldScroll = true) {
  const ch = activeChapter();
  const issue =
    kind === "typo"
      ? (ch.typos || []).find((t) => t.id === id && !t.ignored)
      : (ch.grammars || []).find((g) => g.id === id && !g.ignored);

  if (!issue) return;

  appState.activeIssue = { kind, id };
  syncEditorHeightAndHighlights();
  renderRightPanel();

  const selector =
    kind === "typo" ? `[data-typo-id="${id}"]` : `[data-grammar-id="${id}"]`;
  const spanEl = editorBackdrop.querySelector(selector);
  if (spanEl) {
    if (shouldScroll) {
      spanEl.scrollIntoView({ block: "center", behavior: "smooth" });
      requestAnimationFrame(() => {
        if (!appState.activeIssue || appState.activeIssue.kind !== kind || appState.activeIssue.id !== id) {
          return;
        }
        const liveSpan = editorBackdrop.querySelector(selector);
        if (liveSpan && liveSpan.isConnected) {
          positionPopupNearSpan(liveSpan, kind, issue);
        }
      });
    } else if (spanEl.isConnected) {
      positionPopupNearSpan(spanEl, kind, issue);
    }
  }
}

function positionPopupNearSpan(spanEl, kind, issue) {
  if (kind === "typo") {
    popupReason.textContent = issue.reason
      ? `疑似错字「${issue.wrong}」→「${issue.suggestion}」（${issue.reason}）`
      : `疑似错字「${issue.wrong}」→「${issue.suggestion}」`;
    popupReason.classList.remove("hidden");
    popupSuggestionText.textContent = `替换为：${issue.suggestion}`;
  } else {
    if (issue.reason) {
      popupReason.textContent = `问题说明：${issue.reason}`;
      popupReason.classList.remove("hidden");
    } else {
      popupReason.classList.add("hidden");
    }
    popupSuggestionText.textContent = issue.suggestion;
  }

  suggestionPopup.classList.remove("hidden");

  const stageRect = editorStage.getBoundingClientRect();
  const spanRect = spanEl.getBoundingClientRect();

  const topOffset = spanRect.bottom - stageRect.top + 8;
  const popupWidth = Math.min(320, stageRect.width - 40);
  let leftOffset = spanRect.left - stageRect.left;
  if (leftOffset + popupWidth > stageRect.width - 20) {
    leftOffset = Math.max(20, stageRect.width - popupWidth - 20);
  }
  if (leftOffset < 20) leftOffset = 20;

  suggestionPopup.style.top = `${topOffset}px`;
  suggestionPopup.style.left = `${leftOffset}px`;
}

function hideSuggestionPopup() {
  appState.activeIssue = null;
  suggestionPopup.classList.add("hidden");
  syncEditorHeightAndHighlights();
  renderRightPanel();
}

function applyActivePopupReplace() {
  if (!appState.activeIssue) return;
  const { kind, id } = appState.activeIssue;
  if (kind === "typo") {
    fixSingleTypo(id);
  } else {
    fixSingleGrammar(id);
  }
}

function fixSingleTypo(id) {
  const ch = activeChapter();
  const idx = (ch.typos || []).findIndex((t) => t.id === id);
  if (idx === -1) return;
  const item = ch.typos[idx];

  const nextText = replaceCharRange(ch.content, item.start, item.end, item.suggestion);
  ch.typos.splice(idx, 1);
  // Shift subsequent issues automatically inside applyTextChange via diff, OR shift directly:
  const oldText = ch.content;
  ch.content = nextText;
  const delta = toChars(item.suggestion).length - (item.end - item.start);
  shiftFollowingOffsets(ch, item.start, item.end, delta);
  if (oldText !== nextText) {
    pushHistorySnapshot(ch.id, nextText);
  }
  editorTextarea.value = nextText;
  hideSuggestionPopup();
  renderWordStats();
  renderChapterList();
  scheduleSave();
}

function fixSingleGrammar(id) {
  const ch = activeChapter();
  const idx = (ch.grammars || []).findIndex((g) => g.id === id);
  if (idx === -1) return;
  const item = ch.grammars[idx];

  const nextText = replaceCharRange(ch.content, item.start, item.end, item.suggestion);
  ch.grammars.splice(idx, 1);
  const delta = toChars(item.suggestion).length - (item.end - item.start);
  shiftFollowingOffsets(ch, item.start, item.end, delta);
  pushHistorySnapshot(ch.id, nextText);
  editorTextarea.value = nextText;
  hideSuggestionPopup();
  renderWordStats();
  renderChapterList();
  scheduleSave();
}

function shiftFollowingOffsets(chapter, start, end, delta) {
  if (delta === 0) return;
  for (const t of chapter.typos || []) {
    if (t.start >= end) {
      t.start += delta;
      t.end += delta;
    } else if (t.start <= start && t.end >= end) {
      t.end += delta;
    }
  }
  for (const g of chapter.grammars || []) {
    if (g.start >= end) {
      g.start += delta;
      g.end += delta;
    } else if (g.start <= start && g.end >= end) {
      g.end += delta;
    }
  }
}

function fixAllTypos() {
  const ch = activeChapter();
  const targets = (ch.typos || [])
    .filter((t) => !t.ignored)
    .slice()
    .sort((a, b) => b.start - a.start);
  if (targets.length === 0) return;

  let text = ch.content;
  for (const item of targets) {
    const curSeg = sliceByChars(text, item.start, item.end);
    if (curSeg !== item.wrong) continue;
    text = replaceCharRange(text, item.start, item.end, item.suggestion);
    const delta = toChars(item.suggestion).length - (item.end - item.start);
    for (const g of ch.grammars || []) {
      if (g.start >= item.end) {
        g.start += delta;
        g.end += delta;
      }
    }
  }

  ch.typos = [];
  ch.content = text;
  pushHistorySnapshot(ch.id, text);
  editorTextarea.value = text;
  hideSuggestionPopup();
  renderWordStats();
  renderChapterList();
  scheduleSave();
}

function ignoreIssue(kind, id) {
  const ch = activeChapter();
  if (kind === "typo") {
    const item = (ch.typos || []).find((t) => t.id === id);
    if (item) item.ignored = true;
  } else {
    const item = (ch.grammars || []).find((g) => g.id === id);
    if (item) item.ignored = true;
  }
  if (appState.activeIssue && appState.activeIssue.id === id) {
    hideSuggestionPopup();
  } else {
    syncEditorHeightAndHighlights();
    renderRightPanel();
  }
  renderChapterList();
  scheduleSave();
}

// ---------------- Detection Calls ----------------

async function runCheck(mode) {
  if (appState.isCheckingTypos || appState.isCheckingGrammar) {
    return;
  }
  const ch = activeChapter();
  if (!ch.content || !ch.content.trim()) {
    showAlert("当前文章为空，请先输入或导入文章后再启动检测", false);
    return;
  }

  hideAlert();
  hideSuggestionPopup();

  appState.checkingChapterId = ch.id;
  appState.checkElapsedSec = 0;
  if (appState.checkTimer) clearInterval(appState.checkTimer);
  appState.checkTimer = setInterval(() => {
    appState.checkElapsedSec += 1;
    renderRightPanel();
  }, 1000);

  if (mode === "typos" || mode === "both") {
    appState.isCheckingTypos = true;
    ch.typo_status = "checking";
    ch.typo_error = null;
  }
  if (mode === "grammar" || mode === "both") {
    appState.isCheckingGrammar = true;
    ch.grammar_status = "checking";
    ch.grammar_error = null;
  }
  renderRightPanel();
  renderChapterList();

  const targetChapterId = ch.id;
  const targetContent = ch.content;

  try {
    const res = await invoke("check_chapter_cmd", {
      chapterId: targetChapterId,
      content: targetContent,
      mode,
    });

    const targetCh = appState.workspace.chapters.find((c) => c.id === targetChapterId);
    if (!targetCh) return;

    if (targetCh.content === targetContent) {
      if (res.typos !== null) {
        targetCh.typos = res.typos;
        targetCh.typo_status = "done";
        targetCh.typo_error = null;
      }
      if (res.grammars !== null) {
        targetCh.grammars = res.grammars;
        targetCh.grammar_status = "done";
        targetCh.grammar_error = null;
      }
    } else {
      if (mode === "typos" || mode === "both") targetCh.typo_status = "idle";
      if (mode === "grammar" || mode === "both") targetCh.grammar_status = "idle";
    }
    await saveImmediately();
  } catch (err) {
    const msg = String(err || "检测失败");
    const targetCh = appState.workspace.chapters.find((c) => c.id === targetChapterId);
    if (targetCh) {
      if (msg.includes("已手动取消")) {
        if (mode === "typos" || mode === "both") targetCh.typo_status = "idle";
        if (mode === "grammar" || mode === "both") targetCh.grammar_status = "idle";
      } else {
        if (mode === "typos" || mode === "both") {
          targetCh.typo_status = "error";
          targetCh.typo_error = msg;
        }
        if (mode === "grammar" || mode === "both") {
          targetCh.grammar_status = "error";
          targetCh.grammar_error = msg;
        }
      }
    }
    if (!msg.includes("已手动取消")) {
      const needSettings = msg.includes("设置") || msg.includes("API Key") || msg.includes("模型");
      showAlert(`检测失败：${msg}`, needSettings);
    }
  } finally {
    if (appState.checkTimer) {
      clearInterval(appState.checkTimer);
      appState.checkTimer = null;
    }
    appState.isCheckingTypos = false;
    appState.isCheckingGrammar = false;
    appState.checkingChapterId = null;
    syncEditorHeightAndHighlights();
    renderRightPanel();
    renderChapterList();
  }
}

async function startBatchCheckAll() {
  if (appState.isBatchChecking) {
    await invoke("cancel_batch_check_cmd");
    return;
  }

  const chapters = appState.workspace.chapters;
  if (chapters.every((c) => !c.content.trim())) {
    showAlert("所有章节内容均为空，请先导入或输入文章", false);
    return;
  }

  hideAlert();
  appState.isBatchChecking = true;
  el("btn-batch-check").textContent = "停止检测";
  el("batch-progress-box").classList.remove("hidden");
  el("batch-progress-text").textContent = `准备检测 0/${chapters.length}`;
  el("batch-progress-fill").style.width = "0%";

  try {
    await invoke("batch_check_all_cmd", {
      chapters: chapters.map((c) => ({ id: c.id, title: c.title, content: c.content })),
    });
  } catch (err) {
    showAlert(`批量检测失败：${err}`, true);
  } finally {
    appState.isBatchChecking = false;
    el("btn-batch-check").textContent = "批量检测";
    await saveImmediately();
  }
}

// ---------------- Chapters & Import / Export ----------------

function switchChapter(id) {
  if (appState.workspace.active_chapter_id === id) return;
  appState.workspace.active_chapter_id = id;
  renderAll();
  scheduleSave();
}

function createNewChapter() {
  const idx = appState.workspace.chapters.length + 1;
  const newCh = {
    id: crypto.randomUUID(),
    title: `第${idx}章`,
    content: "",
    typo_status: "idle",
    typo_error: null,
    typos: [],
    grammar_status: "idle",
    grammar_error: null,
    grammars: [],
  };
  appState.workspace.chapters.push(newCh);
  appState.workspace.active_chapter_id = newCh.id;
  appState.workspace.sidebar_open = true;
  renderSidebarState();
  renderAll();
  scheduleSave();
}

function deleteChapter(id) {
  const ws = appState.workspace;
  if (ws.chapters.length <= 1) {
    ws.chapters[0].title = "正文";
    ws.chapters[0].content = "";
    ws.chapters[0].typos = [];
    ws.chapters[0].grammars = [];
    ws.chapters[0].typo_status = "idle";
    ws.chapters[0].grammar_status = "idle";
    renderAll();
    scheduleSave();
    return;
  }
  const idx = ws.chapters.findIndex((c) => c.id === id);
  if (idx === -1) return;
  ws.chapters.splice(idx, 1);
  if (ws.active_chapter_id === id) {
    ws.active_chapter_id = ws.chapters[Math.max(0, idx - 1)].id;
  }
  renderAll();
  scheduleSave();
}

function clearAllChapters() {
  const fresh = {
    id: crypto.randomUUID(),
    title: "正文",
    content: "",
    typo_status: "idle",
    typo_error: null,
    typos: [],
    grammar_status: "idle",
    grammar_error: null,
    grammars: [],
  };
  appState.workspace.chapters = [fresh];
  appState.workspace.active_chapter_id = fresh.id;
  renderAll();
  scheduleSave();
}

function applyChaptersToWorkspace(chaptersList, replaceAll) {
  const mapped = chaptersList.map((item) => ({
    id: crypto.randomUUID(),
    title: item.title || "未命名章节",
    content: item.content || "",
    typo_status: "idle",
    typo_error: null,
    typos: [],
    grammar_status: "idle",
    grammar_error: null,
    grammars: [],
  }));

  if (replaceAll) {
    appState.workspace.chapters = mapped;
    appState.workspace.active_chapter_id = mapped[0].id;
  } else {
    appState.workspace.chapters.push(...mapped);
    appState.workspace.active_chapter_id = mapped[0].id;
  }

  if (appState.workspace.chapters.length > 1) {
    appState.workspace.sidebar_open = true;
    renderSidebarState();
  }
  renderAll();
  scheduleSave();
}

async function handleImportFile() {
  try {
    const res = await invoke("import_file_cmd");
    if (!res || !res.chapters || res.chapters.length === 0) return;

    const ws = appState.workspace;
    const isEmptySingle = ws.chapters.length === 1 && !ws.chapters[0].content.trim();
    if (isEmptySingle) {
      applyChaptersToWorkspace(res.chapters, true);
    } else {
      appState.pendingImportChapters = res.chapters;
      el("import-choice-title").textContent = `导入「${res.filename}」`;
      el("import-choice-desc").textContent =
        res.chapters.length > 1
          ? `已自动识别并切分出 ${res.chapters.length} 个章节。你想替换当前工作区，还是追加到现有章节后面？`
          : "当前工作区已有内容。你想用导入的文件替换当前内容，还是追加为新章节？";
      el("import-choice-modal").classList.remove("hidden");
    }
  } catch (err) {
    showAlert(`导入失败：${err}`, false);
  }
}

async function handleExport(scope, format) {
  closeAllPopovers();
  try {
    const savedPath = await invoke("export_file_cmd", {
      scope,
      format,
      activeChapterId: appState.workspace.active_chapter_id,
      workspace: appState.workspace,
    });
    if (savedPath) {
      el("footer-hint").textContent = `已导出至：${savedPath}`;
      setTimeout(() => {
        el("footer-hint").textContent = "支持直接粘贴多章节自动切分";
      }, 4000);
    }
  } catch (err) {
    showAlert(`导出失败：${err}`, false);
  }
}

async function handleOneClickFormat() {
  const ch = activeChapter();
  if (!ch.content.trim()) return;
  const formatted = await invoke("format_text_cmd", {
    text: ch.content,
    style: appState.settings.format_style,
  });
  if (formatted !== ch.content) {
    applyTextChange(formatted, true);
  }
}

// ---------------- Find & Replace ----------------

function updateFindMatches() {
  const needle = frFindInput.value;
  const text = activeChapter().content || "";
  appState.findMatches = [];
  if (!needle) {
    appState.findIndex = -1;
    frMatchCount.textContent = "0/0";
    return;
  }
  let pos = 0;
  while (true) {
    const idx = text.indexOf(needle, pos);
    if (idx === -1) break;
    appState.findMatches.push(idx);
    pos = idx + needle.length;
  }
  if (appState.findMatches.length === 0) {
    appState.findIndex = -1;
    frMatchCount.textContent = "0/0";
  } else {
    if (appState.findIndex < 0 || appState.findIndex >= appState.findMatches.length) {
      appState.findIndex = 0;
    }
    frMatchCount.textContent = `${appState.findIndex + 1}/${appState.findMatches.length}`;
  }
}

function jumpFindMatch(delta) {
  updateFindMatches();
  if (appState.findMatches.length === 0) return;
  appState.findIndex =
    (appState.findIndex + delta + appState.findMatches.length) % appState.findMatches.length;
  frMatchCount.textContent = `${appState.findIndex + 1}/${appState.findMatches.length}`;
  const start = appState.findMatches[appState.findIndex];
  const end = start + frFindInput.value.length;
  editorTextarea.focus();
  editorTextarea.setSelectionRange(start, end);
}

// ---------------- Settings Modal ----------------

function openSettingsModal() {
  appState.draftSettings = JSON.parse(JSON.stringify(appState.settings));
  const d = appState.draftSettings;

  const isGo = d.active_provider === "opencode_go";
  el("toggle-opencode-go").checked = isGo;
  el("toggle-custom").checked = !isGo;
  el("section-opencode-go").classList.toggle("active-provider", isGo);
  el("section-custom").classList.toggle("active-provider", !isGo);

  el("go-api-key").value = d.opencode_go.api_key || "";
  el("go-model-input").value = d.opencode_go.model || "";
  el("go-thinking-level").value = d.opencode_go.thinking_level || "low";

  el("custom-base-url").value = d.custom.base_url || "";
  el("custom-api-key").value = d.custom.api_key || "";
  el("custom-model-input").value = d.custom.model || "";
  el("custom-thinking-level").value = d.custom.thinking_level || "auto";

  el("select-detection-style").value = d.detection_style || "gentle";
  el("select-format-style").value = d.format_style || "web_novel";
  el("input-max-chunk-chars").value = d.max_chunk_chars || 4500;
  el("input-batch-concurrency").value = d.batch_concurrency || 3;
  el("select-batch-check-mode").value = d.batch_check_mode || "both_concurrent";
  el("settings-feedback").textContent = "";

  el("go-model-picker").classList.add("hidden");
  el("custom-model-picker").classList.add("hidden");

  renderFavPills("go");
  renderFavPills("custom");
  refreshThinkingHint("go");
  refreshThinkingHint("custom");

  el("settings-modal").classList.remove("hidden");
}

function renderFavPills(kind) {
  const d = appState.draftSettings;
  const prof = kind === "go" ? d.opencode_go : d.custom;
  const container = el(`${kind}-fav-pills`);
  const inputEl = el(`${kind}-model-input`);

  container.innerHTML = "";
  for (const modelId of prof.favorite_models || []) {
    const pill = document.createElement("button");
    pill.type = "button";
    pill.className = "fav-pill" + (inputEl.value.trim() === modelId ? " selected" : "");
    pill.textContent = modelId;
    pill.addEventListener("click", () => {
      inputEl.value = modelId;
      prof.model = modelId;
      renderFavPills(kind);
      refreshThinkingHint(kind, true);
    });
    container.appendChild(pill);
  }
}

function renderModelChecklist(kind) {
  const d = appState.draftSettings;
  const prof = kind === "go" ? d.opencode_go : d.custom;
  const filter = (el(`${kind}-model-filter`).value || "").trim().toLowerCase();
  const listEl = el(`${kind}-model-checklist`);
  const inputEl = el(`${kind}-model-input`);

  listEl.innerHTML = "";
  const items = (prof.available_models || []).filter((m) =>
    !filter || m.id.toLowerCase().includes(filter)
  );

  if (items.length === 0) {
    listEl.innerHTML = `<div style="padding:8px;color:#909399;font-size:12px;">没有匹配的模型</div>`;
    return;
  }

  for (const item of items) {
    const row = document.createElement("div");
    row.className = "model-check-row";
    const isFav = (prof.favorite_models || []).includes(item.id);
    row.innerHTML = `
      <label class="model-check-left">
        <input type="checkbox" ${isFav ? "checked" : ""} />
        <span>${escapeHtml(item.id)}</span>
      </label>
      <button type="button" class="model-use-btn">设为当前</button>
    `;

    const cb = row.querySelector("input[type='checkbox']");
    cb.addEventListener("change", () => {
      prof.favorite_models = prof.favorite_models || [];
      if (cb.checked) {
        if (!prof.favorite_models.includes(item.id)) prof.favorite_models.push(item.id);
      } else {
        prof.favorite_models = prof.favorite_models.filter((x) => x !== item.id);
      }
      renderFavPills(kind);
    });

    row.querySelector(".model-use-btn").addEventListener("click", () => {
      inputEl.value = item.id;
      prof.model = item.id;
      if (!prof.favorite_models.includes(item.id)) {
        prof.favorite_models.push(item.id);
        cb.checked = true;
      }
      renderFavPills(kind);
      refreshThinkingHint(kind, true);
    });

    listEl.appendChild(row);
  }
}

async function handleFetchModels(kind) {
  const btn = el(`btn-fetch-${kind}-models`);
  const isGo = kind === "go";
  const baseUrl = isGo ? "" : el("custom-base-url").value.trim();
  const apiKey = el(`${kind}-api-key`).value.trim();

  if (!isGo && !baseUrl) {
    el("settings-feedback").textContent = "请先填写自定义接口的 Base URL";
    return;
  }

  el("settings-feedback").textContent = "";
  btn.disabled = true;
  btn.textContent = "获取中...";

  try {
    const models = await invoke("fetch_models_cmd", {
      isOpencodeGo: isGo,
      baseUrl,
      apiKey,
    });
    const prof = isGo ? appState.draftSettings.opencode_go : appState.draftSettings.custom;
    prof.available_models = models;
    el(`${kind}-model-picker`).classList.remove("hidden");
    renderModelChecklist(kind);
  } catch (err) {
    el("settings-feedback").textContent = String(err);
  } finally {
    btn.disabled = false;
    btn.textContent = "获取模型列表";
  }
}

async function refreshThinkingHint(kind, applyRecommended = false) {
  const d = appState.draftSettings;
  const prof = kind === "go" ? d.opencode_go : d.custom;
  const modelId = el(`${kind}-model-input`).value.trim();

  // First check cached metadata from fetched catalog
  const cached = (prof.available_models || []).find((m) => m.id === modelId);
  const hint = cached
    ? cached.thinking_hint
    : await invoke("get_thinking_hint_cmd", { modelId });

  const hintEl = el(`${kind}-thinking-hint`);
  hintEl.textContent = hint.hint_text;

  const selectEl = el(`${kind}-thinking-level`);
  const labels = {
    auto: "自动（按模型默认）",
    off: "关闭",
    minimal: "极低",
    low: "低",
    medium: "中",
    high: "高",
    xhigh: "超高",
    max: "极高",
  };
  for (const opt of selectEl.options) {
    const baseLabel = labels[opt.value] || opt.value;
    const isRec = opt.value === hint.recommended_level;
    const isSupported = hint.available_levels.includes(opt.value);
    opt.textContent = isRec ? `${baseLabel}（推荐）` : isSupported ? baseLabel : `${baseLabel}（此模型可能不支持）`;
  }

  if (applyRecommended && hint.recommended_level) {
    selectEl.value = hint.recommended_level;
    prof.thinking_level = hint.recommended_level;
  }
}

async function saveSettingsFromModal() {
  const d = appState.draftSettings;
  d.active_provider = el("toggle-opencode-go").checked ? "opencode_go" : "custom";

  d.opencode_go.api_key = el("go-api-key").value.trim();
  d.opencode_go.model = el("go-model-input").value.trim();
  d.opencode_go.thinking_level = el("go-thinking-level").value;

  d.custom.base_url = el("custom-base-url").value.trim();
  d.custom.api_key = el("custom-api-key").value.trim();
  d.custom.model = el("custom-model-input").value.trim();
  d.custom.thinking_level = el("custom-thinking-level").value;

  d.detection_style = el("select-detection-style").value;
  d.format_style = el("select-format-style").value;
  const rawMaxChars = parseInt(el("input-max-chunk-chars").value, 10);
  d.max_chunk_chars = Number.isFinite(rawMaxChars)
    ? Math.min(30000, Math.max(500, rawMaxChars))
    : 4500;
  const rawConcurrency = parseInt(el("input-batch-concurrency").value, 10);
  d.batch_concurrency = Number.isFinite(rawConcurrency)
    ? Math.min(10, Math.max(1, rawConcurrency))
    : 3;
  d.batch_check_mode = el("select-batch-check-mode").value || "both_concurrent";

  try {
    appState.settings = await invoke("save_settings_cmd", { settings: d });
    el("settings-modal").classList.add("hidden");
    renderModelPill();
    hideAlert();
  } catch (err) {
    el("settings-feedback").textContent = String(err);
  }
}

// ---------------- Helpers & Events ----------------

function showAlert(message, showSettingsBtn) {
  topAlertText.textContent = message;
  topAlertAction.classList.toggle("hidden", !showSettingsBtn);
  topAlertBanner.classList.remove("hidden");
}

function hideAlert() {
  topAlertBanner.classList.add("hidden");
}

function closeAllPopovers() {
  el("popover-font").classList.add("hidden");
  el("popover-bg").classList.add("hidden");
  el("popover-export").classList.add("hidden");
}

function setupEvents() {
  // Window controls
  el("btn-win-min").addEventListener("click", () => invoke("win_minimize"));
  el("btn-win-max").addEventListener("click", () => invoke("win_toggle_maximize"));
  el("btn-win-close").addEventListener("click", () => invoke("win_close"));

  el("btn-fullscreen").addEventListener("click", async () => {
    appState.isFullscreen = !appState.isFullscreen;
    await invoke("win_set_fullscreen", { fullscreen: appState.isFullscreen });
    el("btn-fullscreen").classList.toggle("active", appState.isFullscreen);
  });

  // Sidebar & Right Panel Toggles
  el("btn-toggle-sidebar").addEventListener("click", () => {
    appState.workspace.sidebar_open = !appState.workspace.sidebar_open;
    renderSidebarState();
    scheduleSave();
  });

  el("btn-close-right-panel").addEventListener("click", () => {
    rightPanel.classList.add("hidden");
    btnToggleRightPanel.classList.remove("hidden");
  });

  btnToggleRightPanel.addEventListener("click", () => {
    rightPanel.classList.remove("hidden");
    btnToggleRightPanel.classList.add("hidden");
  });

  // Popovers
  const togglePop = (popId) => {
    const target = el(popId);
    const wasHidden = target.classList.contains("hidden");
    closeAllPopovers();
    if (wasHidden) target.classList.remove("hidden");
  };

  el("btn-font").addEventListener("click", (e) => {
    e.stopPropagation();
    togglePop("popover-font");
  });
  el("btn-bg").addEventListener("click", (e) => {
    e.stopPropagation();
    togglePop("popover-bg");
  });
  el("btn-export").addEventListener("click", (e) => {
    e.stopPropagation();
    togglePop("popover-export");
  });

  document.addEventListener("click", (e) => {
    if (!e.target || !e.target.isConnected) {
      return;
    }
    if (!e.target.closest(".popover-anchor")) {
      closeAllPopovers();
    }
    if (
      !suggestionPopup.classList.contains("hidden") &&
      !e.target.closest("#suggestion-popup") &&
      !e.target.closest(".right-panel") &&
      !e.target.closest("#editor-textarea")
    ) {
      hideSuggestionPopup();
    }
  });

  // Font & Background Changes
  el("select-font-family").addEventListener("change", (e) => {
    appState.settings.font_family = e.target.value;
    applyVisualSettings();
    invoke("save_settings_cmd", { settings: appState.settings });
  });

  el("range-font-size").addEventListener("input", (e) => {
    appState.settings.font_size = Number(e.target.value);
    applyVisualSettings();
  });
  el("range-font-size").addEventListener("change", () => {
    invoke("save_settings_cmd", { settings: appState.settings });
  });

  document.querySelectorAll(".swatch-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.settings.background_theme = btn.dataset.theme;
      applyVisualSettings();
      invoke("save_settings_cmd", { settings: appState.settings });
    });
  });

  // Undo / Redo / Format / Import / Export
  el("btn-undo").addEventListener("click", doUndo);
  el("btn-redo").addEventListener("click", doRedo);
  el("btn-format").addEventListener("click", handleOneClickFormat);
  el("btn-import").addEventListener("click", handleImportFile);

  document.querySelectorAll("[data-export-scope]").forEach((btn) => {
    btn.addEventListener("click", () => {
      handleExport(btn.dataset.exportScope, btn.dataset.exportFormat);
    });
  });

  // Chapter Controls
  el("btn-new-chapter").addEventListener("click", createNewChapter);
  el("btn-new-chapter-bottom").addEventListener("click", createNewChapter);
  el("btn-clear-chapters").addEventListener("click", clearAllChapters);
  el("btn-batch-check").addEventListener("click", startBatchCheckAll);
  el("btn-cancel-batch").addEventListener("click", () => invoke("cancel_batch_check_cmd"));
  chapterSearch.addEventListener("input", renderChapterList);

  activeChapterTitle.addEventListener("input", (e) => {
    const ch = activeChapter();
    ch.title = e.target.value;
    titlebarDocName.textContent = ch.title || "正文";
    renderChapterList();
    scheduleSave();
  });

  // Editor Input + Caret Click on Highlighted Issues
  editorTextarea.addEventListener("input", () => {
    applyTextChange(editorTextarea.value, true);
  });

  editorTextarea.addEventListener("click", () => {
    const ch = activeChapter();
    const charPos = utf16ToCharIdx(editorTextarea.value, editorTextarea.selectionStart);

    const typoHit = (ch.typos || []).find(
      (t) => !t.ignored && charPos >= t.start && charPos <= t.end
    );
    if (typoHit) {
      focusIssue("typo", typoHit.id, false);
      return;
    }

    const grammarHit = (ch.grammars || []).find(
      (g) => !g.ignored && charPos >= g.start && charPos <= g.end
    );
    if (grammarHit) {
      focusIssue("grammar", grammarHit.id, false);
      return;
    }

    if (appState.activeIssue) {
      hideSuggestionPopup();
    }
  });

  // Paste Multi-Chapter Auto-Split
  editorTextarea.addEventListener("paste", (e) => {
    const pasted = (e.clipboardData || window.clipboardData).getData("text");
    if (!pasted || pasted.length < 20) return;

    const hadContentBefore = Boolean(activeChapter().content.trim());
    setTimeout(async () => {
      const targetText = hadContentBefore ? editorTextarea.value : pasted;
      const chapters = await invoke("split_chapters_cmd", {
        text: targetText,
        fallbackTitle: "正文",
      });
      if (chapters.length >= 2) {
        if (!hadContentBefore && appState.workspace.chapters.length === 1) {
          applyChaptersToWorkspace(chapters, true);
        } else {
          appState.pendingPasteChapters = chapters;
          pasteSplitText.textContent = `检测到文本包含 ${chapters.length} 个章节，是否自动切分到左侧章节列表？`;
          pasteSplitBanner.classList.remove("hidden");
        }
      }
    }, 50);
  });

  el("btn-confirm-paste-split").addEventListener("click", () => {
    if (appState.pendingPasteChapters) {
      const replaceAll = appState.workspace.chapters.length === 1;
      applyChaptersToWorkspace(appState.pendingPasteChapters, replaceAll);
      appState.pendingPasteChapters = null;
    }
    pasteSplitBanner.classList.add("hidden");
  });

  el("btn-dismiss-paste-split").addEventListener("click", () => {
    appState.pendingPasteChapters = null;
    pasteSplitBanner.classList.add("hidden");
  });

  // Import Choice Modal
  el("btn-close-import-choice").addEventListener("click", () => {
    appState.pendingImportChapters = null;
    el("import-choice-modal").classList.add("hidden");
  });
  el("btn-import-replace").addEventListener("click", () => {
    if (appState.pendingImportChapters) {
      applyChaptersToWorkspace(appState.pendingImportChapters, true);
      appState.pendingImportChapters = null;
    }
    el("import-choice-modal").classList.add("hidden");
  });
  el("btn-import-append").addEventListener("click", () => {
    if (appState.pendingImportChapters) {
      applyChaptersToWorkspace(appState.pendingImportChapters, false);
      appState.pendingImportChapters = null;
    }
    el("import-choice-modal").classList.add("hidden");
  });

  // Popup Replace
  el("btn-popup-replace").addEventListener("click", applyActivePopupReplace);

  // Right Panel Detection Buttons
  btnCheckTypos.addEventListener("click", () => runCheck("typos"));
  btnCheckGrammar.addEventListener("click", () => runCheck("grammar"));
  btnStartCheck.addEventListener("click", () => {
    if (appState.isCheckingTypos || appState.isCheckingGrammar) {
      invoke("cancel_single_check_cmd");
      return;
    }
    runCheck("both");
  });
  btnFixAllTypos.addEventListener("click", fixAllTypos);

  // Alert Banner
  topAlertAction.addEventListener("click", openSettingsModal);
  el("top-alert-close").addEventListener("click", hideAlert);

  // Find & Replace
  el("btn-find-replace").addEventListener("click", () => {
    findReplaceBar.classList.toggle("hidden");
    if (!findReplaceBar.classList.contains("hidden")) {
      frFindInput.focus();
      updateFindMatches();
    }
  });
  el("fr-close-btn").addEventListener("click", () => findReplaceBar.classList.add("hidden"));
  frFindInput.addEventListener("input", updateFindMatches);
  el("fr-next-btn").addEventListener("click", () => jumpFindMatch(1));
  el("fr-prev-btn").addEventListener("click", () => jumpFindMatch(-1));

  el("fr-replace-one").addEventListener("click", () => {
    const findStr = frFindInput.value;
    if (!findStr) return;
    updateFindMatches();
    if (appState.findMatches.length === 0) return;
    const pos = appState.findMatches[appState.findIndex];
    const ch = activeChapter();
    const rep = frReplaceInput.value;
    const nextText = ch.content.slice(0, pos) + rep + ch.content.slice(pos + findStr.length);
    applyTextChange(nextText, true);
    updateFindMatches();
  });

  el("fr-replace-all").addEventListener("click", () => {
    const findStr = frFindInput.value;
    if (!findStr) return;
    const ch = activeChapter();
    const rep = frReplaceInput.value;
    const nextText = ch.content.split(findStr).join(rep);
    if (nextText !== ch.content) {
      applyTextChange(nextText, true);
      updateFindMatches();
    }
  });

  // Settings Modal Controls
  el("btn-settings").addEventListener("click", openSettingsModal);
  activeModelPill.addEventListener("click", openSettingsModal);
  el("btn-close-settings").addEventListener("click", () => el("settings-modal").classList.add("hidden"));
  el("btn-cancel-settings").addEventListener("click", () => el("settings-modal").classList.add("hidden"));
  el("btn-save-settings").addEventListener("click", saveSettingsFromModal);

  el("toggle-opencode-go").addEventListener("change", (e) => {
    const checked = e.target.checked;
    el("toggle-custom").checked = !checked;
    el("section-opencode-go").classList.toggle("active-provider", checked);
    el("section-custom").classList.toggle("active-provider", !checked);
  });

  el("toggle-custom").addEventListener("change", (e) => {
    const checked = e.target.checked;
    el("toggle-opencode-go").checked = !checked;
    el("section-custom").classList.toggle("active-provider", checked);
    el("section-opencode-go").classList.toggle("active-provider", !checked);
  });

  document.querySelectorAll(".eye-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = el(btn.dataset.target);
      target.type = target.type === "password" ? "text" : "password";
    });
  });

  el("btn-fetch-go-models").addEventListener("click", () => handleFetchModels("go"));
  el("btn-fetch-custom-models").addEventListener("click", () => handleFetchModels("custom"));

  el("go-model-filter").addEventListener("input", () => renderModelChecklist("go"));
  el("custom-model-filter").addEventListener("input", () => renderModelChecklist("custom"));

  document.querySelectorAll(".close-picker-btn").forEach((btn) => {
    btn.addEventListener("click", () => el(btn.dataset.picker).classList.add("hidden"));
  });

  let hintTimer = null;
  const bindModelTyping = (kind) => {
    el(`${kind}-model-input`).addEventListener("input", () => {
      renderFavPills(kind);
      if (hintTimer) clearTimeout(hintTimer);
      hintTimer = setTimeout(() => refreshThinkingHint(kind, false), 220);
    });
  };
  bindModelTyping("go");
  bindModelTyping("custom");

  // Keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      findReplaceBar.classList.remove("hidden");
      frFindInput.focus();
      updateFindMatches();
    } else if (e.ctrlKey && e.key.toLowerCase() === "z" && !e.shiftKey) {
      if (document.activeElement === editorTextarea) {
        e.preventDefault();
        doUndo();
      }
    } else if ((e.ctrlKey && e.key.toLowerCase() === "y") || (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "z")) {
      if (document.activeElement === editorTextarea) {
        e.preventDefault();
        doRedo();
      }
    } else if (e.key === "Escape") {
      hideSuggestionPopup();
      closeAllPopovers();
    }
  });

  window.addEventListener("resize", syncEditorHeightAndHighlights);
}

function setupTauriListeners() {
  listen("batch-progress", (event) => {
    const p = event.payload;
    const conc = appState.settings?.batch_concurrency || 3;
    if (p.stage === "started") {
      el("batch-progress-text").textContent = `已完成 ${p.current_index}/${p.total}（并发 ${conc} 章）`;
      const ch = appState.workspace.chapters.find((c) => c.id === p.chapter_id);
      if (ch) {
        const mode = appState.settings?.batch_check_mode || "both_concurrent";
        if (mode !== "grammar_only") ch.typo_status = "checking";
        if (mode !== "typos_only") ch.grammar_status = "checking";
        renderChapterList();
        if (ch.id === appState.workspace.active_chapter_id) {
          renderRightPanel();
        }
      }
    } else if (p.stage === "progress") {
      el("batch-progress-text").textContent = `已完成 ${p.current_index}/${p.total}（并发 ${conc} 章）`;
      const pct = p.total > 0 ? Math.round((p.current_index / p.total) * 100) : 0;
      el("batch-progress-fill").style.width = `${pct}%`;
    } else if (p.stage === "done") {
      el("batch-progress-text").textContent = `全部 ${p.total} 章检测完成`;
      el("batch-progress-fill").style.width = "100%";
      setTimeout(() => {
        if (!appState.isBatchChecking) {
          el("batch-progress-box").classList.add("hidden");
        }
      }, 2500);
    } else if (p.stage === "cancelled") {
      for (const ch of appState.workspace.chapters) {
        if (ch.typo_status === "checking") ch.typo_status = "idle";
        if (ch.grammar_status === "checking") ch.grammar_status = "idle";
      }
      renderChapterList();
      renderRightPanel();
      el("batch-progress-text").textContent = "已停止批量检测";
    }
  });

  listen("batch-chapter-done", (event) => {
    const d = event.payload;
    const ch = appState.workspace.chapters.find((c) => c.id === d.chapter_id);
    if (!ch) return;

    const mode = appState.settings?.batch_check_mode || "both_concurrent";
    if (d.typos !== null && d.typos !== undefined) {
      ch.typos = d.typos;
      ch.typo_status = "done";
      ch.typo_error = null;
    } else if (d.error && mode !== "grammar_only") {
      ch.typo_status = "error";
      ch.typo_error = d.error;
    }

    if (d.grammars !== null && d.grammars !== undefined) {
      ch.grammars = d.grammars;
      ch.grammar_status = "done";
      ch.grammar_error = null;
    } else if (d.error && mode !== "typos_only") {
      ch.grammar_status = "error";
      ch.grammar_error = d.error;
    }

    renderChapterList();
    if (ch.id === appState.workspace.active_chapter_id) {
      syncEditorHeightAndHighlights();
      renderRightPanel();
    }
  });
}

window.addEventListener("DOMContentLoaded", init);
