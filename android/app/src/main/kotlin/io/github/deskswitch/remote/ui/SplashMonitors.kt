package io.github.deskswitch.remote.ui

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import io.github.deskswitch.remote.ui.SplashTimeline.CHARGE_STAGGER
import io.github.deskswitch.remote.ui.SplashTimeline.DECELERATE
import io.github.deskswitch.remote.ui.SplashTimeline.SPRING
import io.github.deskswitch.remote.ui.SplashTimeline.charge
import io.github.deskswitch.remote.ui.SplashTimeline.ease
import io.github.deskswitch.remote.ui.SplashTimeline.span

/** The two steel monitors: they spring in, and their screens come on like picture tubes. */
internal class SplashMonitors(private val c: SplashColors, private val brush: SteelBrush) {
    private val clamp = Shader.TileMode.CLAMP
    private val sides = Array(2) { Side(SCREENS[it]) }
    private val plinthTones = c.tones(1f, 0.70f, 0.30f, 0.48f)
    private val plinthStops = floatArrayOf(0f, 0.35f, 0.75f, 1f)
    private val plinth = LinearGradient(0f, 82.6f, 0f, 86.9f, plinthTones, plinthStops, clamp)
    private val plinthCharged = LinearGradient(0f, 82.6f, 0f, 86.9f, c.charged(plinthTones), plinthStops, clamp)
    private val shadow = SteelBrush.radial(intArrayOf(Color.BLACK, faded(Color.BLACK, 0f)), null)
    private val toLocal = Matrix()
    private val lit = RectF()
    private val beam = RectF()

    private inner class Side(x: Float) {
        val neck = Path().apply {
            moveTo(x - 4.4f, 64f)
            lineTo(x + 4.4f, 64f)
            lineTo(x + 6f, 83.6f)
            lineTo(x - 6f, 83.6f)
            close()
        }
        private val rodTones = c.tones(0.42f, 0.96f, 0.50f)
        val rod = LinearGradient(x - 6f, 0f, x + 6f, 0f, rodTones, null, clamp)
        val rodCharged = LinearGradient(x - 6f, 0f, x + 6f, 0f, c.charged(rodTones), null, clamp)
        val foot = roundRect(RectF(x - 23f, 82.6f, x + 23f, 86.9f), 2.1f)
        val outer = RectF(x - 50f, SCREEN_Y - 32f, x + 50f, SCREEN_Y + 32f)
        val inner = RectF(outer.left + RIM, outer.top + RIM, outer.right - RIM, outer.bottom - CHIN)
        val glass = roundRect(inner, RADIUS - RIM)
        val bezel = roundRect(outer, RADIUS).apply {
            addRoundRect(inner, RADIUS - RIM, RADIUS - RIM, Path.Direction.CCW)
            fillType = Path.FillType.EVEN_ODD
        }
        val edge = RectF(outer).apply { inset(0.2f, 0.2f) }
        val glassShade = RadialGradient(
            x, SCREEN_Y - 6f, 57.5f,
            intArrayOf(mix(c.glass, c.glassBody, 0.22f), mix(c.glass, c.glassBody, 0.10f), mix(c.glass, Color.BLACK, 0.35f)),
            floatArrayOf(0f, 0.45f, 1f), clamp,
        )
        val reflection = LinearGradient(
            outer.left, outer.top, x - 6f, SCREEN_Y + 14f,
            intArrayOf(faded(c.light, 0.10f), faded(c.light, 0.035f), faded(c.light, 0f)), floatArrayOf(0f, 0.55f, 1f), clamp,
        )
        private val bevelTones = c.tones(1f, 0.78f, 0.30f, 0.66f)
        private val bevelStops = floatArrayOf(0f, 0.30f, 0.68f, 1f)
        val bevel = LinearGradient(outer.left, outer.top, outer.right, outer.bottom, bevelTones, bevelStops, clamp)
        val bevelCharged = LinearGradient(outer.left, outer.top, outer.right, outer.bottom, c.charged(bevelTones), bevelStops, clamp)
        val picture = RadialGradient(
            inner.centerX(), inner.centerY(), inner.width() * 0.55f,
            intArrayOf(mix(c.accent, Color.WHITE, 0.18f), mix(c.accent, c.deep, 0.45f), c.deep),
            floatArrayOf(0f, 0.42f, 1f), clamp,
        )
    }

    fun draw(canvas: Canvas, t: Float, out: Float) {
        for (side in 0..1) monitor(canvas, t, out, side)
        brush.space(null)
    }

