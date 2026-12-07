// ============================================================
// note.rs —— 笔记模块（NotePage.vue / NoteEditor.vue 相关后端命令）
//
// 存储结构（2026-12-06 重构，文件化）：
//   subject/
//     english/note_db.db        —— 数据库仍在 english 下，位置不变
//     note/                     —— 笔记正文与媒体根目录
//       default/                —— 默认目录（应用初始化时创建）
//       <folder_id>/            —— 每个目录一个文件夹，名字是目录 id
//         <note_id>/            —— 每个笔记一个文件夹，名字是笔记 id
//           main.html           —— 富文本正文（wangEditor 的 HTML）
//           img/<uuid>.<ext>    —— 图片，uuid 命名
//           video/<uuid>.<ext>  —— 视频，uuid 命名
//
// 路径约定：
//   · note_db.db 的 note_table.content 列存「main.html 相对 subject/note/ 的路径」，
//     如 `fxxx/nxxx/main.html`（相对路径，不含绝对路径、不含盘符）。
//   · main.html 内的媒体 src 存「相对笔记文件夹的路径」，如 `img/uuid.png`。
//     这样笔记文件夹整体移动 / 备份 / 互传时 HTML 内容无需改动。
//   · 后端在 load_note_content 时把相对媒体路径转成 asset URL 供 WebView 显示；
//     在 update_note_content 时把 asset URL 还原成相对路径再落盘。
//     生成 URL 必须走 Tauri 官方 convert_file_src（asset_url_for）：Windows/Android 是
//     http://asset.localhost/<encoded>，其它平台才是 asset://localhost/<encoded>。
//     曾手拼 asset://localhost/<abs> 导致 Windows 图片/视频全裂图（scheme 未注册）。
//
// ⚠️ 重要约定（曾踩坑）：本文件所有命令带 rename_all="snake_case"，
//    前端 invoke 的「参数名」必须用 snake_case（folder_id / note_ids / note_id），
//    不能写 camelCase（folderId / noteIds / noteId），否则 Tauri 会因参数名不匹配
//    而拒绝执行，导致文件/内容写不进数据库（错误会被前端 .catch 吞掉、不易察觉）。
// ============================================================

use rusqlite::{params, Connection, OptionalExtension};
use serde_json;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// 🖥️桌面端：exe所在目录 → ./data/subject/english/note_db.db
#[cfg(desktop)]
pub fn get_db_path(_app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe_path.parent().ok_or("无法获取exe所在目录")?;

    let dir = exe_dir.join("data").join("subject").join("english");
    let db_file = dir.join("note_db.db");
    println!("[Desktop] note db path: {:?}", db_file);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(db_file)
}

/// 📱手机端Android：app_data_dir/subject/english/note_db.db
#[cfg(mobile)]
pub fn get_db_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let dir = data_dir.join("subject").join("english");
    let db_file = dir.join("note_db.db");
    println!("[Mobile] note db path: {:?}", db_file);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(db_file)
}

/// 笔记文件根目录：subject/note（桌面 = exe/data/subject/note；移动 = app_data_dir/subject/note）
#[cfg(desktop)]
pub fn get_note_root(_app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe_path.parent().ok_or("无法获取exe所在目录")?;
    Ok(exe_dir.join("data").join("subject").join("note"))
}

#[cfg(mobile)]
pub fn get_note_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(data_dir.join("subject").join("note"))
}

/// 应用初始化时调用：创建 note 根目录 + default 文件夹（幂等）。
/// 用户要求：在应用初始化时就建好，而不是点进笔记页才创建。
pub fn ensure_note_root(app: &tauri::AppHandle) -> Result<(), String> {
    let root = get_note_root(app)?;
    fs::create_dir_all(root.join("default")).map_err(|e| e.to_string())?;
    Ok(())
}

