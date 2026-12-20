use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffState},
    input::{Editor, EditorState, Input, InputEvent, InputState, TabSize},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tab::{Tab, TabBar},
};
use gpui_kit::*;
use similar::TextDiff;

use crate::json_ops::{self, Validation};
use crate::{
    CloseTab, CompressJson, FormatJson, NewTab, OpenFile, OpenHttp, SaveFile, SaveFileAs,
    ToggleCompare,
};

/// 一个编辑器标签：独立的编辑状态 + 关联的磁盘文件。
struct JsonTab {
    id: usize,
    state: Entity<EditorState>,
    path: Option<PathBuf>,
    /// 未保存标签的显示名（如导入生成的文件名）。
    name: Option<String>,
    /// 最近一次保存（或打开）时的文本，用于判断是否真的还有未保存修改。
    saved_text: SharedString,
    /// 自上次保存/打开以来是否被修改过，用于标签与标题上的提示。
    dirty: bool,
    _sub: Subscription,
}

pub struct JsonEditorApp {
    tabs: Vec<JsonTab>,
    active_id: usize,
    next_id: usize,
    status: SharedString,
    status_is_error: bool,
    validation: Validation,
    /// 递增代号，用于丢弃过期的异步校验结果。
    validate_seq: u64,
    /// 对比模式：左右两栏输入 + 差异结果。
    compare: Option<CompareMode>,
    /// HTTP 请求面板。
    http: Option<HttpPanel>,
    /// 导出面板：格式选择与预览。
    export: Option<ExportPanel>,
    /// SQL 生成面板。
    sql: Option<SqlPanel>,
}

/// 导出面板支持的格式。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Csv,
    Excel,
    Markdown,
}

impl ExportFormat {
    const ALL: [ExportFormat; 3] = [
        ExportFormat::Csv,
        ExportFormat::Excel,
        ExportFormat::Markdown,
    ];

    fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Excel => "Excel",
            ExportFormat::Markdown => "Markdown",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Excel => "xlsx",
            ExportFormat::Markdown => "md",
        }
    }

    fn index(self) -> usize {
        match self {
            ExportFormat::Csv => 0,
            ExportFormat::Excel => 1,
            ExportFormat::Markdown => 2,
        }
    }
}

/// 导出面板：当前格式、源表格与按格式生成的预览文本。
struct ExportPanel {
    format: ExportFormat,
    table: json_ops::Table,
    preview: SharedString,
}

/// SQL 生成面板：模式、表名、WHERE 字段（可多选）与预览。
struct SqlPanel {
    mode: json_ops::SqlMode,
    table_name: Entity<InputState>,
    where_fields: Vec<String>,
    data: json_ops::Table,
    sql: SharedString,
    error: Option<SharedString>,
    _subs: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

impl HttpMethod {
    const ALL: [HttpMethod; 4] = [
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Delete,
    ];

    fn label(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
        }
    }

    fn index(self) -> usize {
        match self {
            HttpMethod::Get => 0,
            HttpMethod::Post => 1,
            HttpMethod::Put => 2,
            HttpMethod::Delete => 3,
        }
    }
}

/// HTTP 面板可选的 Content-Type。
const CONTENT_TYPES: [&str; 4] = [
    "application/json",
    "application/x-www-form-urlencoded",
    "text/plain",
    "application/xml",
];

/// 请求体的序列化方式，由 Content-Type 决定。
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    Json,
    Form,
    Text,
    Xml,
}

fn body_kind(content_type: &str) -> BodyKind {
    let value = content_type.trim().to_ascii_lowercase();
    if value.contains("json") {
        BodyKind::Json
    } else if value.contains("x-www-form-urlencoded") {
        BodyKind::Form
    } else if value.contains("xml") {
        BodyKind::Xml
    } else {
        BodyKind::Text
    }
}

/// HTTP 请求面板：Method、URL、Content-Type、按 Content-Type 格式化后的请求体与响应。
struct HttpPanel {
    method: HttpMethod,
    url: Entity<InputState>,
    content_type: Entity<SelectState<SearchableVec<&'static str>>>,
    /// 打开面板时当前标签的原始文本。
    source: String,
    /// 按 Content-Type 格式化后的请求体。
    body: SharedString,
    sending: bool,
    response: Option<HttpResponse>,
    _sub: Subscription,
}

struct HttpResponse {
    ok: bool,
    status: String,
    elapsed_ms: u128,
    body: String,
}

/// 对比模式下的状态：左右两个临时编辑器与最近一次比较结果。
struct CompareMode {
    left: Entity<EditorState>,
    right: Entity<EditorState>,
    result: Option<CompareResult>,
}

struct CompareResult {
    identical: bool,
    state: Entity<DiffState>,
}

