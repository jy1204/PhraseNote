# 项目长期约定

## 运行与数据路径
- 桌面（便携式）：工作库 `exe_dir/data/subject/english/phrase_db.db`；`config.json`、`init.json` 均在 exe 目录；种子候选 `exe_dir/resource/...` → `../../src-tauri/resource/...`（dev）。
- Android：包名 `com.jy.tauri-app`；config/init/工作库均在 `/data/data/com.jy.tauri-app/`，工作库为其 `subject/english/phrase_db.db`。APK 内种子先复制到 `_seed_cache` 再打开。
- 初始化唯一入口：`App.vue onMounted → invoke('ensure_init')`。种子 `src-tauri/resource/subject/english/phrase_db.db`（9079 行），由 `scripts/gen_seed.py` 从 `base_phrase.json` 生成；改种子须升 `BASE_DB_VERSION`（当前 2）。
- 用户桌面活数据：`src-tauri/target/debug/data/subject/english/phrase_db.db`；另有非 app 使用的 release/data/english 库，勿混淆。

## 英语笔记文件化（2026-12-06）
- 结构 `subject/note/<folder_id>/<note_id>/{main.html,img/<uuid>.<ext>,video/<uuid>.<ext>}`；db 仍在 subject/english。`note_table.content` 存相对 subject/note 的 main.html 路径；HTML 媒体 src 存笔记文件夹内相对路径。
- URL 铁律：后端 `note.rs::asset_url_for` 必须走 Tauri `convert_file_src`，勿手拼。Windows/Android origin=`http://asset.localhost`，其他=`asset://localhost`。反向须兼容 `%2F`、`%5C`、percent decode；清理与保存共用 `asset_url_to_rel`。
- 媒体上传统一 base64 JSON：`save_note_media(app,note_id,kind,file_name,data_b64)`，前端 FileReader 切前缀。**Android 不支持 IPC raw body，勿回退 Uint8Array/数字数组**（会报错或卡顿）。
- Android 视频 Range 补丁：wry #1864 对 206 二次应用 Range；`RustWebViewClient.kt` 的 `SkippedPrefixInputStream` 已由 `build.rs` 编译时自动注入，重 init 不丢。用户已确认手机本地视频可播。
- 媒体尺寸：宽 100%、高 auto、`max-height: var(--pn-media-max-height)`（由 `ResizeObserver` 按正文区实测写入），object-fit:contain；`touch-action: pan-y` 保证单指正常滚动，双指缩放时才 preventDefault。
- 视频首帧封面：Android WebView 只加载 metadata 时视频位置是黑块。`patchMediaElements` 给正文 video 设 `preload='auto'`，`loadeddata` 后 seek 到 0.08s 触发首帧；WeakSet 防重复，不写属性进正文。
- wangEditor v5 的视频外层会拦截 `mousedown`，Android WebView 原生控制条还会因手机工具栏换行而落到可视区外；已放弃原生 `<video controls>`。`NoteEditor.vue` 在编辑器 DOM 外提供自定义控件（DOM 必须在编辑器外，防写进正文）：控制条用 `updateVideoBarPos()` 贴到视频画面底部（scroll/resize/缩放/全屏时更新），**并限制在 `.editor-body` 可视区内**，视频滚出时隐藏，避免盖住顶部工具栏。控制条为视频软件样式：播放/时间/进度/静音图标/音量滑块/倍速/全屏一行铺开，已去掉「···」更多面板和缩放/收起按钮。
- **视频全屏**：不可把正文 video 改成 `position:fixed`——Android WebView 视频表面会黑屏，行内 `!important` 尺寸也覆盖不了。改用独立 `<video>` 全屏层（`.pn-video-fs-layer` z-index 1550，控制条 1600）播同一 src；进入时同步进度/播放/音量/倍速并 pause 原视频，退出时同步回去。`playerVideo = computed(() => fullscreenVideoRef.value || activeVideo.value)` 统一控制逻辑。
- 视频触控：`handleVideoPointer` 在 container 捕获阶段接管整个视频 void 节点（video / `.w-e-textarea-video-container` / 含 video 的 `div[contenteditable=false]` wrapper，见 `findVideoArea`）。**滚动交回 WebView 原生**：touchstart/touchmove 单指不 preventDefault（video 有 `touch-action: pan-y`），只按位移 >8px 标记 moved；曾手动逐帧写 `scroller.scrollTop` 导致无惯性、又慢又涩，已废弃。touchend 时 moved=false 且非多指才算点击打开控制条；双指 preventDefault 交缩放；pointerdown 触屏不 preventDefault（部分 WebView 会锁死原生滚动）仅 blur，桌面 mousedown 仍 preventDefault。视频和外层底色必须不透明黑。软键盘跟随 `[contenteditable=true]` 焦点，不能靠 preventDefault（编辑器已聚焦时键盘保持弹出），必须靠 `findVideoArea` + 命中时主动 `blurEditorForMedia()`（touchstart/触屏 pointerdown/`setActiveVideo`）收起。
- 图片：单击交还 wangEditor 选中，**双击**（桌面 dblclick / 触屏两次 touchend）进全屏查看层；查看层手势优先（双击放大/还原、双指缩放+平移、放大后拖动平移），缩放用 transform 只作用查看层，不写回正文；**手势中 `interacting=true` 让内联 transition 变 none 保证跟手，松手恢复 180ms**，并用 setPointerCapture 防手指移出丢失事件。电脑端 `@wheel.prevent="onViewerWheel"` 以指针为锚点缩放。只留右上角关闭按钮（底部手势提示已去掉）。改这块后需重启应用验证，HMR 旧 DOM 标记可能导致监听未重装。
- 工具栏菜单：`NotePage.handleCreated` 在 document 捕获阶段处理两类收起（卸载时由 `cleanupSelectHide` 移除）：(1) 点选项——监听 `.w-e-select-list li, .w-e-drop-panel li`，因 wangEditor 选项只 exec 不 hide、选“默认”等无内容变化不触发 change，延时 220ms 调 `editor.hidePanelOrModal()`；(2) 点按钮二次收起——select 与 dropPanel 的按钮 click 都是 `hidePanelOrModal(); toggle()`，二次点击时 isShow 被提前置 false 导致 toggle 又重新 show，故捕获 `.w-e-bar-item button` 点击，若同一 bar item 下 `.w-e-select-list, .w-e-drop-panel` 有可见面板，则 `preventDefault+stopImmediatePropagation` 拦下默认处理，延时 220ms 调 `hidePanelOrModal()`；不可见时不拦截，普通按钮不受影响。两处延时都为跨过 `PanelAndModal.hide()` 的 200ms 保护窗。wangEditor 可 toggle 面板只有 SelectList/DropPanel；Modal 是表单弹窗，不纳入 toggle。
- **撤销/重做**：wangEditor/Slate 默认把光标连续 insert_text 合并成一个撤销批次，且 `setHtml` 会往历史栈塞「清空+插入」导致跨笔记/重启串台。`NoteEditor.loadContent` 在 setHtml 后 `resetEditorHistory()` 清 `editor.history.undos/redos`，并用 `loadToken` 防 editorRef+selectedNote 双 watch 并发；`NotePage.handleCreated` patch `editor.apply`，**每个 insert_text/remove_text 都临时腾空 undos 后由原 apply 建独立批次，再按序放回（末尾纯 set_selection 批次并入文字批次），实现逐字撤销/逐字重做**；粘贴/输入法一次提交多字符仍算一批。电脑端报错 videoMuted 重复声明系编辑中间态 HMR 残留，当前文件仅一处声明。
- 返回键（2026-12-06 回退到历史 commit `16efde5` 机制，勿再叠加双路径）：统一走 WebView 历史栈。`openNote` 首次进编辑器压 `{pnEditor:true}`，`enterManage` 压 `{pnManage:true}`。`App.vue` 的 `onBackButtonPress` 只做「冷更新弹窗 → `consumeBackPress()` 浮层栈 → `canGoBack ? history.back() : exit(0)`」，**不含编辑器直关分支**；关编辑器由 popstate 消费：`main.js` popstate 里 `selectedNote` 先过 `requestCloseNote()` 未保存守卫（取消则重新 `pushState({pnEditor:true})` 补回），通过才 `backNote()`，管理模式 `exitManage()`。`NoteEditor.back()` 按钮走 `confirmLeave()` → 有 pnEditor 历史则 `history.back()` → popstate，与硬件键统一。`noteGuard.js` 只有 register/unregister/requestCloseNote，**已删除 suppressNextEditorPopstate/consumeEditorPopstateSuppression 互跳标记**。`confirmLeave` 先关图片查看层/全屏/控制条返回 false，`layerCloseGuardUntil` 600ms 抑制浮层关闭后紧随的 popstate。曾经把关编辑器挪进 App.vue 直关分支+互跳标记导致真机「返回键直接退桌面」，已回退；`generated/TauriActivity.kt` 的 `handleBackNavigation=false` 两版一致，不是差异点，勿随意改。
- **退桌面不销毁 WebView（2026-12-06）**：`canGoBack=false` 分支**不能用 `exit(0)`**——Tauri Android 的 `exit` 走 `finishAffinity()` 销毁 WebView，快速重进时旧 WebView 销毁与新实例初始化抢 native mutex → `FORTIFY: pthread_mutex_lock called on a destroyed mutex` native abort 闪退（真机 logcat 实证）。改为 `invoke('minimize_to_back')`：`lib.rs` 的 `minimize_to_back` command 经 JNI（Application context → getClassLoader → loadClass MainActivity → callStaticMethod `moveToBack()Z`）调 `MainActivity.moveToBack()` = `moveTaskToBack(true)`，只切后台不销毁，再进直接恢复。JNI 照搬 update.rs 的 classloader 模式（勿用 find_class，原生线程只有 BootClassLoader 会找不到应用类），每步失败 clear exception 后回退 exit(0)。`minimize()`/`set_minimized()` 在 Android tao 是空实现不可用。MainActivity.kt 是 git 跟踪的用户文件不在 generated/ 子目录，init 不会覆盖。
- 退出清理：以磁盘 main.html 引用为准，清当前笔记；启动后台仅清脏笔记，`.media_clean` 在保存正文/上传媒体时删除、清理成功写回。取消退出不清理。
- 备份/互传携带 note 树：export 收 note/；send 发 note-asset；receive 落 `{device}/note/` 不进列表；import 还原文件树并规范化旧 URL。
- tauri.conf 必须保留 assetProtocol enable + scope `**/subject/note/**`。