// 建表：folder_table + note_table（启用外键，删目录级联删文件）
fn init_tables(conn: &Connection) -> Result<(), String> {
    conn.execute("PRAGMA foreign_keys = ON", [])
        .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS folder_table (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            deletable INTEGER NOT NULL DEFAULT 1,
            renamable INTEGER NOT NULL DEFAULT 1
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS note_table (
            id TEXT PRIMARY KEY,
            folder_id TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            date TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (folder_id) REFERENCES folder_table(id) ON DELETE CASCADE
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // 兼容旧库（曾短暂把正文拆到 note_content_table 的版本）
    let has_content_col: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('note_table') WHERE name = 'content'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if has_content_col == 0 {
        conn.execute(
            "ALTER TABLE note_table ADD COLUMN content TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    conn.execute("DROP TABLE IF EXISTS note_content_table", [])
        .ok();

    Ok(())
}

// 打开连接并建表（每个命令复用）
fn open_db(app: &tauri::AppHandle) -> Result<Connection, String> {
    let db_path = get_db_path(app)?;
    let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
    init_tables(&conn)?;
    Ok(conn)
}

// 当前 UTC 日期字符串（YYYY-MM-DD）
fn today_string() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    const DAY: u64 = 86400;
    let days = (secs / DAY) as i64 + 719468;
    let z = days;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}", y, m, d)
}

// ---------- 路径 / asset URL 互转 ----------

/// 把绝对路径转成 WebView 可加载的 asset URL。
/// ⚠️ 必须走 Tauri 官方 convert_file_src，不能手拼 asset://localhost/<path>：
///    · Windows / Android 上 asset 协议的 origin 是 http://asset.localhost，
///      其它平台才是 asset://localhost（见 tauri protocol/mod.rs::origin）。
///    · 路径必须按 encodeURIComponent 百分号编码，否则含空格/中文/特殊字符的路径加载失败。
/// 手拼的 asset://localhost/... 在 Windows WebView2 里 scheme 未注册 → 图片/视频全部裂图。
fn asset_url_for(app: &tauri::AppHandle, abs: &std::path::Path) -> String {
    use tauri::Manager;
    if let Some(win) = app.get_webview_window("main") {
        if let Ok(url) = win.convert_file_src(abs, None) {
            return url;
        }
    }
    // 兜底（拿不到主窗口时极少见）：按 Tauri 规则手动拼，仍做百分号编码
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    let s = abs.to_string_lossy().replace('\\', "/");
    #[cfg(any(windows, target_os = "android"))]
    let origin = "http://asset.localhost";
    #[cfg(not(any(windows, target_os = "android")))]
    let origin = "asset://localhost";
    format!("{}/{}", origin, utf8_percent_encode(&s, NON_ALPHANUMERIC))
}

/// Windows/WebView2 视频专用协议 URL。内置 asset 协议每个 Range 最多返回 1MB，
/// 对 moov 位于末尾的大 MP4 会出现「文件完整但元数据读不到」的黑屏/00:00。
/// 独立协议按浏览器请求的 Range 原样返回，且只允许访问 note/video 下的文件。
#[cfg(windows)]
fn note_video_url_for(abs: &Path) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    let s = abs.to_string_lossy().replace('\\', "/");
    format!("http://note-media.localhost/{}", utf8_percent_encode(&s, NON_ALPHANUMERIC))
}

/// 把笔记文件夹里 HTML 的相对媒体路径（img/xxx.png）转成 WebView 可加载的 URL。
/// note_dir = note_root/<folder_id>/<note_id>
fn html_rel_to_asset(app: &tauri::AppHandle, html: &str, note_dir: &Path) -> String {
    rewrite_src_attrs(html, |v| {
        if v.contains("://") || v.starts_with("data:") || v.starts_with('#') {
            return None;
        }
        // 只处理指向 img/ 或 video/ 的相对路径
        if !(v.starts_with("img/") || v.starts_with("video/")) {
            return None;
        }
        let abs = note_dir.join(v);
        #[cfg(windows)]
        if v.starts_with("video/") {
            return Some(note_video_url_for(&abs));
        }
        Some(asset_url_for(app, &abs))
    })
}

#[cfg(windows)]
fn note_media_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "m4v" => "video/x-m4v",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        _ => "video/mp4",
    }
}

#[cfg(windows)]
fn parse_media_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 || suffix > len {
            return None;
        }
        Some((len - suffix, len - 1))
    } else {
        let start: u64 = start.parse().ok()?;
        if start >= len {
            return None;
        }
        let end = if end.is_empty() {
            len - 1
        } else {
            let end: u64 = end.parse().ok()?;
            if end < start {
                return None;
            }
            end.min(len - 1)
        };
        Some((start, end))
    }
}

/// Windows 视频媒体协议：支持 GET/HEAD 与单段 Range，不设置 asset 协议的 1MB 上限。
#[cfg(windows)]
pub fn note_media_protocol(
    ctx: tauri::UriSchemeContext<tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        macro_rules! bad {
            ($status:expr) => {{
                responder.respond(
                    tauri::http::Response::builder()
                        .status($status)
                        .header("Access-Control-Allow-Origin", "*")
                        .body(Vec::new())
                        .unwrap(),
                );
                return;
            }};
        }
        let raw_path = percent_encoding::percent_decode(request.uri().path().trim_start_matches('/').as_bytes())
            .decode_utf8_lossy()
            .into_owned();
        let candidate = PathBuf::from(raw_path);
        let root = match get_note_root(&app).and_then(|p| p.canonicalize().map_err(|e| e.to_string())) {
            Ok(p) => p,
            Err(_) => { bad!(tauri::http::StatusCode::INTERNAL_SERVER_ERROR); }
        };
        let canonical = match candidate.canonicalize() {
            Ok(p) => p,
            Err(_) => { bad!(tauri::http::StatusCode::NOT_FOUND); }
        };
        if !canonical.starts_with(&root) {
            bad!(tauri::http::StatusCode::FORBIDDEN);
        }
        let rel = match canonical.strip_prefix(&root) {
            Ok(p) => p,
            Err(_) => { bad!(tauri::http::StatusCode::FORBIDDEN); }
        };
        let parts: Vec<_> = rel.components().collect();
        if parts.len() != 4 || parts[2].as_os_str() != "video" {
            bad!(tauri::http::StatusCode::FORBIDDEN);
        }
        let metadata = match tokio::fs::metadata(&canonical).await {
            Ok(m) => m,
            Err(_) => { bad!(tauri::http::StatusCode::NOT_FOUND); }
        };
        if !metadata.is_file() {
            bad!(tauri::http::StatusCode::NOT_FOUND);
        }
        let len = metadata.len();
        let range = request.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|v| parse_media_range(v, len));
        if request.headers().contains_key("range") && range.is_none() {
            let response = tauri::http::Response::builder()
                .status(tauri::http::StatusCode::RANGE_NOT_SATISFIABLE)
                .header("Access-Control-Allow-Origin", "*")
                .header("Content-Range", format!("bytes */{}", len))
                .body(Vec::new())
                .unwrap();
            responder.respond(response);
            return;
        }
        let (start, end) = range.unwrap_or((0, len.saturating_sub(1)));
        let read_len = if len == 0 { 0 } else { end + 1 - start };
        let data = if read_len == 0 {
            Vec::new()
        } else {
            let mut file = match tokio::fs::File::open(&canonical).await {
                Ok(f) => f,
                Err(_) => { bad!(tauri::http::StatusCode::NOT_FOUND); }
            };
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
                bad!(tauri::http::StatusCode::INTERNAL_SERVER_ERROR);
            }
            let mut buf = Vec::with_capacity(read_len as usize);
            if file.take(read_len).read_to_end(&mut buf).await.is_err() {
                bad!(tauri::http::StatusCode::INTERNAL_SERVER_ERROR);
            }
            buf
        };
        let mut response = tauri::http::Response::builder()
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Expose-Headers", "Content-Range, Content-Length, Accept-Ranges")
            .header("Accept-Ranges", "bytes")
            .header("Content-Type", note_media_mime(&canonical))
            .header("Cache-Control", "private, max-age=3600");
        if range.is_some() {
            response = response
                .status(tauri::http::StatusCode::PARTIAL_CONTENT)
                .header("Content-Range", format!("bytes {}-{}/{}", start, end, len));
        }
        let response = response
            .header("Content-Length", data.len())
            .body(if request.method() == tauri::http::Method::HEAD { Vec::new() } else { data })
            .unwrap();
        responder.respond(response);
    });
}

