// ============ 局域网发送 ============
// 负责：把本机 subject 下的 .db 通过 HTTP 发给选定设备，并在最后附带 manifest.json。
// 2026-12-06：改为 LocalSend 式「先请求后传输」——每台设备先发元信息请求，
// 接收端把请求列入接收设备列表，用户点「导入」时才裁决接受/拒绝；
// 只有被接受的设备才真正传文件。多台设备并发、互不阻塞。

use futures_util::TryStreamExt;
use reqwest;
use reqwest::multipart::Part;
use serde_json;
use tokio_util::io::ReaderStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

use crate::core::device::{AppState, DeviceInfo};
use crate::core::paths::{module_of_file, scan_subject_db_files};

/// 发送取消标志
pub struct SendState {
    pub cancel: Arc<AtomicBool>,
}

/// 单台设备的发送结果（跳过不算失败，用于前端区分「部分成功」与「整体失败」）
#[derive(Debug, Clone, Copy, PartialEq)]
enum SendStatus {
    Sent,    // 文件真正传完（含 manifest）
    Skipped, // 未选中/被拒且无原因，跳过，不传任何字节，也不算失败
}

#[tauri::command]
pub async fn send_files_to_devices(
    app: AppHandle,
    state: State<'_, AppState>,
    send_state: State<'_, SendState>,
    device_ids: Vec<String>,
    session_id: String,
) -> Result<serde_json::Value, String> {
    let db_files = scan_subject_db_files(app.clone())?;
    if db_files.is_empty() {
        return Err("subject 目录下没有找到 .db 文件".into());
    }

    // 笔记正文/媒体文件（subject/note/**）：与 db 一起发送，zip 内路径为 note/xxx。
    // 用 (绝对路径, note/ 相对路径) 表示；接收端按相对路径落盘。
    let note_assets = collect_note_assets(app.clone());

    // 带上本机名，使接收端能显示「谁发的」（发现阶段 mDNS 展示的也是这个值）
    let my_name = state.my_name.clone();

    let devices = state.devices.lock().await;
    let targets: Vec<DeviceInfo> = device_ids
        .iter()
        .filter_map(|id| devices.get(id).cloned())
        .collect();
    drop(devices);

    if targets.is_empty() {
        return Err("未选择任何有效设备".into());
    }

    let cancel = send_state.cancel.clone();
    cancel.store(false, Ordering::SeqCst);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // 手机 WiFi 节能 / mDNS 刚发现对端时，3 秒建连太紧，容易直接落到
        // "error sending request for url"；放宽到 10 秒，单次上传仍有 1 小时覆盖。
        .connect_timeout(Duration::from_secs(10))
        // 禁用 keep-alive 连接复用：整轮传输是「db 文件 → 若干 note 文件 → manifest」
        // 多次独立 POST。若复用上一条已被接收端关闭的空闲连接，下一次 .send() 会直接
        // 报 "error sending request for url"（连接层失败，拿不到 HTTP 响应）。
        // 局域网内每次握手开销可忽略，换来弱网/多文件传输的稳定性。
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|e| e.to_string())?;

    let total = targets.len() * (db_files.len() + note_assets.len());
    let done = Arc::new(AtomicUsize::new(0));

    // 生成 manifest.json（与导出 export_subject_dirs 完全同构：{format, items:[{module, path}]}），
    // 接收端导入时按 manifest 的 module 派发到不同导入函数。path 取 subject 之后的相对路径，
    // 与接收端落盘的 relative_path 一致。
    let mut manifest_items: Vec<serde_json::Value> = Vec::new();
    // 同一份文件清单也用于传输前的请求：只给接收端展示文件名/模块，不含文件内容
    let mut transfer_files: Vec<serde_json::Value> = Vec::new();
    for fp in &db_files {
        // 扁平结构：所有 .db 统一放在 english/ 下、以原始文件名区分
        // （english/phrase_db.db、english/note_db.db），与接收端 save_path 对齐，
        // 便于接收端 resolve_module 按 path 匹配并派发到对应导入函数
        let base = Path::new(fp)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown.db".to_string());
        let rel_str = format!("english/{}", base);
        let module = module_of_file(Path::new(fp))
            .unwrap_or("unknown")
            .to_string();
        manifest_items.push(serde_json::json!({ "module": module.clone(), "path": rel_str }));
        transfer_files.push(serde_json::json!({ "name": base, "module": module }));
    }
    // 把 note 资产也声明进 manifest（虽然接收端按 module 字段派发，manifest 主要用于 zip 备份；
    // 这里保持一致，标注 note-asset 与 note/xxx 路径）
    for (abs, rel) in &note_assets {
        // manifest 带 expected size：接收端在收到清单时逐项验收。
        // 这样即使某个视频 POST 因网络原因“看起来成功”但只落了半截，
        // 也不会被当成完整传输完成、更不会被导入成打不开的视频。
        let size = std::fs::metadata(abs)
            .map(|m| m.len())
            .unwrap_or_else(|_| {
                println!("[send] 读取笔记文件大小失败，manifest 不写 size: {}", abs);
                0
            });
        let mut item = serde_json::json!({ "module": "note-asset", "path": rel.clone() });
        if size > 0 {
            item["size"] = serde_json::json!(size);
        }
        manifest_items.push(item);
    }
    let manifest = serde_json::json!({ "format": 1, "items": manifest_items });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;

    // 进入「等待设备接收」阶段：前端据此把发送按钮改成等待文案，不显示发送遮罩。
    // 带 sessionId：前端只响应当前发送轮次，避免上一轮迟到的事件误挂遮罩。
    let _ = app.emit("send_waiting", serde_json::json!({
        "total": targets.len(),
        "sessionId": session_id.clone(),
    }));

    // 每台设备独立一路：发请求 → 等裁决 →（接受后）传文件。
    // 并发执行，谁先点导入谁先传，未确认的那台不会阻塞其它设备。
    let mut tasks = Vec::new();
    for device in targets {
        tasks.push(send_to_one_device(
            app.clone(),
            client.clone(),
            device,
            my_name.clone(),
            db_files.clone(),
            note_assets.clone(),
            manifest_bytes.clone(),
            transfer_files.clone(),
            cancel.clone(),
            done.clone(),
            total,
            session_id.clone(),
        ));
    }

    // 汇总各路结果：返回结构化统计，让前端区分「全部成功 / 部分成功 / 全部失败」，
    // 避免 A 成功、B 被拒时误报整体「发送失败」。取消仍作为 Err 由前端单独处理。
    let mut cancelled = false;
    let mut succeeded = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for result in futures_util::future::join_all(tasks).await {
        match result {
            Ok(SendStatus::Sent) => succeeded += 1,
            Ok(SendStatus::Skipped) => {}
            Err(e) if e.contains("取消") => cancelled = true,
            Err(e) => errors.push(e),
        }
    }
    if cancelled {
        return Err("用户取消了发送".into());
    }
    Ok(serde_json::json!({
        "succeeded": succeeded,
        "failed": errors,
    }))
}

