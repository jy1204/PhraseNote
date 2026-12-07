import { onBeforeUnmount, ref, shallowRef } from 'vue'
import { ElMessage } from 'element-plus'
import { Editor, Toolbar } from '@wangeditor/editor-for-vue'
import { Boot, SlateEditor } from '@wangeditor/editor'
import '@wangeditor/editor/dist/css/style.css'
import { selectedNote } from './index.js'
import { saveNoteMedia } from './noteStore.js'

// ------------------------------------------------------------
// 富文本工具栏里的「搜索」按钮：唤起 App 的全局查找栏。
// exec 运行在 wangEditor 菜单实例内，拿不到 Vue 的 inject，所以用自定义事件通知 App；
// 事件名与 App.vue 的监听保持一致。
// ------------------------------------------------------------
const SEARCH_ICON_SVG =
  '<svg viewBox="0 0 1024 1024" xmlns="http://www.w3.org/2000/svg">' +
  '<path d="M420 30a390 390 0 1 1 0 780 390 390 0 1 1 0-780zm0 140a250 250 0 1 0 0 500 250 250 0 1 0 0-500zm180 530 100-100 290 290-100 100z"/>' +
  '</svg>'

class PnSearchMenu {
  constructor() {
    this.title = '搜索'
    this.iconSvg = SEARCH_ICON_SVG
    this.tag = 'button'
  }
  getValue() { return '' }
  isActive() { return false }
  isDisabled() { return false }
  exec() {
    window.dispatchEvent(new CustomEvent('pn-open-find'))
  }
}

Boot.registerMenu({ key: 'pnSearch', factory: () => new PnSearchMenu() })

// ============================================================
// v-marquee：跑马灯自动横向滚动指令（无缝循环版）
// DOM 结构要求：元素内放两份相同文本（.marquee-chunk），指令驱动 scrollLeft
// 滚到第一份结束时瞬间回卷一份宽度，视觉上无缝衔接、持续流动。
// 交互约定：
//   - 自动模式：RAF 匀速驱动 scrollLeft，滚过一份文本宽度即回卷，重复循环。
//   - 打断：手指/鼠标左键按住期间即可拖拽跟手（捕获指针，移出元素边界也不中断），
//     松开或浏览器接管手势后，延迟恢复自动循环。
//   - 点击 vs 滑动：位移超过阈值判为「滑动」——只滚动文本，并吞掉随后的 click
//     （不进入文件 / 不展开目录）；位移不足判为「点击」——click 照常冒泡，进入文件 / 展开目录。
// 用法：<span v-marquee><span class="marquee-chunk">文本</span>
//                            <span class="marquee-chunk" aria-hidden="true">文本</span></span>
// ============================================================

const SPEED = 40           // 自动滚动速度 px/s
const RESUME_DELAY = 1500  // 松手/失焦后延迟多久恢复自动滚动（ms）
const DRAG_THRESHOLD = 5   // 位移超过该像素才判定为“拖动”，否则视为点击

// 单份文本宽度：判断是否需要跑马灯（文本本身是否超出容器）
function getTextWidth(el) {
  const chunk = el.querySelector('.marquee-chunk')
  return chunk ? chunk.offsetWidth : 0
}

// 回卷周期 = 两份 chunk 起点间距（文本宽 + 间隙 margin），无缝循环用
function getCycleWidth(el) {
  const chunks = el.querySelectorAll('.marquee-chunk')
  if (chunks.length < 2) return 0
  return chunks[1].offsetLeft - chunks[0].offsetLeft
}

// 只有当单份文本超宽时才需要跑马灯；两份拼接后 scrollWidth 必然 > clientWidth，
// 所以不能用 scrollWidth 判断，要用单份宽度对比容器宽度
function needsMarquee(el) {
  return getTextWidth(el) > el.clientWidth + 1
}

