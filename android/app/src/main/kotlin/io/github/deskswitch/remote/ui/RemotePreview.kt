package io.github.deskswitch.remote.ui

import android.app.Activity
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import io.github.deskswitch.remote.BuildConfig
import io.github.deskswitch.remote.domain.Computer
import io.github.deskswitch.remote.domain.Pairing
import io.github.deskswitch.remote.domain.PointerMode
import io.github.deskswitch.remote.domain.PointerSettings

/** Debug-only fixture rendered by the real Activity and written to app-owned storage. */
internal class RemotePreview private constructor(private val activity: Activity, val name: String) {
    val computer = Computer(
        "Living room PC",
        "192.168.1.20",
        advertisedWorkspaceId = "12".repeat(32),
    )
    val opensControls get() = name == "settings" || expandsUpdates || focusesAppearance
    val expandsUpdates get() = name == "updates"
    val focusesAppearance get() = name == "appearance"
    /** The splash fixture holds the scene at this intro time; the charge peaks at 910 ms. */
    val splashMillis: Float
        get() = activity.intent.getFloatExtra(StartupSplash.DEBUG_PHASE, 960f)
            .takeIf { it in 0f..SplashTimeline.END } ?: 960f

    fun state(): ScreenState {
        val controls = PointerSettings(mode = if (name == "joystick") PointerMode.JOYSTICK else PointerMode.TOUCHPAD)
        return when (name) {
            "remote", "joystick" -> ScreenState(connected = computer, controls = controls)
            "pairing" -> ScreenState(pairing = Pairing(computer, "284 761", "01".repeat(32)), controls = controls)
            else -> ScreenState(nearby = listOf(computer), controls = controls)
        }
    }

    companion object {
        private val fixtures = setOf("remote", "joystick", "nearby", "settings", "pairing", "updates", "appearance", "splash")

        fun from(activity: Activity): RemotePreview? =
            if (BuildConfig.DEBUG) activity.intent.getStringExtra("preview")
                ?.takeIf { it in fixtures }
                ?.let { RemotePreview(activity, it) }
            else null
    }

    fun capture(view: View, attempt: Int = 0) {
        if (!BuildConfig.DEBUG) return
        view.postDelayed({
            if (view.width <= 0 || view.height <= 0) {
                if (attempt < 20) capture(view, attempt + 1) else activity.finish()
            } else {
                try {
                    val bitmap = android.graphics.Bitmap.createBitmap(view.width, view.height, android.graphics.Bitmap.Config.ARGB_8888)
                    view.draw(android.graphics.Canvas(bitmap))
                    java.io.File(activity.getExternalFilesDir(null), "preview-$name.png").outputStream().use {
                        bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it)
                    }
                    val layout = org.json.JSONArray()
                    fun describe(node: View, x: Int, y: Int, depth: Int) {
                        if (depth > 12 || layout.length() >= 256) return
                        val item = org.json.JSONObject().put("view", node.javaClass.simpleName)
                            .put("x", x).put("y", y).put("width", node.width).put("height", node.height)
                        if (node is TextView) item.put("text", node.text.toString().take(120))
                        layout.put(item)
                        if (node is ViewGroup) for (index in 0 until node.childCount) {
                            val child = node.getChildAt(index)
                            describe(child, x + child.left - node.scrollX, y + child.top - node.scrollY, depth + 1)
                        }
                    }
                    describe(view, 0, 0, 0)
                    java.io.File(activity.getExternalFilesDir(null), "preview-$name-layout.json").writeText(layout.toString())
                    bitmap.recycle()
                } finally { activity.finish() }
            }
        }, 100)
    }
}
