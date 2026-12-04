package io.github.deskswitch.remote.ui

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Build
import android.provider.Settings
import android.view.Choreographer
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewTreeObserver

/**
 * Plays the launch scene over the remote and reveals the remote through the iris. The intro waits for steady frames
 * after the first one is on screen, follows the system animation scale and runs its ending at once on a tap or Esc.
 */
internal class StartupSplash private constructor(
    activity: Activity,
    private val container: ViewGroup,
    private val content: View,
    private val heldMillis: Float,
    private val onDismiss: () -> Unit,
) {
    private val scene = SplashScene(activity)
    private val contentAccessibility = content.importantForAccessibility
    private val choreographer = Choreographer.getInstance()
    private val firstFrame = ViewTreeObserver.OnPreDrawListener { firstFrame() }
    private val frameCommitted = Runnable { frameCommitted() }
    private val watchdog = Runnable { dismiss() }
    private val nextFrame = Choreographer.FrameCallback { animate(it) }
    private var playback: SplashTimeline.Playback? = null
    private var released = false
    private var dismissed = false

    init {
        content.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        scene.setOnTouchListener(::touch)
        // The remote stands back behind the backdrop until the iris opens.
        scene.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> if (playback == null) placeContent(maxOf(heldMillis, 0f), 0f) }
        val fill = ViewGroup.LayoutParams.MATCH_PARENT
        container.addView(scene, ViewGroup.LayoutParams(fill, fill))
        if (heldMillis >= 0f) {
            scene.show(heldMillis, 0f)
        } else {
            scene.viewTreeObserver.addOnPreDrawListener(firstFrame)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            activity.splashScreen.setOnExitAnimationListener { system ->
                system.remove()
                if (!dismissed && heldMillis < 0f && playback?.started != true) {
                    // Settle again once the remote's own first frame is on screen instead of the system splash.
                    cancelFrameCallbacks()
                    playback = null
                    scene.show(0f, 0f)
                    scene.viewTreeObserver.addOnPreDrawListener(firstFrame)
                }
            }
        }
    }

    private fun firstFrame(): Boolean {
        if (scene.width == 0 || scene.height == 0 || !scene.isShown) return true
        scene.viewTreeObserver.removeOnPreDrawListener(firstFrame)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && scene.isHardwareAccelerated) {
            scene.viewTreeObserver.registerFrameCommitCallback(frameCommitted)
        } else {
            scene.post(frameCommitted)
        }
        return true
    }

    /** The backdrop is on screen: frames are counted from now and the intro starts once they are steady. */
    private fun frameCommitted() {
        if (dismissed) return
        val scale = durationScale(scene.context)
        if (scale <= 0f) return dismiss()
        playback = SplashTimeline.Playback(frameNanos(), scale)
        run()
    }

    private fun frameNanos(): Long {
        val refresh = scene.display?.refreshRate ?: 60f
        return (1_000_000_000L / (if (refresh >= 20f) refresh else 60f)).toLong()
    }

    private fun run() {
        val playback = playback ?: return
        scene.removeCallbacks(watchdog)
        scene.postDelayed(watchdog, playback.limitMillis + WATCHDOG_SLACK_MS)
        choreographer.removeFrameCallback(nextFrame)
        choreographer.postFrameCallback(nextFrame)
    }

    private fun animate(frameNanos: Long) {
        val playback = playback ?: return
        if (dismissed) return
        if (!ValueAnimator.areAnimatorsEnabled() || !scene.isShown || scene.windowVisibility != View.VISIBLE) return dismiss()
        if (playback.onFrame(frameNanos)) {
            if (playback.done(frameNanos)) return dismiss()
            val t = playback.millis
            val skipped = playback.skipped(frameNanos)
            if (playback.ending) release()
            scene.show(t, skipped)
            placeContent(t, skipped)
        }
        choreographer.postFrameCallback(nextFrame)
    }

    /**
     * Runs the ending at once, as a tap or Esc asks. Answers whether the input was used for that; while the
     * ending already runs the splash goes away at once and the input belongs to the remote.
     */
    fun skip(): Boolean {
        if (dismissed) return false
        val current = playback
        if (heldMillis >= 0f || current != null && current.started && current.ending) {
            scene.post { dismiss() }
            return false
        }
        val scale = durationScale(scene.context)
        if (scale <= 0f) {
            dismiss()
            return true
        }
        cancelFrameCallbacks()
        val playback = current ?: SplashTimeline.Playback(frameNanos(), scale).also { playback = it }
        playback.skip(System.nanoTime())
        release()
        run()
        return true
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun touch(view: View, event: MotionEvent): Boolean =
        if (event.actionMasked == MotionEvent.ACTION_DOWN) skip() else !released

    /** Hands accessibility back to the remote as soon as it starts to show. */
    private fun release() {
        if (released) return
        released = true
        content.importantForAccessibility = contentAccessibility
    }

    /** Removes the splash at once. */
    fun dismiss() {
        if (dismissed) return
        dismissed = true
        cancelFrameCallbacks()
        scene.removeCallbacks(watchdog)
        content.scaleX = 1f
        content.scaleY = 1f
        if (scene.parent === container) container.removeView(scene)
        release()
        onDismiss()
    }

    /** Scales the remote around the cursor, where the iris opens. */
    private fun placeContent(t: Float, skipped: Float) {
        if (dismissed || scene.width == 0) return
        val scale = SplashTimeline.contentScale(t, skipped)
        content.pivotX = scene.left + scene.focusX - content.left
        content.pivotY = scene.top + scene.focusY - content.top
        content.scaleX = scale
        content.scaleY = scale
    }

    private fun cancelFrameCallbacks() {
        val observer = scene.viewTreeObserver
        observer.removeOnPreDrawListener(firstFrame)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) observer.unregisterFrameCommitCallback(frameCommitted)
        scene.removeCallbacks(frameCommitted)
        choreographer.removeFrameCallback(nextFrame)
    }

    companion object {
        /** A debuggable build holds the scene at this many milliseconds of intro time, for screenshots. */
        const val DEBUG_PHASE = "intro_millis"
        /** Beyond the planned length the splash removes itself, so it can never stay over the remote. */
        private const val WATCHDOG_SLACK_MS = 1_500L

        /**
         * Plays the splash over `content` (the Activity's content view) when system animations run, or holds it at
         * `heldMillis` (or a debuggable build's [DEBUG_PHASE] extra). Answers null when nothing is shown.
         */
        fun attach(activity: Activity, content: View, heldMillis: Float? = null, onDismiss: () -> Unit = {}): StartupSplash? {
            val held = heldMillis ?: debugMillis(activity)
            if (held < 0f && durationScale(activity) <= 0f) return null
            val container = content.parent as? ViewGroup ?: return null
            return StartupSplash(activity, container, content, held, onDismiss)
        }

        private fun debugMillis(activity: Activity): Float {
            val debuggable = activity.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
            return if (debuggable) activity.intent?.getFloatExtra(DEBUG_PHASE, -1f) ?: -1f else -1f
        }

        private fun durationScale(context: Context): Float = when {
            !ValueAnimator.areAnimatorsEnabled() -> 0f
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU -> ValueAnimator.getDurationScale()
            else -> Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        }
    }
}
