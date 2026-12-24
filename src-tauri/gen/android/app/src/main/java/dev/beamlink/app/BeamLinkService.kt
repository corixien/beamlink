package dev.beamlink.app

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/**
 * Vordergrunddienst: hält den Prozess (und damit den Rust-Kern mit laufenden
 * Übertragungen und der Verbindung zum PC) am Leben, wenn BeamLink im Hintergrund ist.
 */
class BeamLinkService : Service() {
  private var wakeLock: PowerManager.WakeLock? = null
  private var wifiLock: WifiManager.WifiLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onDestroy() {
    keepAwake(false)
    if (instance === this) instance = null
    super.onDestroy()
  }

  /** Während einer Sitzung darf der Bildschirm aus sein, ohne dass Übertragungen stocken. */
  @SuppressLint("WakelockTimeout")
  private fun keepAwake(on: Boolean) {
    if (on) {
      val wake = wakeLock ?: getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "beamlink:session")
        .apply { setReferenceCounted(false) }
      wakeLock = wake
      // Mit Ablaufzeit: bleibt nie hängen, wird bei jeder Statusmeldung erneuert.
      wake.acquire(WAKE_MILLIS)
      @Suppress("DEPRECATION")
      val wifi = wifiLock ?: (applicationContext.getSystemService(WIFI_SERVICE) as WifiManager)
        .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "beamlink:session")
        .apply { setReferenceCounted(false) }
      wifiLock = wifi
      wifi.acquire()
    } else {
      wakeLock?.takeIf { it.isHeld }?.release()
      wifiLock?.takeIf { it.isHeld }?.release()
    }
  }

  private fun buildNotification(text: String): Notification {
    val open = PendingIntent.getActivity(
      this, 0,
      Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE
    )
    return NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(R.drawable.ic_stat_beamlink)
      .setColor(0xFF2F7BFF.toInt())
      .setContentTitle("BeamLink")
      .setContentText(text)
      .setContentIntent(open)
      .setOngoing(true)
      .setSilent(true)
      .setOnlyAlertOnce(true)
      .setPriority(NotificationCompat.PRIORITY_LOW)
      .build()
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val manager = getSystemService(NotificationManager::class.java)
    if (Build.VERSION.SDK_INT >= 26) {
      manager.createNotificationChannel(
        NotificationChannel(CHANNEL, "BeamLink", NotificationManager.IMPORTANCE_LOW).apply {
          description = "Hält Verbindung und Übertragungen im Hintergrund aktiv"
          setShowBadge(false)
        }
      )
    }
    instance = this
    val notification = buildNotification("Übertragungen laufen auch im Hintergrund weiter.")
    val type = if (Build.VERSION.SDK_INT >= 29) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0
    ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, type)
    return START_NOT_STICKY
  }

  // Android 15 begrenzt dataSync-Dienste; dann sauber beenden.
  override fun onTimeout(startId: Int, fgsType: Int) {
    stopSelf()
  }

  companion object {
    private const val CHANNEL = "beamlink"
    private const val NOTIFICATION_ID = 1
    private const val WAKE_MILLIS = 10 * 60 * 1000L
    private var instance: BeamLinkService? = null

    fun setStatus(connected: Boolean, text: String) {
      val service = instance ?: return
      service.keepAwake(connected)
      service.getSystemService(NotificationManager::class.java)
        .notify(NOTIFICATION_ID, service.buildNotification(text))
    }
  }
}
