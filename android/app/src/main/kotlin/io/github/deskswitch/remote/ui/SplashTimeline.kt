package io.github.deskswitch.remote.ui

/**
 * Timing of the startup splash in milliseconds of intro time at an animator duration scale of 1. It matches the
 * desktop splash and is free of Android types, so it runs in plain JVM tests.
 */
internal object SplashTimeline {
    const val BODY_START = 60f
    const val BODY_VISIBLE = 360f
    /** The left and right monitors spring into place one after the other. */
    val MONITORS = floatArrayOf(60f, 130f)
    const val MONITOR_OPEN = 380f
    const val MONITOR_VISIBLE = 180f
    /** The left screen comes on dimly while it settles: a line, then the picture. */
    val LEFT_POWER = floatArrayOf(170f, 220f, 300f)
    const val LINK_START = 250f
    const val LINK_DRAWN = 470f
    const val NODE_STAGGER = 45f
    const val CURSOR_START = 240f
    const val CURSOR_FULL = 500f
    const val TITLE_START = 300f
    const val TITLE_VISIBLE = 560f
    const val RULE_START = 400f
    const val RULE_DRAWN = 680f
    const val CAPTION_START = 500f
    const val CAPTION_VISIBLE = 760f
    const val GLINT_START = 380f
    const val GLINT_END = 1080f
    /** The cursor crosses the gap between these times, then clicks. */
    const val GLIDE_START = 470f
    const val GLIDE_END = 800f
    const val PRESS = 790f
    const val PRESS_LENGTH = 220f
    /** The right screen comes on as a line that widens, then opens to the full picture. */
    const val POWER_START = 800f
    const val POWER_WIDE = 850f
    const val POWER_FULL = 930f
    const val CHARGE_START = 800f
    const val CHARGE_FULL = 910f
    const val CHARGE_FADE = 990f
    const val CHARGE_END = 1170f
    /** The charge reaches the link and then the left monitor this much later each. */
    const val CHARGE_STAGGER = 45f
    const val PULSE_START = 810f
    const val PULSE_SECOND = 930f
    const val PULSE_LENGTH = 420f
    /** The left screen brightens to match the right one once the charge arrives over the link. */
    val LEFT_RISE = floatArrayOf(880f, 1020f)
    const val TEXT_OUT_START = 1220f
    const val TEXT_OUT_END = 1390f
    /** The scene flies past the viewer and fades between these times. */
    const val EXIT_START = 1350f
    const val EXIT_END = 1670f
    /** The iris opens from the cursor onto the remote between this time and the end. */
    const val OPEN_START = 1410f
    const val END = 1750f
    /** A tap or Escape runs the ending over this time. */
    const val SKIP = 340f
    /** How far the remote stands back behind the backdrop until the iris opens, as a share of its size. */
    const val CONTENT_DEPTH = 0.08f

    val STANDARD = Easing(0.4f, 0f, 0.2f, 1f)
    val DECELERATE = Easing(0f, 0f, 0.2f, 1f)
    val ACCELERATE = Easing(0.4f, 0f, 1f, 1f)
    val SPRING = Easing(0.22f, 1.18f, 0.36f, 1f)
    val BACK = Easing(0.34f, 1.56f, 0.64f, 1f)

    fun span(t: Float, from: Float, to: Float): Float = ((t - from) / (to - from)).coerceIn(0f, 1f)

    fun ease(t: Float, from: Float, to: Float): Float = STANDARD.at(span(t, from, to))

    /** How strongly the steel is charged with the accent; parts further from the click charge `delay` later. */
    fun charge(t: Float, delay: Float = 0f): Float {
        val local = t - delay
        return ease(local, CHARGE_START, CHARGE_FULL) * (1f - ease(local, CHARGE_FADE, CHARGE_END))
    }

    /** How far the cursor has crossed from the left screen to the right one, 0..1. */
    fun travel(t: Float): Float = ease(t, GLIDE_START, GLIDE_END)

    /** A quick rise and a slower fall over 0..1, for the click. */
    fun bump(x: Float): Float = when {
        x <= 0f || x >= 1f -> 0f
        x < 0.3f -> STANDARD.at(x / 0.3f)
        else -> ((1f - x) / 0.7f).let { it * it }
    }

