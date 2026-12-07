# 项目长期约定

## 路径/初始化
- 桌面：exe_dir/data/subject/english/phrase_db.db，config/init 在 exe 目录；活库 src-tauri/target/debug/data/...。Android 包名 com.jy.tauri-app，全在 /data/data/com.jy.tauri-app/。种子 src-tauri/resource/...（9079 行，scripts/gen_seed.py 由 base_phrase.json 生成，改则升 BASE_DB_VERSION=2），先复制 _seed_cache。唯一初始化 App.vue onMounted→invoke('ensure_init')。

## 笔记文件化
- 结构 subject/note/<folder_id>/<note_id>/{main.html,img/,video/}，DB 在 subject/english，note_table.content 存相对路径，HTML 媒体 src 相对笔记目录。
- URL：图片必须 note.rs::asset_url_for→Tauri convert_file_src，勿手拼；Windows/Android=http://asset.localhost，其他 asset://localhost。Windows 视频专用 http://note-media.localhost（note_media_protocol，GET/HEAD+Range，无 1MB 上限，仅 note/video），因 asset 协议加载 moov 在末尾的大 MP4 会黑屏/00:00；Android 仍用 asset+Range 补丁。反向兼容 %2F/%5C/percent decode，清理与保存共用 asset_url_to_rel。
- 媒体上传 base64 JSON save_note_media(app,note_id,kind,file_name,data_b64)，FileReader 切前缀；Android 不支持 IPC raw body。
- Android 视频 Range 206 补丁由 build.rs 编译时注入 RustWebViewClient.kt，重 init 不丢。
- 媒体 CSS 拆分（NoteEditor.css）：img 宽100%高auto display:block、**无 max-height/contain**，填满父容器 .w-e-image-container（inline width 由 wangEditor 从节点 style.width 渲染）→ 父级贴合图片、改大小/窗口变化一起变；父容器须 max-width:100% !important——旧笔记存写死 px 会在窄屏/传手机撑出正文，img 自身 max-width 只管自己管不住父容器；video 仍 max-height:var(--pn-media-max-height)+contain（控制条贴可视区），父容器 .w-e-textarea-video-container **勿设 fit-content**（会让 width:100% video 退化到固有宽变得很小），只 margin:0。双指缩放只对视频生效（attachMediaGestures pointermove 里图片直接 return，不再 setMediaWidth；正文图片真实尺寸统一由「⋯」菜单改，查看大图层用 transform 缩放不改正文）；视频双指走 setMediaWidth 行内 width/height !important 覆盖 CSS。首帧 preload=auto + seek 0.08s（WeakSet）。
- 视频控件 DOM 在编辑器外；updateVideoBarPos 贴底限 .editor-body 可视区；喇叭单点开 .pn-volume-menu（顶部百分比+静音 chip，下滑块），声波三档 volumeIconLevel，静音圆圈+/×；进度 .pn-filmstrip 6 帧当前格放大+主题色，帧条与视频画面等宽（updateFilmstripPos 用 -padL/calc(100%+padL+padR) 抵消控制条 padding 铺满视频宽，勿改回跟进度条等宽），ensureFilmstrip 选中即预热、松手不取消、按 src 缓存，input 即写 currentTime、主画面 90ms 节流 seek；拖动开始 pause + resumeVideoAfterSeek 记原态，松手仅原在播才 play，pointercancel/closeVideoControls 按原态恢复；formatRate() 勿 toFixed(1)。playerVideo=computed(fullscreenVideoRef||activeVideo)。
- 视频全屏：**WebView 独立全屏层方案（当前版本）**——正文 video 不可 fixed（Android 黑屏），用独立全屏层播同一 src，进出同步进度/播放/音量/倍速，body.pn-video-fullscreen-active。2026-12-07 曾试系统级全屏（invoke set_video_fullscreen / JNI setVideoFullscreen / 桌面 set_fullscreen），用户要求"先改回上一版"，已全部回退；勿再恢复，除非用户明确重提。
- 视频触控 handleVideoPointer 捕获阶段接管 void 节点，单指滚动交 WebView（不 preventDefault，位移>8px 标 moved），双指缩放；命中媒体 blurEditorForMedia() 收键盘；video 底色不透明黑。
- 图片双击全屏查看层（transform 缩放不写回正文，interacting=true transition none）；桌面 wheel 锚点缩放。
- 「⋯」菜单：查看/全屏→图片更改大小（带箭头子面板 mediaResizeOpen：较小/中等/铺满三按钮mediaResize()）→替换→删除；视频无改大小入口（wangEditor 只认 width/height 属性）。改大小宽度必须写**百分比**（60%/80%/100%）而非 px：写死 px + maxWidth='none' 会在窗口变化后溢出/不自适应；wangEditor parseElemHtml::getStyleValue 原样保留 style 字符串、elemToHtml 写 width，故百分比可持久化，maxWidth/maxHeight 会被丢弃勿依赖。2026-12-07 19:39 用户已 git 回档到 b6854c7，拖动条/数据驱动 setNodes 方案均不在当前代码，勿据旧记忆改。DOM 在编辑器外 fixed，updateMediaMenuPos/updateMediaPanelPos 定位。写操作 editMediaInHtml()：getCleanHtml→DOMParser 按同类节点索引定位→改 DOM→setHtml（headless 内部抛错但内容已写入，catch 按成功）；wangEditor image 的 style/src 用 Transforms.setNodes 会被 parseElemHtml 规范化还原，必须 setHtml。mediaResizeOpen 必须纳入 closeMediaMenu/closeAllMediaLayers/confirmLeave，漏清→返回守卫死循环。改完不聚焦。
- wangEditor 内置 .w-e-hover-bar / .w-e-image-dragger 一律隐藏，勿恢复两套 UI。
- 聚焦：editorConfig.autoFocus=false（内核默认 true 是点开文件聚焦主因）；loadContent/editMediaInHtml 不聚焦；setup 注册 document focusin 捕获，guardEditorFocus(ms) 保护窗（初始 600ms，loadContent/setHtml/点媒体 400–600ms），窗内 contenteditable 聚焦立即 blur，不 preventDefault。
- void 吞字：data-slate-spacer 落光标打字不发 insert_text，NotePage.handleCreated patch editor.apply 先过 redirectVoidSelection() 用 SlateEditor.after 移到媒体后。
- 撤销：loadContent setHtml 后 resetEditorHistory()+loadToken；apply patch 每 insert_text/remove_text 独立批次逐字撤销/重做。
- 工具栏菜单：handleCreated document 捕获处理选项点击/按钮二次点击收起，延时 220ms 跨 200ms 保护窗。