/// 单个 src 值：asset URL → 相对笔记文件夹路径（img/xxx.png / video/xxx.mp4）。
/// 不是 asset URL、或解析不出 img/video 段时返回 None。
/// 保存正文（html_asset_to_rel）与清理引用（collect_media_refs）共用此函数，
/// 避免两处各写一套导致格式判断不一致（曾因只处理 %2F 漏掉 %5C 而误删正在用的媒体）。
fn asset_url_to_rel(v: &str) -> Option<String> {
    // 兼容三种来源：asset://localhost（Linux/Mac）、http(s)://asset.localhost（Win/Android）
    let is_asset = v.starts_with("asset://localhost")
        || v.contains("://asset.localhost/")
        || v.contains("://asset.localhost")
        || v.contains("://note-media.localhost");
    if !is_asset {
        return None;
    }
    // 取最后一个 "/img/" 或 "/video/" 及其后的文件名，拼回相对路径。
    // 分隔符可能被编码成 %2F（正斜杠）或 %5C（Windows 反斜杠），两种都还原成 "/"：
    //   · Mac/Linux/Android 路径用 "/"，编码后是 %2F；
    //   · Windows 上 convert_file_src 用反斜杠绝对路径，编码后是 %5C，
    //     若只处理 %2F 则 rfind("/img/") 找不到，asset URL 会原样落盘，
    //     导致清理器认不出引用而误删正在使用的图片/视频。
    let norm = v
        .replace("%2F", "/").replace("%2f", "/")
        .replace("%5C", "/").replace("%5c", "/");
    let i_img = norm.rfind("/img/");
    let i_vid = norm.rfind("/video/");
    let (pos, kind) = match (i_img, i_vid) {
        (Some(a), Some(b)) if a > b => (a, "img"),
        (Some(_), Some(b)) => (b, "video"),
        (Some(a), None) => (a, "img"),
        (None, Some(b)) => (b, "video"),
        (None, None) => return None,
    };
    let file = &norm[pos + kind.len() + 2..]; // +2 = 跳过 "/"
    if file.is_empty() {
        return None;
    }
    // 文件名可能被 encodeURIComponent 编码（如中文），还原成原始字符再落盘，
    // 保证下次 load 时 join 出的绝对路径与实际文件一致。
    use percent_encoding::percent_decode_str;
    let file_decoded = percent_decode_str(file).decode_utf8_lossy();
    Some(format!("{}/{}", kind, file_decoded))
}

/// 把 HTML 里的 asset URL 还原成相对笔记文件夹的路径（img/xxx.png），再落盘。
/// URL 是百分号编码过的（Tauri convert_file_src 用 encodeURIComponent），
/// 且 Windows 上是 http://asset.localhost/<encoded>，所以先按 /img/ /video/ 字面定位即可
/// —— img/video 这些字面段不会被编码（都是 ASCII 字母），文件名部分若含编码字符整体保留。
fn html_asset_to_rel(html: &str) -> String {
    rewrite_src_attrs(html, |v| asset_url_to_rel(v))
}

