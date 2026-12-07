package com.jy.tauri_app

import android.app.Activity
import android.net.wifi.WifiManager
import android.os.Bundle
import android.util.Log
import androidx.activity.enableEdgeToEdge
import java.lang.ref.WeakReference

class MainActivity : TauriActivity() {
  private var multicastLock: WifiManager.MulticastLock? = null

  companion object {
    // 静态持有当前 Activity（弱引用，避免泄漏），供 Rust 经 JNI 调用 moveTaskToBack。
    private var currentActivity: WeakReference<Activity>? = null

    /**
     * 安卓返回键「退桌面」入口：由 Rust 经 JNI 调用。
     * 用 moveTaskToBack 把整个 task 切到后台，Activity 与 WebView 都保留不销毁。
     * 不用 finish/finishAffinity——那样会销毁 WebView，紧接着重新进入时
     * Chromium 的销毁与新实例初始化争抢 native mutex，触发 FORTIFY abort 闪退。
     */
    @JvmStatic
    fun moveToBack(): Boolean {
      val activity = currentActivity?.get() ?: return false
      return activity.moveTaskToBack(true)
    }

  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    currentActivity = WeakReference(this)
    holdMulticastLock()
  }

  /**
   * Android 默认在 Wi-Fi 驱动层丢弃所有组播帧（mDNS 使用 224.0.0.251:5353）。
   * 不持有 MulticastLock 时，mdns-sd 一个 mDNS 包都收不到，设备扫描永远为空。
   * 必须在发现服务开始前持有锁，并保持到应用退出。
   */
  private fun holdMulticastLock() {
    try {
      val wifi = applicationContext.getSystemService(WIFI_SERVICE) as WifiManager
      multicastLock = wifi.createMulticastLock("PhraseApp_mDNS").apply {
        setReferenceCounted(false)
        acquire()
      }
      Log.i("MainActivity", "MulticastLock 已持有，mDNS 组播接收已启用")
    } catch (e: Exception) {
      Log.w("MainActivity", "获取 MulticastLock 失败: ${e.message}")
    }
  }

  override fun onDestroy() {
    multicastLock?.let { lock ->
      if (lock.isHeld) lock.release()
    }
    multicastLock = null
    super.onDestroy()
  }
}
