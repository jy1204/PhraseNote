// 笔记编辑器「关闭前确认」守卫。
//
// 关闭编辑器统一走 WebView 历史栈：打开笔记时压一条 pnEditor 历史，
// 安卓返回键 / 编辑器返回按钮都回退这条历史，最终由 main.js 的 popstate
// 消费并关掉编辑器。popstate 里先过 requestCloseNote()，由 NoteEditor 注册的
// guard 决定当前笔记是否有未保存内容、是否需要弹窗三选一。
//
// 返回 true  = 允许继续关闭
// 返回 false = 用户点「取消」，关闭动作必须中止（main.js 会补回历史记录）

let closeGuard = null

/** NoteEditor 挂载时注册关闭确认函数（async () => boolean） */
export function registerNoteCloseGuard(fn) {
  closeGuard = fn
}

/** NoteEditor 卸载时注销（只清自己注册的那个，防止误清新实例） */
export function unregisterNoteCloseGuard(fn) {
  if (closeGuard === fn) closeGuard = null
}

/**
 * 请求关闭编辑器。没有 guard（编辑器没打开）时直接放行。
 * guard 抛异常也放行，避免弹窗异常把用户卡在编辑器里。
 */
export async function requestCloseNote() {
  if (!closeGuard) return true
  try {
    return await closeGuard()
  } catch (e) {
    console.warn('关闭笔记确认失败', e)
    return true
  }
}
