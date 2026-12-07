// ============ 接收 HTTP 服务 / 上传落盘 / 接收开关 ============
// 负责：在 51234 端口起 axum 接收服务，把对端发来的文件落盘到 _received/{device}/，
// 维护接收列表与接收开关。

use axum::{
    extract::{DefaultBodyLimit, Json, Multipart},
    routing::post,
    Router,
};
use tokio::io::{AsyncWriteExt, BufWriter};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{oneshot, Mutex, Notify};

use crate::core::paths::sanitize_device;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceivedFile {
    pub id: String,
    /// 发送端设备名（展示用，如「我的手机」）
    pub from_device: String,
    /// 设备目录名（由 from_device 清洗得到，用于把同一设备所有文件放进同一临时文件夹）
    pub device: String,
    /// 相对 subject 的路径（如 english/我的笔记/note_db.db），与发送端 manifest 的 path 对齐，
    /// 供导入时按 manifest 查 module 派发到对应导入函数
    pub relative_path: String,
    pub saved_path: String,
    /// 模块类型：phrase / note / unknown。manifest 缺失或查不到时作为回退，
    /// 正常情况下导入以 manifest.json 为准（与导出 manifest 的 module 字段等价）
    pub module: String,
}

pub struct ReceiveState {
    pub received: Arc<Mutex<Vec<ReceivedFile>>>,
}

/// 接收开关：只有接收面板打开时才允许 handle_upload 接受文件
pub struct ReceiveControl {
    pub enabled: Arc<AtomicBool>,
}

/// 接收端对传输请求的裁决结果，回传给发送端用于区分拒绝原因
#[derive(Debug, Clone)]
pub struct TransferDecision {
    pub accepted: bool,
    /// 拒绝原因（accepted=false 时才有）：
    ///   Some("对方已关闭接收面板") —— 关面板 / 取消导致待确认请求被撤销，需明确提示；
    ///   None —— 前端点「导入」时未选中该设备，属正常跳过，无需提示。
    pub reason: Option<String>,
}

/// 一条待接收的传输请求：既给前端列表展示，也持有等待裁决的应答通道
pub struct PendingTransfer {
    pub request_id: String,
    /// 发送端设备名（展示用）
    pub from_device: String,
    /// 清洗后的设备目录名（前端按它分组）
    pub device: String,
    pub files: Vec<TransferFileInfo>,
    /// 前端点「导入」裁决后 send(TransferDecision)；取消 / 关面板时 drop 即视为拒绝
    pub decision_tx: Option<oneshot::Sender<TransferDecision>>,
    /// 文件传输阶段是否已经开始（accept 后由 respond 置位，供前端区分「待接收 / 接收中」）
    pub accepted: bool,
}

/// 待确认的传输请求列表（每台设备一条，按 request_id 唯一）
pub type PendingTransfers = Arc<Mutex<Vec<PendingTransfer>>>;

/// 已收到取消通知的 request_id → 取消时刻。
/// 解决「秒取消」竞态：发送端点完发送又立刻取消时，/cancel-request 可能比
/// /transfer-request 先被处理，此时 pending 里还没有这条请求，取消就"打空"了；
/// 等 transfer-request 姗姗来迟又注册进列表，就变成永远没人裁决的幽灵请求。
/// 这里先记下被取消的 id，请求到达时若在有效期内直接回绝，不注册、不 emit。
pub type CanceledRequests = Arc<Mutex<HashMap<String, Instant>>>;

/// 取消记录有效期：只需覆盖乱序到达的窗口，10 分钟足够；超时后惰性清理避免无限增长
const CANCELED_TTL: Duration = Duration::from_secs(600);

/// 传输请求中的单个文件元信息（只用于接收端列表展示，不含文件字节）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferFileInfo {
    pub name: String,
    pub module: String,
}

/// 发送端在真正传文件之前发出的请求（LocalSend 式握手）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRequestPayload {
    pub request_id: String,
    pub from_device: String,
    pub files: Vec<TransferFileInfo>,
}

/// 发送给前端展示的待接收请求（不含应答通道）
/// rename_all=camelCase：前端按 requestId 区分同一设备多轮，字段名必须与事件一致，
/// 否则序列化出的 request_id 会让前端读到 undefined，多轮标记全部失效。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTransferView {
    pub request_id: String,
    pub from_device: String,
    pub device: String,
    pub files: Vec<TransferFileInfo>,
    pub accepted: bool,
}

