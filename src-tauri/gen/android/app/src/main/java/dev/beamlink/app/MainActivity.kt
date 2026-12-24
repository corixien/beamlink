package dev.beamlink.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.annotation.RequiresApi
import androidx.core.view.WindowCompat
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * BeamLink-Hauptaktivität.
 *
 * Brücke zur Web-Oberfläche (`window.BeamLinkAndroid`):
 * - `pickFiles()` öffnet die Systemauswahl (mehrere Dateien).
 * - `ready()` meldet, dass die Oberfläche Dateien annehmen kann.
 *
 * Ausgewählte oder über das Teilen-Menü empfangene Dateien gehen als abgelöste
 * Dateideskriptoren mit Name und Größe an `window.__beamlinkFiles([...])`; Rust liest
 * sie direkt (keine Kopie). Geteilter Text geht an `window.__beamlinkText(text)`.
 */
class MainActivity : TauriActivity() {
  private var webView: WebView? = null
  private var jsReady = false
  private val pendingFiles = JSONArray()
  private val pendingTexts = mutableListOf<String>()

  override fun onCreate(savedInstanceState: Bundle?) {
    // Schwarzer Hintergrund: helle Symbole, bis die Oberfläche etwas anderes meldet.
    val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
    enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
    saveDeviceName()
    super.onCreate(savedInstanceState)
    startTransferService()
    handleIntent(intent)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    handleIntent(intent)
  }

  override fun onDestroy() {
    if (isFinishing) {
      stopService(Intent(this, BeamLinkService::class.java))
    }
    super.onDestroy()
  }