impl JsonEditorApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            active_id: 0,
            next_id: 1,
            status: "就绪".into(),
            status_is_error: false,
            validation: Validation::Empty,
            validate_seq: 0,
            compare: None,
            http: None,
            export: None,
            sql: None,
        };
        this.new_tab(window, cx);
        this
    }

    // ---------- 标签管理 ----------

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.push_tab(String::new(), None, None, window, cx);
        self.active_id = id;
        self.set_info("新建空白标签");
        self.focus_active(window, cx);
        self.update_window_title(window);
        cx.notify();
    }

    /// 创建一个 JSON 编辑器，并保证已有内容在首帧后就带上语法高亮。
    fn create_editor(
        &self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(text)
        });

        // 语法高亮器由 Editor 在首次渲染时安装，下一帧再刷新一次，让已有内容立即着色。
        let freshly_rendered = state.clone();
        window.on_next_frame(move |window, cx| {
            freshly_rendered.update(cx, |state, cx| state.refresh(cx));
            window.refresh();
        });

        state
    }

    fn push_tab(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next_id;
        self.next_id += 1;

        let saved_text: SharedString = text.clone().into();
        let state = self.create_editor(text, window, cx);
        let sub = cx.subscribe(
            &state,
            |this: &mut Self, source: Entity<EditorState>, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.state == source) {
                    tab.dirty = true;
                }
                this.schedule_validate(cx);
                cx.notify();
            },
        );

        self.tabs.push(JsonTab {
            id,
            state,
            path,
            name,
            saved_text,
            dirty: false,
            _sub: sub,
        });
        self.active_id = id;
        self.schedule_validate(cx);
        id
    }

    fn active_tab(&self) -> Option<&JsonTab> {
        self.tabs.iter().find(|tab| tab.id == self.active_id)
    }

    fn tab_name(&self, tab: &JsonTab) -> String {
        match tab.path.as_ref().and_then(|path| path.file_name()) {
            Some(name) => name.to_string_lossy().to_string(),
            None => tab
                .name
                .clone()
                .unwrap_or_else(|| format!("untitled-{}", tab.id)),
        }
    }

    fn remove_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let removed = self.tabs.iter().position(|tab| tab.id == id);
        if let Some(index) = removed {
            self.tabs.remove(index);
        }

        if self.tabs.is_empty() {
            self.new_tab(window, cx);
            return;
        }

        if !self.tabs.iter().any(|tab| tab.id == self.active_id) {
            let index = removed.unwrap_or(0).min(self.tabs.len() - 1);
            self.active_id = self.tabs[index].id;
        }

        self.focus_active(window, cx);
        self.schedule_validate(cx);
        self.update_window_title(window);
        cx.notify();
    }

    fn activate(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active_id = id;
        self.focus_active(window, cx);
        self.schedule_validate(cx);
        self.update_window_title(window);
        cx.notify();
    }

    fn close_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };

        // 以文本与上次保存内容的差异为准，避免输入法提交等事件把标记误置为已修改。
        let unsaved = tab.state.read(cx).value() != tab.saved_text;
        if !unsaved {
            self.remove_tab(id, window, cx);
            return;
        }

        let prompt = window.prompt(
            PromptLevel::Warning,
            "存在未保存的修改",
            Some("关闭该标签后这些修改将丢失，是否继续？"),
            &["放弃保存", "取消"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = prompt.await {
                this.update_in(cx, |this, window, cx| this.remove_tab(id, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.active_id;
        self.close_tab(id, window, cx);
    }

    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.active_tab() {
            let handle = tab.state.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    // ---------- 对比模式 ----------

    fn toggle_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compare.is_some() {
            self.compare = None;
            self.set_info("已退出对比模式");
            self.focus_active(window, cx);
            cx.notify();
            return;
        }

        let seed = self
            .active_tab()
            .map(|tab| tab.state.read(cx).value().to_string())
            .unwrap_or_default();
        let left = self.create_editor(seed, window, cx);
        let right = self.create_editor(String::new(), window, cx);
        self.http = None;
        let focus_state = left.clone();
        window.on_next_frame(move |window, cx| {
            let handle = focus_state.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        self.compare = Some(CompareMode {
            left,
            right,
            result: None,
        });
        self.set_info("对比模式：左右各输入一份 JSON，然后点击「比较」");
        cx.notify();
    }

    fn run_compare(&mut self, cx: &mut Context<Self>) {
        let Some(compare) = &self.compare else {
            return;
        };
        let left_text = compare.left.read(cx).value().to_string();
        let right_text = compare.right.read(cx).value().to_string();
        let identical = left_text == right_text;
        let files = if identical {
            Vec::new()
        } else {
            diff_files(&left_text, &right_text)
        };
        let state = cx.new(|cx| DiffState::new(files, cx));

        if let Some(compare) = &mut self.compare {
            compare.result = Some(CompareResult { identical, state });
        }
        self.set_info(if identical {
            "两份 JSON 内容完全一致"
        } else {
            "已生成差异结果"
        });
        cx.notify();
    }

    // ---------- HTTP 请求 ----------

    fn toggle_http(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.http.is_some() {
            self.http = None;
            cx.notify();
            return;
        }

        let source = self
            .active_tab()
            .map(|tab| tab.state.read(cx).value().to_string())
            .unwrap_or_default();
        let url = cx.new(|cx| InputState::new(window, cx));
        let content_type = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(CONTENT_TYPES.to_vec()),
                Some(IndexPath::default().row(0)),
                window,
                cx,
            )
        });
        let body = format_body(BodyKind::Json, &source).into();
        self.compare = None;

        // Content-Type 变化时重新生成请求体。
        let sub = cx.subscribe(
            &content_type,
            |this: &mut Self,
            _,
             event: &SelectEvent<SearchableVec<&'static str>>,
             cx| {
                let SelectEvent::Confirm(Some(value)) = event else {
                    return;
                };
                let kind = body_kind(value);
                if let Some(panel) = &mut this.http {
                    panel.body = format_body(kind, &panel.source).into();
                }
                this.set_info(format!("请求体已按 {value} 格式化"));
                cx.notify();
            },
        );

        self.http = Some(HttpPanel {
            method: HttpMethod::Post,
            url,
            content_type,
            source,
            body,
            sending: false,
            response: None,
            _sub: sub,
        });
        self.set_info("HTTP 请求：填写 URL 后点击「发送」");
        cx.notify();
    }

    fn send_http(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.http else {
            return;
        };
        if panel.sending {
            return;
        }

        let url = panel.url.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.set_error("请先填写请求 URL");
            cx.notify();
            return;
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.set_error("URL 需要以 http:// 或 https:// 开头");
            cx.notify();
            return;
        }

        let method = panel.method;
        let content_type = panel
            .content_type
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(CONTENT_TYPES[0])
            .to_string();
        let body = panel.body.to_string();

        if let Some(panel) = &mut self.http {
            panel.sending = true;
            panel.response = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let response = cx
                .background_spawn(async move { run_http(method, url, content_type, body) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(panel) = &mut this.http {
                    panel.sending = false;
                    panel.response = Some(response);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------- 文件读写 ----------

    fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("打开 JSON / CSV / Excel / YAML 文件".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            match paths.await {
                Ok(Ok(Some(paths))) => {
                    let mut documents = Vec::new();
                    for path in paths {
                        let label = path
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| "文件".to_string());
                        let result = cx
                            .background_spawn(async move { read_document(path) })
                            .await;
                        documents.push((label, result));
                    }

                    this.update_in(cx, |this, window, cx| {
                        this.open_documents(documents, window, cx)
                    })
                    .ok();
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    this.update(cx, |this, cx| {
                        this.set_error(format!("打开文件失败：{err}"));
                        cx.notify();
                    })
                    .ok();
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    /// 把读取好的文档逐个变成标签：JSON 绑定原路径，其它格式已转换为 JSON。
    fn open_documents(
        &mut self,
        documents: Vec<(String, Result<Document, String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut opened = 0;
        for (label, result) in documents {
            match result {
                Ok(document) => {
                    if let Some(path) = &document.path {
                        if let Some(existing) = self
                            .tabs
                            .iter()
                            .find(|tab| tab.path.as_deref() == Some(path.as_path()))
                        {
                            self.active_id = existing.id;
                            continue;
                        }
                    }
                    self.push_tab(document.text, document.path, document.name, window, cx);
                    opened += 1;
                }
                Err(err) => self.set_error(format!("{label}：{err}")),
            }
        }

        if opened > 0 {
            self.set_info(format!("已打开 {opened} 个文件"));
        }
        self.focus_active(window, cx);
        self.schedule_validate(cx);
        self.update_window_title(window);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let id = tab.id;
        let path = tab.path.clone();

        match path {
            Some(path) => {
                let text = tab.state.read(cx).value().to_string();
                self.write_to(id, path, text, window, cx);
            }
            None => self.save_as(window, cx),
        }
    }

    fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let id = tab.id;
        let name = self.tab_name(tab);
        let directory = tab
            .path
            .as_ref()
            .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let target = cx.prompt_for_new_path(&directory, Some(&name));

        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = target.await {
                this.update_in(cx, |this, window, cx| {
                    let text = this
                        .tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.state.read(cx).value().to_string());
                    if let Some(text) = text {
                        this.write_to(id, path, text, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn write_to(
        &mut self,
        id: usize,
        path: PathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match std::fs::write(&path, text.as_bytes()) {
            Ok(()) => {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.path = Some(path.clone());
                    tab.saved_text = text.into();
                    tab.dirty = false;
                }
                self.set_info(format!("已保存到 {}", path.display()));
                self.focus_active(window, cx);
                self.update_window_title(window);
            }
            Err(err) => self.set_error(format!("保存失败：{err}")),
        }
        cx.notify();
    }

    // ---------- 导出（CSV / Excel / Markdown） ----------

    fn toggle_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.export.is_some() {
            self.export = None;
            self.focus_active(window, cx);
            cx.notify();
            return;
        }

        let Some(text) = self
            .active_tab()
            .map(|tab| tab.state.read(cx).value().to_string())
        else {
            return;
        };

        let table = match json_ops::json_to_table(&text) {
            Ok(table) => table,
            Err(validation) => {
                self.validation = validation.clone();
                self.report_invalid(&validation);
                cx.notify();
                return;
            }
        };
        if table.is_empty() {
            self.set_error("当前 JSON 没有可导出的表格数据");
            cx.notify();
            return;
        }

        let preview = export_preview(ExportFormat::Csv, &table);
        self.export = Some(ExportPanel {
            format: ExportFormat::Csv,
            table,
            preview,
        });
        self.set_info("选择格式后可将当前 JSON 导出为文件");
        cx.notify();
    }

    fn set_export_format(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.export {
            if panel.format != format {
                panel.format = format;
                panel.preview = export_preview(format, &panel.table);
            }
        }
        cx.notify();
    }

    fn export_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((format, table)) = self
            .export
            .as_ref()
            .map(|panel| (panel.format, panel.table.clone()))
        else {
            return;
        };

        let path = self.active_tab().and_then(|tab| tab.path.clone());
        let stem = path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "export".to_string());
        let suggested = format!("{stem}.{}", format.extension());
        let directory = path
            .as_ref()
            .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let target = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(target_path))) = target.await {
                let display = target_path.display().to_string();
                let result = cx
                    .background_spawn(async move { write_export(target_path, table, format) })
                    .await;
                this.update(cx, |this, cx| {
                    match result {
                        Ok(()) => {
                            this.export = None;
                            this.set_info(format!("已导出到 {display}"));
                        }
                        Err(err) => this.set_error(format!("导出失败：{err}")),
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn save_content(
        &mut self,
        content: SharedString,
        extension: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.active_tab().and_then(|tab| tab.path.clone());
        let stem = path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| "export".to_string());
        let suggested = format!("{stem}.{extension}");
        let directory = path
            .as_ref()
            .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let target = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(target_path))) = target.await {
                let display = target_path.display().to_string();
                let result = cx
                    .background_spawn(async move {
                        std::fs::write(&target_path, content.to_string())
                            .map_err(|err| err.to_string())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    match result {
                        Ok(()) => this.set_info(format!("已保存到 {display}")),
                        Err(err) => this.set_error(format!("保存失败：{err}")),
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    // ---------- SQL 生成 ----------

    fn toggle_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sql.is_some() {
            self.sql = None;
            cx.notify();
            return;
        }

        let Some((text, default_name)) = self.active_tab().map(|tab| {
            (
                tab.state.read(cx).value().to_string(),
                tab.path
                    .as_ref()
                    .and_then(|path| path.file_stem())
                    .map(|stem| stem.to_string_lossy().to_string())
                    .unwrap_or_else(|| "table_name".to_string()),
            )
        }) else {
            return;
        };

        let table = match json_ops::json_to_table(&text) {
            Ok(table) => table,
            Err(validation) => {
                self.validation = validation.clone();
                self.report_invalid(&validation);
                cx.notify();
                return;
            }
        };
        if table.is_empty() {
            self.set_error("当前 JSON 没有可生成 SQL 的表格数据");
            cx.notify();
            return;
        }

        let table_name = cx.new(|cx| InputState::new(window, cx).default_value(default_name));

        let table_sub = cx.subscribe(&table_name, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.recompute_sql(cx);
            }
        });

        // 默认用 id 作为 WHERE 字段，没有 id 时退回第一列。
        let where_fields = if table.headers.iter().any(|header| header == "id") {
            vec!["id".to_string()]
        } else {
            table.headers.first().cloned().into_iter().collect()
        };

        self.sql = Some(SqlPanel {
            mode: json_ops::SqlMode::Insert,
            table_name,
            where_fields,
            data: table,
            sql: SharedString::default(),
            error: None,
            _subs: vec![table_sub],
        });
        self.recompute_sql(cx);
        cx.notify();
    }

    fn toggle_where_field(&mut self, field: String, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.sql {
            if let Some(index) = panel.where_fields.iter().position(|item| item == &field) {
                panel.where_fields.remove(index);
            } else {
                panel.where_fields.push(field);
            }
        }
        self.recompute_sql(cx);
    }

    fn set_sql_mode(&mut self, mode: json_ops::SqlMode, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.sql {
            panel.mode = mode;
        }
        self.recompute_sql(cx);
    }

    fn recompute_sql(&mut self, cx: &mut Context<Self>) {
        let Some((table_name, where_fields)) = self.sql.as_ref().map(|panel| {
            (
                panel.table_name.read(cx).value().to_string(),
                panel.where_fields.clone(),
            )
        }) else {
            return;
        };

        let Some(panel) = &mut self.sql else {
            return;
        };
        match json_ops::to_sql(&panel.data, &table_name, panel.mode, &where_fields) {
            Ok(sql) => {
                panel.sql = sql.into();
                panel.error = None;
            }
            Err(err) => {
                panel.sql = SharedString::default();
                panel.error = Some(err.into());
            }
        }
        cx.notify();
    }

    fn save_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(content) = self.sql.as_ref().map(|panel| panel.sql.clone()) else {
            return;
        };
        if content.is_empty() {
            self.set_error("当前没有可保存的 SQL");
            cx.notify();
            return;
        }
        self.save_content(content, "sql", window, cx);
    }

    // ---------- JSON 操作 ----------

    fn format_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transform_active(true, window, cx);
    }

    fn compress_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transform_active(false, window, cx);
    }

    fn transform_active(&mut self, pretty: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let state = tab.state.clone();
        let text = state.read(cx).value().to_string();

        let result = if pretty {
            json_ops::format_json(&text)
        } else {
            json_ops::compress_json(&text)
        };

        match result {
            Ok(transformed) => {
                self.validation = json_ops::validate(&transformed);
                self.set_info(if pretty { "已格式化" } else { "已压缩" });
                state.update(cx, |state, cx| {
                    state.replace_all(transformed, window, cx);
                });
            }
            Err(validation) => {
                self.validation = validation.clone();
                self.report_invalid(&validation);
            }
        }

        self.focus_active(window, cx);
        cx.notify();
    }

    // ---------- 递归解码 ----------

    fn decode_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let state = tab.state.clone();
        let text = state.read(cx).value().to_string();

        match json_ops::decode_json_strings(&text) {
            Ok((_, 0)) => self.set_info("没有可解码的 JSON 字符串"),
            Ok((decoded, count)) => {
                self.validation = json_ops::validate(&decoded);
                state.update(cx, |state, cx| state.replace_all(decoded, window, cx));
                self.set_info(format!("已递归解码 {count} 处 JSON 字符串"));
            }
            Err(validation) => {
                self.validation = validation.clone();
                self.report_invalid(&validation);
            }
        }

        self.focus_active(window, cx);
        cx.notify();
    }

    // ---------- 编码为 JSON 字符串 ----------

    fn encode_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let state = tab.state.clone();
        let text = state.read(cx).value().to_string();

        match json_ops::encode_to_json_string(&text) {
            Ok(encoded) => {
                self.validation = json_ops::validate(&encoded);
                state.update(cx, |state, cx| state.replace_all(encoded, window, cx));
                self.set_info("已编码为 JSON 字符串");
            }
            Err(validation) => {
                self.validation = validation.clone();
                self.report_invalid(&validation);
            }
        }

        self.focus_active(window, cx);
        cx.notify();
    }

    // ---------- 校验与状态 ----------

    fn schedule_validate(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let tab_id = tab.id;
        let text = tab.state.read(cx).value().to_string();

        self.validate_seq += 1;
        let seq = self.validate_seq;

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let validation = cx.background_spawn(async move { json_ops::validate(&text) }).await;
            this.update(cx, |this, cx| {
                if this.validate_seq == seq && this.active_id == tab_id {
                    this.validation = validation;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn report_invalid(&mut self, validation: &Validation) {
        if let Validation::Invalid {
            line,
            column,
            message,
        } = validation
        {
            self.set_error(format!("第 {line} 行第 {column} 列：{message}"));
        }
    }

    fn set_info(&mut self, message: impl Into<SharedString>) {
        self.status = message.into();
        self.status_is_error = false;
    }

    fn set_error(&mut self, message: impl Into<SharedString>) {
        self.status = message.into();
        self.status_is_error = true;
    }

    fn update_window_title(&self, window: &mut Window) {
        let title = match self.active_tab() {
            Some(tab) => {
                let name = self.tab_name(tab);
                if tab.dirty {
                    format!("• {name} — JSON 编辑器")
                } else {
                    format!("{name} — JSON 编辑器")
                }
            }
            None => "JSON 编辑器".to_string(),
        };
        window.set_window_title(&title);
    }
}

impl Render for JsonEditorApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.background;
        let foreground = theme.foreground;
        let border = theme.border;
        let muted_foreground = theme.muted_foreground;
        let danger = theme.danger;
        let success = theme.success;

        let active_index = self
            .tabs
            .iter()
            .position(|tab| tab.id == self.active_id)
            .unwrap_or(0);
        let tab_entries: Vec<(usize, String, bool)> = self
            .tabs
            .iter()
            .map(|tab| (tab.id, self.tab_name(tab), tab.dirty))
            .collect();
        let http_info = self.http.as_ref().map(|panel| {
            (
                panel.method,
                panel.url.clone(),
                panel.content_type.clone(),
                panel.body.clone(),
                panel.sending,
                panel
                    .response
                    .as_ref()
                    .map(|response| {
                        (
                            response.ok,
                            response.status.clone(),
                            response.elapsed_ms,
                            response.body.clone(),
                        )
                    }),
            )
        });
        let compare_info = self.compare.as_ref().map(|compare| {
            (
                compare.left.clone(),
                compare.right.clone(),
                compare
                    .result
                    .as_ref()
                    .map(|result| (result.identical, result.state.clone())),
            )
        });
        let export_info = self.export.as_ref().map(|panel| {
            (
                panel.format,
                panel.table.headers.len(),
                panel.table.rows.len(),
                panel.preview.clone(),
            )
        });
        let sql_info = self.sql.as_ref().map(|panel| {
            (
                panel.mode,
                panel.table_name.clone(),
                panel.where_fields.clone(),
                panel.data.headers.clone(),
                panel.sql.clone(),
                panel.error.clone(),
            )
        });
        let active_path = self
            .active_tab()
            .and_then(|tab| tab.path.as_ref())
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "未命名".to_string());
        let editor_state = self.active_tab().map(|tab| tab.state.clone());

        let mut tab_bar = TabBar::new("json-tabs")
            .underline()
            .selected_index(active_index);
        for (id, name, dirty) in tab_entries {
            let label = if dirty {
                format!("• {name}")
            } else {
                name
            };
            tab_bar = tab_bar.child(
                Tab::new()
                    .label(label)
                    .suffix(
                        Button::new(("close-tab", id))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab(id, window, cx)
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate(id, window, cx)
                    })),
            );
        }

        let toolbar = div()
            .h_flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(
                Button::new("new-tab")
                    .icon(IconName::Plus)
                    .label("新建")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
            )
            .child(
                Button::new("open-file")
                    .icon(IconName::FolderOpen)
                    .label("打开")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.open_files(window, cx))),
            )
            .child(
                Button::new("save-file")
                    .icon(IconName::CircleCheck)
                    .label("保存")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(
                Button::new("save-file-as")
                    .icon(IconName::Copy)
                    .label("另存为")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.save_as(window, cx))),
            )
            .child(div().w(px(8.)))
            .child(
                Button::new("format-json")
                    .icon(IconName::Replace)
                    .label("格式化")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.format_active(window, cx))),
            )
            .child(
                Button::new("compress-json")
                    .icon(IconName::Minimize)
                    .label("压缩")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.compress_active(window, cx))),
            )
            .child(
                Button::new("decode-json")
                    .label("解码")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.decode_active(window, cx))),
            )
            .child(
                Button::new("encode-json")
                    .label("编码")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.encode_active(window, cx))),
            )
            .child(
                Button::new("open-diff")
                    .icon(IconName::BookOpen)
                    .label("对比")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_compare(window, cx))),
            )
            .child(
                Button::new("open-http")
                    .icon(IconName::Globe)
                    .label("HTTP")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_http(window, cx))),
            )
            .child(
                Button::new("export")
                    .icon(IconName::ArrowDown)
                    .label("导出")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_export(window, cx))),
            )
            .child(
                Button::new("sql")
                    .icon(IconName::FileText)
                    .label("SQL")
                    .ghost()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sql(window, cx))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(muted_foreground)
                    .child(active_path),
            );

        let tab_strip = div()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(border)
            .child(tab_bar);

        let mut editor_area = div().flex_1().min_h(px(0.));
        if let Some(state) = editor_state {
            editor_area = editor_area.child(Editor::new(&state).bordered(false).size_full());
        }

        let (validation_text, validation_color) = if self.compare.is_some() {
            (String::new(), muted_foreground)
        } else {
            match &self.validation {
                Validation::Empty => ("空文档".to_string(), muted_foreground),
                Validation::Valid {
                    line_count,
                    char_count,
                } => (
                    format!("✓ JSON 有效 · {line_count} 行 · {char_count} 字符"),
                    success,
                ),
                Validation::Invalid {
                    line,
                    column,
                    message,
                } => (
                    format!("✕ 第 {line} 行第 {column} 列：{message}"),
                    danger,
                ),
            }
        };
        let status_color = if self.status_is_error {
            danger
        } else {
            muted_foreground
        };

        let status_bar = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .text_xs()
                    .text_color(status_color)
                    .child(self.status.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(validation_color)
                    .child(validation_text),
            );

        let compare_view = compare_info.map(|(left, right, result)| {
            let compare_toolbar = div()
                .h_flex()
                .items_center()
                .gap_1()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(
                    Button::new("run-compare")
                        .icon(IconName::BookOpen)
                        .label("比较")
                        .primary()
                        .compact()
                        .on_click(cx.listener(|this, _, _, cx| this.run_compare(cx))),
                )
                .child(
                    Button::new("exit-compare")
                        .icon(IconName::Close)
                        .label("退出对比")
                        .ghost()
                        .compact()
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_compare(window, cx))),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(muted_foreground)
                        .child("左侧已填入当前标签内容；两侧输入 JSON 后点击「比较」"),
                );

            let split = div()
                .h_flex()
                .items_stretch()
                .flex_1()
                .min_h(px(0.))
                .gap_2()
                .px_3()
                .py_2()
                .child(compare_pane("左侧", left, border, muted_foreground))
                .child(compare_pane("右侧", right, border, muted_foreground));

            let result_panel = result.map(|(identical, state)| {
                let has_changes = !identical && !state.read(cx).files().is_empty();
                let body = if identical {
                    div().flex_1().flex().items_center().justify_center().child(
                        div()
                            .text_sm()
                            .text_color(muted_foreground)
                            .child("两份 JSON 内容完全一致"),
                    )
                } else if has_changes {
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .child(Diff::new(&state).line_number(true).syntax_highlight(true))
                } else {
                    div().flex_1().flex().items_center().justify_center().child(
                        div().text_sm().text_color(danger).child("无法生成差异"),
                    )
                };

                div()
                    .h(px(280.))
                    .v_flex()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .child(div().text_xs().text_color(muted_foreground).child("差异结果")),
                    )
                    .child(body)
            });

            (compare_toolbar, split, result_panel)
        });

        let http_overlay = http_info.map(|(method, url, content_type, body, sending, response)| {
            let mut method_bar = TabBar::new("http-methods")
                .segmented()
                .selected_index(method.index());
            for item in HttpMethod::ALL {
                method_bar = method_bar.child(Tab::new().label(item.label()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(panel) = &mut this.http {
                            panel.method = item;
                        }
                        cx.notify();
                    }),
                ));
            }

            let send_label = if sending { "发送中…" } else { "发送" };
            let content_type_value = content_type
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(CONTENT_TYPES[0]);
            let body_chars = body.chars().count();
            let body_hint = if method == HttpMethod::Get {
                "GET 不发送请求体".to_string()
            } else {
                format!("按 {content_type_value} 格式化（{body_chars} 字符）")
            };

            let response_block = match response {
                Some((ok, status, elapsed, text)) => div()
                    .flex_1()
                    .min_h(px(0.))
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(if ok { success } else { danger })
                            .child(format!("{status} · {elapsed} ms")),
                    )
                    .child(
                        div()
                            .id("http-response-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .text_xs()
                            .child(text),
                    ),
                None => div().flex_1().flex().items_center().justify_center().child(
                    div()
                        .text_xs()
                        .text_color(muted_foreground)
                        .child("尚未发送请求"),
                ),
            };

            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.35))
                .child(
                    div()
                        .w(px(900.))
                        .h(px(600.))
                        .v_flex()
                        .gap_2()
                        .p_4()
                        .bg(background)
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_sm().child("HTTP 请求"))
                                .child(
                                    Button::new("close-http")
                                        .icon(IconName::Close)
                                        .label("关闭")
                                        .ghost()
                                        .compact()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.http = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            // 第一行：Method + URL + 发送
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(method_bar)
                                .child(div().flex_1().child(Input::new(&url)))
                                .child(
                                    Button::new("send-http")
                                        .icon(IconName::ArrowRight)
                                        .label(send_label)
                                        .primary()
                                        .compact()
                                        .on_click(cx.listener(|this, _, _, cx| this.send_http(cx))),
                                ),
                        )
                        .child(
                            // 第二行：Content-Type 选择
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted_foreground)
                                        .child("Content-Type"),
                                )
                                .child(Select::new(&content_type).w(px(320.)))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted_foreground)
                                        .child("请求体取自当前标签，切换类型会自动格式化"),
                                ),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_xs().text_color(muted_foreground).child("请求体"))
                                .child(div().text_xs().text_color(muted_foreground).child(body_hint)),
                        )
                        .child(
                            div()
                                .id("http-request-body")
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .child(body),
                        )
                        .child(div().text_xs().text_color(muted_foreground).child("响应"))
                        .child(response_block),
                )
        });

        let export_overlay = export_info.map(|(format, column_count, row_count, preview)| {
            let copy_text = preview.clone();
            let mut format_bar = TabBar::new("export-formats")
                .segmented()
                .selected_index(format.index());
            for item in ExportFormat::ALL {
                format_bar = format_bar.child(Tab::new().label(item.label()).on_click(
                    cx.listener(move |this, _, _, cx| this.set_export_format(item, cx)),
                ));
            }

            let mut actions = div().h_flex().gap_2().justify_end();
            // Excel 是二进制表格，预览只是摘要，复制没有意义。
            if format != ExportFormat::Excel {
                actions = actions.child(
                    Button::new("copy-export")
                        .icon(IconName::Copy)
                        .label("复制")
                        .ghost()
                        .compact()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                copy_text.to_string(),
                            ));
                            this.set_info("导出内容已复制到剪贴板");
                            cx.notify();
                        })),
                );
            }
            actions = actions.child(
                Button::new("export-file")
                    .icon(IconName::ArrowDown)
                    .label(format!("导出 .{}", format.extension()))
                    .primary()
                    .compact()
                    .on_click(cx.listener(|this, _, window, cx| this.export_file(window, cx))),
            );

            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.35))
                .child(
                    div()
                        .w(px(760.))
                        .h(px(560.))
                        .v_flex()
                        .gap_2()
                        .p_4()
                        .bg(background)
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_sm().child("导出"))
                                .child(
                                    Button::new("close-export")
                                        .icon(IconName::Close)
                                        .label("关闭")
                                        .ghost()
                                        .compact()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(format_bar)
                                .child(
                                    div().text_xs().text_color(muted_foreground).child(format!(
                                        "{row_count} 行 × {column_count} 列"
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .id("export-preview")
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .child(preview),
                        )
                        .child(actions),
                )
        });

        let sql_overlay =
            sql_info.map(|(mode, table_name, where_fields, headers, sql, error)| {
                let selected = if mode == json_ops::SqlMode::Insert { 0 } else { 1 };
                let mode_bar = TabBar::new("sql-modes")
                    .segmented()
                    .selected_index(selected)
                    .child(Tab::new().label("INSERT").on_click(cx.listener(
                        |this, _, _, cx| this.set_sql_mode(json_ops::SqlMode::Insert, cx),
                    )))
                    .child(Tab::new().label("UPDATE").on_click(cx.listener(
                        |this, _, _, cx| this.set_sql_mode(json_ops::SqlMode::Update, cx),
                    )));

                let mut where_chips = div().h_flex().flex_wrap().gap_1();
                for (index, header) in headers.iter().enumerate() {
                    let active = where_fields.contains(header);
                    let field = header.clone();
                    let button = if active {
                        Button::new(("where-chip", index))
                            .label(header.clone())
                            .primary()
                            .xsmall()
                    } else {
                        Button::new(("where-chip", index))
                            .label(header.clone())
                            .ghost()
                            .xsmall()
                    };
                    where_chips = where_chips.child(button.on_click(cx.listener(
                        move |this, _, _, cx| this.toggle_where_field(field.clone(), cx),
                    )));
                }

                let copy_source = sql.clone();
            let body = match &error {
                Some(message) => div()
                    .flex_1()
                    .p_2()
                    .text_xs()
                    .text_color(danger)
                    .child(message.clone()),
                None => div().flex_1().min_h(px(0.)).child(
                    div()
                        .id("sql-preview")
                        .size_full()
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .child(sql),
                ),
            };

            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.35))
                .child(
                    div()
                        .w(px(820.))
                        .h(px(580.))
                        .v_flex()
                        .gap_2()
                        .p_4()
                        .bg(background)
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_sm().child("生成 SQL"))
                                .child(
                                    Button::new("close-sql")
                                        .icon(IconName::Close)
                                        .label("关闭")
                                        .ghost()
                                        .compact()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sql = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .child(mode_bar)
                                .child(div().flex_1().child(Input::new(&table_name))),
                        )
                        .child(
                            div()
                                .v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted_foreground)
                                        .child("WHERE 字段（可多选，未被选中的列写入 SET）"),
                                )
                                .child(where_chips),
                        )
                        .child(body)
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("copy-sql")
                                        .icon(IconName::Copy)
                                        .label("复制")
                                        .ghost()
                                        .compact()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_source.to_string(),
                                            ));
                                            this.set_info("SQL 已复制到剪贴板");
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("save-sql")
                                        .icon(IconName::ArrowDown)
                                        .label("保存为 .sql")
                                        .primary()
                                        .compact()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_sql(window, cx)
                                        })),
                                ),
                        ),
                )
        });

        let mut root = div()
            .v_flex()
            .size_full()
            .bg(background)
            .text_color(foreground)
            .key_context("JsonEditorApp")
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| this.open_files(window, cx)))
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|this, _: &SaveFileAs, window, cx| this.save_as(window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_active_tab(window, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatJson, window, cx| {
                this.format_active(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CompressJson, window, cx| {
                this.compress_active(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleCompare, window, cx| {
                this.toggle_compare(window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenHttp, window, cx| {
                this.toggle_http(window, cx)
            }));

        if let Some((compare_toolbar, split, result_panel)) = compare_view {
            root = root.child(compare_toolbar).child(split);
            if let Some(panel) = result_panel {
                root = root.child(panel);
            }
            root = root.child(status_bar);
        } else {
            root = root
                .child(toolbar)
                .child(tab_strip)
                .child(editor_area)
                .child(status_bar);
        }
        if let Some(overlay) = http_overlay {
            root = root.child(overlay);
        }
        if let Some(overlay) = export_overlay {
            root = root.child(overlay);
        }
        if let Some(overlay) = sql_overlay {
            root = root.child(overlay);
        }
        root
    }
}

/// 对比模式下的单侧编辑面板。
fn compare_pane(label: &str, state: Entity<EditorState>, border: Hsla, muted: Hsla) -> Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .v_flex()
        .gap_1()
        .child(div().text_xs().text_color(muted).child(label.to_string()))
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .border_1()
                .border_color(border)
                .rounded_md()
                .overflow_hidden()
                .child(Editor::new(&state).bordered(false).size_full()),
        )
}

/// 用行级统一 diff 文本构建 DiffFile 列表。
fn diff_files(left: &str, right: &str) -> Vec<DiffFile> {
    let diff = TextDiff::from_lines(left, right);
    let patch = diff
        .unified_diff()
        .header("左侧标签", "右侧标签")
        .to_string();
    DiffFile::parse(&patch).unwrap_or_default()
}

/// 按 Content-Type 把来源 JSON 转成实际发送的请求体。
fn format_body(kind: BodyKind, raw: &str) -> String {
    match kind {
        BodyKind::Json => json_ops::format_json(raw).unwrap_or_else(|_| raw.to_string()),
        BodyKind::Form => form_encode(raw),
        BodyKind::Xml => xml_from_json(raw),
        BodyKind::Text => raw.to_string(),
    }
}

/// 把 JSON 对象编码成 application/x-www-form-urlencoded 的键值对。
fn form_encode(raw: &str) -> String {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(raw) else {
        return raw.to_string();
    };

    map.iter()
        .map(|(key, value)| {
            let text = match value {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            format!("{}={}", percent_encode(key), percent_encode(&text))
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn percent_encode(text: &str) -> String {
    let mut output = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                output.push(byte as char);
            }
            // 表单编码里空格写成 "+"。
            b' ' => output.push('+'),
            _ => output.push_str(&format!("%{byte:02X}")),
        }
    }
    output
}

/// 把 JSON 转成最简 XML：对象键作为标签，数组元素统一用 <item>。
fn xml_from_json(raw: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.to_string();
    };

    let mut output = String::from("<root>");
    push_xml(&mut output, &value, 1);
    output.push_str("\n</root>");
    output
}

fn push_xml(output: &mut String, value: &serde_json::Value, depth: usize) {
    let pad = "    ".repeat(depth);
    match value {
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                let tag = xml_tag(key);
                match item {
                    serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                        output.push_str(&format!("\n{pad}<{tag}>"));
                        push_xml(output, item, depth + 1);
                        output.push_str(&format!("\n{pad}</{tag}>"));
                    }
                    other => output.push_str(&format!(
                        "\n{pad}<{tag}>{}</{tag}>",
                        xml_escape(&xml_text(other))
                    )),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                match item {
                    serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                        output.push_str(&format!("\n{pad}<item>"));
                        push_xml(output, item, depth + 1);
                        output.push_str(&format!("\n{pad}</item>"));
                    }
                    other => output.push_str(&format!(
                        "\n{pad}<item>{}</item>",
                        xml_escape(&xml_text(other))
                    )),
                }
            }
        }
        other => output.push_str(&format!("\n{pad}{}", xml_escape(&xml_text(other)))),
    }
}

