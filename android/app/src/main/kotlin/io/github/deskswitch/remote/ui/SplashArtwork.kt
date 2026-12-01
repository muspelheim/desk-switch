package io.github.deskswitch.remote.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.view.View
import androidx.core.content.ContextCompat
import io.github.deskswitch.remote.R

/** Draws the monitor and remote handoff in portrait and landscape. */
internal class SplashArtwork(context: Context) : View(context) {
    private val emblem = checkNotNull(ContextCompat.getDrawable(context, R.drawable.remote_brand_mark))
    private val title = context.getString(R.string.app_name)
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val caption = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }
    private var backdrop: Shader? = null
    private var halo: Shader? = null
    var fraction = 0f
        set(value) {
            field = value
            alpha = 1f - smooth(0.78f, 1f, value)
            invalidate()
        }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (w <= 0 || h <= 0) return
        val unit = minOf(w, h).toFloat() / 360f
        backdrop = LinearGradient(0f, 0f, w.toFloat(), h.toFloat(), 0xFF151B31.toInt(), 0xFF0C1120.toInt(), Shader.TileMode.CLAMP)
        halo = RadialGradient(w / 2f, h * 0.44f, 155f * unit, 0x77405EC8, 0x00405EC8, Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        val scale = minOf(width, height).toFloat() / 360f
        if (scale <= 0f) return
        val centerX = width / 2f
        val centerY = height * 0.44f
        paint.style = Paint.Style.FILL
        paint.alpha = 255
        paint.shader = backdrop
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), paint)
        paint.shader = halo
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), paint)
        paint.shader = null

        val reveal = smooth(0f, 0.54f, fraction)
        val travel = smooth(0.08f, 0.79f, fraction)
        canvas.save()
        canvas.translate(centerX, centerY)
        canvas.scale(scale, scale)
        panels(canvas, reveal)
        signal(canvas, travel)
        val size = 149f + reveal * 17f
        val halfHeight = size * emblem.intrinsicHeight / emblem.intrinsicWidth / 2f
        emblem.alpha = ((0.44f + 0.56f * reveal) * 255f).toInt()
        emblem.setBounds((-size / 2f).toInt(), (-halfHeight).toInt(), (size / 2f).toInt(), halfHeight.toInt())
        emblem.draw(canvas)
        caption.textSize = 31f
        caption.alpha = (smooth(0.22f, 0.72f, fraction) * 255f).toInt()
        canvas.drawText(title, 0f, 103f + (1f - reveal) * 11f, caption)
        canvas.restore()
    }

    private fun panels(canvas: Canvas, reveal: Float) {
        val spread = 26f * (1f - reveal)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = 0.9f
        paint.color = 0xFF59DDD8.toInt()
        paint.alpha = (107f * reveal).toInt()
        canvas.drawRoundRect(-139f - spread, -39f, -23f - spread, 37f, 13f, 13f, paint)
        paint.color = 0xFF9BA7FF.toInt()
        paint.alpha = (141f * reveal).toInt()
        canvas.drawRoundRect(27f + spread, -51f, 139f + spread, 23f, 13f, 13f, paint)
    }

    private fun signal(canvas: Canvas, travel: Float) {
        val x = -148f + 296f * travel
        val strength = smooth(0.04f, 0.27f, travel) * (1f - smooth(0.85f, 1f, travel))
        val y = 14f - 18f * travel
        paint.style = Paint.Style.FILL
        for (index in 10 downTo 1) {
            paint.color = 0xFF85D5FF.toInt()
            paint.alpha = ((11 - index) * 16f * strength).toInt()
            canvas.drawCircle(x - index * 6f, y + index * 0.34f, 1.8f - index * 0.1f, paint)
        }
        paint.color = Color.WHITE
        paint.alpha = (255f * strength).toInt()
        canvas.drawCircle(x, y, 3f, paint)
    }
}

private fun smooth(start: Float, end: Float, value: Float): Float {
    val progress = ((value - start) / (end - start)).coerceIn(0f, 1f)
    return progress * progress * (3f - 2f * progress)
}
