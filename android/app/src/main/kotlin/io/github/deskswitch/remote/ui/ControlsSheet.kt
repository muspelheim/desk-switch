package io.github.deskswitch.remote.ui

import android.animation.ValueAnimator
import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.view.Window
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.CheckBox
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.core.view.doOnLayout
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.domain.AppLanguage
import io.github.deskswitch.remote.domain.AppTheme
import io.github.deskswitch.remote.domain.AppearanceSettings
import io.github.deskswitch.remote.domain.Computer
import io.github.deskswitch.remote.domain.PointerSettings

/** Presents local controls and the active update state in a single sheet. */
internal class ControlsSheet(
    private val activity: Activity,
    private val views: RemoteViews,
    private val updates: UpdateViewModel,
    private val preview: Boolean,
    private val currentControls: () -> PointerSettings,
    private val setControls: (PointerSettings) -> Unit,
    private val currentAppearance: () -> AppearanceSettings,
    private val onAppearanceChanged: (AppearanceSettings) -> Unit,
    private val onForget: (Computer) -> Unit,
    private val onDismiss: () -> Unit,
    private val onPreviewReady: (View) -> Unit,
) {
    private val colors = views.colors
    private var settingsDialog: Dialog? = null
    private var appearancePicker: AlertDialog? = null
    private var updatePanel: UpdatesPanel? = null
    private var previewMessage: TextView? = null
    private var latestPreviewError: String? = null

    var updatesExpanded = false
    val isShowing: Boolean get() = settingsDialog?.isShowing == true

    fun dismiss() {
        appearancePicker?.dismiss()
        settingsDialog?.dismiss()
    }

    fun renderUpdates(state: UpdateScreenState) {
        updatePanel?.render(state)
    }

    fun updatePreviewError(error: String?) {
        latestPreviewError = error
        previewMessage?.apply {
            text = error ?: activity.getString(R.string.preview_help)
            setTextColor(if (error == null) colors.muted else colors.danger)
        }
    }

    private fun themeName(theme: AppTheme): String = activity.getString(when (theme) {
        AppTheme.SYSTEM -> R.string.follow_system
        AppTheme.LIGHT -> R.string.theme_light
        AppTheme.DARK -> R.string.theme_dark
    })

    private fun languageName(language: AppLanguage): String =
        if (language == AppLanguage.SYSTEM) activity.getString(R.string.follow_system) else language.displayName

    private fun appearanceRow(label: String, value: String, open: () -> Unit): View = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(views.dp(14), views.dp(8), views.dp(12), views.dp(8))
        minimumHeight = views.dp(52)
        background = RemoteStyle.interactive(activity)
        addView(views.text(label, 15f, medium = true), LinearLayout.LayoutParams(0, -2, 1f))
        addView(views.text(value, 14f, colors.muted).apply { maxWidth = views.dp(152) })
        addView(ImageView(activity).apply {
            setImageDrawable(GlyphDrawable(activity, Glyph.CHEVRON, colors.muted))
        }, LinearLayout.LayoutParams(views.dp(20), views.dp(20)).apply { marginStart = views.dp(8) })
        contentDescription = "$label · $value"
        isFocusable = true
        setOnClickListener { open() }
    }

    private fun <T> appearanceChoice(title: Int, choices: List<T>, current: T, label: (T) -> String, choose: (T) -> Unit) {
        if (appearancePicker?.isShowing == true) return
        val dialog = AlertDialog.Builder(activity).setTitle(title)
            .setSingleChoiceItems(choices.map(label).toTypedArray(), choices.indexOf(current)) { picker, index ->
                picker.dismiss()
                choose(choices[index])
            }.setNegativeButton(R.string.cancel, null).create()
        appearancePicker = dialog
        dialog.setOnDismissListener { if (appearancePicker === dialog) appearancePicker = null }
        dialog.show()
    }

    fun show(saved: List<Computer>, focusAppearance: Boolean = false) {
        if (settingsDialog?.isShowing == true) return
        val settings = currentControls()
        val sheet = views.column().apply {
            setPadding(views.dp(22), views.dp(20), views.dp(22), views.dp(22))
            background = RemoteStyle.shape(activity, colors.surface, 28f)
        }
        val heading = LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL }
        heading.addView(views.text(activity.getString(R.string.controls), 23f, medium = true), LinearLayout.LayoutParams(0, -2, 1f))
        heading.addView(views.icon(Glyph.CLOSE, activity.getString(R.string.close_settings)) { settingsDialog?.dismiss() }, LinearLayout.LayoutParams(views.dp(48), views.dp(48)).apply { leftMargin = views.dp(8) })
        views.add(sheet, heading, 14)
        val list = views.column()
        updatePanel = UpdatesPanel(activity, views, updates, preview, updatesExpanded) { updatesExpanded = it }
        updatePanel?.addTo(list)
        showPointerSpeed(list, settings)
        showScrolling(list, settings)
        showCursorPreview(list, settings)
        val appearanceTitle = showAppearance(list)
        showSavedConnections(list, saved)
        views.add(list, views.text(activity.getString(R.string.background_help), 12f, colors.muted), 14)
        views.add(list, views.button(activity.getString(R.string.licenses)) {
            val licenses = activity.resources.openRawResource(R.raw.native_licenses).bufferedReader().use { it.readText() }
            AlertDialog.Builder(activity).setTitle(activity.getString(R.string.licenses)).setMessage(licenses).setPositiveButton(activity.getString(R.string.done), null).show()
        }, 0)
        val scroll = ScrollView(activity).apply {
            overScrollMode = View.OVER_SCROLL_NEVER
            scrollBarStyle = View.SCROLLBARS_INSIDE_INSET
            addView(list)
            if (focusAppearance) doOnLayout { scrollTo(0, appearanceTitle.top) }
        }
        views.add(sheet, scroll, 0, 1f)
        val maxHeight = (activity.resources.displayMetrics.heightPixels * 0.84).toInt()
        val dialog = Dialog(activity).apply {
            requestWindowFeature(Window.FEATURE_NO_TITLE)
            setContentView(sheet)
            window?.setBackgroundDrawableResource(android.R.color.transparent)
            window?.setGravity(Gravity.BOTTOM)
            window?.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
            window?.setDimAmount(0.6f)
            setOnDismissListener { dismissed ->
                if (settingsDialog === dismissed) {
                    settingsDialog = null
                    previewMessage = null
                    updatePanel = null
                    onDismiss()
                }
            }
            setOnShowListener {
                window?.setLayout(-1, maxHeight)
                if (preview) window?.decorView?.let(onPreviewReady)
                else if (ValueAnimator.areAnimatorsEnabled()) {
                    sheet.translationY = views.dp(24).toFloat(); sheet.alpha = 0f
                    sheet.animate().translationY(0f).alpha(1f).setDuration(220).setInterpolator(DecelerateInterpolator()).start()
                }
            }
        }
        settingsDialog = dialog
        dialog.show()
    }

    private fun showScrolling(list: LinearLayout, settings: PointerSettings) {
        views.add(list, views.text(activity.getString(R.string.scrolling), 11f, colors.muted, true), 6)
        views.add(list, views.controlSwitch(activity.getString(R.string.double_tap_scroll), settings.doubleTapScroll) { enabled ->
            setControls(currentControls().copy(doubleTapScroll = enabled))
        }, 2)
        views.add(list, views.text(activity.getString(R.string.double_tap_help), 13f, colors.muted), 16)
        views.slider(list, activity.getString(R.string.scroll_gesture_speed), settings.scrollGestureSpeed, 0.5f, 3f, { activity.getString(R.string.speed_multiplier, it) }) {
            setControls(currentControls().copy(scrollGestureSpeed = it))
        }
        views.slider(list, activity.getString(R.string.scroll_joystick_speed), settings.scrollStickSpeed, 0.5f, 3f, { activity.getString(R.string.speed_multiplier, it) }) {
            setControls(currentControls().copy(scrollStickSpeed = it))
        }
        views.add(list, views.controlSwitch(activity.getString(R.string.reverse_scroll), settings.invertScroll) { enabled ->
            setControls(currentControls().copy(invertScroll = enabled))
        }, 22)
    }

    private fun showPointerSpeed(list: LinearLayout, settings: PointerSettings) {
        views.add(list, views.text(activity.getString(R.string.pointer_speed), 11f, colors.muted, true), 10)
        views.slider(list, activity.getString(R.string.touchpad_speed), settings.touchpadSpeed, 0.35f, 3f, { activity.getString(R.string.speed_multiplier, it) }) { value ->
            setControls(currentControls().copy(touchpadSpeed = value))
        }
        views.slider(list, activity.getString(R.string.joystick_speed), settings.joystickSpeed, 300f, 2400f, { activity.getString(R.string.pixels_per_second, it.toInt()) }) { value ->
            setControls(currentControls().copy(joystickSpeed = value))
        }
        views.add(list, views.text(activity.getString(R.string.joystick_speed_help), 13f, colors.muted), 24)
    }

    private fun showCursorPreview(list: LinearLayout, settings: PointerSettings) {
        val fpsControls = views.column()
        views.slider(fpsControls, activity.getString(R.string.preview_frame_rate), settings.previewFps.toFloat(), 1f, 30f,
            { activity.getString(R.string.frames_per_second, kotlin.math.round(it).toInt()) }) { value ->
            setControls(currentControls().copy(previewFps = kotlin.math.round(value).toInt()))
        }
        fpsControls.visibility = if (settings.previewEnabled) View.VISIBLE else View.GONE
        val previewToggle = views.controlSwitch(activity.getString(R.string.cursor_preview), settings.previewEnabled) { enabled ->
            setControls(currentControls().copy(previewEnabled = enabled))
            fpsControls.visibility = if (enabled) View.VISIBLE else View.GONE
            if (enabled && !preview && ValueAnimator.areAnimatorsEnabled()) fpsControls.apply {
                alpha = 0f
                animate().alpha(1f).setDuration(180).start()
            }
        }.apply { contentDescription = activity.getString(R.string.cursor_preview_action) }
        views.add(list, previewToggle, 4)
        views.add(list, views.text(activity.getString(R.string.preview_help), 13f, colors.muted)
            .also { previewMessage = it }, 14)
        views.add(list, fpsControls, 20)
        updatePreviewError(latestPreviewError)
    }

    private fun showAppearance(list: LinearLayout): View {
        val appearance = currentAppearance()
        val title = views.text(activity.getString(R.string.appearance), 11f, colors.muted, true)
        views.add(list, title, 10)
        views.add(list, appearanceRow(activity.getString(R.string.theme), themeName(appearance.theme)) {
            appearanceChoice(R.string.theme, AppTheme.entries, currentAppearance().theme, ::themeName) {
                onAppearanceChanged(currentAppearance().copy(theme = it))
            }
        }, 8)
        views.add(list, appearanceRow(activity.getString(R.string.language), languageName(appearance.language)) {
            appearanceChoice(R.string.language, AppLanguage.entries, currentAppearance().language, ::languageName) {
                onAppearanceChanged(currentAppearance().copy(language = it))
            }
        }, 8)
        views.add(list, CheckBox(activity).apply {
            setText(R.string.show_splash_on_launch)
            textSize = 16f
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            setTextColor(colors.ink)
            minimumHeight = views.dp(52)
            isChecked = appearance.showSplashOnLaunch
            setOnCheckedChangeListener { _, checked ->
                onAppearanceChanged(currentAppearance().copy(showSplashOnLaunch = checked))
            }
        }, 20)
        return title
    }

    private fun showSavedConnections(list: LinearLayout, saved: List<Computer>) {
        if (saved.isEmpty()) return
        views.add(list, views.text(activity.savedHeading(saved), 11f, colors.muted, true), 12)
        saved.forEach { computer ->
            val title = views.text(activity.connectionName(computer), 15f).apply { maxLines = 2 }
            val forget = views.button(activity.getString(R.string.forget)) {
                onForget(computer)
                settingsDialog?.dismiss()
                val message = if (computer.isWorkspaceConnection) R.string.workspace_forgotten else R.string.computer_forgotten
                Toast.makeText(activity, message, Toast.LENGTH_SHORT).show()
            }
            views.add(list, views.row(title, forget), 12)
        }
    }
}
