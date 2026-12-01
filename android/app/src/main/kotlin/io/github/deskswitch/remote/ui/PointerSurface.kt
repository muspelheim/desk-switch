package io.github.deskswitch.remote.ui

import android.app.Activity
import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.domain.PointerSettings

/** Binds the active pointer, scroll stick and IME to a remote session. */
internal class PointerSurface(
    private val activity: Activity,
    private val content: LinearLayout,
    private val views: RemoteViews,
    private val model: RemoteViewModel,
    private val landscape: Boolean,
) {
    val pad: TouchpadView? get() = touchpad
    private val colors = views.colors
    private var touchpad: TouchpadView? = null
    private var scrollStick: ScrollStickView? = null
    private var keyboard: RemoteKeyboard? = null
    private var keyboardButton: Button? = null
    private var shortcuts: View? = null
    private var remotePreviewError: TextView? = null
    private var previewError: String? = null
    private var typing = false
    private var inForeground = false

    private fun mouseButton(label: String, glyph: Glyph, code: Int): View {
        val compact = landscape || activity.resources.configuration.screenWidthDp <= 360 || activity.resources.configuration.fontScale > 1.25f
        if (compact) return views.icon(glyph, label, colors.ink) { clickRemote(code) }
        return views.button(label, glyph = glyph) { clickRemote(code) }.apply {
            setPaddingRelative(views.dp(8), paddingTop, views.dp(8), paddingBottom)
            compoundDrawablePadding = views.dp(5)
            isSingleLine = false
            maxLines = 2
        }
    }

    fun show(state: ScreenState) {
        val settings = state.controls
        previewError = state.previewError
        val root = LinearLayout(activity).apply { orientation = if (landscape) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL }
        val surface = views.column()
        views.add(surface, views.text(previewError.orEmpty(), 13f, colors.danger).apply {
            maxLines = 3
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            visibility = if (previewError == null || typing) View.GONE else View.VISIBLE
            remotePreviewError = this
        }, 8)
        val pad = TouchpadView(activity, model::input).apply {
            id = R.id.touchpad
            preferences(settings)
            setHintForeground(inForeground)
            touchpad = this
        }
        views.add(surface, pad, if (landscape) 0 else 12, 1f)
        val controls = views.column()
        val left = mouseButton(activity.getString(R.string.left_click), Glyph.LEFT_CLICK, 272)
        val right = mouseButton(activity.getString(R.string.right_click), Glyph.RIGHT_CLICK, 273)
        val stick = ScrollStickView(activity) { input ->
            touchpad?.noteRemoteActivity()
            model.input(input)
        }.apply { preferences(settings); scrollStick = this }
        val clicks = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(left, LinearLayout.LayoutParams(0, views.dp(52), 1f))
            addView(stick, LinearLayout.LayoutParams(views.dp(72), views.dp(52)).apply {
                marginStart = views.dp(8); marginEnd = views.dp(8)
            })
            addView(right, LinearLayout.LayoutParams(0, views.dp(52), 1f))
        }
        views.add(controls, clicks, 10)
        val shortcutButtons = arrayOf(
            views.button(activity.getString(R.string.key_back)) { touchpad?.noteRemoteActivity(); model.chord(56, 105) },
            views.button(activity.getString(R.string.key_space)) { tapRemote(57) },
            views.button(activity.getString(R.string.key_enter)) { tapRemote(28) },
        )
        if (landscape) shortcutButtons.forEach { key ->
            key.textSize = 13f
            key.setPaddingRelative(views.dp(4), key.paddingTop, views.dp(4), key.paddingBottom)
        }
        views.add(controls, views.row(*shortcutButtons).also { shortcuts = it }, 10)
        views.add(controls, views.button(activity.getString(R.string.keyboard), true, Glyph.KEYBOARD) {
            touchpad?.noteRemoteActivity()
            if (typing) hideKeyboard(false) else showKeyboard()
        }.apply { id = R.id.keyboard; keyboardButton = this }, 0)
        if (landscape) {
            root.addView(surface, LinearLayout.LayoutParams(0, -1, 1f).apply { rightMargin = views.dp(14) })
            root.addView(controls, LinearLayout.LayoutParams(views.dp(190), -2))
        } else {
            root.addView(surface, LinearLayout.LayoutParams(-1, 0, 1f))
            root.addView(controls, LinearLayout.LayoutParams(-1, -2))
        }
        views.add(content, root, 0, 1f)
    }

    fun bind(settings: PointerSettings, error: String?) {
        touchpad?.preferences(settings)
        scrollStick?.preferences(settings)
        previewError = error
        remotePreviewError?.text = error.orEmpty()
        applyTypingLayout()
    }

    fun typing(active: Boolean) {
        typing = active
        applyTypingLayout()
    }

    fun foreground(active: Boolean) {
        inForeground = active
        touchpad?.setHintForeground(active)
        if (!active) {
            touchpad?.preview(null)
            touchpad?.cancelInteractions(false)
            scrollStick?.cancelInteraction()
        }
    }

    fun clear() {
        touchpad?.cancelInteractions(false)
        scrollStick?.cancelInteraction()
        keyboard?.discardComposition()
        touchpad = null
        scrollStick = null
        keyboard = null
        keyboardButton = null
        shortcuts = null
        remotePreviewError = null
    }

    fun suspendInput() {
        touchpad?.cancelInteractions(false)
        scrollStick?.cancelInteraction()
        hideKeyboard()
    }

    fun discardComposition() {
        keyboard?.discardComposition()
    }

    private fun applyTypingLayout() {
        shortcuts?.visibility = if (typing) View.GONE else View.VISIBLE
        remotePreviewError?.visibility = if (typing || previewError == null) View.GONE else View.VISIBLE
        keyboardButton?.apply {
            text = if (typing) activity.getString(R.string.hide_keyboard) else activity.getString(R.string.keyboard)
            contentDescription = text
        }
        touchpad?.minimumHeight = views.dp(if (typing) 70 else 120)
    }
    private fun hideKeyboard(discard: Boolean = true) {
        keyboard?.let { (activity.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(it.windowToken, 0) }
        if (discard) keyboard?.discardComposition()
    }
    private fun clickRemote(code: Int) {
        touchpad?.noteRemoteActivity()
        model.click(code)
    }
    private fun tapRemote(code: Int) {
        touchpad?.noteRemoteActivity()
        model.tap(code)
    }
    private fun showKeyboard() {
        touchpad?.cancelInteractions()
        scrollStick?.cancelInteraction()
        if (keyboard == null) {
            keyboard = RemoteKeyboard(activity, { value ->
                touchpad?.noteRemoteActivity()
                runCatching { model.text(value) }.onFailure {
                    Toast.makeText(activity, activity.getString(R.string.text_too_long), Toast.LENGTH_SHORT).show()
                }
            }, ::tapRemote).also { content.addView(it, ViewGroup.LayoutParams(1, 1)) }
        }
        keyboard?.let { editor ->
            editor.requestFocus()
            (activity.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager)
                .showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT)
        }
    }
}
