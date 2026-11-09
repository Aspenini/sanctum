package dev.sanctum.app

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.os.Process

/**
 * Runs one HolyC program in its own process (`android:process=":runner"`).
 *
 * The compatibility runtime keeps process-wide state and HolyC code is
 * unchecked native code, so each program gets a fresh process: a crash or a
 * program that ignores Stop cannot take the app down, and stopping the service
 * kills the process outright. The program talks to the app over the same
 * authenticated localhost protocol the desktop child process uses.
 */
class RunnerService : Service() {
    companion object {
        init {
            System.loadLibrary("sanctum_android")
        }

        const val EXTRA_ENTRY = "entry"
        const val EXTRA_ADDRESS = "address"
        const val EXTRA_TOKEN = "token"
        const val EXTRA_TEMPLEOS_ROOT = "templeos_root"
        const val EXTRA_DATA_ROOT = "data_root"
    }

    private external fun nativeRunSession(
        entry: String,
        address: String,
        token: String,
        templeosRoot: String?,
        dataRoot: String,
    ): Boolean

    @Volatile
    private var started = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // One program per process: a second start (for example a redelivered
        // intent) is ignored rather than sharing this runtime.
        if (intent == null || started) return START_NOT_STICKY
        started = true
        val entry = intent.getStringExtra(EXTRA_ENTRY) ?: return stop()
        val address = intent.getStringExtra(EXTRA_ADDRESS) ?: return stop()
        val token = intent.getStringExtra(EXTRA_TOKEN) ?: return stop()
        val templeosRoot = intent.getStringExtra(EXTRA_TEMPLEOS_ROOT)
        val dataRoot = intent.getStringExtra(EXTRA_DATA_ROOT) ?: ""
        Thread({
            nativeRunSession(entry, address, token, templeosRoot, dataRoot)
            // Background HolyC tasks may still be parked inside generated
            // code; ending the process is the only complete cleanup.
            Process.killProcess(Process.myPid())
        }, "holyc-runner").start()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        super.onDestroy()
        // The app stopped us (Stop timed out, or the app is closing).
        Process.killProcess(Process.myPid())
    }

    private fun stop(): Int {
        stopSelf()
        return START_NOT_STICKY
    }
}
