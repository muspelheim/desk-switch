package io.github.deskswitch.remote.ui

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Shader
import io.github.deskswitch.remote.ui.SplashTimeline.BACK
import io.github.deskswitch.remote.ui.SplashTimeline.CHARGE_STAGGER
import io.github.deskswitch.remote.ui.SplashTimeline.STANDARD
import io.github.deskswitch.remote.ui.SplashTimeline.charge
import io.github.deskswitch.remote.ui.SplashTimeline.ease
import io.github.deskswitch.remote.ui.SplashTimeline.span
import io.github.deskswitch.remote.ui.SplashTimeline.travel
import kotlin.math.hypot
import kotlin.math.sqrt

/** The link between the monitors with its three beads, and the steel cursor that crosses it with a trail. */
internal class SplashLink(private val c: SplashColors, private val brush: SteelBrush) {
    private val clamp = Shader.TileMode.CLAMP
    private val barTones = c.tones(0.95f, 0.40f, 0.80f)
    private val bar = LinearGradient(0f, SCREEN_Y - 1.2f, 0f, SCREEN_Y + 1.2f, barTones, null, clamp)
    private val barCharged = LinearGradient(0f, SCREEN_Y - 1.2f, 0f, SCREEN_Y + 1.2f, c.charged(barTones), null, clamp)
    private val beam = LinearGradient(
        0f, SCREEN_Y - 4f, 0f, SCREEN_Y + 4f,
        intArrayOf(faded(c.accent, 0f), faded(c.accent, 0.22f), faded(c.accent, 0f)), null, clamp,
    )
    private val beadTones = c.tones(1f, 0.66f, 0.16f)
    private val beadStops = floatArrayOf(0f, 0.55f, 1f)
    private val bead = SteelBrush.radial(beadTones, beadStops)
    private val beadCharged = SteelBrush.radial(
        IntArray(3) { mix(c.charged(beadTones[it]), mix(c.accent, Color.WHITE, 0.55f), 0.55f) }, beadStops,
    )
    private val core = SteelBrush.radial(
        intArrayOf(mix(c.accent, Color.WHITE, 0.7f), faded(mix(c.accent, Color.WHITE, 0.4f), 0.8f), faded(c.accent, 0f)),
        floatArrayOf(0f, 0.6f, 1f),
    )
    private val faceTones = c.tones(1f, 0.84f, 0.50f)
    private val faceStops = floatArrayOf(0f, 0.45f, 1f)
    private val face = LinearGradient(0f, 0f, 10f, 19f, faceTones, faceStops, clamp)
    private val faceCharged = LinearGradient(0f, 0f, 10f, 19f, c.charged(faceTones), faceStops, clamp)
    private val arrow = Path().apply {
        moveTo(0f, 0f)
        lineTo(0f, 17.6f)
        lineTo(4.2f, 13.7f)
        lineTo(7.0f, 19.9f)
        lineTo(9.7f, 18.7f)
        lineTo(6.9f, 12.6f)
        lineTo(12.3f, 12.6f)
        close()
    }
    private val glow = LinearGradient(0f, 0f, 1f, 0f, intArrayOf(faded(c.accent, 0f), faded(c.accent, 0.32f)), null, clamp)
    private val streak = LinearGradient(
        0f, 0f, 1f, 0f,
        intArrayOf(faded(c.accent, 0f), faded(c.accent, 0.5f), mix(c.accent, Color.WHITE, 0.3f)), floatArrayOf(0f, 0.25f, 1f), clamp,
    )
    private val ribbon = Path()
    private val spine = FloatArray((STEPS + 1) * 2)
    private val along = Matrix()
    private val toLocal = Matrix()
    private val rect = RectF()

    fun drawLink(canvas: Canvas, t: Float, out: Float) {
        val drawn = ease(t, SplashTimeline.LINK_START, SplashTimeline.LINK_DRAWN)
        if (drawn <= 0f) return
        val opacity = sqrt(drawn) * out
        val charged = charge(t, CHARGE_STAGGER)
        val end = LINK_LEFT + (LINK_RIGHT - LINK_LEFT) * drawn
        ribbon.rewind()
        ribbon.addRect(LINK_LEFT, SCREEN_Y - 1.2f, end, SCREEN_Y + 1.2f, Path.Direction.CW)
        brush.steel(canvas, ribbon, bar, barCharged, opacity, charged)

        // The lit part follows the cursor across and stays lit once it has arrived.
        val reach = START_X + (FOCUS_X - START_X) * travel(t)
        val head = reach.coerceIn(LINK_LEFT, end)
        if (head > LINK_LEFT) {
            val strength = (0.75f + 0.25f * charged) * out
            brush.fill.shader = beam
            brush.fill.alpha = alpha(strength)
            canvas.drawRect(LINK_LEFT, SCREEN_Y - 4f, head, SCREEN_Y + 4f, brush.fill)
            rect.set(LINK_LEFT, SCREEN_Y - 0.9f, head, SCREEN_Y + 0.9f)
            canvas.drawRoundRect(rect, 0.9f, 0.9f, brush.solid(c.accent, strength))
        }
        for ((index, x) in NODES.withIndex()) {
            val begin = SplashTimeline.LINK_START + 60f + index * SplashTimeline.NODE_STAGGER
            val pop = BACK.at(span(t, begin, begin + 260f))
            if (pop <= 0f) continue
            val shown = ease(t, begin, begin + 120f) * out
            val lit = STANDARD.at(((reach - x) / 10f).coerceIn(0f, 1f)) * out
            brush.glow(canvas, brush.accentGlow, x, SCREEN_Y, 11f, 11f, (0.50f + 0.30f * charged) * lit)
            val radius = 3.1f * pop
            val hx = x - 0.35f * radius
            val hy = SCREEN_Y - 0.45f * radius
            along.setScale(radius * 1.5f, radius * 1.5f)
            along.postTranslate(hx, hy)
            for ((shader, strength) in arrayOf(bead to shown, beadCharged to shown * maxOf(lit, charged) * c.chargeDepth)) {
                if (strength <= 0f) continue
                shader.setLocalMatrix(along)
                brush.fill.shader = shader
                brush.fill.alpha = alpha(strength)
                canvas.drawCircle(x, SCREEN_Y, radius, brush.fill)
            }
            brush.glow(canvas, core, x, SCREEN_Y, 1.6f, 1.6f, lit)
        }
    }