/// 本轮「导入」裁决中被接受的传输（device + requestId）。
/// 由 respond_transfer_requests 直接返回，前端据此等待，不依赖
/// get_pending_transfers 的异步刷新（IPC 失败时旧快照会漏掉 accepted 条目，
/// 导致跳过等待、把半截文件当完整数据导入）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedTransferView {
    pub request_id: String,
    pub device: String,
}

/// 发送端取消通知：关发送面板 / 传输中途取消时撤回请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelTransferPayload {
    pub from_device: String,
    /// 本次请求的 id：新版发送端会带，接收端据此精确撤回，避免误伤同设备的新一轮；
    /// 旧版发送端不带时为 None，退化为按设备名撤回（兼容旧版）
    pub request_id: Option<String>,
}

/// Tauri 状态：前端接收列表点「导入」时按设备批量裁决
pub struct TransferState {
    pub pending: PendingTransfers,
}

/// HTTP 服务任务句柄：启动后保存，应用退出时用于 abort / 触发优雅关闭，以释放 51234 端口
pub struct ServerHandle {
    pub task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// 优雅关闭信号：退出时 notify，让 axum 主动断开所有连接（含卡死在半开连接上的上传任务），
    /// 避免这些连接处理任务拖住 tokio 运行时关闭、进程关不掉。
    pub shutdown: Arc<Notify>,
}

#[allow(dead_code)]
#[derive(Clone)]
struct HttpState {
    save_dir: PathBuf,
    received: Arc<Mutex<Vec<ReceivedFile>>>,
    app: AppHandle,
    receiving: Arc<AtomicBool>,
    pending: PendingTransfers,
    canceled: CanceledRequests,
}

pub async fn start_http_server(
    port: u16,
    save_dir: PathBuf,
    received: Arc<Mutex<Vec<ReceivedFile>>>,
    receiving: Arc<AtomicBool>,
    pending: PendingTransfers,
    canceled: CanceledRequests,
    app: AppHandle,
    server_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    shutdown: Arc<Notify>,
) -> Result<(), String> {
    let state = HttpState {
        save_dir: save_dir.clone(),
        received: received.clone(),
        app: app.clone(),
        receiving,
        pending,
        canceled,
    };

    let router = Router::new()
        .route("/upload", post(handle_upload))
        .route("/transfer-request", post(handle_transfer_request))
        .route("/cancel-request", post(handle_cancel_request))
        // Multipart 默认只允许 2MB；视频动辄数十/数百 MB，且下方已改流式写盘，
        // 不再需要靠请求体上限保护内存，故按局域网互传需求关闭。
        .layer(DefaultBodyLimit::disable())
        .with_state(state);

    // 用 TcpSocket 显式打开 SO_REUSEADDR：避免上一次进程退出后端口处于 TIME_WAIT 时，
    // 立刻重启报 "Address already in use"（端口占用残留的根因之一）
    let addr: std::net::SocketAddr = format!("0.0.0.0:{}", port)
        .parse()
        .map_err(|e: std::net::AddrParseError| e.to_string())?;
    let socket = tokio::net::TcpSocket::new_v4().map_err(|e| e.to_string())?;
    socket.set_reuseaddr(true).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    socket.set_reuseport(true).ok();
    socket.bind(addr).map_err(|e| e.to_string())?;
    let listener = socket.listen(1024).map_err(|e| e.to_string())?;

    let handle = tokio::spawn(async move {
        // 优雅关闭：收到 shutdown 信号后 axum 停止接收新连接并主动断开现有连接，
        // 让卡在半开连接上的上传处理任务立即报错结束，避免拖住进程退出。
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            shutdown.notified().await;
        });
        server.await.ok();
    });
    *server_handle.lock().await = Some(handle);

    Ok(())
}