fn xml_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn xml_tag(key: &str) -> String {
    let mut tag: String = key
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if tag.is_empty() || tag.starts_with(|ch: char| ch.is_ascii_digit()) {
        tag.insert_str(0, "item_");
    }
    tag
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 同步发送 HTTP 请求（在后台线程执行，避免阻塞界面）。
fn run_http(method: HttpMethod, url: String, content_type: String, body: String) -> HttpResponse {
    let started = std::time::Instant::now();

    let client = match reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            return HttpResponse {
                ok: false,
                status: "客户端初始化失败".to_string(),
                elapsed_ms: started.elapsed().as_millis(),
                body: err.to_string(),
            };
        }
    };

    let mut request = match method {
        HttpMethod::Get => client.get(&url),
        HttpMethod::Post => client.post(&url),
        HttpMethod::Put => client.put(&url),
        HttpMethod::Delete => client.delete(&url),
    };

    // GET 不携带请求体，其余方法按 Content-Type 发送当前 JSON。
    if method != HttpMethod::Get {
        if !content_type.trim().is_empty() {
            request = request.header("Content-Type", content_type.trim().to_string());
        }
        request = request.body(body);
    }

    match request.send() {
        Ok(response) => {
            let status = match response.status().canonical_reason() {
                Some(reason) => format!("{} {}", response.status().as_u16(), reason),
                None => response.status().as_u16().to_string(),
            };
            let ok = response.status().is_success();
            let body = response
                .text()
                .unwrap_or_else(|err| format!("读取响应失败：{err}"));
            HttpResponse {
                ok,
                status,
                elapsed_ms: started.elapsed().as_millis(),
                body,
            }
        }
        Err(err) => HttpResponse {
            ok: false,
            status: "请求失败".to_string(),
            elapsed_ms: started.elapsed().as_millis(),
            body: err.to_string(),
        },
    }
}
/// 按导出格式生成面板预览文本。
fn export_preview(format: ExportFormat, table: &json_ops::Table) -> SharedString {
    match format {
        ExportFormat::Csv => json_ops::to_csv(table).into(),
        ExportFormat::Markdown => json_ops::to_markdown(table).into(),
        // 二进制表格无法直接预览，改为展示将要写入的规模与表头。
        ExportFormat::Excel => format!(
            "将写入 {} 行 × {} 列的 .xlsx 文件（第一张工作表）\n\n表头：{}",
            table.rows.len(),
            table.headers.len(),
            table.headers.join(" | ")
        )
        .into(),
    }
}

