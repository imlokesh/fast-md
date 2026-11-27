#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod text;

use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
};

use include_dir::{Dir, include_dir};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use serde::{Deserialize, Serialize};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Window, WindowBuilder},
};
use text::{Encoding, Format};
use wry::{
    DragDropEvent, WebContext, WebView, WebViewBuilder,
    http::{Request, Response, StatusCode, header},
};

/// The built frontend (see web/). Served under `/_/`.
static DIST: Dir = include_dir!("$CARGO_MANIFEST_DIR/assets/dist");
const ORIGIN: &str = "http://app.localhost";

/// Policy for the app page. Scripts may only come from the embedded bundle (`/_/`), never from
/// the document's folder, so HTML inside a Markdown file can't run code.
const PAGE_CSP: &str = "default-src 'none'; \
    script-src http://app.localhost/_/; \
    style-src http://app.localhost/_/ 'unsafe-inline'; \
    font-src http://app.localhost/_/ data:; \
    img-src * data: blob:; media-src *; \
    connect-src 'none'; frame-src 'none'; object-src 'none'; \
    base-uri 'self'; form-action 'none'";
/// Policy for files served from disk: inert, even if opened directly.
const DOC_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

#[derive(Default)]
struct Doc {
    path: Option<PathBuf>,
    md: String,
    fmt: Format,
    dirty: bool,
    /// Bumped whenever a different document is loaded, so messages from the previous page are dropped.
    generation: u64,
}

impl Doc {
    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }
    fn dir(&self) -> PathBuf {
        self.path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }
}

enum UserEvent {
    Ipc(String),
    OpenPath(PathBuf),
}

#[derive(Deserialize)]
struct Envelope {
    g: u64,
    #[serde(flatten)]
    msg: Msg,
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Msg {
    Update { md: String, render: bool },
    Dirty { v: bool },
    Save { md: String },
    Open,
    Link { href: String },
}

fn render(md: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM;
    let mut out = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut out, Parser::new_ext(md, opts));
    out
}

/// JSON that is safe to embed inside a `<script>` element.
fn script_json(v: &serde_json::Value) -> String {
    let mut out = String::new();
    for c in v.to_string().chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

// ---------- mapping local paths <-> /doc/ URLs ----------

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// `C:\a b\docs` -> `/doc/C%3A/a%20b/docs/`, `\\srv\share\x` -> `/doc/UNC/srv/share/x/`.
/// Using the absolute directory lets `../img.png` style links resolve naturally.
fn dir_to_url(dir: &Path) -> String {
    let mut url = String::from("/doc/");
    for comp in dir.components() {
        match comp {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    url.push(d as char);
                    url.push_str("%3A/");
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    url.push_str("UNC/");
                    for s in [server, share] {
                        url.extend(utf8_percent_encode(&s.to_string_lossy(), SEGMENT));
                        url.push('/');
                    }
                }
                _ => {}
            },
            Component::Normal(s) => {
                url.extend(utf8_percent_encode(&s.to_string_lossy(), SEGMENT));
                url.push('/');
            }
            _ => {}
        }
    }
    url
}

/// Inverse of [`dir_to_url`] for a full file path. Rejects anything that isn't a clean,
/// absolute path.
fn url_to_path(rest: &str) -> Option<PathBuf> {
    let mut segs = rest.split('/').map(|s| percent_decode_str(s).decode_utf8().ok());
    let first = segs.next()??;
    let mut path = if first == "UNC" {
        let server = segs.next()??;
        let share = segs.next()??;
        PathBuf::from(format!(r"\\{server}\{share}\"))
    } else {
        let b = first.as_bytes();
        if b.len() != 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
            return None;
        }
        PathBuf::from(format!("{first}\\"))
    };
    for seg in segs {
        let seg = seg?;
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['\\', '/', ':', '\0']) {
            return None;
        }
        path.push(&*seg);
    }
    path.is_absolute().then_some(path)
}

/// UNC server of a path (lowercased), if it is a network path.
fn unc_server(p: &Path) -> Option<String> {
    match p.components().next()? {
        Component::Prefix(pre) => match pre.kind() {
            Prefix::UNC(s, _) | Prefix::VerbatimUNC(s, _) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        },
        _ => None,
    }
}