// 拖动浏览文本时吞掉随后的 click：click 由 pointerdown→pointerup 同目标派生，
// 在 window 捕获阶段拦截一次并自毁，避免滑动结束误触发行点击（进入文件/展开目录）。
// 返回清理函数，供下一次 pointerdown / 组件卸载时取消残留拦截。
function suppressNextClick() {
  const swallow = (e) => {
    e.stopPropagation()
    e.preventDefault()
    cleanup()
  }
  const cleanup = () => {
    window.removeEventListener('click', swallow, true)
    clearTimeout(timer)
  }
  window.addEventListener('click', swallow, true)
  // click 与 pointerup 同任务或紧随其后的任务派发，都先于本宏任务；
  // 用 setTimeout(0) 兜底自毁，不会误吞下一次交互的 click
  const timer = setTimeout(cleanup, 0)
  return cleanup
}

function createMarqueeState(el) {
  const st = {
    running: false,
    paused: false,
    raf: null,
    lastTs: 0,
    resumeTimer: null,
    ro: null,
    dragging: false,
    moved: false,
    startX: 0,
    startScrollLeft: 0,
    cycleWidth: 0,
    cancelSuppressClick: null,
  }

  const stopRaf = () => { if (st.raf != null) { cancelAnimationFrame(st.raf); st.raf = null } }

  // 按需显示第二份文本（副本）：超宽才需要跑马灯，否则只显示一份，避免「名称 名称」重复
  function ensureActive() {
    const need = needsMarquee(el)
    if (need) {
      el.classList.add('marquee-active') // CSS 用它显示副本 .marquee-chunk + .marquee-chunk
      st.cycleWidth = getCycleWidth(el)
    } else {
      el.classList.remove('marquee-active')
      st.cycleWidth = 0
      el.scrollLeft = 0
    }
    return need
  }

  function tick(ts) {
    st.raf = null
    if (st.paused || st.dragging) return
    const cycle = st.cycleWidth
    if (!cycle) { st.running = false; return }
    if (st.lastTs === 0) st.lastTs = ts
    const dt = Math.min(ts - st.lastTs, 64)
    st.lastTs = ts

    // 无缝循环：滚过一个周期就回卷一个周期，视觉上持续流动无跳变
    let next = el.scrollLeft + (SPEED * dt) / 1000
    if (next >= cycle) next %= cycle
    el.scrollLeft = next
    schedule()
  }
  const schedule = () => { st.raf = requestAnimationFrame(tick) }

  function start() {
    if (st.running) return
    if (!ensureActive()) return
    st.running = true
    st.paused = false
    st.lastTs = 0
    el.scrollLeft = 0
    stopRaf()
    schedule()
  }
  function pause() { st.paused = true; stopRaf() }

  function resume() {
    st.paused = false
    st.dragging = false
    st.moved = false
    st.lastTs = 0
    if (ensureActive()) {
      // 归一化到一个周期内再继续流动：内容是双份重复的，取模后视觉位置不变，
      // 避免松手恢复时跳回起点
      const cycle = st.cycleWidth
      if (cycle > 0) el.scrollLeft = ((el.scrollLeft % cycle) + cycle) % cycle
      st.running = true
      stopRaf()
      schedule()
    } else {
      st.running = false
    }
  }

  function onPointerDown(e) {
    if (e.pointerType === 'mouse' && e.button !== 0) return
    if (!needsMarquee(el)) return // 短文本无需跑马灯，保留原生点击/选中
    // 若上一次拖动的 click 拦截还没自毁，先取消，避免误吞本次正常点击
    if (st.cancelSuppressClick) { st.cancelSuppressClick(); st.cancelSuppressClick = null }
    st.dragging = true
    st.moved = false
    st.startX = e.clientX
    st.startScrollLeft = el.scrollLeft
    pause()
    clearTimeout(st.resumeTimer)
    el.style.userSelect = 'none'
    el.style.webkitUserSelect = 'none'
    // 按住期间捕获指针：即使指针移出元素边界（窄文本很容易竖向漂出），
    // move/up 仍会连续送达本元素，拖拽跟手不会中断，松开前始终可控制滚动
    try { el.setPointerCapture(e.pointerId) } catch { /* 不支持则退化为 window 监听 */ }
  }
  // pointermove / pointerup / pointercancel 绑定 window：双重保险，拖出边界仍能跟手
  function onPointerMove(e) {
    if (!st.dragging) return
    const dx = e.clientX - st.startX
    if (Math.abs(dx) >= DRAG_THRESHOLD) st.moved = true
    if (!st.moved) return
    // 跟手滚动；无缝循环：位置对周期取模，拖到底不会卡住，可无限左右拖
    const cycle = st.cycleWidth
    let target = st.startScrollLeft - dx
    if (cycle > 0) target = ((target % cycle) + cycle) % cycle
    el.scrollLeft = target
  }
  function onPointerUp(e) {
    if (!st.dragging) return
    const wasMoved = st.moved
    st.dragging = false
    st.moved = false
    el.style.userSelect = ''
    el.style.webkitUserSelect = ''
    try { el.releasePointerCapture(e.pointerId) } catch { /* ignore */ }
    if (wasMoved) {
      // 点击 vs 滑动判定：位移超阈值 = 滑动 → 只滚动文本，吞掉随后的 click（不进入文件）
      st.cancelSuppressClick = suppressNextClick()
      st.resumeTimer = setTimeout(resume, RESUME_DELAY)
    } else if (st.running) {
      // 位移不足 = 点击 → 不拦截 click，照常进入文件/展开目录；自动滚动继续
      st.paused = false
      st.lastTs = 0
      stopRaf()
      schedule()
    }
  }
  function onWheel(e) {
    if (Math.abs(e.deltaX) < 1) return
    pause()
    clearTimeout(st.resumeTimer)
    st.resumeTimer = setTimeout(resume, RESUME_DELAY)
  }

  el.addEventListener('pointerdown', onPointerDown)
  el.addEventListener('wheel', onWheel, { passive: true })
  window.addEventListener('pointermove', onPointerMove)
  window.addEventListener('pointerup', onPointerUp)
  // 浏览器接管手势（如纵向滚动）时同上收尾，避免卡死在拖拽态
  window.addEventListener('pointercancel', onPointerUp)
  el.style.touchAction = 'pan-y'

  st.ro = new ResizeObserver(() => {
    if (ensureActive()) {
      if (!st.running && !st.paused && !st.dragging) start()
    } else {
      st.running = false
      stopRaf()
    }
  })
  st.ro.observe(el)

  st.start = start
  st.ensureActive = ensureActive
  st.cleanup = () => {
    stopRaf()
    clearTimeout(st.resumeTimer)
    if (st.cancelSuppressClick) { st.cancelSuppressClick(); st.cancelSuppressClick = null }
    st.ro.disconnect()
    el.removeEventListener('pointerdown', onPointerDown)
    el.removeEventListener('wheel', onWheel)
    window.removeEventListener('pointermove', onPointerMove)
    window.removeEventListener('pointerup', onPointerUp)
    window.removeEventListener('pointercancel', onPointerUp)
  }

  return st
}