    fun drawCursor(canvas: Canvas, t: Float, out: Float) {
        val visible = ease(t, SplashTimeline.CURSOR_START, SplashTimeline.CURSOR_START + 160f) * out
        if (visible <= 0f) return
        val travel = travel(t)
        val charged = charge(t)
        val power = ease(t, SplashTimeline.POWER_START, SplashTimeline.POWER_FULL)

        // A short trail in the accent behind the cursor that catches up with it on arrival.
        val gathered = ease(t, SplashTimeline.GLIDE_END - 20f, SplashTimeline.GLIDE_END + 150f)
        val length = 0.26f * ease(t, SplashTimeline.GLIDE_START, SplashTimeline.GLIDE_START + 90f) * (1f - gathered)
        val tail = maxOf(travel - length, 0f)
        if (travel - tail > 0.004f) {
            for (step in 0..STEPS) bend(tail + (travel - tail) * step / STEPS, spine, step * 2)
            trail(canvas, glow, 1.5f, 5.5f, out)
            trail(canvas, streak, 0.4f, 1.5f, out)
        }
        bend(travel, spine, 0)
        val tipX = spine[0]
        val tipY = spine[1]
        val moving = ease(t, SplashTimeline.GLIDE_START, SplashTimeline.GLIDE_START + 100f) * (1f - gathered)
        brush.glow(canvas, brush.accentGlow, tipX, tipY, 13f, 13f, 0.38f * moving * out)

        val pop = BACK.at(span(t, SplashTimeline.CURSOR_START, SplashTimeline.CURSOR_FULL))
        val press = 1f - 0.14f * SplashTimeline.bump(span(t, SplashTimeline.PRESS, SplashTimeline.PRESS + SplashTimeline.PRESS_LENGTH))
        val size = 1.06f * pop * press
        if (size <= 0f) return
        canvas.save()
        canvas.translate(tipX, tipY)
        canvas.scale(size, size)
        toLocal.setTranslate(-tipX, -tipY)
        toLocal.postScale(1f / size, 1f / size)
        brush.space(toLocal)
        canvas.save()
        canvas.translate(0.7f, 1.2f)
        canvas.drawPath(arrow, brush.solid(Color.BLACK, (if (c.dark) 0.5f else 0.24f) * visible))
        canvas.restore()
        brush.steel(canvas, arrow, face, faceCharged, visible, charged)
        // The cursor turns to light while the screen comes on behind it.
        val shine = maxOf(power * 0.55f, charged * 0.85f)
        if (shine > 0f) canvas.drawPath(arrow, brush.solid(mix(c.light, Color.WHITE, 0.7f), shine * visible))
        brush.line.shader = null
        brush.line.strokeWidth = 0.5f
        brush.line.color = c.tone(0.98f)
        brush.line.alpha = alpha(0.7f * visible)
        canvas.drawPath(arrow, brush.line)
        canvas.restore()
        brush.space(null)
    }

    /** A ribbon along the spine that widens from `thin` at the tail by `grow` toward the cursor. */
    private fun trail(canvas: Canvas, shader: Shader, thin: Float, grow: Float, out: Float) {
        ribbon.rewind()
        for (pass in 0..1) for (n in 0..STEPS) {
            val step = if (pass == 0) n else STEPS - n
            val previous = maxOf(step - 1, 0) * 2
            val next = minOf(step + 1, STEPS) * 2
            val dx = spine[next] - spine[previous]
            val dy = spine[next + 1] - spine[previous + 1]
            val norm = hypot(dx, dy).coerceAtLeast(1e-4f)
            val half = (thin + grow * step / STEPS) * if (pass == 0) 1f else -1f
            val x = spine[step * 2] - dy / norm * half
            val y = spine[step * 2 + 1] + dx / norm * half
            if (pass == 0 && n == 0) ribbon.moveTo(x, y) else ribbon.lineTo(x, y)
        }
        ribbon.close()
        val dx = spine[STEPS * 2] - spine[0]
        val dy = spine[STEPS * 2 + 1] - spine[1]
        along.setValues(floatArrayOf(dx, -dy, spine[0], dy, dx, spine[1], 0f, 0f, 1f))
        shader.setLocalMatrix(along)
        brush.fill.shader = shader
        brush.fill.alpha = alpha(out)
        canvas.drawPath(ribbon, brush.fill)
    }

    private companion object {
        const val STEPS = 28
        const val LINK_LEFT = 107f
        const val LINK_RIGHT = 157f
        val NODES = floatArrayOf(120f, 132f, 144f)
        const val START_X = 51f
        const val START_Y = 29f
        const val BEND_X = 125f
        const val BEND_Y = -22f

        /** The cursor's path: a soft arc from the left screen over the gap to the right one. */
        fun bend(travel: Float, into: FloatArray, at: Int) {
            val u = 1f - travel
            into[at] = u * u * START_X + 2f * u * travel * BEND_X + travel * travel * FOCUS_X
            into[at + 1] = u * u * START_Y + 2f * u * travel * BEND_Y + travel * travel * FOCUS_Y
        }
    }
}
