package io.github.deskswitch.remote.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorMatrix
import android.graphics.ColorMatrixColorFilter
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PathMeasure
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.view.View
import androidx.core.content.ContextCompat
import io.github.deskswitch.remote.R

/** Draws a touchpad signal reaching the desktop and activating its pointer. */
internal class SplashArtwork(context: Context) : View(context) {
    private val colors = RemoteStyle.palette(context)
    private val scene = checkNotNull(ContextCompat.getDrawable(context, R.drawable.remote_splash_scene))
    private val emblem = checkNotNull(ContextCompat.getDrawable(context, R.drawable.remote_brand_mark)).mutate().apply {
        colorFilter = ColorMatrixColorFilter(ColorMatrix().apply { setSaturation(0.65f) })
    }
    private val title = context.getString(R.string.app_name)
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }
    private val caption = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = colors.ink
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        textSize = 26f
        val titleWidth = measureText(title)
        if (titleWidth > 270f) textSize *= 270f / titleWidth
    }
    private val route = Path().apply {
        moveTo(113f, 0f)
        cubicTo(97f, -72f, 28f, -76f, -58f, -24f)
    }
    private val cursor = Path().apply {
        moveTo(-58f, -24f)
        lineTo(-53f, -5f)
        lineTo(-49f, -11f)
        lineTo(-41f, -13f)
        close()
    }
    private val routeMeasure = PathMeasure(route, false)
    private val sweep = Path()
    private val signalPosition = FloatArray(2)
    private var scale = 0f
    private var centerX = 0f
    private var centerY = 0f
    private var backdrop: Shader? = null
    private var halo: Shader? = null
    var fraction = 0f
        set(value) {
            field = value
            invalidate()
        }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (w <= 0 || h <= 0) return
        scale = minOf(w, h).toFloat() / 360f
        centerX = w / 2f
        centerY = h * 0.44f
        backdrop = LinearGradient(0f, 0f, w.toFloat(), h.toFloat(), colors.surface, colors.background, Shader.TileMode.CLAMP)
        halo = RadialGradient(centerX, centerY, 170f * scale, colors.touchpadGlow, colors.touchpadGlow and 0x00FFFFFF, Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        if (scale <= 0f) return
        val arrival = smooth(0.54f, 0.74f, fraction)
        val handoff = smooth(0.78f, 1f, fraction)
        val wipe = handoff * width
        val edge = width - wipe
        canvas.save()
        if (wipe > 0f) {
            canvas.clipRect(0f, 0f, edge, height.toFloat())
            canvas.translate(-wipe * 0.19f, 0f)
        }
        paint.style = Paint.Style.FILL
        paint.alpha = 255
        paint.shader = backdrop
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), paint)
        paint.shader = halo
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), paint)
        paint.shader = null

        canvas.save()
        canvas.translate(centerX, centerY)
        canvas.scale(scale, scale)
        canvas.save()
        canvas.translate(0f, -12f * arrival)
        val approach = 0.94f + 0.06f * smooth(0.02f, 0.62f, fraction)
        canvas.scale(approach, approach)
        scene.setBounds(-165, -110, 165, 110)
        scene.draw(canvas)
        signal(canvas, smooth(0.08f, 0.65f, fraction), arrival)
        canvas.restore()
        brand(canvas)
        canvas.restore()
        canvas.restore()
        if (handoff > 0f && handoff < 1f) {
            paint.style = Paint.Style.FILL
            paint.color = 0xFFACB8FF.toInt()
            paint.alpha = ((1f - handoff) * 160f).toInt()
            canvas.drawRect((edge - 1.5f * scale).coerceAtLeast(0f), 0f, edge, height.toFloat(), paint)
        }
    }

    private fun brand(canvas: Canvas) {
        val brandWidth = 22f
        val offset = (brandWidth + 9f) / 2f
        val brandLeft = -caption.measureText(title) / 2f - offset
        emblem.setBounds(brandLeft.toInt(), 126, (brandLeft + brandWidth).toInt(), 141)
        emblem.draw(canvas)
        canvas.drawText(title, offset, 143f, caption)
    }

    private fun signal(canvas: Canvas, travel: Float, arrival: Float) {
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 1f
        paint.color = 0xFF93A2D6.toInt()
        paint.alpha = 104
        canvas.drawPath(route, paint)
        val lead = routeMeasure.length * travel
        if (lead > 0f) {
            sweep.rewind()
            routeMeasure.getSegment(0f, lead, sweep, true)
            paint.color = 0xFFA6B6FF.toInt()
            paint.alpha = (128f - arrival * 32f).toInt()
            canvas.drawPath(sweep, paint)
            sweep.rewind()
            routeMeasure.getSegment((lead - 50f).coerceAtLeast(0f), lead, sweep, true)
            paint.strokeWidth = 2.5f
            paint.color = 0xFFCED3FF.toInt()
            paint.alpha = (244f - arrival * 106f).toInt()
            canvas.drawPath(sweep, paint)
        }
        if (travel > 0f && travel < 1f && routeMeasure.getPosTan(lead, signalPosition, null)) {
            paint.style = Paint.Style.FILL
            paint.color = 0xFFBEC9FF.toInt()
            paint.alpha = 80
            canvas.drawCircle(signalPosition[0], signalPosition[1], 6f, paint)
            paint.color = Color.WHITE
            canvas.drawCircle(signalPosition[0], signalPosition[1], 3f, paint)
        }
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 1.5f
        paint.color = 0xFFCCD3FF.toInt()
        paint.alpha = (230f * (1f - travel)).toInt()
        canvas.drawCircle(113f, 0f, 5f + travel * 14f, paint)
        paint.color = 0xFFE0D2FF.toInt()
        paint.alpha = (arrival * 190f * (1f - smooth(0.76f, 0.92f, fraction))).toInt()
        canvas.drawCircle(-58f, -24f, 7f + arrival * 16f, paint)
        paint.style = Paint.Style.FILL
        paint.color = 0xFFF4EDFF.toInt()
        paint.alpha = (arrival * 255f).toInt()
        canvas.drawPath(cursor, paint)
    }
}

private fun smooth(start: Float, end: Float, value: Float): Float {
    val progress = ((value - start) / (end - start)).coerceIn(0f, 1f)
    return progress * progress * (3f - 2f * progress)
}