    private fun monitor(canvas: Canvas, t: Float, out: Float, index: Int) {
        val start = SplashTimeline.MONITORS[index]
        val opacity = ease(t, start, start + SplashTimeline.MONITOR_VISIBLE) * out
        if (opacity <= 0f) return
        val s = sides[index]
        val x = SCREENS[index]
        val settle = SPRING.at(span(t, start, start + SplashTimeline.MONITOR_OPEN))
        val grow = 0.86f + 0.14f * settle
        val rise = 7f * (1f - settle)
        val anchorY = SCREEN_Y + 20f
        canvas.save()
        canvas.translate(x, anchorY + rise)
        canvas.scale(grow, grow)
        canvas.translate(-x, -anchorY)
        toLocal.setTranslate(-x, -anchorY - rise)
        toLocal.postScale(1f / grow, 1f / grow)
        toLocal.postTranslate(x, anchorY)
        brush.space(toLocal)
        // The right monitor charges first; the charge reaches the left one over the link.
        val charged = charge(t, CHARGE_STAGGER * 2f * (1 - index))

        brush.glow(canvas, shadow, x, 87.8f, 32f, 3.4f, c.shadow * opacity)
        brush.steel(canvas, s.neck, s.rod, s.rodCharged, opacity, charged)
        brush.steel(canvas, s.foot, plinth, plinthCharged, opacity, charged)

        val fill = brush.fill
        fill.shader = s.glassShade
        fill.alpha = alpha(opacity)
        canvas.drawPath(s.glass, fill)
        fill.shader = s.reflection
        canvas.drawPath(s.glass, fill)
        val power = picture(canvas, t, index, s, opacity)
        if (power < 1f) brush.glintOver(canvas, s.glass, 0.22f * (1f - power) * opacity)

        brush.steel(canvas, s.bezel, s.bevel, s.bevelCharged, opacity, charged)
        // A dark line where the glass meets the steel and a bright one on the outer edge.
        val line = brush.line
        line.shader = null
        line.strokeWidth = 0.5f
        line.color = c.tone(0.08f)
        line.alpha = alpha(0.85f * opacity)
        canvas.drawRoundRect(s.inner, RADIUS - RIM, RADIUS - RIM, line)
        line.strokeWidth = 0.4f
        line.color = c.tone(1f)
        line.alpha = alpha(0.5f * opacity)
        canvas.drawRoundRect(s.edge, RADIUS - 0.2f, RADIUS - 0.2f, line)
        canvas.restore()
    }

    /**
     * The picture of a screen coming on like a tube: a bright line across the middle widens, then opens to the
     * whole glass and stays lit. Answers how far the picture is on, 0..1.
     */
    private fun picture(canvas: Canvas, t: Float, index: Int, s: Side, opacity: Float): Float {
        val wide: Float
        val tall: Float
        val level: Float
        if (index == 0) {
            val (start, widened, full) = SplashTimeline.LEFT_POWER
            val rise = ease(t, SplashTimeline.LEFT_RISE[0], SplashTimeline.LEFT_RISE[1])
            wide = DECELERATE.at(span(t, start, widened))
            tall = DECELERATE.at(span(t, widened - 20f, full))
            level = SCREEN_DIM + (SCREEN_ON - SCREEN_DIM) * rise + (1f - SCREEN_ON) * charge(t, 2f * CHARGE_STAGGER)
        } else {
            wide = DECELERATE.at(span(t, SplashTimeline.POWER_START, SplashTimeline.POWER_WIDE))
            tall = DECELERATE.at(span(t, SplashTimeline.POWER_WIDE - 30f, SplashTimeline.POWER_FULL))
            level = SCREEN_ON + (1f - SCREEN_ON) * charge(t)
        }
        if (wide <= 0f) return 0f
        val glass = s.inner
        val halfX = glass.width() * 0.5f * (0.08f + 0.92f * wide)
        val halfY = maxOf(glass.height() * 0.5f * tall, 0.7f)
        lit.set(glass.centerX() - halfX, glass.centerY() - halfY, glass.centerX() + halfX, glass.centerY() + halfY)
        val radius = minOf(RADIUS - RIM, halfY)
        val fill = brush.fill
        fill.shader = s.picture
        fill.alpha = alpha(level * wide * opacity)
        canvas.drawRoundRect(lit, radius, radius, fill)
        val line = wide * (1f - tall)
        if (line > 0f) {
            beam.set(lit.left, glass.centerY() - 0.6f, lit.right, glass.centerY() + 0.6f)
            canvas.drawRoundRect(beam, 0.6f, 0.6f, brush.solid(mix(c.accent, Color.WHITE, 0.75f), line * opacity))
        }
        return wide * tall
    }

    private companion object {
        const val RADIUS = 7f
        const val RIM = 3.2f
        const val CHIN = 5f
        /** How bright a screen stays once it is on; the charge lights it fully for a moment. */
        const val SCREEN_ON = 0.72f
        const val SCREEN_DIM = 0.5f
    }
}
