package io.github.deskswitch.remote.ui

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import io.github.deskswitch.remote.BuildConfig
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.data.ApkInstaller
import io.github.deskswitch.remote.data.AppearancePreferences
import io.github.deskswitch.remote.data.ComputerDiscovery
import io.github.deskswitch.remote.data.NoiseSessionFactory
import io.github.deskswitch.remote.data.PhoneStore
import io.github.deskswitch.remote.data.PointerPreferences
import io.github.deskswitch.remote.data.UpdatePreferences
import io.github.deskswitch.remote.data.phoneName
import io.github.deskswitch.remote.domain.AppearanceSettings
import io.github.deskswitch.remote.update.GitHubUpdates
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val RESTORE_CONTROLS = "restoreControls"
private const val UPDATES_EXPANDED = "updatesExpanded"

/** Composes the remote and coordinates Android lifecycle and installer hand-offs. */
class RemoteActivity : ComponentActivity() {
    private val model: RemoteViewModel by viewModels {
        object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T = RemoteViewModel(
                PhoneStore(applicationContext),
                { onTrusted -> NoiseSessionFactory(BuildConfig.VERSION_NAME, phoneName(applicationContext), onTrusted) },
                PointerPreferences(applicationContext),
                AppearancePreferences(applicationContext),
            ) as T
        }
    }
    private val installer by lazy { ApkInstaller(applicationContext) }
    private val updates: UpdateViewModel by viewModels {
        object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T = UpdateViewModel(
                BuildConfig.VERSION_NAME, GitHubUpdates(), installer, UpdatePreferences(applicationContext),
            ) as T
        }
    }
    private val updateSystemActivity = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        if (!updates.handingOff) return@registerForActivityResult
        updates.systemReturned(result.resultCode == Activity.RESULT_OK, result.resultCode == Activity.RESULT_CANCELED)
        if (!controlsSheet.isShowing && preview == null) {
            restoreControls = true
            content.post(::restoreSettingsIfRequested)
        }
    }
    private val preview by lazy { RemotePreview.from(this) }
    private lateinit var content: LinearLayout
    private lateinit var screen: RemoteScreen
    private lateinit var controlsSheet: ControlsSheet
    private var discovery: ComputerDiscovery? = null
    private var splash: StartupSplash? = null
    private var restoreControls = false
    private var resumed = false

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(newBase.withAppearance(AppearancePreferences(newBase).load()))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        val landscape = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
        val light = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK != Configuration.UI_MODE_NIGHT_YES
        setTheme(if (light) R.style.LightAppTheme else R.style.AppTheme)
        super.onCreate(savedInstanceState)
        restoreControls = savedInstanceState?.getBoolean(RESTORE_CONTROLS) == true

        val views = RemoteViews(this)
        content = views.column().apply { setBackgroundColor(views.colors.background) }
        screen = RemoteScreen(this, content, views, model, landscape, preview != null, ::openControls)
        controlsSheet = ControlsSheet(
            activity = this,
            views = views,
            updates = updates,
            preview = preview != null,
            currentControls = { screen.controls },
            setControls = screen::setControls,
            currentAppearance = { model.appearance.value },
            onAppearanceChanged = ::changeAppearance,
            onForget = model::forget,
            onDismiss = { if (preview == null) model.foreground(resumed && !restoreControls) },
            onPreviewReady = { view -> preview?.capture(view) },
        ).apply {
            updatesExpanded = savedInstanceState?.getBoolean(UPDATES_EXPANDED) == true
        }
        applyInsets(views, landscape)
        setContentView(content)
        if (savedInstanceState == null && preview == null && model.appearance.value.showSplashOnLaunch) {
            splash = StartupSplash.attach(this, content) { splash = null }
        }
        val fixture = preview
        if (fixture == null) {
            observeModels()
            updates.startup()
            if (restoreControls) content.post(::restoreSettingsIfRequested)
        } else {
            render(fixture.state())
            when {
                fixture.opensControls -> {
                    controlsSheet.updatesExpanded = fixture.expandsUpdates
                    content.post(::openControls)
                }
                fixture.name == "splash" -> {
                    StartupSplash.attach(this, content, heldMillis = fixture.splashMillis)
                    fixture.capture(findViewById(android.R.id.content))
                }
                else -> fixture.capture(content)
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun applyInsets(views: RemoteViews, landscape: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        } else {
            window.decorView.systemUiVisibility = window.decorView.systemUiVisibility or
                View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
        }
        content.setOnApplyWindowInsetsListener { view, insets ->
            val left: Int
            val top: Int
            val right: Int
            val bottom: Int
            val typing: Boolean
            if (Build.VERSION.SDK_INT >= 30) {
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime())
                left = bars.left
                top = bars.top
                right = bars.right
                bottom = bars.bottom
                typing = insets.isVisible(WindowInsets.Type.ime())
            } else {
                left = insets.systemWindowInsetLeft
                top = insets.systemWindowInsetTop
                right = insets.systemWindowInsetRight
                bottom = insets.systemWindowInsetBottom.coerceAtMost(views.dp(48))
                typing = insets.systemWindowInsetBottom > views.dp(150)
            }
            screen.pointer.typing(typing)
            view.setPadding(
                views.dp(20) + left, views.dp(if (landscape) 4 else 8) + top,
                views.dp(20) + right, views.dp(12) + bottom,
            )
            insets
        }
    }

    private fun observeModels() {
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                launch { model.state.collect(::render) }
                launch { updates.state.collect(controlsSheet::renderUpdates) }
                launch {
                    repeatOnLifecycle(Lifecycle.State.RESUMED) {
                        updates.effects.collect(::handleUpdateEffect)
                    }
                }
                launch {
                    model.inputErrors.collect { error ->
                        if (resumed && !controlsSheet.isShowing) Toast.makeText(this@RemoteActivity, error, Toast.LENGTH_SHORT).show()
                    }
                }
                launch { model.previewFrames.collectLatest(::renderPreview) }
            }
        }
    }

    private fun render(state: ScreenState) {
        screen.render(state)
        controlsSheet.updatePreviewError(state.previewError)
    }

    private suspend fun renderPreview(bytes: ByteArray?) {
        val destination = screen.pointer.pad ?: return
        if (bytes == null) {
            destination.preview(null)
            return
        }
        var decoded: Bitmap? = null
        try {
            withContext(Dispatchers.Default) { decoded = PreviewImage.decode(bytes) }
            currentCoroutineContext().ensureActive()
            if (destination === screen.pointer.pad && model.state.value.controls.previewEnabled &&
                model.previewFrames.value === bytes) {
                destination.preview(decoded)
                decoded = null
            }
        } finally {
            decoded?.recycle()
        }
    }

    private fun openControls() {
        if (controlsSheet.isShowing) return
        if (preview == null) model.foreground(false)
        screen.pointer.suspendInput()
        val saved = preview?.let { listOf(it.computer) } ?: model.state.value.saved
        controlsSheet.show(saved, focusAppearance = preview?.focusesAppearance == true)
    }

    private fun restoreSettingsIfRequested() {
        if (!restoreControls || isFinishing || isDestroyed) return
        restoreControls = false
        openControls()
    }

    private fun changeAppearance(appearance: AppearanceSettings) {
        val previous = model.appearance.value
        if (previous == appearance) return
        model.setAppearance(appearance)
        if (previous.theme == appearance.theme && previous.language == appearance.language) return
        restoreControls = true
        controlsSheet.dismiss()
        recreate()
    }

    private fun handleUpdateEffect(effect: UpdateEffect) {
        if (effect is UpdateEffect.StartupNotice) {
            Toast.makeText(this, getString(R.string.update_available, effect.version), Toast.LENGTH_SHORT).show()
            return
        }
        try {
            val intent = when (effect) {
                UpdateEffect.RequestPermission -> installer.permissionIntent()
                is UpdateEffect.OpenInstaller -> installer.installIntent(effect.file)
                is UpdateEffect.StartupNotice -> return
            }
            updateSystemActivity.launch(intent)
        } catch (_: ActivityNotFoundException) {
            updates.handoffFailed()
        } catch (_: SecurityException) {
            updates.handoffFailed()
        } catch (_: IllegalArgumentException) {
            updates.handoffFailed()
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(RESTORE_CONTROLS, restoreControls || controlsSheet.isShowing)
        outState.putBoolean(UPDATES_EXPANDED, controlsSheet.updatesExpanded)
    }

    override fun onStart() {
        super.onStart()
        if (preview != null) return
        model.discovered(emptyList())
        discovery = runCatching {
            ComputerDiscovery(this, { model.discovered(it) }, { code ->
                model.discoveryFailed(code?.let { ScreenIssue.Local(R.string.discovery_failed_code, it) })
            })
        }.onFailure {
            model.discoveryFailed(ScreenIssue.Local(R.string.discovery_unavailable))
        }.getOrNull()
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        screen.pointer.foreground(true)
        if (preview == null) model.foreground(!controlsSheet.isShowing && !restoreControls)
    }

    override fun onPause() {
        resumed = false
        if (preview == null) model.foreground(false)
        screen.pointer.foreground(false)
        super.onPause()
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        val pad = screen.pointer.pad
        if (event.actionMasked == MotionEvent.ACTION_DOWN) pad?.remoteTouch(true)
        val handled = super.dispatchTouchEvent(event)
        if (!handled || event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            pad?.remoteTouch(false)
        }
        return handled
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_ESCAPE && event.action == KeyEvent.ACTION_DOWN && splash?.skip() == true) return true
        return super.dispatchKeyEvent(event)
    }

    override fun onStop() {
        content.animate().cancel()
        discovery?.close()
        discovery = null
        screen.pointer.discardComposition()
        controlsSheet.dismiss()
        if (preview == null && !isChangingConfigurations && !updates.handingOff) model.disconnect()
        super.onStop()
    }

    override fun onDestroy() {
        controlsSheet.dismiss()
        super.onDestroy()
    }
}