/// 通知接收端撤销本设备的传输请求（fire-and-forget）。
/// 等待裁决阶段取消 → 撤回待确认请求；上传/清单阶段取消 → 接收端
/// 移除已接受条目、前端解除「正在接收文件...」等待（否则 manifest 不会再来）。
fn notify_cancel(client: &reqwest::Client, cancel_url: &str, cancel_body: &serde_json::Value) {
    let c = client.clone();
    let u = cancel_url.to_string();
    let b = cancel_body.clone();
    tokio::spawn(async move {
        let _ = c.post(&u).json(&b).send().await;
    });
}

/// 解读接收端上传失败响应：接收端用 axum 的 `Err(String)` 把拒绝原因写进 body
/// 展开 reqwest 错误的完整 source 链。
/// reqwest 的 Display 只给顶层「error sending request for url (…)」，真正的底层原因
/// （Connection reset by peer / tcp connect error / operation timed out 等）藏在 source 里，
/// 用 {} 格式化会被吞掉，用户只看到一句没信息量的话。这里逐层拼出，便于定位弱网断连。
fn reqwest_error_detail(e: &reqwest::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(cause) = src {
        parts.push(cause.to_string());
        src = cause.source();
    }
    parts.join(" <- ")
}

///（HTTP 500 + text/plain），旧逻辑只看状态码会丢掉真实原因，只剩「HTTP 500」。
/// 这里把 body 读出来：已知的「取消 / 未开面板」场景转成友好文案，其余原样带上 body，
/// 避免用户只看到光秃秃的状态码。
async fn upload_error_message(device: &str, what: &str, resp: reqwest::Response) -> String {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let reason = if body.contains("没有对应的已接受传输请求") || body.contains("取消") {
        "对方已取消接收本次传输".to_string()
    } else if body.contains("未打开接收面板") {
        "对方未打开接收面板".to_string()
    } else if body.is_empty() {
        status.to_string()
    } else {
        body
    };
    format!("发送到 {} 的{}失败: {}", device, what, reason)
}