/// 按导出格式把表格写成 CSV（带 UTF-8 BOM）、xlsx 或 Markdown 文件。
fn write_export(path: PathBuf, table: json_ops::Table, format: ExportFormat) -> Result<(), String> {
    match format {
        ExportFormat::Excel => {
            let mut workbook = rust_xlsxwriter::Workbook::new();
            let sheet = workbook.add_worksheet();
            for (col, header) in table.headers.iter().enumerate() {
                sheet
                    .write_string(0, col as u16, header.as_str())
                    .map_err(|err| err.to_string())?;
            }
            for (row, cells) in table.rows.iter().enumerate() {
                for (col, cell) in cells.iter().enumerate() {
                    if cell.is_empty() {
                        continue;
                    }
                    let row_number = (row + 1) as u32;
                    let col_number = col as u16;
                    match cell.parse::<f64>() {
                        Ok(number) => {
                            sheet
                                .write_number(row_number, col_number, number)
                                .map_err(|err| err.to_string())?;
                        }
                        Err(_) => {
                            sheet
                                .write_string(row_number, col_number, cell.as_str())
                                .map_err(|err| err.to_string())?;
                        }
                    }
                }
            }
            workbook.save(&path).map_err(|err| err.to_string())
        }
        ExportFormat::Csv => {
            let mut content = String::from("\u{feff}");
            content.push_str(&json_ops::to_csv(&table));
            std::fs::write(&path, content).map_err(|err| err.to_string())
        }
        ExportFormat::Markdown => {
            std::fs::write(&path, json_ops::to_markdown(&table)).map_err(|err| err.to_string())
        }
    }
}

