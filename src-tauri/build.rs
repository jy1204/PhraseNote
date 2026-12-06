use std::fs;
use std::path::PathBuf;

fn main() {
    tauri_build::build();
    inject_android_video_range_patch();
    println!("cargo:rerun-if-changed=build.rs");
}

/// wry#1864：Android WebView 会对自定义协议返回的 206 响应再次应用 Range。
/// Tauri 的 RustWebViewClient.kt 是自动生成文件，android init/build 可能覆盖它，
/// 因此在每次 Rust 构建时幂等重新注入补丁，避免修复随重新生成而丢失。
fn inject_android_video_range_patch() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("gen/android/app/src/main/java/com/jy/tauri_app/generated/RustWebViewClient.kt");
    if !path.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", path.display());

    let source = fs::read_to_string(&path).expect("read RustWebViewClient.kt");
    let mut patched = source.clone();

    if !patched.contains("private class SkippedPrefixInputStream") {
        let anchor = "import androidx.webkit.WebViewAssetLoader\n";
        let injection = r#"import androidx.webkit.WebViewAssetLoader
import android.util.Log
import java.io.InputStream

/**
 * wry#1864 本地补丁：Android WebView 会对 shouldInterceptRequest 返回的 206 响应
 * 再次应用请求 Range，而 wry 返回的 body 已经是目标分片，导致视频第二段起字节错位。
 * 用「可跳过但读不到」的前缀抵消 WebView 的二次 skip。
 * 注意：本文件由 tauri android init 生成；src-tauri/build.rs 会在构建时重新注入。
 */
private class SkippedPrefixInputStream(
    prefixLength: Long,
    private val body: InputStream
) : InputStream() {
    private var prefixRemaining = prefixLength

    override fun available(): Int {
        val total = prefixRemaining + body.available()
        // Chromium 把 available() 当 int；返回 0 可绕过其 Range 边界校验（wry#1864）。
        return if (total > Int.MAX_VALUE) 0 else total.toInt()
    }

    override fun skip(n: Long): Long {
        if (n <= 0) return 0
        if (prefixRemaining > 0) {
            val skipped = minOf(n, prefixRemaining, Int.MAX_VALUE.toLong())
            prefixRemaining -= skipped
            return skipped
        }
        return body.skip(n)
    }

    override fun read(): Int = body.read()
    override fun read(b: ByteArray, off: Int, len: Int): Int = body.read(b, off, len)
    override fun close() = body.close()
}
"#;
        if let Some(pos) = patched.find(anchor) {
            patched.replace_range(pos..pos + anchor.len(), injection);
        }
    }

    if !patched.contains("private fun wrapRangeResponseIfNeeded") {
        let anchor = "    override fun shouldOverrideUrlLoading(";
        let injection = r#"    /**
     * 仅包装单段 206（bytes=N- 或 bytes=N-M，且 N>0）。
     * 0-、多段 Range、后缀 Range 和 200 均保持 wry 原响应。
     */
    private fun wrapRangeResponseIfNeeded(
        request: WebResourceRequest,
        response: WebResourceResponse?
    ): WebResourceResponse? {
        if (response == null || response.statusCode != 206) return response
        val range = request.requestHeaders["Range"] ?: return response
        val match = Regex("^bytes=(\\d+)-(\\d*)$").find(range) ?: return response
        val start = match.groupValues[1].toLongOrNull() ?: return response
        if (start <= 0) return response
        val headers = response.responseHeaders?.toMutableMap() ?: mutableMapOf()
        val contentRange = headers.entries.firstOrNull {
            it.key.equals("Content-Range", ignoreCase = true)
        }?.value
        // 以响应 Content-Range 为准，避免请求 Range 与响应分片不一致时加错前缀。
        val responseStart = contentRange
            ?.let { Regex("^bytes\\s+(\\d+)-", RegexOption.IGNORE_CASE).find(it) }
            ?.groupValues?.get(1)?.toLongOrNull()
        if (responseStart == null || responseStart <= 0) return response
        val body = response.data ?: return response
        return try {
            Log.d("VideoRangePatch", "wrap 206 $range -> $contentRange, body=${body.available()}")
            WebResourceResponse(
                response.mimeType,
                response.encoding,
                response.statusCode,
                response.reasonPhrase,
                headers,
                SkippedPrefixInputStream(responseStart, body)
            )
        } catch (e: Exception) {
            Log.w("VideoRangePatch", "wrap failed; use original response", e)
            response
        }
    }

"#;
        if let Some(pos) = patched.find(anchor) {
            patched.insert_str(pos, injection);
        }
    }

    if !patched.contains("return wrapRangeResponseIfNeeded(request, response)") {
        let anchor = "            interceptedState[request.url.toString()] = response != null\n            return response";
        if let Some(pos) = patched.find(anchor) {
            let replacement = anchor.replace("return response", "return wrapRangeResponseIfNeeded(request, response)");
            patched.replace_range(pos..pos + anchor.len(), &replacement);
        }
    }

    if patched != source {
        fs::write(&path, patched).expect("write RustWebViewClient.kt patch");
        println!("cargo:warning=Android video Range patch (wry#1864) injected");
    }
}