/// 单台设备的完整发送流程（在主流程里并发调用）
#[allow(clippy::too_many_arguments)]
async fn send_to_one_device(
    app: AppHandle,
    client: reqwest::Client,
    device: DeviceInfo,
    my_name: String,
    db_files: Vec<String>,
    note_assets: Vec<(String, String)>,
    manifest_bytes: Vec<u8>,
    transfer_files: Vec<serde_json::Value>,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    total: usize,
    session_id: String,
) -> Result<SendStatus, String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let request_body = serde_json::json!({
        "request_id": request_id,
        "from_device": my_name.clone(),
        "files": transfer_files,
    });
    let request_url = format!("http://{}:{}/transfer-request", device.ip, device.port);
    let cancel_url = format!("http://{}:{}/cancel-request", device.ip, device.port);
    // 带 request_id：接收端据此精确撤回本次请求，不会误伤同一设备刚发起的新一轮
    let cancel_body = serde_json::json!({
        "from_device": my_name.clone(),
        "request_id": request_id.clone(),
    });

    // 等裁决期间也要响应「取消发送」：每 200ms 检查一次 cancel 标志。
    // 取消时主动通知接收端撤回这台设备的请求（fire-and-forget），
    // 接收端 drop 对应 decision_tx → 挂起的 /transfer-request 按拒绝返回。
    // 不设等待超时：请求一直挂着，直到接收端裁决 / 取消 / 关面板。
    let request_fut = client
        .post(&request_url)
        .json(&request_body)
        .timeout(Duration::from_secs(86400))
        .send();
    let resp = tokio::select! {
        r = request_fut => r.map_err(|e| format!("向 {} 发送传输请求失败: {}", device.name, e))?,
        _ = async {
            while !cancel.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        } => {
            notify_cancel(&client, &cancel_url, &cancel_body);
            return Err("用户取消了发送".into());
        }
    };

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(format!("设备 {} 的版本较旧，不支持接收确认", device.name));
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let reason = if body.is_empty() { status.to_string() } else { body };
        return Err(format!("设备 {} 未接受传输请求: {}", device.name, reason));
    }
    let ack: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 {} 的应答失败: {}", device.name, e))?;
    if !ack.get("accepted").and_then(|v| v.as_bool()).unwrap_or(false) {
        // 接收端带原因的拒绝（如关面板 / 取消导致请求被撤销）：作为错误汇总，前端明确提示
        if let Some(reason) = ack.get("reason").and_then(|v| v.as_str()) {
            return Err(format!("设备 {}：{}", device.name, reason));
        }
        // 未选中的设备（无原因）：直接跳过，不传任何文件，也不算失败
        return Ok(SendStatus::Skipped);
    }

    // 被接受：这一刻才显示「正在发送」遮罩。带 sessionId 防止上一轮迟到事件误挂遮罩。
    let _ = app.emit(
        "send_transfer_started",
        serde_json::json!({ "device": device.name, "sessionId": session_id }),
    );

    // accept 之后的全部传输步骤包成内部 async 块：任一步失败都从块内返回 Err，
    // 由块外统一收尾（见下方 match）——无论取消、网络错误、HTTP 错误、读文件失败
    // 还是 manifest 失败，都会通知接收端中止，解除其「正在接收文件...」无超时等待。
    let transfer_result: Result<(), String> = async {
    for file_path in &db_files {
        if cancel.load(Ordering::SeqCst) {
            return Err("用户取消了发送".into());
        }
        let url = format!("http://{}:{}/upload", device.ip, device.port);
        let file_name = Path::new(file_path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown.db".into());

        // 发送端按表名嗅探模块（phrase/note），随传输带上，
        // 使接收端导入时无需再猜，与导出 manifest 的 module 字段等价
        let module = module_of_file(Path::new(file_path))
            .unwrap_or("unknown")
            .to_string();

        // 短语库只发 source='user' 行（与导出 export_subject_dirs 同策略）：
        // base 是公共种子，不随个人数据互传；其它模块（笔记等）保持整库原样发送。
        // 过滤失败则回退整库，不阻断发送。
        let bytes = if module == "phrase" {
            let p = file_path.clone();
            match tokio::task::spawn_blocking(move || {
                crate::english::phrase::export_user_rows_bytes(Path::new(&p))
            })
            .await
            {
                Ok(Ok(b)) => b,
                Ok(Err(e)) => {
                    println!("[send] phrase 过滤失败，回退整库发送: {}", e);
                    tokio::fs::read(file_path)
                        .await
                        .map_err(|e| e.to_string())?
                }
                Err(e) => {
                    println!("[send] phrase 过滤任务失败，回退整库发送: {}", e);
                    tokio::fs::read(file_path)
                        .await
                        .map_err(|e| e.to_string())?
                }
            }
        } else {
            tokio::fs::read(file_path)
                .await
                .map_err(|e| e.to_string())?
        };
        let bytes_size = bytes.len();
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(file_name.clone())
            .mime_str("application/octet-stream")
            .map_err(|e| e.to_string())?;
        let form = reqwest::multipart::Form::new()
            .text("relative_path", file_path.clone())
            .text("module", module)
            .text("from_device", my_name.clone())
            // 接收端写盘后按 length 校验，避免半截 db 被当成完整数据导入
            .text("file_size", bytes_size.to_string())
            // 带 request_id：接收端据此校验本设备确有 accepted 传输，防止面板开着时注入脏数据
            .text("request_id", request_id.clone())
            .part("file", part);

        // 单独放宽到 1 小时：client 全局 10s 超时只适合握手，大视频在慢链路上传会误判失败
        let resp = client
            .post(&url)
            .timeout(Duration::from_secs(3600))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("发送到 {} 失败: {}", device.name, reqwest_error_detail(&e)))?;

        if !resp.status().is_success() {
            return Err(upload_error_message(&device.name, "文件", resp).await);
        }

        done.fetch_add(1, Ordering::SeqCst);
        let _ = app.emit(
            "send_progress",
            serde_json::json!({
                "current": done.load(Ordering::SeqCst),
                "total": total,
                "device": device.name,
                "file": file_name,
            }),
        );
    }

    // db 发完后，发送笔记正文/媒体（note-asset），接收端按 relative_path 原样落盘到设备目录。
    for (abs_path, rel_path) in &note_assets {
        if cancel.load(Ordering::SeqCst) {
            return Err("用户取消了发送".into());
        }
        let base = Path::new(abs_path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "asset".into());

        // 连接层失败 / 接收端报「传输不完整」都重试：笔记媒体含大视频，流式传输时间长，
        // 手机 WiFi 抖动 / 熄屏断连时 reqwest 报「error sending request for url」，
        // 对 POST 默认不重试。接收端按 relative_path 原子落盘（.part + rename），
        // 且只在实收长度 == file_size 时才 rename，重传同一个文件幂等，不会留下半截视频。
        let mut last_err = String::new();
        let mut resp: Option<reqwest::Response> = None;
        for attempt in 0..3 {
            if cancel.load(Ordering::SeqCst) {
                return Err("用户取消了发送".into());
            }
            // 流式 part 只能消费一次，每次重试都必须重建。
            let (part, file_size) = file_part(abs_path).await?;
            let form = reqwest::multipart::Form::new()
                .text("relative_path", rel_path.clone())
                .text("module", "note-asset")
                .text("from_device", my_name.clone())
                .text("file_size", file_size.to_string())
                .text("request_id", request_id.clone())
                .part("file", part);
            match client
                .post(&format!("http://{}:{}/upload", device.ip, device.port))
                .timeout(Duration::from_secs(3600))
                .multipart(form)
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => {
                    resp = Some(r);
                    break;
                }
                Ok(r) => {
                    let msg = upload_error_message(
                        &device.name,
                        &format!("笔记文件 {}", base),
                        r,
                    ).await;
                    // 接收端按大小校验拒绝的半截文件属于可重试错误。
                    if msg.contains("传输不完整") && attempt + 1 < 3 {
                        last_err = msg;
                        println!("[send] 笔记文件 {} 传输不完整，重试 {}/3: {}", base, attempt + 2, last_err);
                        tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
                        continue;
                    }
                    return Err(msg);
                }
                Err(e) => {
                    last_err = reqwest_error_detail(&e);
                    if attempt + 1 < 3 {
                        println!("[send] 笔记文件 {} 连接失败，重试 {}/3: {}", base, attempt + 2, last_err);
                        tokio::time::sleep(Duration::from_millis(500 * (attempt as u64 + 1))).await;
                    }
                }
            }
        }
        if resp.is_none() {
            return Err(format!(
                "发送笔记文件 {} 到 {} 失败（已重试两次）: {}",
                base, device.name, last_err
            ));
        }
        done.fetch_add(1, Ordering::SeqCst);
        let _ = app.emit(
            "send_progress",
            serde_json::json!({
                "current": done.load(Ordering::SeqCst),
                "total": total,
                "device": device.name,
                "file": base,
            }),
        );
    }

    // 所有文件发完后，再发送 manifest.json（file_name 固定为 manifest.json，
    // 接收端据此识别并落盘为本设备的 manifest，不入 received 列表）
    if cancel.load(Ordering::SeqCst) {
        return Err("用户取消了发送".into());
    }
    let mpart = reqwest::multipart::Part::bytes(manifest_bytes)
        .file_name("manifest.json".to_string())
        .mime_str("application/octet-stream")
        .map_err(|e| e.to_string())?;
    let mform = reqwest::multipart::Form::new()
        .text("relative_path", format!("{}/manifest.json", device.name))
        .text("module", "manifest")
        .text("from_device", my_name.clone())
        // 带 request_id：接收端凭它确认是本轮已接受的请求，并在完成事件里回传
        .text("request_id", request_id.clone())
        .part("file", mpart);

    let mresp = client
        .post(&format!("http://{}:{}/upload", device.ip, device.port))
        .timeout(Duration::from_secs(3600))
        .multipart(mform)
        .send()
        .await
        .map_err(|e| format!("发送清单到 {} 失败: {}", device.name, reqwest_error_detail(&e)))?;
    if !mresp.status().is_success() {
        return Err(upload_error_message(&device.name, "清单", mresp).await);
    }

    Ok(())
    }
    .await;

    // 统一收尾：成功才算 Sent；任何失败都通知接收端中止并解除等待轮询。
    // 这一步是 fire-and-forget，即使网络已断、通知发不出去也不影响本地错误上报。
    match transfer_result {
        Ok(()) => Ok(SendStatus::Sent),
        Err(e) => {
            notify_cancel(&client, &cancel_url, &cancel_body);
            Err(e)
        }
    }
}

