package io.github.deskswitch.remote.ui

import android.animation.ValueAnimator
import android.app.Activity
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.domain.PointerMode
import io.github.deskswitch.remote.domain.PointerSettings

/** Renders the active screen from the view model and owns view-only state. */
internal class RemoteScreen(
    private val activity: Activity,
    private val content: LinearLayout,
    private val views: RemoteViews,
    private val model: RemoteViewModel,
    private val landscape: Boolean,
    private val preview: Boolean,
    private val openControls: () -> Unit,
) {
    private val colors = views.colors
    private val connections = ConnectionScreens(activity, views, model, landscape)
    val pointer = PointerSurface(activity, content, views, model, landscape)
    private var stateShown: ScreenState? = null
    private var modeButton: ImageButton? = null

    val controls: PointerSettings
        get() = if (preview) stateShown?.controls ?: PointerSettings() else model.state.value.controls

    fun setControls(settings: PointerSettings) {
        if (preview) stateShown?.let { render(it.copy(controls = settings)) }
        else model.controls(settings)
    }

    private fun appBar(state: ScreenState): View = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        val connected = state.connected
        val configuration = activity.resources.configuration
        val compact = configuration.screenWidthDp < 400 || configuration.fontScale > 1.25f
        if (landscape || connected == null || !compact) {
            val logo = ImageView(activity).apply {
                setImageResource(R.drawable.remote_brand_mark)
                scaleType = ImageView.ScaleType.FIT_CENTER
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }
            val size = views.dp(if (landscape) 34 else 42)
            addView(logo, LinearLayout.LayoutParams(size, size).apply { marginEnd = views.dp(8) })
        }
        val title = views.text(activity.getString(R.string.brand), if (landscape) 16f else 20f, medium = true).apply {
            isSingleLine = true
            ellipsize = TextUtils.TruncateAt.END
        }
        val status = views.text(if (connected == null) activity.getString(R.string.phone_remote) else activity.getString(R.string.connected_computer, activity.connectionName(connected)),
            12f, if (connected == null) colors.muted else colors.success).apply {
            isSingleLine = true
            ellipsize = TextUtils.TruncateAt.END
        }
        val titles = if (landscape) LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(title, LinearLayout.LayoutParams(-2, -2))
            addView(status, LinearLayout.LayoutParams(0, -2, 1f).apply { marginStart = views.dp(12) })
        } else views.column().apply {
            views.add(this, title, 2)
            views.add(this, status, 0)
        }
        addView(titles, LinearLayout.LayoutParams(0, -2, 1f))
        if (connected != null) {
            val toggle = views.icon(Glyph.TOUCHPAD, "", colors.accent) {
                val settings = controls
                setControls(settings.copy(mode = alternateMode(settings.mode)))
            }.apply { id = R.id.pointer_mode }
            toggle.background = RemoteStyle.interactive(activity, selected = true)
            modeButton = toggle
            updateModeButton(state.controls.mode)
            addView(toggle, LinearLayout.LayoutParams(views.dp(48), views.dp(48)).apply { marginStart = views.dp(8) })
        }
        addView(views.icon(Glyph.SETTINGS, activity.getString(R.string.control_settings)) { openControls() }.apply { id = R.id.settings },
            LinearLayout.LayoutParams(views.dp(48), views.dp(48)).apply { marginStart = views.dp(8) })
        if (connected != null) addView(views.icon(Glyph.DISCONNECT, activity.getString(R.string.disconnect), colors.danger) {
            pointer.suspendInput()
            model.disconnect()
        }.apply { id = R.id.disconnect }, LinearLayout.LayoutParams(views.dp(48), views.dp(48)).apply { marginStart = views.dp(8) })
    }

    fun render(state: ScreenState) {
        val previous = stateShown
        stateShown = state
        if (previous != null) {
            if (state.connected != null && state.connected == previous.connected && state.error == previous.error) {
                pointer.bind(state.controls, state.previewError)
                updateModeButton(state.controls.mode)
                return
            }
            if (state.pairing != null && state.pairing == previous.pairing) return
            if (state.connecting != null && previous.connecting == state.connecting &&
                previous.pairing == null && previous.connected == null && previous.error == state.error) return
        }
        pointer.clear()
        modeButton = null
        content.removeAllViews()
        activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        views.add(content, appBar(state), if (landscape) 8 else 16)
        when {
            state.pairing != null -> connections.pairing(content, state.pairing)
            state.connected != null -> {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                pointer.show(state)
                pointer.bind(state.controls, state.previewError)
            }
            state.connecting != null -> connections.connecting(content, state.connecting)
            else -> connections.computers(content, state)
        }
        if (!preview && previous != null && previous.connected != state.connected &&
            ValueAnimator.areAnimatorsEnabled()) {
            content.animate().cancel()
            content.alpha = 0f; content.translationY = views.dp(9).toFloat()
            content.animate().alpha(1f).translationY(0f).setDuration(240).setInterpolator(DecelerateInterpolator()).start()
        }
    }

    private fun alternateMode(mode: PointerMode): PointerMode =
        if (mode == PointerMode.TOUCHPAD) PointerMode.JOYSTICK else PointerMode.TOUCHPAD

    private fun modeName(mode: PointerMode): String =
        activity.getString(if (mode == PointerMode.TOUCHPAD) R.string.touchpad else R.string.joystick)

    private fun updateModeButton(mode: PointerMode) {
        val toggle = modeButton ?: return
        if (toggle.tag == mode) return
        val glyph = if (mode == PointerMode.TOUCHPAD) Glyph.TOUCHPAD else Glyph.JOYSTICK
        val label = activity.getString(R.string.pointer_mode_toggle, modeName(mode), modeName(alternateMode(mode)))
        toggle.setImageDrawable(GlyphDrawable(activity, glyph, colors.accent))
        toggle.contentDescription = label
        toggle.tooltipText = label
        toggle.tag = mode
    }
}