/// 遍历 HTML 里所有 src="..."（双引号），按 transform 改写属性值。
fn rewrite_src_attrs(html: &str, mut transform: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(pos) = rest.find("src=\"") {
        out.push_str(&rest[..pos + 5]);
        let after = &rest[pos + 5..];
        match after.find('"') {
            Some(end) => {
                let val = &after[..end];
                if let Some(new_val) = transform(val) {
                    out.push_str(&new_val);
                } else {
                    out.push_str(val);
                }
                out.push('"');
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(after);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 由 note_id 查 content 列的相对路径，拼出 note_root 下的绝对路径。
fn note_main_path(conn: &Connection, app: &tauri::AppHandle, note_id: &str) -> Result<PathBuf, String> {
    let rel: String = conn
        .query_row("SELECT content FROM note_table WHERE id = ?1", params![note_id], |r| r.get(0))
        .unwrap_or_default();
    if rel.is_empty() {
        return Err("该笔记没有正文文件路径".into());
    }
    Ok(get_note_root(app)?.join(rel))
}

/// 由 note_id 查 content 列相对路径，取其父目录（笔记文件夹）绝对路径。
fn note_dir_path(conn: &Connection, app: &tauri::AppHandle, note_id: &str) -> Result<PathBuf, String> {
    let p = note_main_path(conn, app, note_id)?;
    Ok(p.parent().ok_or("笔记路径无效")?.to_path_buf())
}

// ---------- 笔记树 ----------

// 加载笔记树（目录 + 文件「元数据」，不含正文）。
#[tauri::command(rename_all = "snake_case")]
pub fn load_note_tree(app: tauri::AppHandle) -> Result<Vec<serde_json::Value>, String> {
    // 启动时未建（老版本升级）时兜底补建，幂等
    let _ = ensure_note_root(&app);
    let conn = open_db(&app)?;

    let folder_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM folder_table", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if folder_count == 0 {
        conn.execute(
            "INSERT INTO folder_table (id, name, deletable, renamable) VALUES ('default', '默认目录', 0, 0)",
            [],
        )
        .map_err(|e| e.to_string())?;
    }

    let mut fstmt = conn
        .prepare("SELECT id, name, deletable, renamable FROM folder_table ORDER BY rowid ASC")
        .map_err(|e| e.to_string())?;
    let folder_rows = fstmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut folders = Vec::new();
    for fr in folder_rows {
        let (id, name, deletable, renamable) = fr.map_err(|e| e.to_string())?;

        let mut nstmt = conn
            .prepare("SELECT id, folder_id, title, date FROM note_table WHERE folder_id = ?1 ORDER BY rowid ASC")
            .map_err(|e| e.to_string())?;
        let note_rows = nstmt
            .query_map(params![id.clone()], |row| {
                Ok(serde_json::json!({
                    "id": row.get::<_, String>(0)?,
                    "folder_id": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "date": row.get::<_, String>(3)?,
                    "content": "",
                }))
            })
            .map_err(|e| e.to_string())?;
        let mut notes = Vec::new();
        for nr in note_rows {
            notes.push(nr.map_err(|e| e.to_string())?);
        }

        folders.push(serde_json::json!({
            "id": id,
            "name": name,
            "deletable": deletable != 0,
            "renamable": renamable != 0,
            "expanded": true,
            "notes": notes,
        }));
    }

    Ok(folders)
}

// 按需加载某篇正文：读 main.html，把相对媒体路径转成 asset URL。
#[tauri::command(rename_all = "snake_case")]
pub fn load_note_content(app: tauri::AppHandle, note_id: String) -> Result<String, String> {
    let conn = open_db(&app)?;
    let path = note_main_path(&conn, &app, &note_id)?;
    let raw = fs::read_to_string(&path).unwrap_or_default();
    let dir = path.parent().ok_or("笔记路径无效")?;
    Ok(html_rel_to_asset(&app, &raw, dir))
}

// 新建目录：写库 + 建 subject/note/<folder_id>/ 文件夹。
#[tauri::command(rename_all = "snake_case")]
pub fn create_folder(app: tauri::AppHandle, name: String) -> Result<String, String> {
    let conn = open_db(&app)?;
    let id = format!("f{}", Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO folder_table (id, name, deletable, renamable) VALUES (?1, ?2, 1, 1)",
        params![id, name],
    )
    .map_err(|e| e.to_string())?;
    fs::create_dir_all(get_note_root(&app)?.join(&id)).map_err(|e| e.to_string())?;
    Ok(id)
}

// 新建文件：写库 + 建 <folder_id>/<note_id>/ 文件夹（含 main.html / img / video），
// content 列存 main.html 相对 subject/note/ 的路径。
#[tauri::command(rename_all = "snake_case")]
pub fn create_note(
    app: tauri::AppHandle,
    folder_id: String,
    title: String,
) -> Result<String, String> {
    let conn = open_db(&app)?;
    let id = format!("n{}", Uuid::new_v4().simple());
    let date = today_string();
    let title = title.trim().to_string();
    let rel = format!("{}/{}/main.html", folder_id, id);

    let dir = get_note_root(&app)?.join(&folder_id).join(&id);
    fs::create_dir_all(dir.join("img")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("video")).map_err(|e| e.to_string())?;
    fs::write(dir.join("main.html"), "").map_err(|e| e.to_string())?;

    conn.execute(
        "INSERT INTO note_table (id, folder_id, title, date, content) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, folder_id, title, date, rel],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

// 保存目录（改名；文件夹名是 id，不受改名影响）
#[tauri::command(rename_all = "snake_case")]
pub fn save_folder(
    app: tauri::AppHandle,
    id: String,
    name: String,
    deletable: i64,
    renamable: i64,
) -> Result<(), String> {
    let conn = open_db(&app)?;
    conn.execute(
        "INSERT INTO folder_table (id, name, deletable, renamable) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, deletable = excluded.deletable, renamable = excluded.renamable",
        params![id, name, deletable, renamable],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// 保存文件（仅改名 / 移动元数据，不碰正文；若 folder_id 变化则搬文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn save_note(
    app: tauri::AppHandle,
    id: String,
    folder_id: String,
    title: String,
    date: String,
    _content: String,
) -> Result<(), String> {
    let conn = open_db(&app)?;
    let old_folder: Option<String> = conn
        .query_row("SELECT folder_id FROM note_table WHERE id = ?1", params![id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;

    conn.execute(
        "INSERT INTO note_table (id, folder_id, title, date, content) VALUES (?1, ?2, ?3, ?4, '')
         ON CONFLICT(id) DO UPDATE SET folder_id = excluded.folder_id, title = excluded.title, date = excluded.date",
        params![id, folder_id, title, date],
    )
    .map_err(|e| e.to_string())?;

    if let Some(old) = old_folder {
        if old != folder_id {
            move_note_dir(&app, &id, &old, &folder_id)?;
        }
    }
    Ok(())
}

/// 搬一个笔记文件夹：<old_folder>/<note_id> → <new_folder>/<note_id>，并更新 content 路径。
fn move_note_dir(app: &tauri::AppHandle, note_id: &str, old_folder: &str, new_folder: &str) -> Result<(), String> {
    let root = get_note_root(app)?;
    let src = root.join(old_folder).join(note_id);
    let dst_dir = root.join(new_folder);
    let dst = dst_dir.join(note_id);
    fs::create_dir_all(&dst_dir).map_err(|e| e.to_string())?;
    if src.exists() && src != dst {
        // 目标已存在（异常残留）：先删目标，避免 fs::rename 在 Windows 上失败
        if dst.exists() {
            let _ = fs::remove_dir_all(&dst);
        }
        fs::rename(&src, &dst).map_err(|e| e.to_string())?;
    }
    let conn = open_db(app)?;
    conn.execute(
        "UPDATE note_table SET content = ?1 WHERE id = ?2",
        params![format!("{}/{}/main.html", new_folder, note_id), note_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// 删除目录（级联删文件 + 删文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn delete_folder(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let conn = open_db(&app)?;
    conn.execute("DELETE FROM folder_table WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    let dir = get_note_root(&app)?.join(&id);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// 删除单个文件（删库 + 删文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn delete_note(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let conn = open_db(&app)?;
    let dir = note_dir_path(&conn, &app, &id).ok();
    conn.execute("DELETE FROM note_table WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    if let Some(d) = dir {
        if d.exists() {
            fs::remove_dir_all(&d).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// 移动单个文件到其他目录（搬文件夹 + 改库）
#[tauri::command(rename_all = "snake_case")]
pub fn move_note(app: tauri::AppHandle, id: String, folder_id: String) -> Result<(), String> {
    let conn = open_db(&app)?;
    let old_folder: String = conn
        .query_row("SELECT folder_id FROM note_table WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap_or_default();
    if old_folder.is_empty() || old_folder == folder_id {
        return Ok(());
    }
    move_note_dir(&app, &id, &old_folder, &folder_id)?;
    conn.execute("UPDATE note_table SET folder_id = ?2 WHERE id = ?1", params![id, folder_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

// 批量移动（事务改库 + 逐个搬文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn batch_move_notes(
    app: tauri::AppHandle,
    note_ids: Vec<String>,
    folder_id: String,
) -> Result<(), String> {
    let mut conn = open_db(&app)?;
    let mut moves: Vec<(String, String)> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT folder_id FROM note_table WHERE id = ?1").map_err(|e| e.to_string())?;
        for nid in &note_ids {
            let old: String = stmt.query_row(params![nid], |r| r.get(0)).unwrap_or_default();
            if !old.is_empty() && old != folder_id {
                moves.push((nid.clone(), old));
            }
        }
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for nid in &note_ids {
        tx.execute("UPDATE note_table SET folder_id = ?2 WHERE id = ?1", params![nid, folder_id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    for (nid, old) in moves {
        move_note_dir(&app, &nid, &old, &folder_id)?;
    }
    Ok(())
}

// 批量删除文件（删库 + 删文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn batch_delete_notes(app: tauri::AppHandle, note_ids: Vec<String>) -> Result<(), String> {
    let mut conn = open_db(&app)?;
    let mut dirs = Vec::new();
    for nid in &note_ids {
        if let Ok(d) = note_dir_path(&conn, &app, nid) {
            dirs.push(d);
        }
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for nid in &note_ids {
        tx.execute("DELETE FROM note_table WHERE id = ?1", params![nid])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    for d in dirs {
        if d.exists() {
            let _ = fs::remove_dir_all(&d);
        }
    }
    Ok(())
}

// 批量删除目录（单事务 + 删文件夹）
#[tauri::command(rename_all = "snake_case")]
pub fn batch_delete_folders(app: tauri::AppHandle, folder_ids: Vec<String>) -> Result<(), String> {
    let mut conn = open_db(&app)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for fid in &folder_ids {
        tx.execute("DELETE FROM folder_table WHERE id = ?1", params![fid])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    let root = get_note_root(&app)?;
    for fid in &folder_ids {
        let d = root.join(fid);
        if d.exists() {
            let _ = fs::remove_dir_all(&d);
        }
    }
    Ok(())
}

// 单独保存正文：把 asset URL 还原成相对路径后写 main.html。
#[tauri::command(rename_all = "snake_case")]
pub fn update_note_content(app: tauri::AppHandle, id: String, content: String) -> Result<(), String> {
    let conn = open_db(&app)?;
    let path = note_main_path(&conn, &app, &id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let rel_html = html_asset_to_rel(&content);
    fs::write(&path, rel_html.as_bytes()).map_err(|e| e.to_string())?;
    // 正文变了 → 媒体引用可能变化，撤销「已清理」标记，让退出/启动清理重新核对。
    if let Some(parent) = path.parent() {
        let _ = fs::remove_file(parent.join(".media_clean"));
    }
    Ok(())
}

// 保存媒体文件（图片/视频）：从内存字节写到对应笔记的 img/ 或 video/，uuid 命名。
// 返回 asset URL 供编辑器直接显示；落盘的 main.html 里只存相对路径。
//
// ★ 字节统一用 base64 传（JSON 参数 data_b64），桌面与 Android 走完全相同的路径。
//   不能用 Tauri IPC raw body：Tauri 2.12 官方明确 Android 不支持 InvokeBody::Raw，
//   传 Uint8Array 会被序列化成 Json，后端 Raw 校验必然失败。
//   base64 仍是官方给 Android 的推荐方案，比最初的 Array.from 数字数组快一个量级。
#[tauri::command(rename_all = "snake_case")]
pub fn save_note_media(
    app: tauri::AppHandle,
    note_id: String,
    kind: String,
    file_name: String,
    data_b64: String,
) -> Result<String, String> {
    if kind != "img" && kind != "video" {
        return Err("媒体类型只能是 img 或 video".into());
    }
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&data_b64)
        .map_err(|e| format!("媒体数据解码失败: {}", e))?;

    let conn = open_db(&app)?;
    let dir = note_dir_path(&conn, &app, &note_id)?;
    let target_dir = dir.join(&kind);
    fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;

    let ext = Path::new(&file_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let name = if ext.is_empty() {
        Uuid::new_v4().simple().to_string()
    } else {
        format!("{}.{}", Uuid::new_v4().simple(), ext)
    };
    let saved = target_dir.join(&name);
    fs::write(&saved, &bytes).map_err(|e| e.to_string())?;
    // 新落盘的媒体还没写进正文，属于「待定稿」状态：撤销干净标记，
    // 让退出清理/启动兜底把它算进孤儿候选（若最终没被引用就删掉）。
    let _ = fs::remove_file(dir.join(".media_clean"));

    #[cfg(windows)]
    if kind == "video" {
        return Ok(note_video_url_for(&saved));
    }
    Ok(asset_url_for(&app, &saved))
}

// ============================================================
// 笔记媒体孤儿清理（2026-12-06）
// ------------------------------------------------------------
// 背景：媒体在上传那一刻就落盘，正文只在保存时写引用。于是有两类孤儿：
//   ① 上传了没保存就退出/崩溃；② 保存后从正文删掉引用再保存。
// 规则：以磁盘上的 main.html 的 src 引用为准，删掉笔记文件夹 img/ video/ 下
//       没有任何引用的文件。只在「退出编辑器」和「启动兜底」时触发，不在保存时触发
//       —— 这样保存后立刻撤回（DOM 恢复引用、正文重写）不会被误删。
// 脏标记：每篇笔记文件夹下的 .media_clean 表示「上次清理已完成且之后没再变过」。
//   · 正文保存 / 媒体上传 → 删除标记（变脏，需要重新清理）
//   · 清理完成 → 写回标记（变干净，启动兜底可跳过）
// 这样启动时的全量兜底只需处理脏笔记，正常情况下几乎零开销。
// 标记文件随笔记文件夹一起备份/互传，导入后状态天然一致。
// ============================================================

/// 从 HTML 收集媒体引用。兼容两种 src 形态：
///   · 相对路径 img/xxx、video/xxx（正常落盘格式）
///   · asset URL http://asset.localhost/...（旧版正文里原样落盘的遗留格式）
/// 后者走 asset_url_to_rel 还原，避免把仍在引用的文件误判为孤儿。
fn collect_media_refs(html: &str) -> HashSet<String> {
    let mut refs = HashSet::new();
    rewrite_src_attrs(html, |v| {
        if v.starts_with("img/") || v.starts_with("video/") {
            refs.insert(v.to_string());
        } else if let Some(rel) = asset_url_to_rel(v) {
            refs.insert(rel);
        }
        None
    });
    refs
}

/// 清理单篇笔记的孤儿媒体；成功写回干净标记。返回删除文件数。
/// main.html 不存在时跳过（不清理），避免误删。
fn cleanup_one_note(conn: &Connection, app: &tauri::AppHandle, note_id: &str) -> Result<usize, String> {
    let dir = note_dir_path(conn, app, note_id)?;
    let main = note_main_path(conn, app, note_id)?;
    if !main.exists() {
        return Ok(0);
    }
    let html = fs::read_to_string(&main).unwrap_or_default();
    let refs = collect_media_refs(&html);
    let mut removed = 0usize;
    for kind in ["img", "video"] {
        let sub = dir.join(kind);
        if let Ok(entries) = fs::read_dir(&sub) {
            for e in entries.flatten() {
                let path = e.path();
                if !path.is_file() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = format!("{}/{}", kind, name);
                if !refs.contains(&rel) && fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    let _ = fs::write(dir.join(".media_clean"), b"1");
    Ok(removed)
}

/// 退出编辑器时调用：强制清理指定笔记的孤儿媒体（不管脏标记）。
#[tauri::command(rename_all = "snake_case")]
pub fn cleanup_note_media(app: tauri::AppHandle, note_id: String) -> Result<usize, String> {
    let conn = open_db(&app)?;
    cleanup_one_note(&conn, &app, &note_id)
}

/// 启动兜底：只清理「脏」笔记（没有 .media_clean 标记的），干净的跳过。
/// Tauri 同步命令本身跑在后台工作线程，前端可 fire-and-forget 不阻塞界面。
#[tauri::command(rename_all = "snake_case")]
pub fn cleanup_stale_notes(app: tauri::AppHandle) -> Result<usize, String> {
    let conn = open_db(&app)?;
    let root = get_note_root(&app)?;
    let mut stmt = conn.prepare("SELECT id, content FROM note_table").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut targets = Vec::new();
    for row in rows.flatten() {
        let (id, rel) = row;
        if rel.is_empty() {
            continue;
        }
        let dir = match root.join(&rel).parent() {
            Some(p) => p.to_path_buf(),
            None => continue,
        };
        if !dir.join(".media_clean").exists() {
            targets.push(id);
        }
    }
    drop(stmt);

    let mut total = 0usize;
    for id in targets {
        match cleanup_one_note(&conn, &app, &id) {
            Ok(n) => total += n,
            Err(e) => eprintln!("[note] 启动清理笔记 {} 的媒体失败：{}", id, e),
        }
    }
    Ok(total)
}

// ============================================================
// 导入：从 zip 合并笔记库 + 还原 note 文件树
// 由 lib.rs 的 import_subject_zip / import_received_files 派发调用。
// 导入的目录统一重命名为「prefix-原名」并分配全新 id，笔记也分配全新 id，
// 对应的笔记文件夹按新 id 重建（源文件夹内容由调用方一并提供）。
// ============================================================

/// 导入笔记库字节；若提供 note_root_src，则按新 id 把源笔记文件夹内容复制过去。
/// source_note_root：zip 解出的 note/ 目录（临时目录），其下结构 <folder_id>/<note_id>/...
pub fn import_note_bytes(
    bytes: &[u8],
    app: &tauri::AppHandle,
    prefix: &str,
    imported: &mut i64,
    skipped: &mut i64,
    source_note_root: Option<&Path>,
) -> Result<(), String> {
    let tmp_dir = crate::core::paths::import_tmp_dir(app)?;
    let tmp = tmp_dir.join(format!("note_import_{}.db", Uuid::new_v4().simple()));
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;

    let src = Connection::open(&tmp).map_err(|e| e.to_string())?;

    let has_folder: i64 = src
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='folder_table')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let has_note: i64 = src
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='note_table')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if has_folder == 0 || has_note == 0 {
        let _ = fs::remove_file(&tmp);
        *skipped += 1;
        return Ok(());
    }

    let mut folder_rows = src
        .prepare("SELECT id, name, deletable, renamable FROM folder_table ORDER BY rowid ASC")
        .map_err(|e| e.to_string())?;
    let folders = folder_rows
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut folder_list: Vec<(String, String, i64, i64)> = Vec::new();
    for f in folders {
        folder_list.push(f.map_err(|e| e.to_string())?);
    }

    // 读源库笔记（含 content 相对路径，用于重建文件夹）
    let mut note_rows = src
        .prepare("SELECT id, folder_id, title, date, content FROM note_table ORDER BY rowid ASC")
        .map_err(|e| e.to_string())?;
    let notes = note_rows
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut note_list: Vec<(String, String, String, String, String)> = Vec::new();
    for n in notes {
        note_list.push(n.map_err(|e| e.to_string())?);
    }

    let mut dst = open_db(app)?;
    let tx = dst.transaction().map_err(|e| e.to_string())?;

    let mut folder_map: HashMap<String, String> = HashMap::new();
    for (old_id, name, _d, _r) in &folder_list {
        let new_id = format!("f{}", Uuid::new_v4().simple());
        let new_name = format!("{}-{}", prefix, name);
        folder_map.insert(old_id.clone(), new_id.clone());
        tx.execute(
            "INSERT INTO folder_table (id, name, deletable, renamable) VALUES (?1,?2,1,1)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, deletable = 1, renamable = 1",
            params![new_id, new_name],
        )
        .map_err(|e| e.to_string())?;
        *imported += 1;
    }

    let dst_root = get_note_root(app)?;
    for (old_id, old_folder, title, date, old_content) in &note_list {
        let new_id = format!("n{}", Uuid::new_v4().simple());
        let new_folder = match folder_map.get(old_folder) {
            Some(f) => f.clone(),
            None => continue,
        };
        let rel = format!("{}/{}/main.html", new_folder, new_id);
        tx.execute(
            "INSERT INTO note_table (id, folder_id, title, date, content) VALUES (?1,?2,?3,?4,?5)",
            params![new_id, new_folder, title, date, rel],
        )
        .map_err(|e| e.to_string())?;
        *imported += 1;

        // 重建文件夹：优先从 zip 解出的源目录复制（按旧 folder_id/旧 note_id）
        let dst_dir = dst_root.join(&new_folder).join(&new_id);
        let _ = fs::create_dir_all(dst_dir.join("img"));
        let _ = fs::create_dir_all(dst_dir.join("video"));
        let main_html = dst_dir.join("main.html");
        let mut copied_main = false;
        if let Some(root_src) = source_note_root {
            let src_dir = root_src.join(old_folder).join(old_id);
            if src_dir.exists() {
                copy_dir_recursive(&src_dir, &dst_dir).ok();
                copied_main = main_html.exists();
            }
        }
        // 旧版 Windows 笔记的 main.html 可能存着发送端绝对路径的 asset URL。
        // 原样导入到手机后 URL 仍指向电脑，媒体无法打开；导入时统一还原为相对路径，
        // 由目标设备 load_note_content 再转换成本机 asset URL。
        if copied_main {
            if let Ok(html) = fs::read_to_string(&main_html) {
                let rel_html = html_asset_to_rel(&html);
                if rel_html != html {
                    fs::write(&main_html, rel_html.as_bytes()).map_err(|e| e.to_string())?;
                }
            }
        }
        // 兼容旧版备份（正文在 db 的 content 列、无独立 main.html）：
        // 没有复制到 main.html 时，把旧 content 直接写进去，避免正文丢失。
        if !copied_main {
            let _ = fs::write(&main_html, html_asset_to_rel(old_content).as_bytes());
        }
    }

    tx.commit().map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&tmp);
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod media_ref_tests {
    use super::{asset_url_to_rel, collect_media_refs, html_asset_to_rel};

    #[test]
    fn relative_paths_are_collected() {
        let html = r#"<p><img src="img/aaa.png"><video src="video/bbb.mp4"></p>"#;
        let refs = collect_media_refs(html);
        assert!(refs.contains("img/aaa.png"), "相对 img 路径未收集");
        assert!(refs.contains("video/bbb.mp4"), "相对 video 路径未收集");
        assert_eq!(refs.len(), 2);
    }

    #[test]
    fn windows_asset_url_with_backslash_is_collected() {
        let url = "http://asset.localhost/F%3A%5Chtml%5Cnote%5Cdefault%5Cn1%5Cimg%5Cf86ebcbc.png";
        let html = format!(r#"<p><img src="{}"></p>"#, url);
        let refs = collect_media_refs(&html);
        assert!(
            refs.contains("img/f86ebcbc.png"),
            "Windows %5C asset URL 未还原收集: {:?}",
            refs
        );
        assert_eq!(asset_url_to_rel(url).as_deref(), Some("img/f86ebcbc.png"));
    }

    #[test]
    fn unix_asset_url_with_slash_is_collected() {
        let url = "asset://localhost/home/user/note/n1/video/9b1c.mp4";
        let html = format!(r#"<p><video src="{}"></video></p>"#, url);
        let refs = collect_media_refs(&html);
        assert!(refs.contains("video/9b1c.mp4"), "Unix asset URL 未收集: {:?}", refs);
    }

    #[test]
    fn legacy_windows_html_is_normalized_for_cross_device_import() {
        let html = r#"<video><source src="http://asset.localhost/F%3A%5Cnotes%5Cn1%5Cvideo%5Cabc.mp4" type="video/mp4"></video>"#;
        let normalized = html_asset_to_rel(html);
        assert!(normalized.contains(r#"src="video/abc.mp4""#), "{}", normalized);
        assert!(!normalized.contains("asset.localhost"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_note_media_url_is_normalized() {
        let html = r#"<video><source src="http://note-media.localhost/F%3A%5Cnotes%5Cn1%5Cvideo%5Cabc.mp4" type="video/mp4"></video>"#;
        let normalized = html_asset_to_rel(html);
        assert!(normalized.contains(r#"src="video/abc.mp4""#), "{}", normalized);
        assert!(!normalized.contains("note-media.localhost"));
    }

    #[cfg(windows)]
    #[test]
    fn media_range_parser_handles_open_and_suffix_ranges() {
        assert_eq!(super::parse_media_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(super::parse_media_range("bytes=90-199", 100), Some((90, 99)));
        assert_eq!(super::parse_media_range("bytes=-25", 100), Some((75, 99)));
        assert_eq!(super::parse_media_range("bytes=100-", 100), None);
        assert_eq!(super::parse_media_range("bytes=0-1,4-5", 100), None);
    }

    #[test]
    fn non_media_src_is_ignored() {
        let html = r#"<p><img src="https://example.com/a.png"><a href="x">y</a></p>"#;
        let refs = collect_media_refs(html);
        assert!(refs.is_empty(), "非资产 URL 不应被收集: {:?}", refs);
    }
}
