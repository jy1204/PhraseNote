<template>
  <div class="note-editor">
    <!-- 顶部：返回按钮 + 当前笔记标题（整屏编辑，隐藏了原 app 的菜单栏与侧边导航） -->
    <div class="editor-header">
      <div class="editor-back" @click="back">‹</div>
      <div class="editor-title" v-marquee>
        <span class="marquee-chunk">{{ selectedNote?.title || '未命名笔记' }}</span>
        <span class="marquee-chunk" aria-hidden="true">{{ selectedNote?.title || '未命名笔记' }}</span>
      </div>
      <div class="editor-save" @click="onSave" title="保存"><el-icon><Check /></el-icon><span class="save-text">保存</span></div>
    </div>
    <!-- 富文本工具栏 -->
    <Toolbar
      style="border-bottom: 1px solid var(--pn-border, #ccc)"
      :editor="editorRef"
      :defaultConfig="toolbarConfig"
      :mode="mode"
    />
    <!-- 编辑区：占满剩余高度 -->
    <div class="editor-body">
      <Editor
        style="height: 100%; overflow-y: hidden;"
        v-model="valueHtml"
        :defaultConfig="editorConfig"
        :mode="mode"
        @onCreated="handleCreated"
      />
    </div>

    <!-- 未保存确认弹窗：关闭编辑器（返回按钮 / 安卓返回键 / 历史回退）时若正文有改动弹出 -->
    <el-dialog
      v-model="leaveDialogShow"
      title="未保存的更改"
      width="360px"
      align-center
      class="pn-leave-dialog"
      :close-on-click-modal="false"
      :close-on-press-escape="false"
      :show-close="false"
      @closed="onLeaveDialogClosed"
    >
      <div class="leave-dialog-text">当前笔记有未保存的内容，是否保存后退出？</div>
      <template #footer>
        <el-button @click="cancelLeave">取消</el-button>
        <el-button @click="discardAndLeave">不保存退出</el-button>
        <el-button type="primary" :loading="leaveSaving" @click="saveAndLeave">保存并退出</el-button>
      </template>
    </el-dialog>

    <!-- 视频全屏层：用独立 video 节点。
         不能直接把正文里的 video 改成 position:fixed——wangEditor 的
         contentEditable/overflow 父层在 Android WebView 上会让视频表面变黑，
         而且行内 !important 尺寸也无法被样式表覆盖。这里另起节点，退出时把
         进度同步回原视频。 -->
    <div
      v-if="videoFullscreen && fullscreenSrc"
      class="pn-video-fs-layer"
      @click.self="toggleVideoFullscreen"
    >
      <video
        ref="fullscreenVideoRef"
        class="pn-video-fs-player"
        :src="fullscreenSrc"
        playsinline
        preload="auto"
        @click.stop
        @timeupdate="syncVideoState"
        @loadedmetadata="syncVideoState"
        @durationchange="syncVideoState"
        @play="syncVideoState"
        @pause="syncVideoState"
        @ended="syncVideoState"
        @volumechange="syncVideoState"
      ></video>
    </div>

    <!-- 视频控制条：常见视频播放器样式，叠在画面底部。
         DOM 留在编辑器之外，避免被 wangEditor 重绘或写进正文 -->
    <div
      v-if="activeVideo"
      ref="videoBarRef"
      class="pn-video-bar"
      :class="{ 'pn-video-bar-hidden': videoBarHidden }"
      :style="videoBarStyle"
      @mousedown.stop
      @touchstart.stop
      @click.stop
    >
      <!-- 拖动进度时的整条视频缩略帧条：横铺整段时间，当前滑到的帧着重标注 -->
      <div
        v-if="filmstripOpen"
        class="pn-filmstrip"
        :style="filmstripStyle"
        aria-hidden="true"
      >
        <div class="pn-filmstrip-cells">
          <div
            v-for="(cell, i) in filmstripCells"
            :key="i"
            class="pn-filmstrip-cell"
            :class="{ 'pn-filmstrip-cell-on': i === filmstripActiveIndex }"
          >
            <img v-if="!filmstripUseVideoFallback && cell.src" :src="cell.src" alt="" />
            <video
              v-else-if="filmstripUseVideoFallback && filmstripSrc"
              :src="filmstripSrc"
              muted
              playsinline
              preload="auto"
              @loadedmetadata="seekFilmstripVideo($event, cell.time)"
            ></video>
            <span v-else class="pn-filmstrip-placeholder"></span>
          </div>
        </div>
        <div class="pn-filmstrip-cursor" :style="{ left: filmstripCursorLeft }">
          <span class="pn-filmstrip-time">{{ formatTime(videoCurrent) }}</span>
        </div>
      </div>
      <!-- 播放 / 暂停 -->
      <button
        class="pn-vc-btn pn-vc-primary"
        :aria-label="videoPlaying ? '暂停' : '播放'"
        @click="toggleVideoPlay"
      >
        <svg v-if="!videoPlaying" viewBox="0 0 24 24" aria-hidden="true"><path d="M8 5v14l11-7z" /></svg>
        <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="M6 5h4v14H6zm8 0h4v14h-4z" /></svg>
      </button>
      <!-- 时间 -->
      <span class="pn-vc-time">{{ formatTime(videoCurrent) }} / {{ formatTime(videoDuration) }}</span>
      <!-- 进度：--vc-fill 驱动「已播放段」着色（主题色），thumb 为同色圆点；拖动只更新显示，松手才 seek -->
      <input
        class="pn-vc-seek"
        type="range"
        min="0"
        max="1000"
        :value="videoProgress"
        :style="{ '--vc-fill': (videoProgress / 10) + '%' }"
        aria-label="播放进度"
        @input="onVideoSeek"
        @change="onVideoSeekEnd"
        @pointercancel="cancelVideoSeek"
      />
      <!-- 音量：只留一个喇叭图标，点击弹出面板调节音量（静音入口收进面板内） -->
      <div class="pn-vc-vol-wrap">
        <button
          class="pn-vc-vol-icon"
          :class="{ 'pn-vc-vol-active': volumeMenuOpen }"
          :aria-label="'音量 ' + displayVolume + '%，点击调节'"
          @click="toggleVolumeMenu"
        >
          <!-- 喇叭内部的声波随音量档位变化：静音=叉、低音量=1 弧、高音量=2 弧 -->
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M3 9v6h4l5 5V4L7 9H3z" />
            <path v-if="volumeIconLevel === 'off'" d="M16 9l5 5m0-5l-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
            <path v-else-if="volumeIconLevel === 'down'" d="M15.5 8.5a5 5 0 0 1 0 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
            <template v-else>
              <path d="M15 8.5a5 5 0 0 1 0 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              <path d="M18 5.5a9 9 0 0 1 0 13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
            </template>
          </svg>
        </button>
        <div v-if="volumeMenuOpen" class="pn-volume-menu" @click.stop>
          <div class="pn-volume-head">
            <span class="pn-volume-value">{{ displayVolume }}%</span>
            <!-- 静音开关：与「打开面板」的喇叭区分开，并用文字标明动作（不只靠颜色） -->
            <button
              class="pn-volume-mute"
              :class="{ 'pn-volume-mute-on': videoMuted || videoVolume === 0 }"
              :aria-label="videoMuted ? '取消静音' : '静音'"
              @click="toggleVideoMute"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 18a8 8 0 1 1 0-16 8 8 0 0 1 0 16z" />
                <path v-if="videoMuted || videoVolume === 0" d="M8 8l8 8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
                <path v-else d="M8.5 12h7M12 8.5v7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              </svg>
              <span>{{ (videoMuted || videoVolume === 0) ? '取消静音' : '静音' }}</span>
            </button>
          </div>
          <input
            class="pn-volume-slider"
            type="range"
            min="0"
            max="100"
            :value="displayVolume"
            :style="{ '--vc-fill': displayVolume + '%' }"
            aria-label="音量，{{ displayVolume }}%"
            @input="onVideoVolume"
          />
        </div>
      </div>
      <!-- 倍速：点击弹出竖排菜单（近黑底、选中项主题色高亮、文字居中） -->
      <div class="pn-vc-rate-wrap">
        <button
          class="pn-vc-btn pn-vc-rate"
          :class="{ 'pn-vc-rate-active': rateMenuOpen }"
          :aria-label="'播放倍速，当前 ' + formatRate(videoRate) + 'x'"
          @click="toggleRateMenu"
        >{{ formatRate(videoRate) }}x</button>
        <div v-if="rateMenuOpen" class="pn-rate-menu" @click.stop>
          <button
            v-for="r in videoRates"
            :key="r"
            class="pn-rate-item"
            :class="{ 'pn-rate-item-on': Math.abs(videoRate - r) < 0.001 }"
            @click="setVideoRate(r)"
          >{{ formatRate(r) }}x</button>
        </div>
      </div>
      <!-- 全屏 -->
      <button
        class="pn-vc-btn"
        :aria-label="videoFullscreen ? '退出全屏' : '全屏'"
        @click="toggleVideoFullscreen"
      >
        <svg v-if="!videoFullscreen" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9V4h5v2H6v3zm11-5h5v5h-2V6h-3zM4 15h2v3h3v2H4zm14 0h2v5h-5v-2h3z" /></svg>
        <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="M9 4v2H6v3H4V4zm11 0v5h-2V6h-3V4zM4 15h2v3h3v2H4zm14 0h2v5h-5v-2h3z" /></svg>
      </button>
    </div>

    <!-- 媒体右上角「⋯」菜单：点选图片/视频后出现，DOM 在编辑器外。
         菜单项顺序：查看大图(仅图片，视频全屏在控制条上) → 图片「更改大小」(展开档位) → 替换素材 → 删除素材 -->
    <div
      v-if="activeMedia && !imageViewer && !videoFullscreen"
      ref="mediaMenuRef"
      class="pn-media-more"
      :class="{ 'pn-media-more-hidden': mediaMenuHidden }"
      :style="mediaMenuStyle"
      @mousedown.stop
      @touchstart.stop
      @click.stop
    >
      <button
        class="pn-mm-btn"
        :aria-label="mediaMenuOpen ? '收起菜单' : '更多操作'"
        @click="toggleMediaMenu"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.8" /><circle cx="12" cy="12" r="1.8" /><circle cx="19" cy="12" r="1.8" /></svg>
      </button>
      <div
        v-if="mediaMenuOpen"
        ref="mediaPanelRef"
        class="pn-mm-panel"
        :style="mediaPanelStyle"
      >
        <!-- 视频全屏入口只在控制条上，视频的「⋯」菜单不再提供全屏播放 -->
        <button v-if="mediaKind !== 'video'" class="pn-mm-item" @click="mediaViewFullscreen">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 14H5v5h5v-2H7v-3zm-2-4h2V7h3V5H5v5zm12 7h-3v2h5v-5h-2v3zM14 5v2h3v3h2V5h-5z" /></svg>
          <span>查看大图</span>
        </button>
        <!-- 视频的宽高由 wangEditor 节点属性管理，style 改动会被规范化丢弃；不提供视频改大小入口 -->
        <template v-if="mediaKind !== 'video'">
          <button class="pn-mm-item" @click="toggleMediaResize">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 9h2V7H3v2zm0 4h2v-2H3v2zm0 4h2v-2H3v2zm4 0h2v-2H7v2zm0-8h2V7H7v2zm0 4h2v-2H7v2zm8-4h2V7h-2v2zm0 8h2v-2h-2v2zm0-4h2v-2h-2v2zm4-8v2h2V5h-2zm0 16h2v-2h-2v2zm0-12v2h2V9h-2zm0 8v2h2v-2h-2zM11 7v2h2V7h-2zm0 8v2h2v-2h-2zm0-4v2h2v-2h-2z" /></svg>
            <span>更改大小</span>
            <svg class="pn-mm-chevron" :class="{ 'pn-mm-chevron-open': mediaResizeOpen }" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6l6 6-6 6" /></svg>
          </button>
          <div v-if="mediaResizeOpen" class="pn-mm-resize">
            <button @click="mediaResize(0.6)">较小</button>
            <button @click="mediaResize(0.8)">中等</button>
            <button @click="mediaResize('fill')">铺满</button>
          </div>
        </template>
        <button class="pn-mm-item" @click="mediaReplace">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M17 3h-3.2L12 5.8 10.2 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zm0 16H7V5h2.6l1.2 2h2.4l1.2-2H17v14zm-5-3a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z" /></svg>
          <span>替换素材</span>
        </button>
        <button class="pn-mm-item pn-mm-danger" @click="mediaDelete">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 19a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z" /></svg>
          <span>删除素材</span>
        </button>
      </div>
      <!-- 隐藏的文件选择框：替换素材用 -->
      <input
        ref="mediaReplaceInput"
        type="file"
        :accept="mediaKind === 'video' ? 'video/*' : 'image/*'"
        class="pn-mm-file"
        @change="onMediaReplaceFile"
      />
    </div>

    <!-- 图片全屏查看：手势优先（双击缩放 / 双指缩放 / 拖动平移），只留关闭按钮 -->
    <div
      v-if="imageViewer"
      class="pn-image-viewer"
      @click.self="closeImageViewer"
      @mousedown.stop
      @touchstart.stop
    >
      <img
        :src="imageViewer.src"
        class="pn-image-viewer-img"
        :style="viewerStyle"
        draggable="false"
        @click.stop
        @dblclick.stop="onViewerDoubleClick"
        @wheel.prevent="onViewerWheel"
        @pointerdown="onViewerPointerDown"
        @pointermove="onViewerPointerMove"
        @pointerup="onViewerPointerUp"
        @pointercancel="onViewerPointerUp"
      />
      <button class="pn-viewer-close" aria-label="关闭查看" @click.stop="closeImageViewer">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z" /></svg>
      </button>
    </div>
  </div>