export const vMarquee = {
  mounted(el) {
    const st = createMarqueeState(el)
    el.__marquee = st
    st.start()
  },
  updated(el) {
    const st = el.__marquee
    if (!st) return
    // 文本变化（重命名/筛选）后重新评估：超宽则（重）启动并显示副本，否则复位停止
    if (st.ensureActive && st.ensureActive()) {
      if (!st.running && !st.paused && !st.dragging) st.start()
    } else {
      st.running = false
    }
  },
  beforeUnmount(el) {
    const st = el.__marquee
    if (st) { st.cleanup(); delete el.__marquee }
  },
}

// NotePage 的逻辑（富文本编辑器 + 搜索框状态）抽到独立的组合式函数。
export function useNotePage() {
  // 编辑器实例，必须用 shallowRef
  const editorRef = shallowRef()

  // 内容 HTML
  const valueHtml = ref('')

  const toolbarConfig = {
    // 去掉工具栏里的「全屏」按钮（编辑器本身已是整屏，无需再放大）
    excludeKeys: ['fullScreen'],
    // 在工具栏末尾追加自定义「搜索」按钮（与菜单栏的全局搜索同一查找栏）
    insertKeys: { index: 100, keys: ['pnSearch'] },
  }
  // 图片/视频上传：落到当前笔记文件夹的 img/ 或 video/ 下（uuid 命名），
  // 后端返回 asset://localhost/... 应用内 URL，编辑器据此显示。
  // main.html 里只存相对路径（img/uuid.png），由后端在保存时还原，故正文与文件一起备份/互传。
  const MAX_IMAGE_SIZE = 10 * 1024 * 1024
  const MAX_VIDEO_SIZE = 50 * 1024 * 1024
  const editorConfig = {
    placeholder: '请输入内容...',
    // wangEditor 内核默认 autoFocus:true，首次渲染 textarea 时会自己 focus（弹软键盘），
    // 与应用层 loadContent 无关。关掉它：打开笔记不再自动聚焦，需要输入时用户点正文。
    autoFocus: false,
    // 图片/视频的操作全部由编辑页自己的「⋯」菜单接管：关掉 wangEditor 自带
    // 悬浮条，避免窄屏下按钮溢出视口；其余类型（文字/表格等）保留默认配置。
    hoverbarKeys: {
      ...(Boot.editorConfig?.hoverbarKeys || {}),
      image: { menuKeys: [] },
      video: { menuKeys: [] },
    },
    MENU_CONF: {
      uploadImage: {
        async customUpload(file, insertFn) {
          if (file.size > MAX_IMAGE_SIZE) { ElMessage.error('图片不能超过 10MB'); return }
          const noteId = selectedNote.value?.id
          if (!noteId) { ElMessage.error('请先打开一篇笔记再插入图片'); return }
          try {
            const url = await saveNoteMedia(noteId, 'img', file)
            insertFn(url, file.name, '')
          } catch (e) {
            ElMessage.error('图片保存失败：' + (e?.message || e))
          }
        },
      },
      uploadVideo: {
        async customUpload(file, insertFn) {
          if (file.size > MAX_VIDEO_SIZE) { ElMessage.error('视频不能超过 50MB'); return }
          const noteId = selectedNote.value?.id
          if (!noteId) { ElMessage.error('请先打开一篇笔记再插入视频'); return }
          try {
            const url = await saveNoteMedia(noteId, 'video', file)
            insertFn(url, '')
          } catch (e) {
            ElMessage.error('视频保存失败：' + (e?.message || e))
          }
        },
      },
    },
  }

  // handleCreated 里挂的文档级监听器，卸载时必须摘掉，避免切换笔记后残留
  let cleanupSelectHide = () => {}

  // 组件销毁时，也及时销毁编辑器
  onBeforeUnmount(() => {
    cleanupSelectHide()
    const editor = editorRef.value
    if (editor == null) return
    editor.destroy()
  })

  const handleCreated = (editor) => {
    editorRef.value = editor // 记录 editor 实例，重要！

    // 撤销粒度：wangEditor/Slate 默认按「相邻 offset」把连续 insert_text 合并成
    // 一个批次，于是快速输入 aa11 也会一次撤销全清。这里让每个文字增删操作
    // 都独立成批：临时腾空撤销栈，使 slate-history 把本次操作当作新批次，
    // 再把旧批次按原顺序放回、新批次压栈。这样逐字输入就逐字撤销，粘贴/输入法
    // 一次提交多个字符仍是一次撤销，符合常规文本编辑习惯。
    const rawApply = editor.apply.bind(editor)
    const HISTORY_LIMIT = 100
    const isTextOp = (op) => op && (op.type === 'insert_text' || op.type === 'remove_text')

    // 图片/视频是 Slate 的 void 节点，wangEditor 会在里面塞一个 data-slate-spacer
    // 零宽字符占位。点媒体时光标可能落进这个占位里，而 Slate 对 void 内部的
    // insert_text 是「直接吞掉」——既不显示，也不进 getHtml（删掉媒体文字就没了）。
    // 这里在选区进入 void 内部的瞬间把它挪到该媒体之后，打字就落在正常文本区。
    // 只处理折叠光标（拖选不动），避免影响媒体选中态。
    const redirectVoidSelection = (op) => {
      if (!op || op.type !== 'set_selection' || !op.newProperties) return op
      const { anchor, focus } = op.newProperties
      if (!anchor?.path || !focus?.path) return op
      if (JSON.stringify(anchor) !== JSON.stringify(focus)) return op
      for (let depth = anchor.path.length - 1; depth >= 1; depth--) {
        let node
        try { node = SlateEditor.node(editor, anchor.path.slice(0, depth))[0] } catch (e) { continue }
        if (node && SlateEditor.isVoid(editor, node)) {
          const voidPath = anchor.path.slice(0, depth)
          const at = SlateEditor.after(editor, voidPath) || SlateEditor.end(editor, [])
          if (at) return { ...op, newProperties: { anchor: at, focus: at } }
          break
        }
      }
      return op
    }

    editor.apply = (op) => {
      op = redirectVoidSelection(op)
      const history = editor.history
      const undos = history && history.undos
      if (!isTextOp(op) || !Array.isArray(undos)) return rawApply(op)

      const saved = undos.splice(0, undos.length)
      const result = rawApply(op)
      const fresh = undos.splice(0, undos.length)

      // 上一次若只留下了选区变化，并入本次文字批次，避免多出一步「只移动光标」的撤销。
      // rawApply 未产生新批次（如 undo/redo 回放中）时不要动历史栈。
      if (fresh.length) {
        while (
          saved.length &&
          saved[saved.length - 1].length &&
          saved[saved.length - 1].every((o) => o.type === 'set_selection')
        ) {
          fresh.unshift(...saved.pop())
        }
      }

      for (const batch of saved) undos.push(batch)
      for (const batch of fresh) undos.push(batch)
      while (undos.length > HISTORY_LIMIT) undos.shift()
      return result
    }

    // 工具栏可展开菜单（select 下拉：字体/行高等；dropPanel：颜色/表情等）：
    // 点一次展开、再点一次收起。wangEditor 的按钮 click 处理器都会先
    // hidePanelOrModal() 再 toggle，二次点击时 isShow 被提前置 false，面板随即
    // 又被重新展开；且 PanelAndModal.hide() 有 200ms 保护窗，刚展开就点第二次
    // 会被直接忽略。两种情况都导致「点第二次收不起」。
    // 这里在捕获阶段识别「面板已展开时的再次点击」，拦下 wangEditor 默认处理，
    // 跨过保护窗后统一 hidePanelOrModal，确保 toggle 生效。普通工具栏按钮没有
    // 面板，不影响原有行为。
    const onMenuToggleClick = (e) => {
      const target = e.target
      if (!target || typeof target.closest !== 'function') return
      const btn = target.closest('.w-e-bar-item button')
      if (!btn) return
      const barItem = btn.closest('.w-e-bar-item')
      if (!barItem) return
      const panels = barItem.querySelectorAll('.w-e-select-list, .w-e-drop-panel')
      let hasVisiblePanel = false
      for (const panel of panels) {
        if (getComputedStyle(panel).display !== 'none') {
          hasVisiblePanel = true
          break
        }
      }
      // 面板当前不可见 → 这次是「展开」，交给 wangEditor 默认处理
      if (!hasVisiblePanel) return
      // 面板当前可见 → 这次是「收起」，阻止默认处理，延时跨过 200ms 保护窗后收起
      e.preventDefault()
      e.stopImmediatePropagation()
      setTimeout(() => {
        if (editorRef.value === editor) editor.hidePanelOrModal()
      }, 220)
    }
    document.addEventListener('click', onMenuToggleClick, true)

    // 所有可展开面板（select 下拉 + dropPanel 弹出）点完选项后统一收起。
    // wangEditor 的下拉/弹出选项点击后只执行 menu.exec，不主动 hide；平时靠
    // editor.on('change') 顺带隐藏，但选「默认」、点当前颜色/表情等值往往不产生
    // 实际内容变化，且 PanelAndModal.hide 在面板显示不足 200ms 时会拒绝隐藏，
    // 于是面板卡住。这里捕获两类面板内的所有 li 选项点击，延时跨过 200ms
    // 保护窗后强制收起，保证所有功能选项行为一致。
    const onMenuOptionClick = (e) => {
      const target = e.target
      if (!target || typeof target.closest !== 'function') return
      if (!target.closest('.w-e-select-list li, .w-e-drop-panel li')) return
      setTimeout(() => {
        if (editorRef.value === editor) editor.hidePanelOrModal()
      }, 220)
    }
    document.addEventListener('click', onMenuOptionClick, true)
    cleanupSelectHide = () => {
      document.removeEventListener('click', onMenuToggleClick, true)
      document.removeEventListener('click', onMenuOptionClick, true)
      cleanupSelectHide = () => {}
    }
  }

  return {
    editorRef,
    valueHtml,
    mode: 'default', // 或 'simple'
    toolbarConfig,
    editorConfig,
    handleCreated,
  }
}