// 传输请求（LocalSend 式握手）：只带元信息，不落盘。
// 收到即加入待接收列表并 emit 给前端展示（不弹窗）；本地挂起等待前端裁决。
// 前端点「导入」时选中的设备 send(true)（接受），未选中的 send(false)（拒绝）；
// 发送端关面板时 /cancel-request 丢弃条目（drop tx）同样按拒绝处理。
// 不加超时：请求会一直挂着，直到裁决 / 取消 / 关闭接收面板。
// 权限口径与 /upload 一致：必须接收面板打开（receiving=true）。
async fn handle_transfer_request(
    axum::extract::State(state): axum::extract::State<HttpState>,
    Json(payload): Json<TransferRequestPayload>,
) -> Result<Json<serde_json::Value>, String> {
    if !state.receiving.load(Ordering::SeqCst) {
        return Err("对方未打开接收面板".into());
    }

    let device = sanitize_device(&payload.from_device);

    // 秒取消竞态：先清掉过期的取消记录，再看本次 request_id 是否已被取消。
    // 若 cancel 先于本请求到达（/cancel-request 已把 id 记入 canceled），
    // 直接回绝且绝不注册进 pending / emit，避免留下无人裁决的幽灵条目。
    {
        let mut canceled = state.canceled.lock().await;
        let now = Instant::now();
        canceled.retain(|_, t| now.duration_since(*t) < CANCELED_TTL);
        if canceled.contains_key(&payload.request_id) {
            canceled.remove(&payload.request_id);
            return Ok(Json(serde_json::json!({
                "accepted": false,
                "reason": "发送方已取消本次传输",
            })));
        }
    }

    let (tx, rx) = oneshot::channel();
    {
        let mut pending = state.pending.lock().await;
        if let Some(existing) = pending.iter_mut().find(|p| p.device == device) {
            if existing.accepted {
                // 该设备已有一轮被接受、正在传文件：拒绝新请求，不打断正在进行的传输。
                // 直接 retain 会把正在传的旧条目移除（前端「接收中」消失、manifest 覆盖），
                // 新请求带 reason 回拒绝，发送端会提示「该设备正在接收中」。
                return Ok(Json(serde_json::json!({
                    "accepted": false,
                    "reason": "该设备正在接收中，请等本轮完成后再发",
                })));
            }
            // 旧请求尚未裁决：明确回一个带原因的拒绝，再入新的。
            // 不能只 drop tx——那会让旧那路误报「对方已关闭接收面板」。
            if let Some(tx) = existing.decision_tx.take() {
                let _ = tx.send(TransferDecision {
                    accepted: false,
                    reason: Some("已被同一设备的新请求取代".into()),
                });
            }
            pending.retain(|p| p.device != device);
        }
        pending.push(PendingTransfer {
            request_id: payload.request_id.clone(),
            from_device: payload.from_device.clone(),
            device: device.clone(),
            files: payload.files.clone(),
            decision_tx: Some(tx),
            accepted: false,
        });
    }

    let _ = state.app.emit("transfer_request", serde_json::json!({
        "requestId": payload.request_id,
        "fromDevice": payload.from_device,
        "device": device,
        "files": payload.files,
    }));

    // 挂起等待裁决：send(decision) 或 sender 被 drop（取消/关面板）都会返回。
    // 通道被 drop（发送端取消 / 接收端关面板撤销）时，回传「对方已关闭接收面板」原因，
    // 让发送端能区分「未选中被跳过」与「面板关闭/取消」并给出明确提示。
    let decision = rx.await.unwrap_or(TransferDecision {
        accepted: false,
        reason: Some("对方已关闭接收面板".into()),
    });

    // 接受的条目保留在列表里（前端显示「接收中」，文件落盘完成后由 clear_pending 移除）；
    // 拒绝的条目这里直接移除。
    if !decision.accepted {
        state.pending.lock().await.retain(|p| p.request_id != payload.request_id);
    }

    Ok(Json(serde_json::json!({
        "accepted": decision.accepted,
        "reason": decision.reason,
    })))
}