/// 把本地文件构造成流式 multipart 分片：不在内存中缓存整个视频。
/// 显式带长度以便接收端/代理正确解析，同时仍按块读取和发送。
/// 返回 (Part, 预期字节数)：接收端据此校验落盘完整性。
async fn file_part(path: &str) -> Result<(Part, u64), String> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("打开文件失败 {}: {}", path, e))?;
    let metadata = file.metadata().await.map_err(|e| e.to_string())?;
    let size = metadata.len();
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "asset".into());
    let part = Part::stream_with_length(
        reqwest::Body::wrap_stream(
            ReaderStream::new(file).map_err(|e| {
                Box::new(e) as Box<dyn std::error::Error + Send + Sync>
            }),
        ),
        size,
    )
        .file_name(name)
        .mime_str("application/octet-stream")
        .map_err(|e| e.to_string())?;
    Ok((part, size))
}

/// 收集 subject/note/ 下所有文件，返回 (绝对路径, zip 内 note/ 相对路径)。
fn collect_note_assets(app: AppHandle) -> Vec<(String, String)> {
    let root = match crate::english::note::get_note_root(&app) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                    out.push((p.to_string_lossy().into_owned(), format!("note/{}", rel)));
                }
            }
        }
    }
    walk(&root, &root, &mut out);
    out
}

#[tauri::command]
pub async fn cancel_send(state: State<'_, SendState>) -> Result<(), String> {
    state.cancel.store(true, Ordering::SeqCst);
    Ok(())
}