## 短语库
- 单表 `phrase_table`，列 `keyword`（旧名 keyboard 已废）、`source`('base'|'user')、`state` 两态（0 显示/1 隐藏）；允许同 keyword 双行。
- base 只读；覆盖/删除 base 均把 base.state=1，另建/更新 user 行（恒 state=0）；删 user 真删且 base 不回 0。升级 base 只替换 base 行，user 不动；导出/互传只含 user。
- 读取已落地 UNION：user 全出 + base state=0 且无同 keyword user 行才出；`save_phrase`/`delete_phrase` 与前端编辑删除路由**仍待按双行模型改造**。
- 常规搜索仅按当前 `*`/字母/`#` 类型过滤，其他逻辑不变（已实现）。
- 导入完成计数 = 第一阶段 imported + 冲突追加/覆盖成功 resolved；跳过/失败/取消不计，不另报重复数。

## 互传与导入（2026-12-06）
- LocalSend 模式：请求直达接收设备列表；选中接受、未选拒绝，裁决返回 accepted 列表；多设备独立；关发送面板撤回；接收端须开面板；无业务超时（HTTP 上传超时 1 小时）。先流式传文件再导入并显示进度。
- 发送 reqwest `stream_with_length(ReaderStream)`；接收 axum 关闭 body limit，`field.chunk()` 写临时文件，失败删半截文件。sessionId 防迟到事件；取消/遮罩/部分成功/归属/重复请求等均已修。
- **遗留待真机闭环**：早期「能接收但导入失败」尚无 logcat 实证，勿当已修。大视频流式改造仅编译验证，双端实测中。

## Android 更新/崩溃教训
- release panic=abort；进度事件须节流（百分比变化且 ≥200ms），防 MainPipe/ANR。
- JNI 必须 `Context.getClassLoader().loadClass`，不能用 `getClass().getClassLoader()`；ndk_context 的 context 是 Application，会得 BootClassLoader。失败每步清异常；安装用 ACTION_INSTALL_PACKAGE，先查未知来源授权，错误原样回传。
- 编译环境：`ANDROID_NDK_HOME=F:/sdk/ndk`（r27d；30.0... 占位不可用），PATH 加 NDK llvm bin；命令 `npm run tauri android dev` / `cargo check --target aarch64-linux-android`。

## 方法论
- 先核实前提假设再下结论；真机验证闭环前，推断标“待验证”，勿写“已修复/勿回退”。
- 用户自己完成的修复不揽功。构建锁冲突用独立 target；Rust 写线程勿持数据 sender 克隆，否则 recv 永不退出。