// 发送端取消：关发送面板 / 传输中途取消时对本机该设备的请求发来。
// 未裁决的 drop decision_tx → 挂起的 /transfer-request 收到 Err → 按拒绝返回；
// 已裁决接受的：manifest 不会再到达，移除条目并 emit accepted=true，让前端
// 解除「正在接收文件...」的无超时轮询（否则会永久卡住）。
async fn handle_cancel_request(
    axum::extract::State(state): axum::extract::State<HttpState>,
    Json(payload): Json<CancelTransferPayload>,
) -> Result<String, String> {
    let device = sanitize_device(&payload.from_device);
    // 先无条件记下被取消的 request_id：即使此刻 pending 里还没有对应请求
    //（取消比请求先到的秒取消竞态），后到的 transfer-request 也会据此被回绝。
    if let Some(rid) = payload.request_id.as_deref() {
        state.canceled.lock().await.insert(rid.to_string(), Instant::now());
    }
    let mut pending = state.pending.lock().await;
    // 带 request_id 时只撤回那一次请求（避免误伤同一设备刚发起的新一轮）；
    // 旧版不带则退化为撤回该设备全部 pending。
    let (had_accepted, canceled_id) = if let Some(rid) = payload.request_id.as_deref() {
        let hit = pending.iter().find(|p| p.request_id == rid);
        let acc = hit.map(|p| p.accepted).unwrap_or(false);
        pending.retain(|p| p.request_id != rid);
        (acc, Some(rid.to_string()))
    } else {
        let acc = pending.iter().any(|p| p.device == device && p.accepted);
        pending.retain(|p| p.device != device);
        (acc, None)
    };
    let _ = state.app.emit("transfer_cancelled", serde_json::json!({
        "device": device,
        "accepted": had_accepted,
        "requestId": canceled_id,
    }));
    Ok("OK".into())
}

async fn handle_upload(
    axum::extract::State(state): axum::extract::State<HttpState>,
    multipart: Multipart,
) -> Result<String, String> {
    // 只有接收面板打开时才接受文件
    if !state.receiving.load(Ordering::SeqCst) {
        return Err("对方未打开接收面板".into());
    }

    // 网络切换 / 对端掉线时，半开 TCP 连接不会立即 RST，read 会一直阻塞
    //（TCP 默认 keepalive 探测可达数小时）。若不加超时，该连接的处理任务永不结束，
    // 会拖住 tokio 运行时关闭，导致进程无法退出。
    // 超时与发送端单次上传的 1 小时对齐，避免大视频在慢 Wi-Fi 上被误判；
    // 退出时另有 axum graceful shutdown 主动断连兜底，不会拖住进程退出。
    match tokio::time::timeout(Duration::from_secs(3600), handle_upload_inner(state, multipart)).await {
        Ok(res) => {
            // 落盘失败 / 归属校验失败会在这里留下日志，便于把发送端那句
            // "error sending request for url" 对应到接收端真实原因。
            if let Err(e) = &res {
                eprintln!("[receive] /upload 失败: {}", e);
            }
            res
        }
        Err(_) => {
            eprintln!("[receive] /upload 超时，连接可能已断开");
            Err("接收超时，连接可能已断开".into())
        }
    }
}

