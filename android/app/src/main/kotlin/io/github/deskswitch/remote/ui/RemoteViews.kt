package io.github.deskswitch.remote.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.SeekBar
import android.widget.Switch
import android.widget.TextView

/** View components shared by the connection, remote and settings screens. */
internal class RemoteViews(private val context: Context) {
    val colors = RemoteStyle.palette(context)
    fun dp(value: Int): Int = RemoteStyle.dp(context, value.toFloat()).toInt()

    fun column() = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    fun text(value: String, size: Float = 16f, color: Int = colors.ink, medium: Boolean = false) = TextView(context).apply {
        text = value; textSize = size; setTextColor(color)
        typeface = Typeface.create(if (medium) "sans-serif-medium" else "sans-serif", Typeface.NORMAL)
        setLineSpacing(dp(3).toFloat(), 1f)
    }
    fun add(parent: LinearLayout, view: View, gap: Int = 12, weight: Float = 0f) {
        parent.addView(view, LinearLayout.LayoutParams(-1, if (weight > 0) 0 else -2, weight).apply { bottomMargin = dp(gap) })
    }
    fun button(value: String, primary: Boolean = false, glyph: Glyph? = null, action: () -> Unit) = Button(context).apply {
        text = value; isAllCaps = false; textSize = 15f; setTextColor(if (primary) colors.accentInk else colors.ink)
        background = RemoteStyle.interactive(context, primary)
        stateListAnimator = null
        minHeight = dp(52); minimumWidth = 0; setPadding(dp(12), dp(8), dp(12), dp(8))
        isSingleLine = false
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.END
        if (glyph != null) {
            setCompoundDrawablesWithIntrinsicBounds(GlyphDrawable(context, glyph,
                if (primary) colors.accentInk else colors.muted), null, null, null)
            compoundDrawablePadding = dp(9)
        }
        contentDescription = value
        RemoteStyle.press(this)
        setOnClickListener { action() }
    }
    fun icon(glyph: Glyph, description: String, color: Int = colors.muted, action: () -> Unit) = ImageButton(context).apply {
        setImageDrawable(GlyphDrawable(context, glyph, color))
        background = RemoteStyle.interactive(context)
        setPadding(dp(13), dp(13), dp(13), dp(13))
        contentDescription = description; tooltipText = description
        scaleType = ImageView.ScaleType.CENTER_INSIDE
        minimumWidth = dp(48); minimumHeight = dp(48)
        RemoteStyle.press(this)
        setOnClickListener { action() }
    }
    fun row(vararg views: View) = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        views.forEachIndexed { index, view -> addView(view, LinearLayout.LayoutParams(0, -2, 1f).apply {
            if (index > 0) marginStart = dp(8)
        }) }
    }

    fun controlSwitch(title: String, enabled: Boolean, changed: (Boolean) -> Unit) = Switch(context).apply {
        text = title; textSize = 16f; setTextColor(colors.ink)
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        minimumHeight = dp(52); switchPadding = dp(18)
        isChecked = enabled
        thumbTintList = ColorStateList(arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
            intArrayOf(colors.accent, colors.muted))
        trackTintList = ColorStateList.valueOf(colors.switchTrack)
        setOnCheckedChangeListener { _, checked -> changed(checked) }
    }

    fun slider(parent: LinearLayout, title: String, value: Float, minimum: Float, maximum: Float,
        format: (Float) -> String, changed: (Float) -> Unit) {
        val labels = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL }
        labels.addView(text(title, 16f, medium = true), LinearLayout.LayoutParams(0, -2, 1f))
        val amount = text(format(value), 14f, colors.accent)
        labels.addView(amount, LinearLayout.LayoutParams(-2, -2).apply { leftMargin = dp(12) })
        add(parent, labels, 4)
        add(parent, SeekBar(context).apply {
            max = 100; progress = ((value - minimum) / (maximum - minimum) * 100).toInt()
            contentDescription = title
            minimumHeight = dp(48)
            progressTintList = ColorStateList.valueOf(colors.accent)
            thumbTintList = ColorStateList.valueOf(colors.accent)
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(seekBar: SeekBar, progress: Int, fromUser: Boolean) {
                    if (fromUser) {
                        val next = minimum + (maximum - minimum) * progress / 100
                        amount.text = format(next); changed(next)
                    }
                }
                override fun onStartTrackingTouch(seekBar: SeekBar) = Unit
                override fun onStopTrackingTouch(seekBar: SeekBar) = Unit
            })
        }, 14)
    }
}