/// Only plain drive paths, or network paths on the same server as the document, are touched.
/// Anything else (other servers, `\\.\` / `\\?\` device paths) could make Windows send
/// credentials to an arbitrary host.
fn may_access(target: &Path, doc_dir: &Path) -> bool {
    let Some(Component::Prefix(pre)) = target.components().next() else { return false };
    match pre.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
            unc_server(target).is_some() && unc_server(target) == unc_server(doc_dir)
        }
        _ => false,
    }
}

// ---------- custom protocol ----------

fn ext_of(path: &str) -> String {
    path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn app_mime(path: &str) -> &'static str {
    match ext_of(path).as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// Only media can be loaded from disk.
fn media_mime(path: &str) -> Option<&'static str> {
    Some(match ext_of(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        _ => return None,
    })
}

type Resp = Response<Cow<'static, [u8]>>;

fn respond(status: StatusCode, ctype: &str, csp: Option<&str>, body: Cow<'static, [u8]>) -> Resp {
    let mut b = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, ctype)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(csp) = csp {
        b = b.header(header::CONTENT_SECURITY_POLICY, csp);
    }
    b.body(body).unwrap()
}

fn not_found() -> Resp {
    respond(StatusCode::NOT_FOUND, "text/plain", Some(DOC_CSP), Cow::Borrowed(b"not found"))
}

fn index_html(doc: &Doc) -> String {
    let init = script_json(&serde_json::json!({ "md": doc.md, "hasFile": doc.path.is_some(), "g": doc.generation }));
    let base = dir_to_url(&doc.dir());
    let body = render(&doc.md);
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<base href="{base}">
<link rel="stylesheet" href="/_/style.css"><link rel="stylesheet" href="/_/hljs.css">
<script id="init" type="application/json">{init}</script>
<script type="module" src="/_/app.js"></script>
</head><body data-mode="preview">
<div id="modes"><button data-mode="preview" title="Preview (Ctrl+1)">Preview</button><button data-mode="edit" title="Edit (Ctrl+2)">Edit</button><button data-mode="split" title="Split (Ctrl+3)">Split</button></div>
<div id="editor-pane"></div><div id="preview-pane" tabindex="-1"><article id="preview">{body}</article></div>
</body></html>"#
    )
}

fn handle_request(doc: &Mutex<Doc>, req: Request<Vec<u8>>) -> Resp {
    let path = req.uri().path();
    if path == "/" {
        let html = index_html(&doc.lock().unwrap());
        return respond(StatusCode::OK, "text/html; charset=utf-8", Some(PAGE_CSP), Cow::Owned(html.into_bytes()));
    }
    if let Some(rest) = path.strip_prefix("/_/") {
        return match DIST.get_file(rest) {
            Some(f) => respond(StatusCode::OK, app_mime(rest), None, Cow::Borrowed(f.contents())),
            None => not_found(),
        };
    }
    if let Some(rest) = path.strip_prefix("/doc/") {
        let Some(file) = url_to_path(rest) else { return not_found() };
        let Some(mime) = media_mime(rest) else { return not_found() };
        if !may_access(&file, &doc.lock().unwrap().dir()) {
            return not_found();
        }
        return match std::fs::read(&file) {
            Ok(bytes) => respond(StatusCode::OK, mime, Some(DOC_CSP), Cow::Owned(bytes)),
            Err(_) => not_found(),
        };
    }
    not_found()
}

fn is_app_page(url: &str) -> bool {
    url.strip_prefix(ORIGIN)
        .is_some_and(|rest| rest == "/" || rest.starts_with("/#"))
}

// ---------- shell helpers ----------

fn system_dark() -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v == 0)
        .unwrap_or(false)
}

/// Opens a web/mail URL in the default handler. Only call with http(s)/mailto URLs.
fn open_url(url: &str) {
    let _ = std::process::Command::new("explorer").arg(url).spawn();
}

/// Shows a file in Explorer (never launches it).
fn reveal(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

fn is_markdown(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdx" | "txt")
    )
}