async fn handle_upload_inner(state: HttpState, mut multipart: Multipart) -> Result<String, String> {
    // 普通文件直接流式落盘，只有很小的 manifest 留在内存。
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut saved_path: Option<PathBuf> = None;
    let mut file_name = String::new();
    let mut module = String::new();
    let mut from_device = String::new();
    let mut request_id = String::new();
    let mut relative_path = String::new();
    // 发送端声明的预期字节数：落盘后必须完全相等，防止半截视频被导入。
    // 旧版发送端不带该字段时为 None，保持兼容。
    let mut file_size: Option<u64> = None;

    while let Some(field) = multipart.next_field().await.map_err(|e| e.to_string())? {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "module" => {
                module = field.text().await.map_err(|e| e.to_string())?;
            }
            "from_device" => {
                from_device = field.text().await.map_err(|e| e.to_string())?;
            }
            "request_id" => {
                request_id = field.text().await.map_err(|e| e.to_string())?;
            }
            "relative_path" => {
                relative_path = field.text().await.map_err(|e| e.to_string())?;
            }
            "file_size" => {
                let txt = field.text().await.map_err(|e| e.to_string())?;
                file_size = Some(txt.trim().parse::<u64>()
                    .map_err(|_| "非法的文件大小字段".to_string())?);
            }
            "file" => {
                file_name = field.file_name().unwrap_or("unknown.db").to_string();
                if file_name == "manifest.json" {
                    file_bytes = Some(field.bytes().await.map_err(|e| e.to_string())?.to_vec());
                    continue;
                }

                // 发送端的 multipart 字段顺序固定：元信息在前、file 在后，
                // 因此这里已能校验归属并计算落盘路径。校验通过后才创建文件。
                let device = sanitize_device(&from_device);
                validate_upload_request(&state, &device, &request_id).await?;
                let safe_name = PathBuf::from(&file_name)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .ok_or("非法的文件名")?;
                file_name = safe_name.clone();
                let target_dir = state.save_dir.join(&device);
                let target = if module == "note-asset" {
                    if relative_path.is_empty()
                        || relative_path.starts_with('/')
                        || relative_path.contains('\\')
                        || relative_path.split('/').any(|s| s == "..")
                        || !relative_path.starts_with("note/")
                    {
                        return Err("非法的笔记文件路径，拒绝写入".into());
                    }
                    target_dir.join(&relative_path)
                } else {
                    target_dir.join("english").join(safe_name)
                };
                stream_field_to_file(field, &target, file_size).await?;
                saved_path = Some(target);
            }
            _ => {}
        }
    }

    let file_id = uuid::Uuid::new_v4().to_string();

    // 旧版本发送端不带 from_device 时回退为「未知设备」
    if from_device.is_empty() {
        from_device = "未知设备".to_string();
    }

    // 同一设备所有文件放进同一个临时文件夹（清洗后的设备名），便于按设备统一导入/清理
    let device = sanitize_device(&from_device);

    // manifest.json：接收端据此按 module 派发导入函数。
    // 单独保存为本设备目录下的 manifest.json，且不进入 received 列表（前端不展示、不导入）。
    if file_name == "manifest.json" {
        let bytes = file_bytes.ok_or("未收到清单数据")?;
        // 归属校验：只有该设备有「已接受、正在传输」的请求时才认这个 manifest。
        // 否则面板开着时任意设备都能 POST 一个 manifest 注入 transfer_complete，
        // 让前端把那台设备误判为「传完」。
        // 优先按 request_id 精确匹配；旧版不带 id 时退化为按设备名 + accepted。
        let is_current = {
            let pending = state.pending.lock().await;
            pending.iter().any(|p| {
                p.device == device && p.accepted &&
                    (request_id.is_empty() || p.request_id == request_id)
            })
        };
        if !is_current {
            return Err("没有对应的已接受传输请求，拒绝写入清单".into());
        }

        let manifest_path = state.save_dir.join(&device).join("manifest.json");
        if let Some(parent) = manifest_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }
        tokio::fs::write(&manifest_path, &bytes)
            .await
            .map_err(|e| e.to_string())?;

        // 清单验收：manifest 是最后到达的，声明的 note 资产必须全部按预期大小落盘。
        // 任一 video 少一个字节都不发 transfer_complete，前端就不会把这批数据导入，
        // 从源头杜绝「未传输完成的视频仍被导入、之后打不开」。
        let manifest_value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("清单解析失败: {}", e))?;
        if let Some(items) = manifest_value.get("items").and_then(|v| v.as_array()) {
            for item in items {
                if item.get("module").and_then(|v| v.as_str()) != Some("note-asset") {
                    continue;
                }
                let expected = match item.get("size").and_then(|v| v.as_u64()) {
                    Some(s) => s,
                    None => continue, // 旧版清单不带 size，按原流程放行
                };
                let rel = item.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if rel.is_empty()
                    || rel.starts_with('/')
                    || rel.contains('\\')
                    || rel.split('/').any(|s| s == "..")
                    || !rel.starts_with("note/")
                {
                    return Err(format!("清单中的笔记文件路径非法: {}", rel));
                }
                let actual_path = state.save_dir.join(&device).join(rel);
                let actual = match tokio::fs::metadata(&actual_path).await {
                    Ok(m) => m.len(),
                    Err(_) => {
                        return Err(format!("笔记文件 {} 未传输完成（接收端缺少该文件）", rel));
                    }
                };
                if actual != expected {
                    return Err(format!(
                        "笔记文件 {} 未传输完成（期望 {} 字节，实收 {} 字节）",
                        rel, expected, actual
                    ));
                }
            }
        }

        // manifest 是每台设备最后发送的文件：收到即表示该设备数据已全部落盘，
        // emit 完成事件让前端把「接收中」切换为可导入状态。带 requestId 区分同设备多轮。
        let _ = state.app.emit("transfer_complete", serde_json::json!({
            "device": device,
            "fromDevice": from_device,
            "requestId": request_id,
        }));
        return Ok("OK".into());
    }

    // 文件已在 file 字段中流式落盘；note-asset 不入 received 列表。
    if module == "note-asset" {
        return Ok("OK".into());
    }

    // 扁平落盘：同一设备所有 .db 统一放在 english/ 下、以原始文件名区分
    // （english/phrase_db.db、english/note_db.db），与发送端 manifest 的 path 对齐，
    // 便于 resolve_module 按 path 匹配并派发导入函数。
    let rel_str = format!("english/{}", file_name);
    let save_path = saved_path.ok_or("未收到文件数据")?;

    let mut received = state.received.lock().await;

    // 幂等去重：同一设备（device）+ 同一相对路径（relative_path，即同文件名）只保留一条记录。
    // 对端重复发送相同的 .db 时，磁盘落盘路径相同会互相覆盖（本就幂等），
    // 但旧实现每次都生成新 id 并 push，导致 received 列表凭空叠加出重复条目
    //（「第一次 2 个、第二次又发同样的变 4 个」的根因）。这里改为复用已有条目。
    let received_file = if let Some(existing) =
        received.iter_mut().find(|f| f.device == device && f.relative_path == rel_str)
    {
        // 命中：复用旧 id，仅刷新展示/导入所需的元信息（展示名可能变化、module 以最新为准）
        existing.from_device = from_device.clone();
        existing.saved_path = save_path.to_string_lossy().into_owned();
        existing.module = module.clone();
        existing.clone()
    } else {
        let rf = ReceivedFile {
            id: file_id,
            from_device: from_device.clone(),
            device: device.clone(),
            relative_path: rel_str,
            saved_path: save_path.to_string_lossy().into_owned(),
            module,
        };
        received.push(rf.clone());
        rf
    };

    drop(received);
    let _ = state.app.emit("file_received", &received_file);
    Ok("OK".into())
}