## 返回键/退桌面
- 历史栈：openNote 压 pnEditor，enterManage 压 pnManage；App.vue onBackButtonPress 只做冷更新弹窗→consumeBackPress()→canGoBack?history.back():invoke('minimize_to_back')；popstate 由 main.js 消费，requestCloseNote 未保存守卫（取消重新 pushState），通过才 backNote/exitManage。noteGuard.js 只 register/unregister/requestCloseNote。浮层优先 confirmLeave→closeAllMediaLayers 收净并返回 false，layerCloseGuardUntil 600ms 抑制 popstate。勿叠加编辑器直关分支/互跳标记。
- 退桌面不能 exit(0)（销毁 WebView→重进 native mutex 崩溃），JNI 调 MainActivity.moveToBack()=moveTaskToBack(true)，用 Application classloader 勿 find_class，失败清异常回退。MainActivity.kt 不在 generated/。
- 退出清理以磁盘 main.html 引用为准；启动仅清脏笔记；.media_clean 保存/上传时删除，取消退出不清理。备份/互传携带 note 树，import 规范化旧 URL。tauri.conf assetProtocol scope **/subject/note/**。

## 短语库
- phrase_table：keyword（旧 keyboard 废）、source('base'|'user')、state(0显示/1隐藏)，同 keyword 双行；base 只读，覆盖/删 base 置 base.state=1 另建 user 行，删 user 真删且 base 不回 0，升级 base 只换 base 行；导出/互传只含 user；UNION 读取 user 全出 + base state=0 且无同 keyword user 行；搜索按当前 */字母/# 类型过滤。导入计数=第一阶段 imported + 冲突解决成功数。

## 互传/导入
- LocalSend：请求直达设备列表，选中接受未选拒绝，关发送面板撤回，接收端须开面板；多设备独立；无业务超时(HTTP 1h)；先流式传文件再导入显示进度；stream_with_length(ReaderStream)+axum 关 body limit field.chunk() 写临时文件失败删半截；sessionId 防迟到事件。"能收但导入失败"待真机闭环。上传稳定性：client `.pool_max_idle_per_host(0)` 禁用 keep-alive 复用 + connect_timeout 10s；note 文件 POST 连接层失败 / "传输不完整"最多 3 次（流式 part 每次重建，接收端原子落盘重传幂等，HTTP 状态码错误不重试）；`reqwest_error_detail()` 展开 source 链替换 `{e}`。**完整性校验**：每个 multipart 带 `file_size`，manifest 的 note-asset 带 `size`；接收端 rename 前校验实收长度，manifest 到达时逐项验收 note 资产，缺/短则拒发 transfer_complete（防半截视频导入成打不开的文件）；`clear_received_files_by_devices` 按设备整目录清 abortedDevices 的残留（note 资产不进 received 列表，file_ids 删不干净）。
- Android 更新：release panic=abort；进度节流(百分比变化且≥200ms)；JNI 必须 Context.getClassLoader().loadClass；安装查未知来源。NDK F:/sdk/ndk(r27d)，npm run tauri android dev / cargo check --target aarch64-linux-android。

## 方法论
- 先核实前提再下结论；真机闭环前标"待验证"，勿写"已修复"。用户自己完成的修复不揽功。构建锁冲突用独立 target；Rust 写线程勿持数据 sender 克隆。