  @SuppressLint("SetJavaScriptEnabled", "JavascriptInterface")
  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
    webView.addJavascriptInterface(Bridge(), "BeamLinkAndroid")
  }

  inner class Bridge {
    @JavascriptInterface
    fun pickFiles() {
      runOnUiThread {
        val pick = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
          addCategory(Intent.CATEGORY_OPENABLE)
          type = "*/*"
          putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        launchActivityForResult(pick) { result ->
          if (result?.resultCode != Activity.RESULT_OK) return@launchActivityForResult
          val data = result.data ?: return@launchActivityForResult
          val uris = mutableListOf<Uri>()
          data.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) uris.add(clip.getItemAt(i).uri)
          }
          if (uris.isEmpty()) data.data?.let { uris.add(it) }
          deliverUris(uris)
        }
      }
    }

    @JavascriptInterface
    fun setStatus(connected: Boolean, text: String) {
      runOnUiThread { BeamLinkService.setStatus(connected, text) }
    }

    @JavascriptInterface
    fun pickFolder() {
      runOnUiThread { chooseFolder() }
    }

    @JavascriptInterface
    fun setDarkBars(dark: Boolean) {
      runOnUiThread {
        WindowCompat.getInsetsController(window, window.decorView).apply {
          isAppearanceLightStatusBars = !dark
          isAppearanceLightNavigationBars = !dark
        }
      }
    }

    @JavascriptInterface
    fun ready() {
      runOnUiThread {
        jsReady = true
        flush()
      }
    }
  }

  /** Speicherort wählen. Rust schreibt direkt in Dateien, braucht also einen echten Pfad. */
  private fun chooseFolder() {
    launchActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)) { result ->
      if (result?.resultCode != Activity.RESULT_OK) return@launchActivityForResult
      val uri = result.data?.data ?: return@launchActivityForResult
      val path = treeToPath(uri)
      when {
        path == null -> deliverFolder(null, "unsupported")
        !needsAllFilesAccess(path) -> deliverFolder(path, null)
        Build.VERSION.SDK_INT < 30 -> deliverFolder(null, "unsupported")
        Environment.isExternalStorageManager() -> deliverFolder(path, null)
        else -> requestAllFilesAccess(path)
      }
    }
  }

  private fun treeToPath(uri: Uri): String? {
    if (uri.authority != "com.android.externalstorage.documents") return null
    val parts = DocumentsContract.getTreeDocumentId(uri).split(':', limit = 2)
    val base = when (parts[0]) {
      "primary" -> Environment.getExternalStorageDirectory().path
      "home" -> Environment.getExternalStorageDirectory().path + "/Documents"
      else -> "/storage/" + parts[0]
    }
    val rest = parts.getOrElse(1) { "" }
    return if (rest.isEmpty()) base else "$base/$rest"
  }

  // In Download und Documents darf jede App eigene Dateien anlegen, sonst braucht es die Freigabe.
  private fun needsAllFilesAccess(path: String): Boolean {
    val root = Environment.getExternalStorageDirectory().path
    return listOf("$root/Download", "$root/Documents").none { path == it || path.startsWith("$it/") }
  }

  @RequiresApi(30)
  private fun requestAllFilesAccess(path: String) {
    val settings = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:$packageName"))
    launchActivityForResult(settings) { _ ->
      if (Environment.isExternalStorageManager()) deliverFolder(path, null) else deliverFolder(null, "denied")
    }
  }

  private fun deliverFolder(path: String?, error: String?) {
    val js = { v: String? -> if (v == null) "null" else JSONObject.quote(v) }
    webView?.evaluateJavascript("window.__beamlinkFolder && window.__beamlinkFolder(${js(path)}, ${js(error)})", null)
  }

  /** Gerätename aus den Einstellungen; Rust liest ihn aus dem Datenordner. */
  private fun saveDeviceName() {
    try {
      val name = Settings.Global.getString(contentResolver, "device_name") ?: return
      File(applicationInfo.dataDir, "device_name").writeText(name)
    } catch (e: Exception) {
      android.util.Log.w("BeamLink", "Gerätename nicht lesbar", e)
    }
  }

  private fun handleIntent(intent: Intent?) {
    intent ?: return
    when (intent.action) {
      Intent.ACTION_SEND -> {
        val uri = streamExtra(intent)
        if (uri != null) {
          deliverUris(listOf(uri))
        } else {
          intent.getStringExtra(Intent.EXTRA_TEXT)?.let { deliverText(it) }
        }
      }
      Intent.ACTION_SEND_MULTIPLE -> deliverUris(streamListExtra(intent))
    }
    // Nicht beim nächsten Neuaufbau erneut verarbeiten.
    intent.action = Intent.ACTION_MAIN
  }

  @Suppress("DEPRECATION")
  private fun streamExtra(intent: Intent): Uri? =
    if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
    else intent.getParcelableExtra(Intent.EXTRA_STREAM)

  @Suppress("DEPRECATION")
  private fun streamListExtra(intent: Intent): List<Uri> =
    (if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
    else intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)) ?: emptyList()

  private fun deliverUris(uris: List<Uri>) {
    for (uri in uris) {
      try {
        var name = uri.lastPathSegment ?: "Datei"
        var size = 0L
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
          if (c.moveToFirst()) {
            val n = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            val s = c.getColumnIndex(OpenableColumns.SIZE)
            if (n >= 0 && !c.isNull(n)) name = c.getString(n)
            if (s >= 0 && !c.isNull(s)) size = c.getLong(s)
          }
        }
        val pfd = contentResolver.openFileDescriptor(uri, "r") ?: continue
        if (size <= 0) size = pfd.statSize.coerceAtLeast(0)
        val fd = pfd.detachFd()
        pendingFiles.put(JSONObject().put("fd", fd).put("size", size).put("name", name.replace(':', '_')))
      } catch (e: Exception) {
        android.util.Log.w("BeamLink", "Datei nicht lesbar: $uri", e)
      }
    }
    flush()
  }

  private fun deliverText(text: String) {
    pendingTexts.add(text)
    flush()
  }

  private fun flush() {
    val view = webView ?: return
    if (!jsReady) return
    if (pendingFiles.length() > 0) {
      val json = pendingFiles.toString()
      while (pendingFiles.length() > 0) pendingFiles.remove(0)
      view.evaluateJavascript("window.__beamlinkFiles && window.__beamlinkFiles($json)", null)
    }
    for (text in pendingTexts) {
      view.evaluateJavascript("window.__beamlinkText && window.__beamlinkText(${JSONObject.quote(text)})", null)
    }
    pendingTexts.clear()
  }

  private fun startTransferService() {
    val start = {
      ContextCompat.startForegroundService(this, Intent(this, BeamLinkService::class.java))
    }
    if (Build.VERSION.SDK_INT >= 33 &&
      ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED
    ) {
      // Der Dienst läuft auch ohne Benachrichtigungsrecht, nur ohne sichtbare Meldung.
      requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS)) { start() }
    } else {
      start()
    }
  }
}