/// 打开文件后的结果：JSON 文本、可选绑定路径与标签展示名。
struct Document {
    text: String,
    path: Option<PathBuf>,
    name: Option<String>,
}

/// 读取文件：JSON 直接打开，CSV / Excel / YAML 转换为 JSON。
fn read_document(path: PathBuf) -> Result<Document, String> {
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "untitled".to_string());

    match extension.as_str() {
        "json" => {
            let text = std::fs::read_to_string(&path).map_err(|err| format!("无法读取：{err}"))?;
            Ok(Document {
                text,
                path: Some(path),
                name: None,
            })
        }
        "csv" | "tsv" | "xlsx" | "xls" | "xlsm" | "ods" => {
            let table = load_table(&path)?;
            let text = json_ops::table_to_json(&table)?;
            Ok(Document {
                text,
                path: None,
                name: Some(format!("{stem}.json")),
            })
        }
        "yaml" | "yml" => {
            let text = std::fs::read_to_string(&path).map_err(|err| format!("无法读取：{err}"))?;
            let json = json_ops::yaml_to_json(&text)?;
            Ok(Document {
                text: json,
                path: None,
                name: Some(format!("{stem}.json")),
            })
        }
        other => Err(format!("不支持的文件类型：{other}")),
    }
}

/// 按扩展名读取 CSV / Excel 并转为表格。
fn load_table(path: &Path) -> Result<json_ops::Table, String> {
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "csv" | "tsv" => {
            let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
            json_ops::parse_csv(&text)
        }
        "xlsx" | "xls" | "xlsm" | "ods" => import_xlsx(path),
        other => Err(format!("不支持的文件类型：{other}")),
    }
}

