mod english {
    pub mod phrase;
    pub mod note;
}
mod core;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::Manager;
use tokio::sync::Mutex;

use crate::core::device::{get_device_name, AppState, MdnsState, ScanState};
use crate::core::import::ImportState;
use crate::core::paths::get_subject_dir;
use crate::core::receive::{
    ReceiveControl, ReceiveState, ServerHandle, TransferState, start_http_server,
};
use crate::core::send::SendState;

/// 安装 panic hook：安卓 release 是 panic="abort"，崩溃时不会有任何提示。
/// 这里把 panic 信息打到 stderr（安卓 logcat 能看到 RustStdout/RustStderr 标签），
/// 便于定位闪退原因；不改变 abort 行为，只补充可读日志。
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        eprintln!("[panic] {} panicked at {}", info, loc);
        prev(info);
    }));
}

/// 安卓返回键「退到桌面」：调用 Activity.moveTaskToBack(true)，只把 task 切到后台，
/// Activity 与 WebView 都原样保留。
///
/// 不能用 exit(0)：Tauri 在 Android 上把它转成 finishAffinity() 销毁 Activity/WebView，
/// 用户立刻重新进入时，旧 WebView 的 native 资源销毁与新实例初始化争抢同一把 mutex，
/// 触发 FORTIFY `pthread_mutex_lock called on a destroyed mutex` → abort 闪退。
/// moveTaskToBack 不销毁 WebView，从根上避开这个竞态。
///
/// 桌面端不触发安卓返回键，这里仅作兜底：直接退出。
#[tauri::command]
fn minimize_to_back(app: tauri::AppHandle) {
    #[cfg(target_os = "android")]
    {
        use jni::objects::{JClass, JObject, JValue};

        let ctx = ndk_context::android_context();
        let vm = match unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) } {
            Ok(vm) => vm,
            Err(e) => {
                eprintln!("[minimize] JavaVM 获取失败: {}, 回退 exit", e);
                app.exit(0);
                return;
            }
        };
        let mut guard = match vm.attach_current_thread() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("[minimize] attach 线程失败: {}, 回退 exit", e);
                app.exit(0);
                return;
            }
        };
        let env = &mut *guard;
        // ndk_context 里是 Application context。用它自己的 ClassLoader 才能加载应用类，
        // 直接 find_class 在原生线程上只有 BootClassLoader，会找不到 MainActivity。
        let app_ctx = unsafe { JObject::from_raw(ctx.context().cast()) };
        let loader = env
            .call_method(&app_ctx, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .and_then(|v| v.l());
        let loader = match loader {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[minimize] getClassLoader 失败: {:?}", e);
                let _ = env.exception_clear();
                app.exit(0);
                return;
            }
        };
        let cls_name = match env.new_string("com.jy.tauri_app.MainActivity") {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[minimize] 构造类名失败: {:?}", e);
                let _ = env.exception_clear();
                app.exit(0);
                return;
            }
        };
        let cls_obj = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&cls_name)],
            )
            .and_then(|v| v.l());
        let cls_obj = match cls_obj {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[minimize] loadClass MainActivity 失败: {:?}", e);
                let _ = env.exception_clear();
                app.exit(0);
                return;
            }
        };
        let cls = unsafe { JClass::from_raw(cls_obj.as_raw()) };
        let moved = env
            .call_static_method(&cls, "moveToBack", "()Z", &[])
            .and_then(|v| v.z());
        match moved {
            Ok(ok) => {
                eprintln!("[minimize] moveTaskToBack 返回: {}", ok);
                if !ok {
                    // 没切成后台（拿不到 Activity）→ 回退 exit，避免停在原地返回键失灵。
                    drop(guard);
                    app.exit(0);
                }
            }
            Err(e) => {
                eprintln!("[minimize] moveToBack 调用失败: {:?}", e);
                let _ = env.exception_clear();
                drop(guard);
                app.exit(0);
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        app.exit(0);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_panic_hook();
    let my_id = uuid::Uuid::new_v4().to_string();
    let my_name = get_device_name();
    println!("[startup] device name = {}", my_name);

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();

            let received = Arc::new(Mutex::new(Vec::new()));
            let devices = Arc::new(Mutex::new(HashMap::new()));
            let http_port = 51234u16;

            app.manage(AppState {
                devices: devices.clone(),
                my_id: my_id.clone(),
                my_name: my_name.clone(),
                http_port,
            });
            app.manage(ReceiveState {
                received: received.clone(),
            });
            app.manage(ScanState {
                running: Arc::new(AtomicBool::new(false)),
                generation: Arc::new(AtomicU64::new(0)),
                daemon: Arc::new(Mutex::new(None)),
            });
            app.manage(ImportState {
                cancel: Arc::new(AtomicBool::new(false)),
            });
            app.manage(SendState {
                cancel: Arc::new(AtomicBool::new(false)),
            });
            app.manage(MdnsState {
                daemon: Arc::new(Mutex::new(None)),
                service_fullname: Arc::new(Mutex::new(None)),
            });

            // HTTP 服务任务句柄：启动后写入，退出时用于 abort / 触发优雅关闭以释放 51234 端口
            let http_server_handle = Arc::new(Mutex::new(None::<tokio::task::JoinHandle<()>>));
            let http_shutdown = Arc::new(tokio::sync::Notify::new());
            app.manage(ServerHandle {
                task: http_server_handle.clone(),
                shutdown: http_shutdown.clone(),
            });

            // 接收开关：默认关闭，只有打开接收面板时才允许收文件
            let receiving = Arc::new(AtomicBool::new(false));
            app.manage(ReceiveControl {
                enabled: receiving.clone(),
            });

            // 待确认的传输请求（LocalSend 式握手）：发送端先发清单，接收端点「接收」后才传数据
            let pending: crate::core::receive::PendingTransfers =
                Arc::new(Mutex::new(Vec::new()));
            app.manage(TransferState {
                pending: pending.clone(),
            });
            // 已取消的请求 id（秒取消竞态：cancel 先于 request 到达时先记下）
            let canceled: crate::core::receive::CanceledRequests =
                Arc::new(Mutex::new(HashMap::new()));

            // 首次启动环境初始化 + 基础词迁移：已从 .setup 移至前端启动时调用
            // （ensure_init 命令），以便窗口先渲染、前端先弹全局遮罩，再异步跑迁移，
            // 避免启动期白屏。此处不再阻塞。

            // 启动 HTTP 接收服务
            let save_dir = get_subject_dir(&handle)
                .unwrap_or_else(|_| PathBuf::from("./received"))
                .join("_received");
            std::fs::create_dir_all(&save_dir).ok();

            // 启动时清空上次会话遗留的接收缓存
            let received_root = save_dir.clone();
            if let Ok(entries) = std::fs::read_dir(&received_root) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        let _ = std::fs::remove_dir_all(&p);
                    }
                }
            }
            println!("[startup] 已清理 _received 缓存: {:?}", received_root);

            let h2 = handle.clone();
            let receiving_for_server = receiving.clone();
            let pending_for_server = pending.clone();
            let canceled_for_server = canceled.clone();
            let sh = http_server_handle.clone();
            let sd = http_shutdown.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = start_http_server(
                    http_port,
                    save_dir,
                    received,
                    receiving_for_server,
                    pending_for_server,
                    canceled_for_server,
                    h2,
                    sh,
                    sd,
                )
                .await
                {
                    eprintln!("HTTP 服务器启动失败: {}", e);
                }
            });

            // mDNS 广播由前端在打开发送/接收面板时调 start_broadcast 手动开启

            Ok(())
        });

        // Windows/WebView2 对内置 asset 协议的 1MB 分段视频兼容性较差，尤其是
        // moov 位于文件末尾的大 MP4。视频改走独立媒体协议，按浏览器 Range
        // 原样返回；Android 仍使用 asset 协议，避免 WebView 重复应用 Range。
        #[cfg(windows)]
        let builder = builder.register_asynchronous_uri_scheme_protocol(
            "note-media",
            crate::english::note::note_media_protocol,
        );

        builder
        .invoke_handler(tauri::generate_handler![
            minimize_to_back,
            crate::english::phrase::save_phrase,
            crate::english::phrase::load_all_phrases,
            crate::english::phrase::load_phrases_page,
            crate::english::phrase::load_phrase_window,
            crate::english::phrase::search_phrases,
            crate::english::phrase::keyword_exists,
            crate::english::phrase::append_phrase,
            crate::english::phrase::delete_phrase,
            crate::core::paths::scan_subject_db_files,
            crate::core::send::send_files_to_devices,
            crate::core::receive::get_received_files,
            crate::core::import::import_received_files,
            crate::core::import::cancel_import,
            crate::english::phrase::resolve_duplicate_overwrite,
            crate::english::phrase::resolve_duplicates_batch,
            crate::english::phrase::batch_entry_phrases,
            crate::core::device::start_scan,
            crate::core::device::stop_scan,
            crate::core::import::clear_received_files,
            crate::core::import::clear_received_files_by_ids,
            crate::core::import::clear_received_files_by_devices,
            crate::core::send::cancel_send,
            crate::core::device::start_broadcast,
            crate::core::device::stop_broadcast,
            crate::core::receive::set_receiving,
            crate::core::receive::get_pending_transfers,
            crate::core::receive::respond_transfer_requests,
            crate::core::receive::clear_accepted_transfers,
            crate::core::export::export_subject_dirs,
            crate::core::import::import_subject_zip,
            crate::english::note::load_note_tree,
            crate::english::note::load_note_content,
            crate::english::note::create_folder,
            crate::english::note::create_note,
            crate::english::note::save_folder,
            crate::english::note::save_note,
            crate::english::note::delete_folder,
            crate::english::note::delete_note,
            crate::english::note::move_note,
            crate::english::note::batch_move_notes,
            crate::english::note::batch_delete_notes,
            crate::english::note::batch_delete_folders,
            crate::english::note::update_note_content,
            crate::english::note::save_note_media,
            crate::english::note::cleanup_note_media,
            crate::english::note::cleanup_stale_notes,
            crate::core::config::load_app_config,
            crate::core::config::save_app_config,
            crate::core::config::load_app_scheme,
            crate::core::config::save_app_scheme,
            crate::core::config::load_check_on_start,
            crate::core::config::save_check_on_start,
            crate::core::init::ensure_init,
            crate::core::update::check_update,
            crate::core::update::download_update,
            crate::core::update::install_downloaded_update,
            crate::core::update::cancel_update
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            // 应用退出时优雅释放资源：停掉 mDNS 广播、中止 HTTP 服务任务，
            // 避免 51234 端口 / mDNS 套接字残留（这正是「软件关闭后端口占用」的根因）
            if let tauri::RunEvent::ExitRequested { .. } = event {
                if let Some(mdns_state) = app_handle.try_state::<MdnsState>() {
                    if let Ok(mut daemon_slot) = mdns_state.daemon.try_lock() {
                        if let Some(mdns) = daemon_slot.take() {
                            if let Ok(mut fn_slot) = mdns_state.service_fullname.try_lock() {
                                if let Some(fullname) = fn_slot.take() {
                                    let _ = mdns.unregister(&fullname);
                                }
                            }
                            let _ = mdns.shutdown();
                        }
                    }
                }
                if let Some(server) = app_handle.try_state::<ServerHandle>() {
                    // 先触发优雅关闭：主动断开所有连接，让卡在半开连接上的上传任务立即报错结束，
                    // 避免它们拖住 tokio 运行时关闭、进程关不掉（网络切换掉线时的典型卡死场景）。
                    server.shutdown.notify_one();
                    if let Ok(mut guard) = server.task.try_lock() {
                        if let Some(handle) = guard.take() {
                            handle.abort();
                        }
                    }
                }
                // 关键：扫描任务内部持有 mdns_sd 的后台轮询线程，而 ServiceDaemon 没有 Drop，
                // 必须显式 shutdown() 才会停线程，否则线程泄漏、进程关不掉。
                // 这里直接对本设备扫描 daemon 调 shutdown()（与广播 daemon 同策略），
                // 同时把 running 置 false 让循环自然退出做双保险。
                if let Some(scan_state) = app_handle.try_state::<ScanState>() {
                    scan_state.running.store(false, Ordering::SeqCst);
                    if let Ok(mut d) = scan_state.daemon.try_lock() {
                        if let Some(mdns) = d.take() {
                            let _ = mdns.shutdown();
                        }
                    }
                }
            }
        });
}
