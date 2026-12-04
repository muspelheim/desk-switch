package io.github.deskswitch.remote.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.view.View
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.ui.SplashTimeline.ACCELERATE
import io.github.deskswitch.remote.ui.SplashTimeline.STANDARD
import io.github.deskswitch.remote.ui.SplashTimeline.charge
import io.github.deskswitch.remote.ui.SplashTimeline.ease
import io.github.deskswitch.remote.ui.SplashTimeline.span
import kotlin.math.hypot
import kotlin.math.sqrt

/**
 * The launch scene, as on the desktop: two steel monitors joined by a link, and a cursor that crosses between them.
 * The left screen comes on dimly, the cursor glides over the gap lighting the link bead by bead and clicks: the
 * right screen comes on like a picture tube, the steel charges in the accent and two rings leave the cursor. The
 * scene then flies past the viewer while an iris opens from the cursor onto the remote.
 */
internal class SplashScene(context: Context) : View(context) {
    private val night = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    private val c = SplashColors(RemoteStyle.palette(context), night)
    private val brush = SteelBrush(c)
    private val monitors = SplashMonitors(c, brush)
    private val link = SplashLink(c, brush)
    private val density = resources.displayMetrics.density
    private val title = context.getString(R.string.app_name)
    private val caption = context.getString(R.string.home_title)
    private val titlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
    }
    private val captionPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif", Typeface.NORMAL)
        color = c.muted
    }
    private val cool = SteelBrush.radial(intArrayOf(faded(c.accent, 0.09f), faded(c.accent, 0.025f), faded(c.accent, 0f)), floatArrayOf(0f, 0.5f, 1f))
    private val warm = SteelBrush.radial(intArrayOf(faded(WARM, 0.035f), faded(WARM, 0f)), null)
    private val halo = SteelBrush.radial(
        intArrayOf(mix(c.window, c.accent, 0.30f), faded(mix(c.window, c.accent, 0.13f), 0.64f), faded(mix(c.window, c.accent, 0.13f), 0f)),
        floatArrayOf(0f, 0.5f, 1f),
    )
    private val room = SteelBrush.radial(intArrayOf(faded(c.accent, 0.42f), faded(c.accent, 0.13f), faded(c.accent, 0f)), floatArrayOf(0f, 0.45f, 1f))
    private val iris = RadialGradient(
        0f, 0f, 1f, intArrayOf(faded(c.window, 0f), faded(c.window, 0f), c.window), floatArrayOf(0f, IRIS_CLEAR, 1f), Shader.TileMode.CLAMP,
    )
    private val irisMatrix = Matrix()
    private var rule: Shader? = null
    private var scale = 1f
    private var originX = 0f
    private var originY = 0f
    private var titleTop = 0f
    private var ruleY = 0f
    private var captionTop = 0f
    private var millis = 0f
    private var skipped = 0f

    /** The cursor's tip on the right screen, where the rings leave and the iris opens, in this view's pixels. */
    val focusX get() = originX + FOCUS_X * scale
    val focusY get() = originY + FOCUS_Y * scale

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    /** Shows the scene at `millis` of intro time, with a skip run `skipped` of the way through the ending. */
    fun show(millis: Float, skipped: Float) {
        this.millis = millis
        this.skipped = skipped
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (w <= 0 || h <= 0) return
        val d = density
        val text = (16f + 30f + 12f + 12f + 18f) * d
        val margin = 24f * d
        scale = minOf(1.7f * d, (w - 2f * margin) / MARK_WIDTH, (h - 2f * margin - text) / MARK_HEIGHT).coerceAtLeast(0.2f * d)
        val mark = MARK_HEIGHT * scale
        originX = w / 2f - MARK_WIDTH / 2f * scale
        originY = ((h - mark - text) * 0.46f).coerceAtLeast(0f)
        titleTop = originY + mark + 16f * d
        ruleY = titleTop + 30f * d + 12f * d
        captionTop = ruleY + 12f * d
        titlePaint.textSize = 25f * d
        val room = w - 2f * margin
        titlePaint.measureText(title).let { if (it > room) titlePaint.textSize *= room / it }
        captionPaint.textSize = 14f * d
        captionPaint.measureText(caption).let { if (it > room) captionPaint.textSize *= room / it }
        val half = RULE_HALF * d
        rule = LinearGradient(w / 2f - half, 0f, w / 2f + half, 0f, intArrayOf(faded(c.accent, 0f), c.accent, faded(c.accent, 0f)), null, Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        if (width == 0) return
        val t = millis
        val open = SplashTimeline.open(t, skipped)
        val leave = SplashTimeline.leave(t, skipped)
        val out = 1f - STANDARD.at(leave)
        val w = width.toFloat()
        val h = height.toFloat()
        val edge = minOf(w, h)
        if (open <= 0f) {
            canvas.drawColor(c.window)
            val lights = 1f - ease(t, SplashTimeline.TEXT_OUT_START, SplashTimeline.OPEN_START)
            brush.glow(canvas, cool, w * 0.94f, h * 0.06f, edge * 1.1f, edge * 1.1f, lights)
            brush.glow(canvas, warm, w * 0.03f, h * 0.98f, edge * 0.85f, edge * 0.85f, lights)
        } else if (open < 1f) {
            val reach = maxOf(hypot(focusX, focusY), hypot(w - focusX, focusY), hypot(focusX, h - focusY), hypot(w - focusX, h - focusY))
            val hole = maxOf(reach * open / IRIS_CLEAR, 1f)
            irisMatrix.setScale(hole, hole)
            irisMatrix.postTranslate(focusX, focusY)
            iris.setLocalMatrix(irisMatrix)
            brush.fill.shader = iris
            brush.fill.alpha = 255
            canvas.drawRect(0f, 0f, w, h, brush.fill)
        }
        val reveal = ease(t, SplashTimeline.BODY_START, SplashTimeline.BODY_VISIBLE)
        if (reveal <= 0f || out <= 0f) return

        val power = ease(t, SplashTimeline.POWER_START, SplashTimeline.POWER_FULL)
        brush.glow(canvas, halo, originX + MARK_WIDTH * 0.5f * scale, originY + (SCREEN_Y + 8f) * scale,
            MARK_WIDTH * 0.62f * scale, MARK_HEIGHT * 1.25f * scale, reveal * out)
        // The screen lights the room once it is on, brightest at the charge.
        val lit = MARK_HEIGHT * 1.2f * scale
        brush.glow(canvas, room, focusX, focusY, lit, lit, maxOf(charge(t), power * 0.3f) * out)

        val flight = 1f + FLIGHT * ACCELERATE.at(leave)
        canvas.save()
        canvas.translate(focusX + (originX - focusX) * flight, focusY + (originY - focusY) * flight)
        canvas.scale(scale * flight, scale * flight)
        pulses(canvas, t, out, scale * flight)
        brush.glint(t)
        monitors.draw(canvas, t, out)
        link.drawLink(canvas, t, out)
        link.drawCursor(canvas, t, out)
        canvas.restore()
        text(canvas, t, out)
    }

    private fun pulses(canvas: Canvas, t: Float, out: Float, units: Float) {
        val line = brush.line
        line.shader = null
        for ((begin, brightness) in arrayOf(SplashTimeline.PULSE_START to 1f, SplashTimeline.PULSE_SECOND to 0.7f)) {
            val pulse = span(t, begin, begin + SplashTimeline.PULSE_LENGTH)
            if (pulse <= 0f || pulse >= 1f) continue
            val radius = MARK_HEIGHT * (0.08f + 1.05f * STANDARD.at(pulse))
            val strength = 0.5f * (1f - pulse) * (1f - pulse) * brightness * out
            line.color = c.accent
            for ((width, share) in arrayOf(4.5f to 0.25f, 1.5f to 1f)) {
                line.strokeWidth = width * density / units
                line.alpha = alpha(strength * share)
                canvas.drawCircle(FOCUS_X, FOCUS_Y, radius, line)
            }
        }
    }

    /** The name, a rule of four devices lighting in turn as the cursor crosses, and the tagline. */
    private fun text(canvas: Canvas, t: Float, out: Float) {
        val fade = (1f - ease(t, SplashTimeline.TEXT_OUT_START, SplashTimeline.TEXT_OUT_END)) * out
        if (fade <= 0f) return
        val d = density
        val center = width / 2f
        val charged = charge(t)
        val shown = ease(t, SplashTimeline.TITLE_START, SplashTimeline.TITLE_VISIBLE)
        if (shown > 0f) {
            titlePaint.color = mix(c.ink, c.accent, charged * 0.85f)
            titlePaint.alpha = alpha(shown * fade)
            canvas.drawText(title, center, titleTop + 6f * d * (1f - shown) - titlePaint.ascent(), titlePaint)
        }
        val drawn = ease(t, SplashTimeline.RULE_START, SplashTimeline.RULE_DRAWN)
        if (drawn > 0f) {
            val fill = brush.fill
            fill.shader = rule
            fill.alpha = alpha((0.55f + 0.45f * charged) * fade)
            canvas.drawRect(center - RULE_HALF * d * drawn, ruleY - d, center + RULE_HALF * d * drawn, ruleY + d, fill)
            val travel = SplashTimeline.travel(t)
            for ((index, offset) in RULE_NODES.withIndex()) {
                val appear = ((drawn - kotlin.math.abs(offset) / RULE_HALF) * 6f).coerceIn(0f, 1f) * fade
                if (appear <= 0f) continue
                val x = center + offset * d
                val turn = (index + 0.6f) / RULE_NODES.size
                val lit = STANDARD.at(((travel - turn) * 9f).coerceIn(0f, 1f)) * appear
                brush.glow(canvas, brush.accentGlow, x, ruleY, 13f * d, 13f * d, 0.42f * (0.55f + 0.45f * charged) * lit)
                brush.line.shader = null
                brush.line.strokeWidth = 1.3f * d
                brush.line.color = c.accent
                brush.line.alpha = alpha((0.42f + 0.48f * lit) * appear)
                canvas.drawCircle(x, ruleY, 4f * d, brush.line)
                if (lit > 0f) canvas.drawCircle(x, ruleY, 2.2f * d * sqrt(lit), brush.solid(mix(c.accent, Color.WHITE, 0.35f * charged), lit))
            }
        }
        val rise = ease(t, SplashTimeline.CAPTION_START, SplashTimeline.CAPTION_VISIBLE)
        if (rise > 0f) {
            captionPaint.alpha = alpha(rise * fade)
            canvas.drawText(caption, center, captionTop + 6f * d * (1f - rise) - captionPaint.ascent(), captionPaint)
        }
    }

    private companion object {
        val WARM = Color.rgb(0xE1, 0xC9, 0x92)
        /** How much of the iris and its feathered edge is clear. */
        const val IRIS_CLEAR = 0.68f
        const val FLIGHT = 0.32f
        const val RULE_HALF = 96f
        val RULE_NODES = floatArrayOf(-72f, -24f, 24f, 72f)
    }
}