fn import_xlsx(path: &Path) -> Result<json_ops::Table, String> {
    use calamine::{Reader as _, open_workbook_auto};

    let mut workbook = open_workbook_auto(path).map_err(|err| err.to_string())?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or_else(|| "工作簿中没有可用的工作表".to_string())?
        .map_err(|err| err.to_string())?;

    let mut rows = range.rows();
    let Some(header_row) = rows.next() else {
        return Ok(json_ops::Table {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    };

    let mut headers: Vec<String> = header_row.iter().map(excel_cell_text).collect();
    while headers
        .last()
        .is_some_and(|header| header.trim().is_empty())
    {
        headers.pop();
    }
    if headers.is_empty() {
        return Ok(json_ops::Table {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    }

    let mut data_rows = Vec::new();
    for row in rows {
        let mut cells: Vec<String> = row.iter().map(excel_cell_text).collect();
        cells.resize(headers.len(), String::new());
        cells.truncate(headers.len());
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        data_rows.push(cells);
    }

    Ok(json_ops::Table {
        headers,
        rows: data_rows,
    })
}

fn excel_cell_text(cell: &calamine::Data) -> String {
    use calamine::Data;
    match cell {
        Data::Empty => String::new(),
        Data::String(text) => text.clone(),
        Data::Int(value) => value.to_string(),
        Data::Float(value) => {
            if value.fract() == 0.0 && value.abs() < 9.0e15 {
                format!("{}", *value as i64)
            } else {
                value.to_string()
            }
        }
        Data::Bool(value) => value.to_string(),
        Data::DateTimeIso(text) | Data::DurationIso(text) => text.clone(),
        Data::DateTime(value) => value.to_string(),
        Data::Error(err) => format!("{err:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{ExportFormat, body_kind, format_body, load_table, write_export};
    use crate::json_ops;

    #[test]
    fn http_body_formatting_follows_content_type() {
        let source = r#"{"name":"张三","age":18}"#;

        let json = format_body(body_kind("application/json"), source);
        assert!(json.starts_with("{\n"), "{json}");
        assert!(json.contains("\"name\": \"张三\""), "{json}");

        let form = format_body(body_kind("application/x-www-form-urlencoded"), source);
        assert_eq!(form, "name=%E5%BC%A0%E4%B8%89&age=18");

        let xml = format_body(body_kind("application/xml"), source);
        assert!(xml.contains("<name>张三</name>"), "{xml}");
        assert!(xml.contains("<age>18</age>"), "{xml}");

        let text = format_body(body_kind("text/plain"), source);
        assert_eq!(text, source);
    }

    #[test]
    fn xlsx_round_trip() {
        let path = std::env::temp_dir().join("json_editor_xlsx_round_trip.xlsx");
        let table = json_ops::Table {
            headers: vec!["name".to_string(), "count".to_string()],
            rows: vec![vec!["张三".to_string(), "12".to_string()]],
        };

        write_export(path.clone(), table.clone(), ExportFormat::Excel).unwrap();
        let imported = load_table(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(imported, table);
    }
}

#[cfg(test)]
mod document_tests {
    use super::read_document;
    use crate::json_ops;
    use std::path::PathBuf;

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("json-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn opens_yaml_as_json_tab() {
        let path = temp_file("config.yaml", "name: demo\nlist: [1, 2]\n");
        let document = read_document(path).unwrap();

        assert!(document.path.is_none());
        assert_eq!(document.name.as_deref(), Some("config.json"));
        assert!(matches!(
            json_ops::validate(&document.text),
            json_ops::Validation::Valid { .. }
        ));
        assert!(document.text.contains("\"name\""));
    }

    #[test]
    fn opens_csv_as_json_tab() {
        let path = temp_file("data.csv", "id,name\n1,alpha\n2,beta\n");
        let document = read_document(path).unwrap();

        assert!(document.path.is_none());
        assert_eq!(document.name.as_deref(), Some("data.json"));
        assert!(document.text.contains("\"alpha\""));
    }

    #[test]
    fn opens_json_with_original_path() {
        let path = temp_file("plain.json", "{\"a\": 1}");
        let document = read_document(path.clone()).unwrap();

        assert_eq!(document.path, Some(path));
        assert!(document.name.is_none());
        assert_eq!(document.text, "{\"a\": 1}");
    }
}
