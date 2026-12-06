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
      <!-- 进度 -->
      <input
        class="pn-vc-seek"
        type="range"
        min="0"
        max="1000"
        :value="videoProgress"
        aria-label="播放进度"
        @input="onVideoSeek"
      />
      <!-- 音量：图标点按静音，滑块调音量 -->
      <button
        class="pn-vc-btn pn-vc-vol-btn"
        :aria-label="videoMuted ? '取消静音' : '静音'"
        @click="toggleVideoMute"
      >
        <svg v-if="videoMuted || videoVolume === 0" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M3 9v6h4l5 5V4L7 9H3z" />
          <path d="M16 9l5 5m0-5l-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
        </svg>
        <svg v-else viewBox="0 0 24 24" aria-hidden="true">
          <path d="M3 9v6h4l5 5V4L7 9H3z" />
          <path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
        </svg>
      </button>
      <input
        class="pn-vc-volume"
        type="range"
        min="0"
        max="100"
        :value="videoVolume"
        aria-label="音量"
        @input="onVideoVolume"
      />
      <!-- 倍速 -->
      <button class="pn-vc-btn pn-vc-rate" aria-label="播放倍速" @click="cycleVideoRate">{{ videoRate }}x</button>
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
  import { ElMessage } from 'element-plus'
  import { useNotePage, vMarquee } from '../js/NotePage.js'
  import { selectedNote, backNote } from '../js/index.js'
  import { registerNoteCloseGuard, unregisterNoteCloseGuard } from '../js/noteGuard.js'
  import { updateNoteContentDb, loadNoteContent, cleanupNoteMedia } from '../js/noteStore.js'
  import '../css/public/NoteEditor.css'

  const {
    editorRef,
    valueHtml,
    mode,
    toolbarConfig,
    editorConfig,
    handleCreated,
  } = useNotePage()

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
  const videoVolume = ref(100)
  const videoRate = ref(1)
  const videoFullscreen = ref(false)
  const videoBarRef = ref(null)
  const videoBarStyle = ref({})
  const videoBarHidden = ref(false)
  const imageViewer = ref(null)
  const fullscreenVideoRef = ref(null)
  const fullscreenSrc = ref('')
  // 控制条统一操作「当前真正用于播放的节点」：全屏时是全屏层里的独立 video，
  // 否则是正文里的 video。这样两套播放器共用一套控制逻辑。
  const playerVideo = computed(() => fullscreenVideoRef.value || activeVideo.value)
  const videoProgress = computed(() => {
    if (!videoDuration.value) return 0
    return Math.round((videoCurrent.value / videoDuration.value) * 1000)
  })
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
    videoCurrent.value = v.currentTime || 0
    videoDuration.value = Number.isFinite(v.duration) ? v.duration : 0
    videoPlaying.value = !v.paused
    videoMuted.value = v.muted
    videoVolume.value = Math.round((v.volume ?? 1) * 100)
    videoRate.value = v.playbackRate || 1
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
    syncVideoState()
    nextTick(updateVideoBarPos)
  }

  function toggleVideoPlay() {
    const v = playerVideo.value
    if (!v) return
    if (v.paused) v.play().catch(() => {})
    else v.pause()
  }

  function onVideoSeek(e) {
    const v = playerVideo.value
    if (!v || !videoDuration.value) return
    v.currentTime = videoDuration.value * (Number(e.target.value) / 1000)
  }

  function toggleVideoMute() {
    const v = playerVideo.value
    if (v) v.muted = !v.muted
  }

  function onVideoVolume(e) {
    const v = playerVideo.value
    if (!v) return
    const volume = Math.max(0, Math.min(100, Number(e.target.value))) / 100
    v.volume = volume
    v.muted = volume === 0
    videoVolume.value = Math.round(volume * 100)
    videoMuted.value = v.muted
  }

  function cycleVideoRate() {
    const v = playerVideo.value
    if (!v) return
    const rates = [0.75, 1, 1.25, 1.5, 2]
    const index = rates.indexOf(v.playbackRate)
    const next = rates[(index + 1) % rates.length]
    v.playbackRate = next
    videoRate.value = next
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
    if (videoFullscreen.value) exitVideoFullscreen()
    activeVideo.value = null
    document.body.classList.remove('pn-video-fullscreen-active')
  }

  function openImageViewer(img) {
    if (mediaPinch.get(img)?.suppressClick) return
    if (imageViewer.value?.el === img) return
    closeVideoControls()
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
    if (container && !container.dataset.pnMediaHandler) {
      container.dataset.pnMediaHandler = '1'
      // 视频（含 wangEditor 的外层容器空白区）在捕获阶段全部接管：
      // 既拦住 wangEditor 的悬浮菜单，也不让编辑器拿到焦点误触发输入。
      // Android WebView 在 contentEditable 区域 touchstart 时就会把焦点给编辑器，
      // 光 stopImmediatePropagation 不够，必须 preventDefault；同时手动转发滚动，
      // 保证在视频上单指滑动仍能正常滚动正文。
      // 软键盘跟随 contentEditable 焦点：编辑器此前已聚焦时，仅 preventDefault
      // 阻止「新聚焦」不够，轻碰视频软键盘仍会保持弹出，所以触碰时主动 blur 收起。
      const blurEditorForMedia = () => {
        const ae = document.activeElement
        if (ae && ae !== document.body && typeof ae.blur === 'function' &&
            ae.closest?.('[contenteditable="true"]')) ae.blur()
      }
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
      // 图片：单击放行给 wangEditor 选中；只有双击才打开全屏查看。
      container.addEventListener('dblclick', (e) => {
        const img = e.target.closest?.('img')
        if (!img || !container.contains(img)) return
        e.stopImmediatePropagation()
        openImageViewer(img)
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
    })
    root.querySelectorAll('.w-e-text-container img').forEach((img) => {
      if (!attachMediaGestures(img)) return
      img.addEventListener('touchend', (e) => onImageDoubleTap(img, e), { passive: true })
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

  // 将当前笔记已保存的内容载入编辑器（首次打开 / 切换笔记时调用），并自动聚焦
  // 正文不随列表树加载，而是按 note_id 从后端按需读取，点开文件时才读。
  async function loadContent() {
    const ed = editorRef.value
    if (!ed) return
    const token = ++loadToken
    const id = selectedNote.value && selectedNote.value.id
    let html = ''
    if (id) {
      try { html = await loadNoteContent(id) } catch (e) { html = '' }
    }
    if (token !== loadToken) return // 期间又触发了载入，丢弃这次过期结果
    ed.setHtml(html || '')
    resetEditorHistory()         // 载入内容产生的操作不进撤销历史，避免跨笔记串台
    savedHtml = getCleanHtml()   // 刚载入视为已保存状态
    // 等浮层渲染到 DOM、编辑区可见后再聚焦（避免挂载瞬间聚焦失败）
    requestAnimationFrame(() => { if (token === loadToken) ed.focus() })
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
    return getCleanHtml() !== savedHtml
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
    if (imageViewer.value) return closeLayerAndGuard(closeImageViewer)
    if (videoFullscreen.value) return closeLayerAndGuard(exitVideoFullscreen)
    if (activeVideo.value) return closeLayerAndGuard(closeVideoControls)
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

  onMounted(() => {
    registerNoteCloseGuard(confirmLeave)
    // 正文滚动 / 窗口变化时让控制条继续贴合视频画面
    window.addEventListener('scroll', updateVideoBarPos, true)
    window.addEventListener('resize', updateVideoBarPos)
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
    window.removeEventListener('scroll', updateVideoBarPos, true)
    window.removeEventListener('resize', updateVideoBarPos)
    mediaHeightObserver?.disconnect()
    document.body.classList.remove('pn-video-fullscreen-active')
    fullscreenSrc.value = ''
    // 弹窗还挂着却已被卸载（外部强制关闭编辑器）：按「取消」放行调用方，
    // 但不再回退历史——编辑器已经关了，多退一步会退到上一个界面甚至退出应用。
    if (leaveResolve) finishLeave(false)
  })

  // 返回：与安卓硬件返回键走同一路径。
  // 若我们为拦截返回键压入了历史记录，则回退该记录（触发 popstate → backNote），
  // 保证历史栈一致；否则（如未压入）直接关掉编辑视图。
  async function back() {
    if (!(await confirmLeave())) return
    const st =
      typeof window !== 'undefined' && window.history ? window.history.state : null;
    if (st && st.pnEditor) {
      window.history.back();
    } else {
      backNote();
    }
  }
</script>
