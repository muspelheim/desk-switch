package io.github.deskswitch.remote.ui

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader

// The mark in its own units, as on the desktop: 264 wide and 92 tall, the screens' centres at SCREEN_Y.
internal const val MARK_WIDTH = 264f
internal const val MARK_HEIGHT = 92f
internal val SCREENS = floatArrayOf(58f, 206f)
internal const val SCREEN_Y = 36f
/** The cursor's tip on the right screen: the rings leave and the iris opens here. */
internal const val FOCUS_X = 199f
internal const val FOCUS_Y = 29f

/** The palette of the splash: the steel's three tones and the colours around it, as the desktop mixes them. */
internal class SplashColors(palette: RemotePalette, val dark: Boolean) {
    val window = palette.background
    val accent = palette.accent
    val ink = palette.ink
    val muted = palette.muted
    /** The deep blue of the lit screens' edges. */
    val deep = mix(if (dark) Color.rgb(81, 91, 187) else palette.accent, Color.BLACK, if (dark) 0.35f else 0.2f)
    private val steel = mix(palette.muted, palette.border, 0.30f)
    private val low = if (dark) mix(mix(steel, window, 0.78f), accent, 0.12f) else mix(ink, accent, 0.25f)
    private val body = if (dark) mix(steel, window, 0.32f) else mix(muted, accent, 0.25f)
    val light = if (dark) mix(steel, Color.WHITE, 0.86f) else mix(accent, window, 0.70f)
    val glass = if (dark) window else mix(ink, accent, 0.18f)
    val glassBody = body
    val shadow = if (dark) 0.65f else 0.22f
    /** How far the charge tints the steel. */
    val chargeDepth = if (dark) 0.82f else 0.5f

    fun tone(level: Float): Int =
        if (level < 0.5f) mix(low, body, level * 2f) else mix(body, light, (level - 0.5f) * 2f)

    fun tones(vararg levels: Float) = IntArray(levels.size) { tone(levels[it]) }

    /** The steel multiplied by the accent: bevels and shadows stay while it takes the accent colour. */
    fun charged(color: Int): Int = Color.argb(
        Color.alpha(color),
        Color.red(color) * Color.red(accent) / 255,
        Color.green(color) * Color.green(accent) / 255,
        Color.blue(color) * Color.blue(accent) / 255,
    )

    fun charged(colors: IntArray) = IntArray(colors.size) { charged(colors[it]) }
}

internal fun mix(a: Int, b: Int, t: Float): Int {
    val k = t.coerceIn(0f, 1f)
    fun channel(x: Int, y: Int) = (x + (y - x) * k + 0.5f).toInt()
    return Color.argb(
        channel(Color.alpha(a), Color.alpha(b)), channel(Color.red(a), Color.red(b)),
        channel(Color.green(a), Color.green(b)), channel(Color.blue(a), Color.blue(b)),
    )
}

/** `color` with its alpha multiplied by `share`; a gradient fades to this at share 0 without darkening. */
internal fun faded(color: Int, share: Float): Int =
    (color and 0x00FFFFFF) or ((Color.alpha(color) * share.coerceIn(0f, 1f) + 0.5f).toInt() shl 24)

internal fun alpha(share: Float) = (share.coerceIn(0f, 1f) * 255f + 0.5f).toInt()

internal fun roundRect(rect: RectF, radius: Float) = Path().apply { addRoundRect(rect, radius, radius, Path.Direction.CW) }

/**
 * Paints steel: the bevel's gradient, the accent charge multiplied over it and the glint stripe that sweeps across
 * all the steel. Shapes are in mark units; [space] tells the glint where a part sits when it is drawn moved.
 */
internal class SteelBrush(private val c: SplashColors) {
    val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
    }
    private val shine = mix(Color.WHITE, c.accent, 0.10f)
    // One diagonal stripe, 30 units wide, centred on the origin; its local matrix moves it along the mark.
    private val glint = LinearGradient(
        -13.05f, 7.39f, 13.05f, -7.39f, intArrayOf(faded(shine, 0f), shine, faded(shine, 0f)), null, Shader.TileMode.CLAMP,
    )
    private val glintAt = Matrix()
    private val glintLocal = Matrix()
    /** A soft glow of the accent, unit radius, brightest in the middle. */
    val accentGlow = radial(intArrayOf(c.accent, faded(c.accent, 0.30f), faded(c.accent, 0f)), floatArrayOf(0f, 0.45f, 1f))
    var glinting = false
        private set

    fun glint(t: Float) {
        glinting = t in SplashTimeline.GLINT_START..SplashTimeline.GLINT_END
        val x = -70f + (MARK_WIDTH + 140f) * SplashTimeline.span(t, SplashTimeline.GLINT_START, SplashTimeline.GLINT_END)
        glintAt.setTranslate(x, SCREEN_Y + 10f)
        space(null)
    }

    /** Places the glint for shapes drawn in a part's own units; `toLocal` maps mark units to them. */
    fun space(toLocal: Matrix?) {
        glintLocal.set(glintAt)
        if (toLocal != null) glintLocal.postConcat(toLocal)
        glint.setLocalMatrix(glintLocal)
    }

    fun steel(canvas: Canvas, path: Path, paint: Shader, charged: Shader, opacity: Float, charge: Float) {
        fill.shader = paint
        fill.alpha = alpha(opacity)
        canvas.drawPath(path, fill)
        val tint = opacity * charge * c.chargeDepth
        if (tint > 0f) {
            fill.shader = charged
            fill.alpha = alpha(tint)
            canvas.drawPath(path, fill)
        }
        glintOver(canvas, path, (0.66f - 0.30f * charge) * opacity)
    }

    fun glintOver(canvas: Canvas, path: Path, strength: Float) {
        if (!glinting || strength <= 0f) return
        fill.shader = glint
        fill.alpha = alpha(strength)
        canvas.drawPath(path, fill)
    }

    /** Draws a unit-radius radial `shader` stretched to an ellipse of radii `rx` x `ry` around a point. */
    fun glow(canvas: Canvas, shader: Shader, x: Float, y: Float, rx: Float, ry: Float, strength: Float) {
        if (strength <= 0f || rx <= 0f || ry <= 0f) return
        canvas.save()
        canvas.translate(x, y)
        canvas.scale(rx, ry)
        fill.shader = shader
        fill.alpha = alpha(strength)
        canvas.drawCircle(0f, 0f, 1f, fill)
        canvas.restore()
    }

    fun solid(color: Int, strength: Float): Paint = fill.apply {
        shader = null
        this.color = color
        alpha = alpha(Color.alpha(color) / 255f * strength)
    }

    companion object {
        fun radial(colors: IntArray, stops: FloatArray?) = RadialGradient(0f, 0f, 1f, colors, stops, Shader.TileMode.CLAMP)
    }
}