fn is_web_url(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

fn show_error(parent: Option<&Window>, msg: &str) {
    let mut d = MessageDialog::new()
        .set_title("fast-md")
        .set_description(msg)
        .set_level(MessageLevel::Error);
    if let Some(w) = parent {
        d = d.set_parent(w);
    }
    d.show();
}

// ---------- app ----------

struct App {
    window: Window,
    webview: WebView,
    doc: Arc<Mutex<Doc>>,
}

impl App {
    fn update_title(&self) {
        let d = self.doc.lock().unwrap();
        let dot = if d.dirty { " \u{2022}" } else { "" };
        let ro = if d.fmt.encoding == Encoding::Unknown { " [read-only]" } else { "" };
        self.window.set_title(&format!("{}{dot}{ro} - fast-md", d.name()));
    }

    fn eval(&self, js: &str) {
        let _ = self.webview.evaluate_script(js);
    }

    /// Writes `md` to the current path (asking for one if needed). Returns true on success.
    fn save(&self, md: String) -> bool {
        let (existing, fmt) = {
            let d = self.doc.lock().unwrap();
            (d.path.clone(), d.fmt)
        };
        let Some(bytes) = text::encode(&md, fmt) else {
            show_error(
                Some(&self.window),
                "This file isn't UTF-8 or UTF-16, so fast-md opened it read-only.\n\
                 Saving it would damage characters that couldn't be read.",
            );
            return false;
        };
        let path = match existing {
            Some(p) => p,
            None => match FileDialog::new()
                .add_filter("Markdown", &["md", "markdown"])
                .set_file_name("Untitled.md")
                .set_parent(&self.window)
                .save_file()
            {
                Some(p) => p,
                None => return false,
            },
        };
        if let Err(e) = text::write_atomic(&path, &bytes) {
            show_error(Some(&self.window), &format!("Could not save {}:\n{e}", path.display()));
            return false;
        }
        {
            let mut d = self.doc.lock().unwrap();
            let new_dir = d.path.is_none();
            d.path = Some(path);
            d.md = md;
            d.dirty = false;
            if new_dir {
                // First save of an untitled doc: the base folder for relative links changed.
                let base = serde_json::to_string(&dir_to_url(&d.dir())).unwrap();
                drop(d);
                self.eval(&format!("fm.setBase({base})"));
            }
        }
        self.update_title();
        true
    }

    /// If there are unsaved changes, asks the user. Returns false if the action should be cancelled.
    fn confirm_discard(&self) -> bool {
        let (dirty, name, md) = {
            let d = self.doc.lock().unwrap();
            (d.dirty, d.name(), d.md.clone())
        };
        if !dirty {
            return true;
        }
        let answer = MessageDialog::new()
            .set_title("fast-md")
            .set_description(format!("Save changes to {name}?"))
            .set_level(MessageLevel::Warning)
            .set_buttons(MessageButtons::YesNoCancel)
            .set_parent(&self.window)
            .show();
        match answer {
            MessageDialogResult::Yes => {
                let ok = self.save(md);
                if ok {
                    self.eval("fm.saved()");
                }
                ok
            }
            MessageDialogResult::No => true,
            _ => false,
        }
    }

    fn open(&self, path: PathBuf) {
        if !self.confirm_discard() {
            return;
        }
        match text::read(&path) {
            Ok((md, fmt)) => {
                {
                    let mut d = self.doc.lock().unwrap();
                    let generation = d.generation + 1;
                    *d = Doc { path: Some(path), md, fmt, dirty: false, generation };
                }
                self.update_title();
                let _ = self.webview.load_url(&format!("{ORIGIN}/"));
            }
            Err(e) => show_error(Some(&self.window), &format!("Could not open {}:\n{e}", path.display())),
        }
    }

    fn on_ipc(&self, raw: &str) {
        let Ok(Envelope { g, msg }) = serde_json::from_str::<Envelope>(raw) else { return };
        if g != self.doc.lock().unwrap().generation {
            return; // from a page that showed a previous document
        }
        match msg {
            Msg::Update { md, render: do_render } => {
                let html = do_render.then(|| render(&md));
                self.doc.lock().unwrap().md = md;
                if let Some(html) = html {
                    self.eval(&format!("fm.rendered({})", serde_json::to_string(&html).unwrap()));
                }
            }
            Msg::Dirty { v } => {
                self.doc.lock().unwrap().dirty = v;
                self.update_title();
            }
            Msg::Save { md } => {
                let ok = self.save(md);
                self.eval(if ok { "fm.saved()" } else { "fm.saveFailed()" });
            }
            Msg::Open => {
                let dir = self.doc.lock().unwrap().dir();
                if let Some(p) = FileDialog::new()
                    .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "mdx", "txt"])
                    .add_filter("All files", &["*"])
                    .set_directory(dir)
                    .set_parent(&self.window)
                    .pick_file()
                {
                    self.open(p);
                }
            }
            Msg::Link { href } => self.follow_link(&href),
        }
    }

    /// Web links open in the browser, Markdown links open here, other local files are only
    /// revealed in Explorer. Nothing is ever executed.
    fn follow_link(&self, href: &str) {
        if is_web_url(href) {
            return open_url(href);
        }
        // Any other scheme (javascript:, file:, ms-...:) is ignored. A single letter before ':'
        // is a drive letter, not a scheme.
        if let Some((scheme, _)) = href.split_once(':') {
            if scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
                return;
            }
        }
        let rel = href.split(['#', '?']).next().unwrap_or("");
        if rel.is_empty() {
            return;
        }
        let rel = percent_decode_str(rel).decode_utf8_lossy().replace('/', "\\");
        let dir = self.doc.lock().unwrap().dir();
        let target = dir.join(rel); // an absolute `rel` replaces `dir`
        let target = std::path::absolute(&target).unwrap_or(target);
        if !may_access(&target, &dir) {
            return;
        }
        if !target.exists() {
            return;
        }
        if is_markdown(&target) {
            self.open(target);
        } else {
            reveal(&target);
        }
    }
}

fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("fast-md"))
}

/// Window size (logical px, so it survives DPI changes) and maximized state, kept between runs.
#[derive(Serialize, Deserialize, Clone, Copy)]
struct WinState {
    width: f64,
    height: f64,
    maximized: bool,
}

impl Default for WinState {
    fn default() -> Self {
        Self { width: 1000.0, height: 800.0, maximized: false }
    }
}

impl WinState {
    fn file() -> Option<PathBuf> {
        data_dir().map(|d| d.join("window.json"))
    }

    fn load() -> Self {
        let s: Self = Self::file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Ignore nonsense (hand-edited or corrupt file); clamp merely odd sizes.
        if !(s.width.is_finite() && s.height.is_finite()) {
            return Self { maximized: s.maximized, ..Self::default() };
        }
        Self { width: s.width.clamp(200.0, 20000.0), height: s.height.clamp(200.0, 20000.0), ..s }
    }

    fn save(&self) {
        let Some(f) = Self::file() else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec(self) {
            let _ = std::fs::write(f, json);
        }
    }
}

fn main() {
    let mut doc = Doc::default();
    if let Some(arg) = std::env::args_os().nth(1) {
        let p = PathBuf::from(arg);
        let p = std::path::absolute(&p).unwrap_or(p);
        match text::read(&p) {
            Ok((md, fmt)) => doc = Doc { path: Some(p), md, fmt, ..Doc::default() },
            // Don't bind the path: saving would overwrite a file we never read.
            Err(e) => show_error(None, &format!("Could not open {}:\n{e}", p.display())),
        }
    }
    let doc = Arc::new(Mutex::new(doc));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let dark = system_dark();
    let bg = if dark { (13, 17, 23, 255) } else { (255, 255, 255, 255) };

    let mut win_state = WinState::load();
    // A size saved on a bigger monitor shouldn't open partly off-screen.
    if let Some(m) = event_loop.primary_monitor() {
        let max: LogicalSize<f64> = m.size().to_logical(m.scale_factor());
        win_state.width = win_state.width.min(max.width);
        win_state.height = win_state.height.min(max.height);
    }
    let window = {
        use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
        WindowBuilder::new()
            .with_title("fast-md")
            .with_inner_size(LogicalSize::new(win_state.width, win_state.height))
            .with_maximized(win_state.maximized)
            .with_window_icon(tao::window::Icon::from_resource(1, None).ok())
            .with_background_color(bg)
            .with_theme(None)
            .with_drag_and_drop(false)
            .build(&event_loop)
            .expect("failed to create window")
    };

    let mut ctx = WebContext::new(data_dir());
    let ipc_proxy = event_loop.create_proxy();
    let drop_proxy = event_loop.create_proxy();
    let proto_doc = doc.clone();

    let builder = {
        use wry::WebViewBuilderExtWindows;
        WebViewBuilder::new_with_web_context(&mut ctx)
            .with_https_scheme(false)
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(true)
    };
    let webview = builder
        .with_url(format!("{ORIGIN}/"))
        .with_background_color(bg)
        .with_devtools(cfg!(debug_assertions))
        .with_custom_protocol("app".into(), move |_id, req| handle_request(&proto_doc, req))
        .with_ipc_handler(move |req| {
            // Only the app page itself may talk to the host.
            if is_app_page(&req.uri().to_string()) {
                let _ = ipc_proxy.send_event(UserEvent::Ipc(req.into_body()));
            }
        })
        .with_navigation_handler(|url| is_app_page(&url))
        .with_new_window_req_handler(|url, _| {
            if !url.starts_with(ORIGIN) && (url.starts_with("http://") || url.starts_with("https://")) {
                open_url(&url);
            }
            wry::NewWindowResponse::Deny
        })
        .with_drag_drop_handler(move |e| {
            if let DragDropEvent::Drop { paths, .. } = e {
                if let Some(p) = paths.into_iter().next() {
                    let _ = drop_proxy.send_event(UserEvent::OpenPath(p));
                }
            }
            true
        })
        .build(&window)
        .expect("failed to create webview (is the WebView2 runtime installed?)");

    let app = App { window, webview, doc };
    app.update_title();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _ = &ctx; // keep the web context alive for the lifetime of the loop
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                if app.confirm_discard() {
                    win_state.save();
                    *control_flow = ControlFlow::Exit;
                }
            }
            // Track maximized state and the restored size. Minimized sizes are skipped so closing
            // from the taskbar keeps the state from before minimizing. tao updates its maximized
            // flag before delivering Resized, so the check is reliable.
            Event::WindowEvent { event: WindowEvent::Resized(size), .. }
                if size.width > 0 && !app.window.is_minimized() =>
            {
                win_state.maximized = app.window.is_maximized();
                if !win_state.maximized {
                    let s: LogicalSize<f64> = size.to_logical(app.window.scale_factor());
                    win_state.width = s.width;
                    win_state.height = s.height;
                }
            }
            Event::UserEvent(UserEvent::Ipc(raw)) => app.on_ipc(&raw),
            Event::UserEvent(UserEvent::OpenPath(p)) => app.open(p),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_url_roundtrip() {
        let dir = Path::new(r"C:\Users\me\my docs\#notes");
        let url = dir_to_url(dir);
        assert_eq!(url, "/doc/C%3A/Users/me/my%20docs/%23notes/");
        let file = url_to_path(&format!("{}img.png", &url[5..])).unwrap();
        assert_eq!(file, dir.join("img.png"));
        let unc = dir_to_url(Path::new(r"\\srv\share\d"));
        assert_eq!(unc, "/doc/UNC/srv/share/d/");
        assert_eq!(url_to_path("UNC/srv/share/d/a.png").unwrap(), Path::new(r"\\srv\share\d\a.png"));
    }

    #[test]
    fn doc_url_rejects_traversal() {
        assert!(url_to_path("C%3A/a/%2e%2e/b.png").is_none());
        assert!(url_to_path("C%3A/a/..%5Cb.png").is_none());
        assert!(url_to_path("relative/a.png").is_none());
        assert!(url_to_path("C%3A/a/b%3A.png").is_none());
        assert!(url_to_path("C%3A/a/..%2F..%2Fb.png").is_none());
    }

    #[test]
    fn unc_needs_same_server() {
        let local = Path::new(r"C:\docs");
        assert!(may_access(Path::new(r"C:\other\a.png"), local));
        assert!(!may_access(Path::new(r"\\evil\share\a.png"), local));
        assert!(may_access(Path::new(r"\\srv\s\a.png"), Path::new(r"\\SRV\s\docs")));
        assert!(!may_access(Path::new(r"\\.\UNC\evil\share\a.md"), local));
        assert!(!may_access(Path::new(r"\\?\GLOBALROOT\Device\Mup\evil\s\a.md"), local));
        assert!(may_access(Path::new(r"\\?\C:\docs\a.md"), local));
    }

    #[test]
    fn app_page_check() {
        assert!(is_app_page("http://app.localhost/"));
        assert!(is_app_page("http://app.localhost/#x"));
        assert!(!is_app_page("http://app.localhost.evil.com/"));
        assert!(!is_app_page("http://app.localhost/doc/C%3A/x.svg"));
    }

    #[test]
    fn init_json_is_script_safe() {
        let s = script_json(&serde_json::json!({ "md": "<!-- <script> </script> & \u{2028}" }));
        assert!(!s.contains('<') && !s.contains('>') && !s.contains('&') && !s.contains('\u{2028}'));
    }
}