/// 文件开始写入前校验本次上传归属，拒绝面板开着时的裸直传。
async fn validate_upload_request(
    state: &HttpState,
    device: &str,
    request_id: &str,
) -> Result<(), String> {
    let pending = state.pending.lock().await;
    let allowed = pending.iter().any(|p| {
        p.device == device
            && p.accepted
            && (request_id.is_empty() || p.request_id == request_id)
    });
    if allowed {
        Ok(())
    } else {
        Err("没有对应的已接受传输请求，拒绝写入文件".into())
    }
}

/// 把 multipart 文件字段按块写入临时文件，完成后原子改名。
/// 失败/断流只清理临时文件，不留下会被误认为完整文件的半截数据。
async fn stream_field_to_file(
    mut field: axum::extract::multipart::Field<'_>,
    target: &std::path::Path,
    expected_size: Option<u64>,
) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    let temp = target.with_file_name(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    let result = async {
        let file = tokio::fs::File::create(&temp)
            .await
            .map_err(|e| format!("创建临时文件失败: {}", e))?;
        let mut writer = BufWriter::new(file);
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| format!("读取上传数据失败: {}", e))?
        {
            writer
                .write_all(&chunk)
                .await
                .map_err(|e| format!("写入文件失败: {}", e))?;
        }
        writer.flush().await.map_err(|e| e.to_string())?;
        drop(writer);

        // 只在实收字节数与发送端声明一致时才允许覆盖目标文件。
        // 断流时 field.chunk() 通常已报错；这里再兜一层，避免“连接看似正常结束、
        // 实际只收到半截视频”的情况把好文件覆盖成打不开的坏文件。
        if let Some(expected) = expected_size {
            let actual = tokio::fs::metadata(&temp)
                .await
                .map_err(|e| format!("读取已接收文件长度失败: {}", e))?
                .len();
            if actual != expected {
                let name = target.file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "文件".into());
                return Err(format!(
                    "{} 传输不完整（期望 {} 字节，实收 {} 字节）",
                    name, expected, actual
                ));
            }
        }

        // Windows 的 rename 不覆盖已存在的目标文件；本目录是接收暂存区，可安全替换。
        if target.exists() {
            tokio::fs::remove_file(target)
                .await
                .map_err(|e| format!("替换旧文件失败: {}", e))?;
        }
        tokio::fs::rename(&temp, target)
            .await
            .map_err(|e| format!("保存文件失败: {}", e))?;
        Ok::<(), String>(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    result
}