</template>

<script setup>
  // 全屏笔记编辑视图：选中文件后由 App 整屏渲染，覆盖原 app 的菜单栏与侧边导航
  import { watch, inject, ref, shallowRef, computed, nextTick, onMounted, onBeforeUnmount } from 'vue'
  import { Editor, Toolbar } from '@wangeditor/editor-for-vue'
  import { Check } from '@element-plus/icons-vue'
  import { ElMessage, ElMessageBox } from 'element-plus'
  import { useNotePage, vMarquee } from '../js/NotePage.js'
  import { invoke } from '@tauri-apps/api/core'
  import { selectedNote, backNote } from '../js/index.js'
  import { registerNoteCloseGuard, unregisterNoteCloseGuard } from '../js/noteGuard.js'
  import { updateNoteContentDb, loadNoteContent, cleanupNoteMedia, saveNoteMedia } from '../js/noteStore.js'
  import '../css/public/NoteEditor.css'

  const {
    editorRef,
    valueHtml,
    mode,
    toolbarConfig,
    editorConfig,
    handleCreated,
  } = useNotePage()

  // 统一聚焦守卫：打开笔记、setHtml 重建、点媒体后，Android WebView / Slate
  // 会短暂把焦点塞回 contentEditable，手机上表现为软键盘闪一下。
  // 守卫在 setup 阶段就注册（早于子编辑器挂载），保护窗内任何编辑器聚焦立即 blur；
  // 用户主动点正文时通常已过保护窗，不影响正常输入。
  let focusGuardUntil = 0
  function guardEditorFocus(ms = 400) {
    focusGuardUntil = Date.now() + ms
    const ae = document.activeElement
    if (ae && ae !== document.body && typeof ae.blur === 'function' &&
        ae.closest?.('[contenteditable="true"]')) ae.blur()
  }
  function onEditorFocusGuard(e) {
    if (Date.now() > focusGuardUntil) return
    const t = e.target
    if (t?.closest?.('[contenteditable="true"]') && typeof t.blur === 'function') t.blur()
  }
  document.addEventListener('focusin', onEditorFocusGuard, true)
  guardEditorFocus(600)

  // ---------- 图片 / 视频自定义操作 ----------
  // 不用浏览器原生 video controls：Android WebView 的原生控制条在内容区高度不足时
  // 会落到可视区外，而且点击事件还会被 wangEditor 的视频外层吞掉。
  // 这里在编辑器 DOM 之外渲染控制条，并让正文里的媒体只负责显示与手势缩放。
  const patchedMedia = new WeakSet()
  const primedFirstFrame = new WeakSet()
  const mediaPinch = new WeakMap()
  const activeVideo = shallowRef(null)
  const videoPlaying = ref(false)
  const videoMuted = ref(false)
  const videoCurrent = ref(0)
  const videoDuration = ref(0)
  // 拖动进度条期间：显示值由滑块驱动，屏蔽异步 timeupdate 回写，避免时间跳动。
  // 预览改为整条视频的缩略帧条：横铺 N 帧，当前滑到的帧高亮；主画面仍按 90ms 节流
  // 跟随 seek（完全不写画面会显得"内容不更新"，每次 input 都写又会让 Android 卡）。
  let seekDragging = false
  // 拖动期间先暂停，松手后只在「拖动前正在播放」时恢复；没播放就不自动播放。
  let resumeVideoAfterSeek = false
  let lastMainSeekAt = 0
  const MAIN_SEEK_INTERVAL = 90
  // 帧条覆盖整条视频；6 帧已能看清分布，比 8 帧少两次 seek，首拖更快。
  const FILMSTRIP_COUNT = 6
  const filmstripOpen = ref(false)
  const filmstripStyle = ref({ left: '0px', width: '0px' })
  const filmstripSrc = ref('')
  const filmstripFrames = ref([])
  const filmstripUseVideoFallback = ref(false)
  let filmstripToken = 0
  let filmstripActiveSrc = ''
  // 同一视频抽帧结果缓存：反复拖动不重复解码（按 src 区分不同笔记的媒体）
  const filmstripCache = new Map()
  // 已确认 asset 协议不给 canvas 跨域的视频：记住后直接走视频回退，不再每次拖都等 2s 超时。
  const filmstripFallbackCache = new Set()
  // 后台预热任务：src -> { token, promise }，切换视频时取消旧 token 并允许切回后重启。
  const filmstripWarmTasks = new Map()
  const videoVolume = ref(100)
  const volumeMenuOpen = ref(false)
  // 静音时界面显示 0%，但保留 videoVolume 原值供取消静音时恢复
  const displayVolume = computed(() => (videoMuted.value ? 0 : videoVolume.value))
  // 喇叭图标内部的声波档位：静音 / 低音量 / 高音量，一眼看出当前音量（不只靠颜色）
  const volumeIconLevel = computed(() => {
    if (videoMuted.value || videoVolume.value === 0) return 'off'
    if (videoVolume.value <= 50) return 'down'
    return 'up'
  })
  const videoRate = ref(1)
  const videoRates = [2, 1.5, 1.25, 1, 0.75, 0.5] // 倍速菜单选项（降序，与参考图一致）
  // toFixed(1) 会把 0.75 显示成 0.8，非整数倍速按原值显示
  const formatRate = (r) => (Number.isInteger(r) ? r.toFixed(1) : String(r))
  const rateMenuOpen = ref(false)
  const videoFullscreen = ref(false)
  const videoBarRef = ref(null)
  const videoBarStyle = ref({})
  const videoBarHidden = ref(false)
  const imageViewer = ref(null)
  const fullscreenVideoRef = ref(null)
  const fullscreenSrc = ref('')
  // 媒体右上角「⋯」菜单：点选图片/视频后出现，DOM 在编辑器外，按几何位置贴合。
  const activeMedia = shallowRef(null) // 当前选中的 img 或 video 元素
  const mediaKind = ref('') // 'img' | 'video'
  const mediaMenuOpen = ref(false)
  const mediaMenuStyle = ref({})
  const mediaMenuHidden = ref(false)
  const mediaMenuRef = ref(null)
  const mediaPanelRef = ref(null)
  const mediaPanelStyle = ref({})
  // 菜单项 2：图片「更改大小」——展开档位子面板；视频不提供该入口。
  const mediaResizeOpen = ref(false)
  // 控制条统一操作「当前真正用于播放的节点」：全屏时是全屏层里的独立 video，
  // 否则是正文里的 video。这样两套播放器共用一套控制逻辑。
  const playerVideo = computed(() => fullscreenVideoRef.value || activeVideo.value)
  const videoProgress = computed(() => {
    if (!videoDuration.value) return 0
    return Math.round((videoCurrent.value / videoDuration.value) * 1000)
  })
  // 缩略帧条：每格取视频等分时间点；当前格按滑块比例高亮，指针同步显示时间。
  const filmstripTimes = computed(() => {
    const d = Math.max(0, videoDuration.value)
    return Array.from({ length: FILMSTRIP_COUNT }, (_, i) => {
      if (i === 0) return Math.min(0.08, d)
      return Math.min(d * (i / (FILMSTRIP_COUNT - 1)), Math.max(0, d - 0.05))
    })
  })
  const filmstripCells = computed(() => filmstripTimes.value.map((time, i) => ({
    time,
    src: filmstripFrames.value[i] || '',
  })))
  const filmstripActiveIndex = computed(() => {
    if (!videoDuration.value) return 0
    const ratio = Math.max(0, Math.min(1, videoCurrent.value / videoDuration.value))
    return Math.round(ratio * (FILMSTRIP_COUNT - 1))
  })
  const filmstripCursorLeft = computed(() => `${Math.max(0, Math.min(100, videoProgress.value / 10))}%`)
  const viewerStyle = computed(() => {
    const v = imageViewer.value
    if (!v) return {}
    return {
      transform: `translate(${v.x}px, ${v.y}px) scale(${v.scale})`,
      // 手势过程中必须即时跟手：过渡动画只在松手后恢复
      transition: v.interacting ? 'none' : 'transform 180ms ease-out',
    }
  })

  const viewerPinch = {
    pointers: new Map(),
    startDistance: 0,
    startScale: 1,
    startCenterX: 0,
    startCenterY: 0,
    startX: 0,
    startY: 0,
    moved: false,
    tapX: 0,
    tapY: 0,
    lastTap: 0,
  }
  let lastViewerDouble = 0
  // 打开查看层后的一小段时间忽略手势：双击打开的那次点击后续事件会落到
  // 刚渲染出来的查看层图片上，若不加保护会被当成一次双击、打开就放大。
  let viewerGestureGuardUntil = 0

  function stopMediaEvent(e) {
    e.stopPropagation()
  }

  function pointerDistance(pointers) {
    const [a, b] = [...pointers.values()]
    return Math.hypot(a.x - b.x, a.y - b.y)
  }

  function mediaRatio(el) {
    if (el.tagName === 'VIDEO') {
      return el.videoWidth && el.videoHeight ? el.videoHeight / el.videoWidth : 9 / 16
    }
    return el.naturalWidth && el.naturalHeight ? el.naturalHeight / el.naturalWidth : 1
  }

  function setMediaWidth(el, width) {
    const w = Math.max(80, Math.min(Math.round(width), 6000))
    const h = Math.round(w * mediaRatio(el))
    el.style.setProperty('width', `${w}px`, 'important')
    el.style.setProperty('height', `${h}px`, 'important')
    el.style.setProperty('max-width', 'none', 'important')
    el.style.setProperty('max-height', 'none', 'important')
    // 视频缩放后控制条要重新贴合画面底部
    if (el.tagName === 'VIDEO') nextTick(updateVideoBarPos)
  }

  // 把控制条贴到当前视频的画面底部（DOM 在编辑器外，用几何位置对齐）。
  // 普通模式限制在正文区内，视频滚到工具栏附近时自动隐藏，避免盖住顶部功能框。
  function updateVideoBarPos() {
    const v = playerVideo.value
    if (!v || !v.isConnected) return
    const rect = v.getBoundingClientRect()
    if (!rect.width || !rect.height) return
    const barH = videoBarRef.value?.offsetHeight || 44
    let topLimit = 0
    let bottomLimit = window.innerHeight
    if (!videoFullscreen.value) {
      const body = document.querySelector('.note-editor .editor-body')
      const bodyRect = body?.getBoundingClientRect()
      if (bodyRect) {
        topLimit = bodyRect.top
        bottomLimit = bodyRect.bottom
      }
    }
    const visibleTop = Math.max(rect.top, topLimit)
    const visibleBottom = Math.min(rect.bottom, bottomLimit)
    videoBarHidden.value = visibleBottom - visibleTop < barH * 0.6
    if (videoBarHidden.value) return
    const width = Math.min(rect.width, window.innerWidth - 12)
    const left = Math.max(6, Math.min(rect.left, window.innerWidth - width - 6))
    // bottom 是「距视口底部」的距离：值越大越靠上。
    // 下限保证控制条不越过正文区底边，上限保证不越过正文区顶边。
    const desired = window.innerHeight - Math.min(rect.bottom, bottomLimit) + 6
    const minBottom = window.innerHeight - bottomLimit + 6
    const maxBottom = window.innerHeight - topLimit - barH - 6
    const bottom = Math.min(Math.max(desired, minBottom), Math.max(minBottom, maxBottom))
    videoBarStyle.value = {
      left: `${left}px`,
      width: `${width}px`,
      bottom: `${bottom}px`,
    }
  }

  function zoomMedia(el, delta) {
    if (!el) return
    const current = el.getBoundingClientRect().width || 400
    setMediaWidth(el, current * (1 + delta))
  }

  function attachMediaGestures(el) {
    if (patchedMedia.has(el)) return false
    patchedMedia.add(el)

    const state = { pointers: new Map(), startDistance: 0, startWidth: 0, suppressClick: false }
    mediaPinch.set(el, state)

    // 视频区域完全接管：不把点击/手势交给编辑器，避免点视频时触发输入。
    // 图片必须保留单击选中能力，所以这里不拦图片的 mousedown/click/touchstart。
    if (el.tagName === 'VIDEO') {
      ;['pointerdown', 'mousedown', 'touchstart', 'click', 'contextmenu'].forEach((type) => {
        el.addEventListener(type, stopMediaEvent)
      })
    }

    el.addEventListener('pointerdown', (e) => {
      if (el.tagName === 'VIDEO') e.stopPropagation()
      state.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY })
      if (state.pointers.size === 2) {
        state.startDistance = pointerDistance(state.pointers)
        state.startWidth = el.getBoundingClientRect().width
      }
    }, { passive: false })

    el.addEventListener('pointermove', (e) => {
      if (el.tagName === 'VIDEO') e.stopPropagation()
      if (!state.pointers.has(e.pointerId)) return
      state.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY })
      // 仅双指缩放时阻止默认行为；单指滑动照常滚动页面。
      if (state.pointers.size < 2 || !state.startDistance) return
      // 图片不提供双指改大小：正文图片的真实尺寸统一由「⋯」菜单改，
      // 双指缩放只在「查看大图」层（transform）里生效，不改正文、不写行内尺寸。
      if (el.tagName !== 'VIDEO') return
      e.preventDefault()
      setMediaWidth(el, state.startWidth * (pointerDistance(state.pointers) / state.startDistance))
      state.suppressClick = true
    }, { passive: false })

    const endPointer = (e) => {
      if (el.tagName === 'VIDEO') e.stopPropagation()
      state.pointers.delete(e.pointerId)
      if (state.pointers.size < 2) {
        state.startDistance = 0
        if (state.suppressClick) setTimeout(() => { state.suppressClick = false }, 300)
      }
    }
    el.addEventListener('pointerup', endPointer)
    el.addEventListener('pointercancel', endPointer)
    return true
  }

  function formatTime(seconds) {
    if (!Number.isFinite(seconds) || seconds < 0) return '0:00'
    const s = Math.floor(seconds)
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
  }

  function syncVideoState() {
    const v = playerVideo.value
    if (!v) return
    // 拖动进度条时 timeupdate 仍在发，但那是旧播放位置；此时以滑块为准，不回写。
    if (!seekDragging) videoCurrent.value = v.currentTime || 0
    videoDuration.value = Number.isFinite(v.duration) ? v.duration : 0
    videoPlaying.value = !v.paused
    videoMuted.value = v.muted
    videoVolume.value = Math.round((v.volume ?? 1) * 100)
    videoRate.value = v.playbackRate || 1
  }

  // ---------- 媒体右上角「⋯」菜单 ----------
  // 菜单放在编辑器 DOM 之外（与视频控制条同理），避免写进正文、避免 Android
  // WebView 点-contenteditable 弹软键盘。位置按选中媒体的真实矩形写入。
  function mediaViewportLimits() {
    const bodyRect = document.querySelector('.note-editor .editor-body')?.getBoundingClientRect()
    return {
      top: bodyRect?.top ?? 0,
      bottom: bodyRect?.bottom ?? window.innerHeight,
      right: window.innerWidth,
    }
  }

  function updateMediaMenuPos() {
    const el = activeMedia.value
    if (!el || !el.isConnected) {
      mediaMenuHidden.value = true
      return
    }
    const rect = el.getBoundingClientRect()
    if (!rect.width || !rect.height) {
      mediaMenuHidden.value = true
      return
    }
    const limits = mediaViewportLimits()
    // 媒体完全滚出正文可视区 → 隐藏，避免菜单飘在工具栏上
    if (rect.bottom <= limits.top + 2 || rect.top >= limits.bottom - 2) {
      mediaMenuHidden.value = true
      return
    }
    mediaMenuHidden.value = false
    // 只定位「⋯」按钮本身（36×32）；面板另行定位，避免展开后把按钮挤出视口
    const btnW = mediaMenuRef.value?.offsetWidth || 36
    const btnH = mediaMenuRef.value?.offsetHeight || 32
    const left = Math.max(6, Math.min(rect.right - btnW - 6, limits.right - btnW - 6))
    const top = Math.max(limits.top + 6, Math.min(rect.top + 6, limits.bottom - btnH - 6))
    mediaMenuStyle.value = { left: `${left}px`, top: `${top}px` }
    nextTick(updateMediaPanelPos)
  }

  // 面板是按钮的绝对定位子元素，展开/子项展开后都要重新夹在视口内。
  // 优先向下展开；下方不够且上方够就向上翻；都不够则限制高度并滚动。
  function updateMediaPanelPos() {
    const panel = mediaPanelRef.value
    const btn = mediaMenuRef.value
    if (!panel || !btn) return
    const btnRect = btn.getBoundingClientRect()
    const limits = mediaViewportLimits()
    const panelW = panel.offsetWidth || 150
    const maxH = Math.max(120, Math.floor(limits.bottom - limits.top - 12))
    // scrollHeight 拿到内容真实高度，避免上次限高后再次展开时按旧高度定位
    const naturalH = Math.max(panel.offsetHeight || 0, panel.scrollHeight || 0)
    const panelH = Math.min(naturalH, maxH)
    const left = Math.max(6, Math.min(btnRect.right - panelW, limits.right - panelW - 6))
    const below = btnRect.bottom + 6
    const above = btnRect.top - panelH - 6
    let top
    if (panelH <= limits.bottom - below - 6) top = below
    else if (above >= limits.top + 6) top = above
    else top = Math.max(limits.top + 6, Math.min(below, limits.bottom - panelH - 6))
    mediaPanelStyle.value = {
      left: `${left - btnRect.left}px`,
      top: `${top - btnRect.top}px`,
      maxHeight: `${maxH}px`,
      overflowY: panelH >= maxH ? 'auto' : 'visible',
    }
  }

  function toggleMediaMenu() {
    mediaMenuOpen.value = !mediaMenuOpen.value
    mediaResizeOpen.value = false
    nextTick(() => { updateMediaMenuPos(); updateMediaPanelPos() })
  }

  function toggleMediaResize() {
    mediaResizeOpen.value = !mediaResizeOpen.value
    nextTick(updateMediaPanelPos)
  }

  // 点选媒体：图片单击 / 视频点按时调用。与视频控制条、图片查看层互斥。
  function selectMedia(el, kind) {
    if (!el) return
    if (videoFullscreen.value) exitVideoFullscreen()
    if (imageViewer.value) closeImageViewer()
    activeMedia.value = el
    mediaKind.value = kind
    mediaMenuOpen.value = false
    mediaResizeOpen.value = false
    nextTick(updateMediaMenuPos)
  }

  function closeMediaMenu() {
    mediaMenuOpen.value = false
    // 「更改大小」子面板也属于媒体浮层。漏清这个标志会让 confirmLeave 每次都
    // 判定还有浮层、只关层并返回 false，桌面左上角和硬件返回键都会卡死。
    mediaResizeOpen.value = false
    activeMedia.value = null
    mediaKind.value = ''
    mediaMenuHidden.value = false
  }

  // 通过 getHtml → DOM 修改 → setHtml 改写媒体节点。
  // 为什么不用 Transforms.setNodes：wangEditor 对 image 节点的 style/src 会经
  // parseElemHtml 规范化还原，实测改不动；setHtml 是 loadContent 已在用的稳定 API。
  // 用「同类节点中的索引」把选中的 DOM 元素映射到 HTML 里的对应节点（支持多篇同图）。
  function editMediaInHtml(mutate) {
    const ed = editorRef.value
    const el = activeMedia.value
    if (!ed || !el || !el.isConnected) return false
    const isVideo = el.tagName === 'VIDEO'
    const selector = isVideo ? 'video' : 'img'
    try {
      // 先撤搜索高亮再取，避免把 <mark> 写进正文（与保存同口径）
      const restoreFind = beforeSaveFind()
      let cleanHtml
      try { cleanHtml = ed.getHtml() } finally { restoreFind() }
      const doc = new DOMParser().parseFromString(`<div>${cleanHtml}</div>`, 'text/html')
      const wrap = doc.querySelector('div')
      if (!wrap) return false
      const htmlNodes = [...wrap.querySelectorAll(selector)]
      const liveNodes = [...document.querySelectorAll(`.w-e-text-container ${selector}`)]
      const idx = Math.max(0, liveNodes.indexOf(el))
      const target = htmlNodes[idx]
      if (!target) return false
      if (mutate({ target, wrap, isVideo }) === false) return false
      try {
        // setHtml 是「清空 + 重建」，Slate 可能在重建后异步把焦点塞回 contentEditable，
        // 手机上会闪一下软键盘。这里不主动 focus：改完大小保持失焦，用户要点正文才输入。
        guardEditorFocus(600)
        ed.setHtml(wrap.innerHTML)
        guardEditorFocus(400)
      } catch (e) {
        // 个别 WebView/测试环境下 setHtml 会在内部抛一次错，但内容已写入 Slate；
        // loadContent 也用 setHtml 且实际工作正常，故此处吞掉、按成功处理。
        console.warn('setHtml 内部告警（内容已写入）', e)
      }
      return true
    } catch (e) {
      console.warn('改写媒体 HTML 失败', e)
      return false
    }
  }

  // 菜单项 1：查看大图 / 全屏
  function mediaViewFullscreen() {
    const el = activeMedia.value
    if (!el) return
    const kind = el.tagName === 'VIDEO' ? 'video' : 'img'
    closeMediaMenu()
    if (kind === 'video') {
      setActiveVideo(el)
      enterVideoFullscreen()
    } else {
      openImageViewer(el)
    }
  }

  // 菜单项 2：图片改大小——展开档位，点一下立即生效。
  // wangEditor 图片 parseElemHtml 读 style.width/height（getStyleValue 原样保留字符串），
  // 所以写 inline style；视频的更改大小已移除，只处理 img。
  //
  // 宽度必须写「相对正文区的百分比」而不是固定 px：
  // 旧版按当前正文宽算 px 写死，且写 maxWidth='none' 解除了 CSS 的 max-width:100% 保护，
  // 窗口一缩小图片就溢出正文、一放大又不跟着变大——这就是窗口变化后显示不兼容的根因。
  // 改成百分比后，图片随正文宽度自适应；档位语义也固定为「正文宽的 60% / 80% / 100%」，
  // 不再受上一次宽度影响（旧版连续点「较小」会越来越小）。
  function mediaResize(ratio) {
    const el = activeMedia.value
    if (!el || el.tagName === 'VIDEO' || !el.isConnected) return
    const width = ratio === 'fill' ? '100%' : `${Math.round(ratio * 100)}%`
    const ok = editMediaInHtml(({ target }) => {
      target.style.width = width
      target.style.height = 'auto'
      // 不写 maxWidth/maxHeight：保留 CSS 的 max-width:100% 防溢出；
      // 这两项 wangEditor 也不持久化，写了只会误导。旧值需清掉，避免历史数据里残留 none。
      target.style.removeProperty('max-width')
      target.style.removeProperty('max-height')
    })
    if (!ok) ElMessage.error('更改大小失败')
    closeMediaMenu()
    // setHtml 重建 DOM 后重新绑定手势 / 高度；保持失焦，不弹软键盘
    nextTick(() => { patchMediaElements(); updateMediaHeight() })
  }

  // 菜单项 3：替换素材——选新文件后上传，替换节点 src（旧文件保存后由孤儿清理处理）
  const mediaReplaceInput = ref(null)
  function mediaReplace() {
    if (!activeMedia.value) return
    mediaMenuOpen.value = false
    mediaReplaceInput.value?.click()
  }
  async function onMediaReplaceFile(e) {
    const file = e.target.files?.[0]
    e.target.value = ''
    if (!file) return
    const el = activeMedia.value
    if (!el || !el.isConnected) return
    const noteId = selectedNote.value?.id
    if (!noteId) { ElMessage.error('请先打开一篇笔记'); return }
    const isVideo = el.tagName === 'VIDEO'
    const kind = isVideo ? 'video' : 'img'
    const max = isVideo ? 50 * 1024 * 1024 : 10 * 1024 * 1024
    if (file.size > max) {
      ElMessage.error(isVideo ? '视频不能超过 50MB' : '图片不能超过 10MB')
      return
    }
    try {
      const url = await saveNoteMedia(noteId, kind, file)
      const ok = editMediaInHtml(({ target, isVideo: v }) => {
        if (v) {
          // 视频 src 在 <source> 上，也可能直接在 <video> 上
          const source = target.querySelector('source')
          if (source) source.setAttribute('src', url)
          else target.setAttribute('src', url)
        } else {
          target.setAttribute('src', url)
        }
      })
      if (!ok) { ElMessage.error('替换失败：无法定位素材'); return }
      ElMessage.success('已替换素材，记得保存笔记')
      closeMediaMenu()
      nextTick(() => { patchMediaElements(); updateMediaHeight() })
    } catch (err) {
      ElMessage.error('替换失败：' + (err?.message || err))
    }
  }

  // 菜单项 4：删除素材——删 Slate 节点（旧文件保存后由孤儿清理处理）
  async function mediaDelete() {
    const el = activeMedia.value
    if (!el || !el.isConnected) return
    const isVideo = el.tagName === 'VIDEO'
    try {
      await ElMessageBox.confirm(
        isVideo ? '确定删除这个视频吗？保存笔记后生效。' : '确定删除这张图片吗？保存笔记后生效。',
        '删除素材',
        { confirmButtonText: '删除', cancelButtonText: '取消', type: 'warning' }
      )
    } catch (e) {
      return // 用户取消
    }
    const ok = editMediaInHtml(({ target, wrap }) => {
      // 视频的外层是 div[data-w-e-type=video]，整块移除才干净
      const block = isVideo ? target.closest('[data-w-e-type="video"]') : null
      ;(block || target).remove()
    })
    if (!ok) { ElMessage.error('删除失败'); return }
    if (isVideo) closeVideoControls()
    closeMediaMenu()
    ElMessage.success('已删除，保存笔记后生效')
    nextTick(() => { patchMediaElements(); updateMediaHeight() })
  }

  function setActiveVideo(video) {
    if (mediaPinch.get(video)?.suppressClick) return
    // 触碰视频即收起软键盘：Android WebView 中软键盘跟随 contentEditable 焦点，
    // 控制条是编辑器外的自定义控件，不需要编辑器保持聚焦。
    const ae = document.activeElement
    if (ae && ae !== document.body && typeof ae.blur === 'function' &&
        ae.closest?.('[contenteditable="true"]')) ae.blur()
    if (videoFullscreen.value) exitVideoFullscreen()
    if (imageViewer.value) closeImageViewer()
    activeVideo.value = video
    // 视频点选同时浮出右上角「⋯」菜单
    activeMedia.value = video
    mediaKind.value = 'video'
    mediaMenuOpen.value = false
    syncVideoState()
    // 选中即后台抽帧：拖动时通常已缓存，不用现等整条视频的 seek。
    ensureFilmstrip(video.currentSrc || video.src)
    nextTick(() => { updateVideoBarPos(); updateMediaMenuPos() })
  }

  function toggleVideoPlay() {
    const v = playerVideo.value
    if (!v) return
    if (v.paused) v.play().catch(() => {})
    else v.pause()
  }

  // 缩略预览帧条与视频画面等宽：控制条本身已按视频宽度定位，
  // 这里抵消掉控制条左右 padding，让帧条横向铺满整个视频宽度
  // （此前是跟进度条等宽，进度条两侧有播放/倍速/音量按钮，比视频窄）。
  function updateFilmstripPos() {
    const bar = videoBarRef.value
    if (!bar) return
    const cs = getComputedStyle(bar)
    const padL = parseFloat(cs.paddingLeft) || 0
    const padR = parseFloat(cs.paddingRight) || 0
    filmstripStyle.value = {
      left: `${-padL}px`,
      width: `calc(100% + ${padL + padR}px)`,
    }
  }

  function waitMediaEvent(el, event, timeout = 4000) {
    return new Promise((resolve, reject) => {
      let done = false
      const timer = setTimeout(() => finish(false), timeout)
      function finish(ok) {
        if (done) return
        done = true
        clearTimeout(timer)
        el.removeEventListener(event, onEvent)
        el.removeEventListener('error', onError)
        ok ? resolve() : reject(new Error(`${event} failed`))
      }
      const onEvent = () => finish(true)
      const onError = () => finish(false)
      el.addEventListener(event, onEvent, { once: true })
      el.addEventListener('error', onError, { once: true })
    })
  }

  // 抽帧：一个临时 video 依次 seek 到各等分点，drawImage 到小 canvas 生成静态 JPEG。
  // Tauri asset 若不给 CORS，toDataURL 会抛 SecurityError，此时回退为多个静音视频节点。
  // 任务在「选中视频」时就后台启动；松手只收起 UI，不取消抽帧，下次拖动直接命中缓存。
  function ensureFilmstrip(src) {
    if (!src) return Promise.resolve(null)
    // 切换视频才取消上一个后台任务；同一个视频的拖动/全屏不打断预热。
    if (filmstripActiveSrc && filmstripActiveSrc !== src) filmstripToken++
    filmstripActiveSrc = src
    const cached = filmstripCache.get(src)
    if (cached && cached.length === FILMSTRIP_COUNT) {
      filmstripUseVideoFallback.value = filmstripFallbackCache.has(src)
      if (filmstripOpen.value && filmstripSrc.value === src) filmstripFrames.value = cached.slice()
      return Promise.resolve(cached)
    }
    const existing = filmstripWarmTasks.get(src)
    if (existing && existing.token === filmstripToken) return existing.promise
    const token = filmstripToken
    const task = (async () => {
      let probe = null
      try {
        probe = document.createElement('video')
        probe.crossOrigin = 'anonymous'
        probe.muted = true
        probe.playsInline = true
        probe.preload = 'auto'
        probe.src = src
        await waitMediaEvent(probe, 'loadedmetadata', 2000)
        if (token !== filmstripToken) return null
        const dur = Number.isFinite(probe.duration) && probe.duration > 0
          ? probe.duration
          : Math.max(0, videoDuration.value)
        const canvas = document.createElement('canvas')
        canvas.width = 160
        canvas.height = 90
        const ctx = canvas.getContext('2d')
        const frames = []
        for (let i = 0; i < FILMSTRIP_COUNT; i++) {
          if (token !== filmstripToken) return null
          const time = i === 0
            ? Math.min(0.08, dur)
            : Math.min(dur * (i / (FILMSTRIP_COUNT - 1)), Math.max(0, dur - 0.05))
          probe.currentTime = time
          await waitMediaEvent(probe, 'seeked', 2000)
          if (token !== filmstripToken) return null
          ctx.drawImage(probe, 0, 0, canvas.width, canvas.height)
          frames.push(canvas.toDataURL('image/jpeg', 0.6))
          // 预热过程中若用户已经拖动，逐格渐进显示，不用等全部抽完。
          if (filmstripOpen.value && filmstripSrc.value === src) filmstripFrames.value = frames.slice()
        }
        if (token !== filmstripToken) return null
        filmstripCache.set(src, frames.slice())
        if (filmstripOpen.value && filmstripSrc.value === src) filmstripFrames.value = frames.slice()
        return frames
      } catch (err) {
        if (token !== filmstripToken) return null
        filmstripFallbackCache.add(src)
        if (filmstripOpen.value && filmstripSrc.value === src) filmstripUseVideoFallback.value = true
        return null
      } finally {
        if (probe) {
          try { probe.pause(); probe.removeAttribute('src'); probe.load?.() } catch (e) { /* ignore */ }
        }
        if (filmstripWarmTasks.get(src)?.promise === task) filmstripWarmTasks.delete(src)
      }
    })()
    filmstripWarmTasks.set(src, { token, promise: task })
    return task
  }

  // 回退方案：asset 协议不开放 CORS 时，每格用独立静音视频只解一帧。
  function seekFilmstripVideo(e, time) {
    try { e.target.currentTime = time } catch (err) { /* 个别 WebView 不支持定位时忽略 */ }
  }

  function startFilmstrip(v, e) {
    const src = v.currentSrc || v.src || fullscreenSrc.value
    if (!src) return
    filmstripSrc.value = src
    filmstripOpen.value = true
    rateMenuOpen.value = false
    volumeMenuOpen.value = false
    const cached = filmstripCache.get(src)
    filmstripFrames.value = cached && cached.length === FILMSTRIP_COUNT
      ? cached.slice()
      : Array(FILMSTRIP_COUNT).fill('')
    filmstripUseVideoFallback.value = filmstripFallbackCache.has(src)
    updateFilmstripPos(e)
    ensureFilmstrip(src)
  }

  // 只收起 UI，不取消后台抽帧：预热结果留在缓存里，下次拖动立即可用。
  function closeFilmstrip() {
    filmstripOpen.value = false
    filmstripSrc.value = ''
    filmstripFrames.value = []
    filmstripUseVideoFallback.value = false
  }

  function onVideoSeek(e) {
    const v = playerVideo.value
    if (!v || !videoDuration.value) return
    const value = Number(e.target.value)
    const time = videoDuration.value * (value / 1000)
    // 时间文字 / 滑块 / 当前帧高亮每帧跟手；主画面按 90ms 节流 seek，兼顾"内容更新"和手机流畅。
    if (!filmstripOpen.value) {
      // 拖动开始时暂停并记录原状态：松手才恢复，避免边拖边播；原本暂停则一直不播。
      resumeVideoAfterSeek = !v.paused
      if (resumeVideoAfterSeek) v.pause()
      startFilmstrip(v, e)
    } else {
      updateFilmstripPos(e)
    }
    seekDragging = true
    videoCurrent.value = time
    const now = performance.now()
    if (now - lastMainSeekAt >= MAIN_SEEK_INTERVAL) {
      lastMainSeekAt = now
      try { v.currentTime = time } catch (err) { /* 个别 WebView seek 异常 */ }
    }
  }

  // 松手（change）：主视频精确 seek 到滑块位置，缩略帧条随即卸载。
  // 只在拖动前处于播放态时恢复播放；原本暂停就保持暂停。
  function onVideoSeekEnd(e) {
    const shouldResume = resumeVideoAfterSeek
    resumeVideoAfterSeek = false
    seekDragging = false
    lastMainSeekAt = 0
    closeFilmstrip()
    const v = playerVideo.value
    if (!v || !videoDuration.value) return
    const value = e?.target ? Number(e.target.value) : (videoCurrent.value / videoDuration.value) * 1000
    const target = videoDuration.value * (value / 1000)
    try { v.currentTime = target } catch (err) { /* 个别 WebView seek 异常 */ }
    videoCurrent.value = target
    if (shouldResume) v.play().catch(() => {})
  }

  // 触屏被系统/手势打断时也要收起帧条，并按原状态恢复播放，避免卡在暂停。
  function cancelVideoSeek() {
    if (!seekDragging) return
    const shouldResume = resumeVideoAfterSeek
    resumeVideoAfterSeek = false
    seekDragging = false
    lastMainSeekAt = 0
    closeFilmstrip()
    const v = playerVideo.value
    if (shouldResume && v) v.play().catch(() => {})
    syncVideoState()
  }

  function toggleVideoMute() {
    const v = playerVideo.value
    if (v) v.muted = !v.muted
  }

  function toggleVolumeMenu() {
    volumeMenuOpen.value = !volumeMenuOpen.value
    if (volumeMenuOpen.value) rateMenuOpen.value = false
  }

  function onVideoVolume(e) {
    const v = playerVideo.value
    if (!v) return
    const pct = Math.max(0, Math.min(100, Number(e.target.value)))
    v.volume = pct / 100
    v.muted = pct === 0
    videoVolume.value = pct
    videoMuted.value = v.muted
  }

  function toggleRateMenu() {
    rateMenuOpen.value = !rateMenuOpen.value
    if (rateMenuOpen.value) volumeMenuOpen.value = false
  }

  function setVideoRate(rate) {
    const v = playerVideo.value
    if (v) v.playbackRate = rate
    videoRate.value = rate
    rateMenuOpen.value = false
  }

  // 进入全屏：把当前进度/播放状态交给独立视频节点播放。
  // 正文里的 video 只暂停、不脱离 DOM，避免 wangEditor 检测到结构变化。
  let fullscreenResume = null

  function enterVideoFullscreen() {
    const v = activeVideo.value
    if (!v) return
    const resume = {
      time: v.currentTime || 0,
      playing: !v.paused,
      muted: v.muted,
      volume: v.volume,
      rate: v.playbackRate || 1,
    }
    fullscreenResume = resume
    fullscreenSrc.value = v.currentSrc || v.src
    ensureFilmstrip(fullscreenSrc.value)
    v.pause()
    videoFullscreen.value = true
    document.body.classList.add('pn-video-fullscreen-active')
    nextTick(() => {
      const fv = fullscreenVideoRef.value
      if (!fv || fullscreenResume !== resume) return
      try {
        fv.muted = resume.muted
        fv.volume = resume.volume
        fv.playbackRate = resume.rate
        if (resume.time > 0) fv.currentTime = resume.time
      } catch (e) { /* 个别格式不支持定位/倍速，忽略 */ }
      if (resume.playing) fv.play().catch(() => {})
      syncVideoState()
      updateVideoBarPos()
    })
  }

  function exitVideoFullscreen() {
    const fv = fullscreenVideoRef.value
    const v = activeVideo.value
    videoFullscreen.value = false
    fullscreenSrc.value = ''
    fullscreenResume = null
    document.body.classList.remove('pn-video-fullscreen-active')
    if (fv && v) {
      try {
        v.currentTime = fv.currentTime || 0
        v.muted = fv.muted
        v.volume = fv.volume
        v.playbackRate = fv.playbackRate || 1
        if (fv.paused) v.pause()
        else v.play().catch(() => {})
      } catch (e) { /* ignore */ }
    }
    nextTick(() => { syncVideoState(); updateVideoBarPos() })
  }

  function toggleVideoFullscreen() {
    if (videoFullscreen.value) exitVideoFullscreen()
    else enterVideoFullscreen()
  }

  function zoomVideo(delta) {
    // 全屏已经是最大画面，缩放会破坏全屏布局；非全屏才调整行内尺寸
    if (videoFullscreen.value) return
    zoomMedia(playerVideo.value, delta)
  }

  function closeVideoControls() {
    rateMenuOpen.value = false
    volumeMenuOpen.value = false
    // 拖动中直接关闭时清掉 seek 状态，避免 timeupdate 被持续屏蔽或帧条残留
    seekDragging = false
    resumeVideoAfterSeek = false
    lastMainSeekAt = 0
    closeFilmstrip()
    if (videoFullscreen.value) exitVideoFullscreen()
    activeVideo.value = null
    document.body.classList.remove('pn-video-fullscreen-active')
  }

  function openImageViewer(img) {
    if (mediaPinch.get(img)?.suppressClick) return
    if (imageViewer.value?.el === img) return
    closeVideoControls()
    // 查看层自身覆盖菜单，进来就清掉媒体选中态，避免退出查看层后还留一层
    // 「⋯」按钮，导致返回键要多按一次。
    closeMediaMenu()
    // 保护窗口：刚打开的 400ms 内忽略查看层的双击/指针手势，
    // 保证先以适应屏幕的 scale=1 展示，不被打开时的残余点击放大。
    viewerGestureGuardUntil = Date.now() + 400
    imageViewer.value = {
      el: img,
      src: img.currentSrc || img.src,
      scale: 1,
      x: 0,
      y: 0,
      interacting: false,
    }
    viewerPinch.pointers.clear()
    viewerPinch.startDistance = 0
    viewerPinch.moved = false
    viewerPinch.lastTap = 0
  }

  // 图片查看改为双击：单击仍交给 wangEditor 选中图片，不干扰正文编辑与滚动。
  // 桌面用 dblclick；触屏没有可靠的 dblclick，用两次 touchend 的时间/位移判断。
  const lastImageTap = { el: null, time: 0, x: 0, y: 0 }
  function onImageDoubleTap(img, e) {
    if (mediaPinch.get(img)?.suppressClick) return
    const point = e.changedTouches?.[0] || e
    const x = point?.clientX ?? 0
    const y = point?.clientY ?? 0
    const now = Date.now()
    if (
      lastImageTap.el === img &&
      now - lastImageTap.time < 350 &&
      Math.abs(x - lastImageTap.x) < 24 &&
      Math.abs(y - lastImageTap.y) < 24
    ) {
      lastImageTap.time = 0
      openImageViewer(img)
    } else {
      lastImageTap.el = img
      lastImageTap.time = now
      lastImageTap.x = x
      lastImageTap.y = y
    }
  }

  function clampViewerOffset() {
    const v = imageViewer.value
    if (!v) return
    // 放大后限制平移范围，避免图片被拖出可视区找不回来
    const maxX = Math.max(0, (window.innerWidth * (v.scale - 1)) / 2)
    const maxY = Math.max(0, (window.innerHeight * (v.scale - 1)) / 2)
    v.x = Math.max(-maxX, Math.min(maxX, v.x))
    v.y = Math.max(-maxY, Math.min(maxY, v.y))
  }

  function applyViewerScale(scale) {
    if (!imageViewer.value) return
    imageViewer.value.scale = Math.max(0.5, Math.min(scale, 8))
    clampViewerOffset()
  }

  function onViewerDoubleClick() {
    const v = imageViewer.value
    if (!v) return
    if (Date.now() < viewerGestureGuardUntil) return
    const now = Date.now()
    if (now - lastViewerDouble < 300) return // 触屏 dblclick 与手写 tap 去重
    lastViewerDouble = now
    if (v.scale > 1.05) {
      v.scale = 1
      v.x = 0
      v.y = 0
    } else {
      applyViewerScale(2.5)
    }
  }

  // 电脑端鼠标滚轮缩放：以指针位置为锚点，缩放时图片不会从光标下跑掉。
  // 图片在查看层里以视口中心为原点，transform 为 translate(x,y) scale(s)。
  function onViewerWheel(e) {
    const v = imageViewer.value
    if (!v) return
    e.preventDefault()
    const factor = Math.exp(-e.deltaY * 0.0015)
    const next = Math.max(0.5, Math.min(v.scale * factor, 8))
    if (next === v.scale) return
    // 指针相对视口中心的坐标
    const px = e.clientX - window.innerWidth / 2
    const py = e.clientY - window.innerHeight / 2
    const ratio = next / v.scale
    // 让指针下的图片点在缩放前后保持同一屏幕位置
    v.x = px - (px - v.x) * ratio
    v.y = py - (py - v.y) * ratio
    v.scale = next
    clampViewerOffset()
  }

  function closeImageViewer() {
    imageViewer.value = null
    viewerPinch.pointers.clear()
    viewerPinch.startDistance = 0
    viewerPinch.moved = false
  }

  function onViewerPointerDown(e) {
    const v = imageViewer.value
    if (!v) return
    if (Date.now() < viewerGestureGuardUntil) return
    // 手势中关掉 transform 过渡，松手再恢复，避免拖动有明显迟滞
    v.interacting = true
    try { e.currentTarget.setPointerCapture?.(e.pointerId) } catch (err) { /* ignore */ }
    viewerPinch.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY })
    viewerPinch.moved = false
    viewerPinch.tapX = e.clientX
    viewerPinch.tapY = e.clientY
    if (viewerPinch.pointers.size === 2) {
      const pts = [...viewerPinch.pointers.values()]
      viewerPinch.startDistance = pointerDistance(viewerPinch.pointers)
      viewerPinch.startScale = v.scale
      viewerPinch.startCenterX = (pts[0].x + pts[1].x) / 2
      viewerPinch.startCenterY = (pts[0].y + pts[1].y) / 2
      viewerPinch.startX = v.x
      viewerPinch.startY = v.y
    }
  }

  function onViewerPointerMove(e) {
    if (!viewerPinch.pointers.has(e.pointerId)) return
    const prev = viewerPinch.pointers.get(e.pointerId)
    viewerPinch.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY })
    const v = imageViewer.value
    if (!v) return
    if (
      Math.abs(e.clientX - viewerPinch.tapX) > 10 ||
      Math.abs(e.clientY - viewerPinch.tapY) > 10
    ) viewerPinch.moved = true
    if (viewerPinch.pointers.size >= 2) {
      if (!viewerPinch.startDistance) return
      e.preventDefault()
      const pts = [...viewerPinch.pointers.values()]
      const cx = (pts[0].x + pts[1].x) / 2
      const cy = (pts[0].y + pts[1].y) / 2
      applyViewerScale(viewerPinch.startScale * (pointerDistance(viewerPinch.pointers) / viewerPinch.startDistance))
      // 双指同时平移，缩放中心跟着手指走
      v.x = viewerPinch.startX + (cx - viewerPinch.startCenterX)
      v.y = viewerPinch.startY + (cy - viewerPinch.startCenterY)
      clampViewerOffset()
      return
    }
    // 单指拖动平移（放大后）
    if (v.scale > 1.05 && prev) {
      e.preventDefault()
      v.x += e.clientX - prev.x
      v.y += e.clientY - prev.y
      clampViewerOffset()
    }
  }

  function onViewerPointerUp(e) {
    const wasSingle = viewerPinch.pointers.size === 1
    viewerPinch.pointers.delete(e.pointerId)
    if (viewerPinch.pointers.size < 2) viewerPinch.startDistance = 0
    if (!viewerPinch.pointers.size && imageViewer.value) {
      imageViewer.value.interacting = false
    }
    try { e.currentTarget.releasePointerCapture?.(e.pointerId) } catch (err) { /* ignore */ }
    // 触屏双击：两次轻点（未拖动）视为双击，桌面由 dblclick 处理
    if (wasSingle && !viewerPinch.moved && e.pointerType === 'touch') {
      const now = Date.now()
      if (now - viewerPinch.lastTap < 320) {
        viewerPinch.lastTap = 0
        onViewerDoubleClick()
      } else {
        viewerPinch.lastTap = now
      }
    }
  }

  function patchMediaElements() {
    const root = document.querySelector('.note-editor')
    if (!root) return
    const container = root.querySelector('.w-e-text-container')
    // 触碰媒体时主动让编辑器失焦：Android WebView 会在 contentEditable 区域
    // touchstart 时把焦点给编辑器并弹软键盘，Slate 同步选区时还会异步 focus。
    // 与打开笔记 / setHtml 共用同一个全局聚焦守卫，避免重复监听。
    const blurEditorForMedia = () => guardEditorFocus(400)
    if (container && !container.dataset.pnMediaHandler) {
      container.dataset.pnMediaHandler = '1'
      // 视频（含 wangEditor 的外层容器空白区）在捕获阶段全部接管：
      // 既拦住 wangEditor 的悬浮菜单，也不让编辑器拿到焦点误触发输入。
      // Android WebView 在 contentEditable 区域 touchstart 时就会把焦点给编辑器，
      // 光 stopImmediatePropagation 不够，必须 preventDefault；同时手动转发滚动，
      // 保证在视频上单指滑动仍能正常滚动正文。
      // 匹配整个视频 void 节点：video、wangEditor 的 .w-e-textarea-video-container，
      // 以及最外层无 class 的 div[contenteditable=false]（其内部含 video）。
      // 之前只匹配前两者，点在 wrapper 空白/边缘会漏网并聚焦编辑器弹软键盘。
      const findVideoArea = (target) => {
        if (!target || typeof target.closest !== 'function') return null
        const direct = target.closest('video, .w-e-textarea-video-container')
        if (direct) return direct
        const wrapper = target.closest('[contenteditable="false"]')
        if (wrapper && wrapper.querySelector('video')) return wrapper
        return null
      }
      let videoTouchScroll = null
      const handleVideoPointer = (e) => {
        const area = findVideoArea(e.target)
        if (!area || !container.contains(area)) return
        const video = area.tagName === 'VIDEO' ? area : area.querySelector('video')
        if (!video) return
        e.stopImmediatePropagation()
        if (e.type === 'touchstart') {
          // 不 preventDefault：把滚动交给 WebView 原生处理，保留惯性与跟手度。
          // 之前 touchstart/touchmove 都 preventDefault + 手动写 scrollTop，
          // 逐帧同步没有惯性，在视频上滑就会又慢又涩。软键盘改由主动 blur 收起。
          blurEditorForMedia()
          videoTouchScroll = {
            x: e.touches[0]?.clientX ?? 0,
            y: e.touches[0]?.clientY ?? 0,
            moved: false,
            multi: e.touches.length >= 2,
          }
          return
        }
        if (e.type === 'touchmove') {
          if (e.touches.length >= 2) {
            // 双指交给缩放手势，此时阻止原生滚动
            e.preventDefault()
            if (videoTouchScroll) videoTouchScroll.moved = true
            return
          }
          // 单指：保留原生滚动，只记录位移用于区分「点击」和「滑动」
          if (videoTouchScroll && e.touches[0]) {
            const dx = e.touches[0].clientX - videoTouchScroll.x
            const dy = e.touches[0].clientY - videoTouchScroll.y
            if (Math.abs(dx) > 8 || Math.abs(dy) > 8) videoTouchScroll.moved = true
          }
          return
        }
        if (e.type === 'touchend') {
          const tapped = !!videoTouchScroll && !videoTouchScroll.moved &&
            !videoTouchScroll.multi && e.touches.length === 0
          videoTouchScroll = null
          if (tapped) setActiveVideo(video)
          return
        }
        if (e.type === 'pointerdown') {
          // 不 preventDefault：在部分 WebView 上会把原生滚动一起锁死
          blurEditorForMedia()
          return
        }
        if (e.type === 'mousedown') {
          e.preventDefault()
          return
        }
        if (e.type === 'click') setActiveVideo(video)
      }
      ;['pointerdown', 'mousedown', 'touchstart', 'touchmove', 'touchend', 'click'].forEach((type) => {
        container.addEventListener(type, handleVideoPointer, true)
      })
      // 图片：点选不自动聚焦编辑器（避免弹软键盘）。在捕获阶段 touchstart / pointerdown
      // 时主动 blur，且不 preventDefault —— 保留原生滚动与单击浮菜单、双击查看。
      const handleImagePointer = (e) => {
        const img = e.target.closest?.('img')
        if (!img || !container.contains(img)) return
        blurEditorForMedia()
      }
      ;['touchstart', 'pointerdown', 'mousedown'].forEach((type) => {
        container.addEventListener(type, handleImagePointer, true)
      })
      // 双击才打开全屏查看
      container.addEventListener('dblclick', (e) => {
        const img = e.target.closest?.('img')
        if (!img || !container.contains(img)) return
        e.stopImmediatePropagation()
        openImageViewer(img)
      }, true)
      // 点正文空白处收起「⋯」菜单（媒体自身的 click 会重新选中，故这里只处理非媒体）。
      container.addEventListener('click', (e) => {
        const onMedia = e.target.closest?.('img, video, .w-e-textarea-video-container')
        if (onMedia) return
        // 点正文空白：收起「⋯」菜单与倍速/音量浮层（浮层在编辑器外，点正文也应收起）
        rateMenuOpen.value = false
        volumeMenuOpen.value = false
        if (!activeMedia.value) return
        closeMediaMenu()
      }, true)
    }
    root.querySelectorAll('.w-e-text-container video').forEach((video) => {
      video.removeAttribute('controls')
      video.controls = false
      // Android WebView 默认只加载 metadata、不解码首帧，视频位置就是黑块。
      // 预加载并轻微 seek 一下，让首帧渲染出来当封面（不写任何属性进正文）。
      if (video.preload !== 'auto') video.preload = 'auto'
      video.setAttribute('playsinline', '')
      if (!primedFirstFrame.has(video)) {
        primedFirstFrame.add(video)
        video.addEventListener('loadeddata', () => {
          if (video.paused && (video.currentTime || 0) < 0.01 && (video.duration || 0) > 0.2) {
            try { video.currentTime = 0.08 } catch (e) { /* ignore */ }
          }
        }, { once: true })
      }
      if (!attachMediaGestures(video)) return
      video.addEventListener('click', () => setActiveVideo(video))
      ;['timeupdate', 'loadedmetadata', 'durationchange', 'play', 'pause', 'ended', 'volumechange']
        .forEach((type) => video.addEventListener(type, syncVideoState))
      // 元数据就绪后再补一次预热：点选时视频可能还没 loadedmetadata。
      video.addEventListener('loadedmetadata', () => {
        if (activeVideo.value === video) ensureFilmstrip(video.currentSrc || video.src)
      })
    })
    root.querySelectorAll('.w-e-text-container img').forEach((img) => {
      if (!attachMediaGestures(img)) return
      img.addEventListener('touchend', (e) => onImageDoubleTap(img, e), { passive: true })
      // 单击选中图片 → 浮出右上角「⋯」菜单。不阻止默认，保留 wangEditor 的选中能力。
      img.addEventListener('click', () => {
        if (mediaPinch.get(img)?.suppressClick) return
        if (imageViewer.value) return // 查看层里点图不触发正文菜单
        selectMedia(img, 'img')
      })
    })
  }

  let mediaHeightObserver = null
  function updateMediaHeight() {
    const root = document.querySelector('.note-editor')
    const body = root?.querySelector('.editor-body')
    if (!root || !body) return
    root.style.setProperty('--pn-media-max-height', `${Math.max(160, body.clientHeight - 16)}px`)
  }

  // 已保存内容的基线：loadContent 载入后、doSave 成功后更新。
  // 关闭时用「当前 html !== 基线」判断有无未保存改动——不依赖编辑器 change 事件，
  // 避免 setHtml / 搜索高亮引起的误判。
  let savedHtml = ''

  // 由 App 注入：保存前的查找处理，返回取完 html 后的恢复函数。
  // 正常（CSS Highlight）模式是空操作；降级 <mark> 模式会临时撤掉再重建。
  const beforeSaveFind = inject('pnBeforeSaveFind', () => () => {})

  // 取「干净」的编辑器 HTML：先撤掉搜索高亮再取，取完恢复（与保存口径一致）。
  function getCleanHtml() {
    const restoreFind = beforeSaveFind()
    try {
      const ed = editorRef.value
      return ed ? ed.getHtml() : valueHtml.value
    } finally {
      restoreFind()
    }
  }

  // 清空编辑器的撤销/重做历史。
  // wangEditor 的 setHtml 内部走 Slate clear + insertFragment，这些操作会进 history；
  // 若不清空，切换笔记 / 重开软件后点撤销会把上一篇笔记的内容撤出来、或撤到空文档，
  // 表现为「撤销/重做按钮出问题」。history 是编辑器公开对象，undos/redos 直接清空即可。
  function resetEditorHistory() {
    const ed = editorRef.value
    const h = ed && ed.history
    if (!h) return
    if (Array.isArray(h.undos)) h.undos.length = 0
    if (Array.isArray(h.redos)) h.redos.length = 0
  }

  // loadContent 会被 editorRef / selectedNote 两个 watch 同时触发，且内部有 await；
  // 用递增 token 保证只有最后一次调用真正写入，避免并发 setHtml 让历史栈清空时机错乱。
  let loadToken = 0

  // 将当前笔记已保存的内容载入编辑器（首次打开 / 切换笔记时调用）。
  // 不自动聚焦：打开笔记 / 切换笔记时 Android WebView 会因 contentEditable 聚焦弹出软键盘，
  // 遮挡正文；需要输入时用户主动点正文即可获得焦点。
  // 正文不随列表树加载，而是按 note_id 从后端按需读取，点开文件时才读。
  async function loadContent() {
    const ed = editorRef.value
    if (!ed) return
    // 载入前先开守卫：setHtml 重建 + Slate 异步选区会在手机上闪一下软键盘。
    guardEditorFocus(600)
    const token = ++loadToken
    const id = selectedNote.value && selectedNote.value.id
    let html = ''
    if (id) {
      try { html = await loadNoteContent(id) } catch (e) { html = '' }
    }
    if (token !== loadToken) return // 期间又触发了载入，丢弃这次过期结果
    ed.setHtml(html || '')
    guardEditorFocus(400)        // setHtml 之后 Slate 还会补一次 selection/focus
    resetEditorHistory()         // 载入内容产生的操作不进撤销历史，避免跨笔记串台
    savedHtml = getCleanHtml()   // 刚载入视为已保存状态
    // 不聚焦、不放光标：用户点开笔记时不再自动弹软键盘。
  }

  // 编辑器实例就绪后载入当前笔记内容
  watch(editorRef, (ed) => { if (ed) loadContent() })
  // 切换笔记（返回历史 / 打开另一篇）时重新载入内容
  watch(selectedNote, () => { if (editorRef.value) loadContent() })
  // 编辑器内容变化后（首次载入 / 插入新媒体 / 撤销重做）重新绑定交互与缩放
  watch(valueHtml, () => { nextTick(() => { patchMediaElements(); updateMediaHeight() }) }, { immediate: true })

  // 保存：把编辑器内容写回当前笔记对象，并持久化到文件（后端负责路径转换）
  async function doSave(silent = false) {
    if (!selectedNote.value) return
    const html = getCleanHtml()
    selectedNote.value.content = html
    await updateNoteContentDb(selectedNote.value.id, html)
    savedHtml = html
    if (!silent) ElMessage({ message: '已保存', type: 'success' })
  }

  async function onSave() {
    try {
      await doSave()
    } catch (e) {
      ElMessage.error('保存失败：' + (e?.message || e))
    }
  }

  // ---------- 关闭前确认（未保存提示） ----------
  const leaveDialogShow = ref(false)
  const leaveSaving = ref(false)
  let leaveResolve = null

  function isDirty() {
    if (!editorRef.value || !selectedNote.value) return false
    // 取 HTML 偶发异常时按「无改动」放行，避免返回按钮直接失效卡在编辑器里。
    try {
      return getCleanHtml() !== savedHtml
    } catch (e) {
      console.warn('读取正文失败，按无未保存改动处理', e)
      return false
    }
  }

  // 供返回按钮 / 安卓返回键 / popstate 共用的关闭守卫：dirty 时弹三选一，返回是否允许关闭。
  // 退出编辑器时清掉当前笔记里没有被正文引用的图片/视频。
  // 失败只告警，不阻断关闭；判定以磁盘上的 main.html 为准，与内存里是否撤回无关。
  async function cleanupOnLeave() {
    if (!selectedNote.value) return
    try {
      await cleanupNoteMedia(selectedNote.value.id)
    } catch (e) {
      console.warn('清理未引用媒体失败', e)
    }
  }

  // 所有媒体浮层统一一次收净。返回守卫和左上角返回都走这里，
  // 避免新增面板时漏清某个标志，导致 confirmLeave 永远判定「还有浮层」而卡住返回。
  function closeAllMediaLayers() {
    closeImageViewer()
    if (videoFullscreen.value) exitVideoFullscreen()
    closeVideoControls()
    closeMediaMenu()
  }

  // Android 返回键由 Tauri 事件与 WebView popstate 两条路径派发，关掉浮层后
  // 可能紧跟一次 popstate；用短窗口抑制它，避免「关浮层」变成「退出编辑器」。
  let layerCloseGuardUntil = 0
  function closeLayerAndGuard(fn) {
    fn()
    layerCloseGuardUntil = Date.now() + 600
    return false
  }

  async function confirmLeave() {
    if (Date.now() < layerCloseGuardUntil) return false
    // 查看层 / 全屏 / 控制条打开时，返回键只关掉这一层，不退出编辑器。
    // 返回 false 会让 App.vue 与 main.js 的返回路径止步，历史栈保持不变。
    if (imageViewer.value || videoFullscreen.value ||
        mediaMenuOpen.value || mediaResizeOpen.value || activeMedia.value ||
        activeVideo.value || rateMenuOpen.value || volumeMenuOpen.value) {
      // 一次返回把所有媒体浮层收净，绝不让某个残留标志把下一次返回也吃掉。
      return closeLayerAndGuard(closeAllMediaLayers)
    }
    if (!isDirty()) {
      // 没改动也走一次清理：兜住「上传了没保存 / 上次强杀残留」这类孤儿
      await cleanupOnLeave()
      return true
    }
    if (leaveResolve) return false // 弹窗已开着，拒绝重复触发
    leaveDialogShow.value = true
    return new Promise((resolve) => { leaveResolve = resolve })
  }

  async function finishLeave(allow) {
    leaveDialogShow.value = false
    // 只有真正放行时才清理；「取消」不动文件。
    // 保存并退出已先 doSave 写盘，这里读到的就是新正文；
    // 不保存退出读的是磁盘旧正文，未保存的删除不算数、引用还在就保留。
    if (allow) await cleanupOnLeave()
    const r = leaveResolve
    leaveResolve = null
    if (r) r(allow)
  }

  async function saveAndLeave() {
    if (leaveSaving.value) return
    leaveSaving.value = true
    try {
      await doSave()      // 成功后 savedHtml 已更新，后续 popstate 不会再弹
      await finishLeave(true)
    } catch (e) {
      ElMessage.error('保存失败：' + (e?.message || e)) // 保留弹窗，可重试或选不保存
    } finally {
      leaveSaving.value = false
    }
  }

  function discardAndLeave() {
    // 用户明确丢弃：把当前内容设为基线，避免 history.back 触发的 popstate 二次弹窗
    savedHtml = getCleanHtml()
    finishLeave(true)
  }

  function cancelLeave() {
    finishLeave(false)
  }

  // 弹窗被强制关闭（X / ESC 已禁用，兜底）按「取消」处理
  function onLeaveDialogClosed() {
    if (leaveResolve) finishLeave(false)
  }

  function updateMediaOverlays() {
    updateVideoBarPos()
    updateMediaMenuPos()
  }

  onMounted(() => {
    registerNoteCloseGuard(confirmLeave)
    // 正文滚动 / 窗口变化时让控制条与「⋯」菜单继续贴合媒体
    window.addEventListener('scroll', updateMediaOverlays, true)
    window.addEventListener('resize', updateMediaOverlays)
    nextTick(() => {
      patchMediaElements()
      updateMediaHeight()
      const root = document.querySelector('.note-editor')
      if (root && typeof ResizeObserver !== 'undefined') {
        mediaHeightObserver = new ResizeObserver(updateMediaHeight)
        mediaHeightObserver.observe(root)
      }
    })
  })
  onBeforeUnmount(() => {
    unregisterNoteCloseGuard(confirmLeave)
    window.removeEventListener('scroll', updateMediaOverlays, true)
    window.removeEventListener('resize', updateMediaOverlays)
    document.removeEventListener('focusin', onEditorFocusGuard, true)
    mediaHeightObserver?.disconnect()
    document.body.classList.remove('pn-video-fullscreen-active')
    fullscreenSrc.value = ''
    videoFullscreen.value = false
    // 弹窗还挂着却已被卸载（外部强制关闭编辑器）：按「取消」放行调用方，
    // 但不再回退历史——编辑器已经关了，多退一步会退到上一个界面甚至退出应用。
    if (leaveResolve) finishLeave(false)
  })

  // 左上角返回：明确退出编辑器。
  // 若我们为拦截返回键压入了历史记录，则回退该记录（触发 popstate → backNote），
  // 保证历史栈一致；否则（如未压入）直接关掉编辑视图。
  // 与硬件返回键不同：这里先清掉所有媒体浮层，不让守卫把这次点击消耗掉。
  async function back() {
    closeAllMediaLayers()
    layerCloseGuardUntil = 0
    let allow = false
    try {
      allow = await confirmLeave()
    } catch (e) {
      // 守卫异常（如 setHtml 后读取 HTML 偶发出错）不能让返回按钮失效；
      // 硬件返回键在 noteGuard 里已有同类兜底，这里必须显式补上。
      console.warn('关闭确认异常，按允许退出处理', e)
      if (leaveResolve) finishLeave(true)
      allow = true
    }
    if (!allow) return
    const st =
      typeof window !== 'undefined' && window.history ? window.history.state : null;
    if (st && st.pnEditor) {
      window.history.back();
    } else {
      backNote();
    }
  }
</script>