    /** How far the iris has opened, 0..1; `skipped` is the progress of a skip. */
    fun open(t: Float, skipped: Float): Float = STANDARD.at(maxOf(span(t, OPEN_START, END), skipped))

    /** How far the scene has left toward the viewer, 0..1. */
    fun leave(t: Float, skipped: Float): Float = maxOf(span(t, EXIT_START, EXIT_END), skipped)

    /** The scale of the remote under the splash: it stands back until the iris opens and steps forward. */
    fun contentScale(t: Float, skipped: Float): Float =
        1f - CONTENT_DEPTH * (1f - DECELERATE.at(maxOf(span(t, OPEN_START, END), skipped)))

    /**
     * Turns frame times into intro time. A cold start lays out the remote under the splash, so the intro waits
     * until frames arrive steadily (or [SETTLE_LIMIT_MS] has passed) and shows only the backdrop until then. A late
     * frame moves the intro on by at most two frames, so a stall shows as a short pause instead of a jump over a
     * beat, and intro time never falls more than half the plan behind the wall clock. A skip runs the ending on
     * the wall clock from the moment it was asked for.
     */
    class Playback(private val frameNanos: Long, durationScale: Float) {
        private val scale = maxOf(durationScale, 0.01f)
        private val plannedNanos = (END * scale * 1_000_000L).toLong()
        private val allowedGap = 2 * frameNanos + frameNanos / 4
        private var firstFrame = -1L
        private var lastSettle = -1L
        private var steady = 0
        private var start = -1L
        private var last = -1L
        private var introNanos = 0L
        private var skipNanos = -1L

        val started get() = start >= 0L
        val skipping get() = skipNanos >= 0L

        /** Feeds one frame time; answers whether the intro plays (it has settled or been skipped). */
        fun onFrame(now: Long): Boolean {
            if (start < 0L) {
                if (firstFrame < 0L) firstFrame = now
                if (lastSettle >= 0L) steady = if (now - lastSettle <= allowedGap) steady + 1 else 0
                lastSettle = now
                if (steady >= STEADY_FRAMES || now - firstFrame >= (SETTLE_LIMIT_MS * 1_000_000L * scale).toLong()) {
                    start = now
                    last = now
                }
                return start >= 0L
            }
            val gap = maxOf(0L, now - last)
            last = now
            introNanos = maxOf(introNanos + minOf(gap, 2 * frameNanos), now - start - plannedNanos / 2)
            return true
        }

        /** Runs the ending from `now`; an intro that has not started starts now. */
        fun skip(now: Long) {
            if (start < 0L) {
                start = now
                last = now
            }
            if (skipNanos < 0L) skipNanos = now
        }

        /** Intro time in milliseconds at the last frame. */
        val millis get() = introNanos / 1_000_000f / scale

        /** How far a skip has run the ending at `now`, 0..1. */
        fun skipped(now: Long): Float =
            if (skipNanos < 0L) 0f else (maxOf(0L, now - skipNanos) / 1_000_000f / scale / SKIP).coerceIn(0f, 1f)

        /** Whether the remote is being revealed: the iris opens on its own or after a skip. */
        val ending get() = skipping || millis >= OPEN_START

        fun done(now: Long) = started && (millis >= END || skipped(now) >= 1f)

        /** The longest the splash can stay in wall-clock milliseconds: settling, a slow pace and a skip. */
        val limitMillis get() = ((SETTLE_LIMIT_MS + END * 1.5f + SKIP) * scale).toLong()

        companion object {
            const val STEADY_FRAMES = 6
            const val SETTLE_LIMIT_MS = 450f
        }
    }

    /** A CSS-style cubic bezier easing through (0, 0), two control points and (1, 1). */
    class Easing(private val x1: Float, private val y1: Float, private val x2: Float, private val y2: Float) {
        fun at(x: Float): Float {
            if (x <= 0f) return 0f
            if (x >= 1f) return 1f
            var low = 0f
            var high = 1f
            repeat(20) {
                val middle = (low + high) * 0.5f
                if (curve(middle, x1, x2) < x) low = middle else high = middle
            }
            return curve((low + high) * 0.5f, y1, y2)
        }

        private fun curve(t: Float, p: Float, q: Float): Float {
            val u = 1f - t
            return 3f * u * u * t * p + 3f * u * t * t * q + t * t * t
        }
    }
}