#[tauri::command]
pub async fn get_received_files(
    state: State<'_, ReceiveState>,
) -> Result<Vec<ReceivedFile>, String> {
    let files = state.received.lock().await;
    Ok(files.clone())
}

#[tauri::command]
pub async fn set_receiving(
    app: AppHandle,
    state: State<'_, ReceiveControl>,
    transfer: State<'_, TransferState>,
    enabled: bool,
) -> Result<(), String> {
    state.enabled.store(enabled, Ordering::SeqCst);
    if !enabled {
        // 关闭接收面板：清空所有待确认请求（drop tx → 挂起的发送端按拒绝返回）。
        // 其中已 accepted、正在接收中的设备：后续 /upload 会被 receiving=false 拒收，
        // manifest 不会到达，必须 emit 中止事件让前端解除「正在接收文件...」轮询。
        let accepted: Vec<(String, String)> = {
            let pending = transfer.pending.lock().await;
            pending
                .iter()
                .filter(|p| p.accepted)
                .map(|p| (p.device.clone(), p.request_id.clone()))
                .collect()
        };
        for (device, request_id) in accepted {
            let _ = app.emit(
                "transfer_cancelled",
                serde_json::json!({
                    "device": device,
                    "accepted": true,
                    "requestId": request_id,
                }),
            );
        }
        transfer.pending.lock().await.clear();
    }
    println!("[receive] set_receiving = {}", enabled);
    Ok(())
}

/// 前端拉取待接收请求列表（按设备分组展示用）
#[tauri::command]
pub async fn get_pending_transfers(
    state: State<'_, TransferState>,
) -> Result<Vec<PendingTransferView>, String> {
    let pending = state.pending.lock().await;
    Ok(pending
        .iter()
        .map(|p| PendingTransferView {
            request_id: p.request_id.clone(),
            from_device: p.from_device.clone(),
            device: p.device.clone(),
            files: p.files.clone(),
            accepted: p.accepted,
        })
        .collect())
}

/// 前端点「导入」时一次性裁决：选中的设备接受（开始传文件），未选中的一律拒绝。
/// accepted_devices 是清洗后的设备目录名列表。
/// 返回本轮被接受的 {device, requestId} 列表，供前端精确等待这些请求完成，
/// 不再依赖 get_pending_transfers 的刷新时序（刷新失败会漏掉 accepted 条目）。
#[tauri::command]
pub async fn respond_transfer_requests(
    state: State<'_, TransferState>,
    accepted_devices: Vec<String>,
) -> Result<Vec<AcceptedTransferView>, String> {
    let mut pending = state.pending.lock().await;
    let mut accepted_list = Vec::new();
    for p in pending.iter_mut() {
        // 已裁决过的不重复 send（oneshot 只能 send 一次）
        if p.decision_tx.is_none() {
            continue;
        }
        let accept = accepted_devices.contains(&p.device);
        if let Some(tx) = p.decision_tx.take() {
            // 点「导入」裁决的拒绝属于「未选中跳过」，不带原因（发送端静默跳过不提示）
            let _ = tx.send(TransferDecision {
                accepted: accept,
                reason: None,
            });
        }
        if accept {
            p.accepted = true; // 保留条目，前端显示「接收中」，落盘完成后清理
            accepted_list.push(AcceptedTransferView {
                request_id: p.request_id.clone(),
                device: p.device.clone(),
            });
        }
    }
    // 未选中的立即从列表移除（前端不再展示）
    pending.retain(|p| p.accepted);
    Ok(accepted_list)
}

/// 文件落盘完成后清理已接受的待接收条目（导入前调用）
#[tauri::command]
pub async fn clear_accepted_transfers(
    state: State<'_, TransferState>,
    devices: Vec<String>,
) -> Result<(), String> {
    let mut pending = state.pending.lock().await;
    pending.retain(|p| !(p.accepted && devices.contains(&p.device)));
    Ok(())
}
