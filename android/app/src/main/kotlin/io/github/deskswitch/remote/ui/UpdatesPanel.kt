package io.github.deskswitch.remote.ui

import android.app.Activity
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ProgressBar
import io.github.deskswitch.remote.BuildConfig
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.data.NativeWire
import io.github.deskswitch.remote.update.UpdateFailure

/** Translates signed-update states into visible actions and progress. */
internal class UpdatesPanel(
    private val activity: Activity,
    private val views: RemoteViews,
    private val updates: UpdateViewModel,
    private val preview: Boolean,
    private var updatesExpanded: Boolean,
    private val onExpanded: (Boolean) -> Unit,
) {
    private val colors = views.colors
    private var applyState: ((UpdateScreenState) -> Unit)? = null
    private var bindingStartup = false

    fun render(state: UpdateScreenState) {
        applyState?.invoke(state)
    }

    fun addTo(list: LinearLayout) {
        val details = views.column().apply { visibility = if (updatesExpanded) View.VISIBLE else View.GONE }
        val heading = views.button(activity.getString(R.string.updates)) {
            updatesExpanded = !updatesExpanded
            onExpanded(updatesExpanded)
            details.visibility = if (updatesExpanded) View.VISIBLE else View.GONE
        }.apply {
            gravity = Gravity.CENTER_VERTICAL or Gravity.START
        }
        views.add(list, heading, 6)
        views.add(list, details, 18)
        views.add(details, views.text(activity.getString(R.string.app_version, BuildConfig.VERSION_NAME), 14f, medium = true), 2)
        views.add(details, views.text(activity.getString(R.string.update_protocol_versions, NativeWire.PROTOCOL, NativeWire.WORKSPACE_PROTOCOL),
            13f, colors.muted), 6)
        val snapshot = if (!preview) updates.state.value else UpdateScreenState()
        val startup = views.controlSwitch(activity.getString(R.string.update_startup), snapshot.startupCheck) {
            if (!preview && !bindingStartup) updates.setStartupCheck(it)
        }
        views.add(details, startup, 6)

        val status = views.text("", 14f, colors.muted)
        val progress = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            progressTintList = android.content.res.ColorStateList.valueOf(colors.accent)
        }
        val check = updateButton(R.string.update_check) { updates.check() }
        val download = updateButton(R.string.update_download, primary = true) { updates.downloadAndInstall() }
        val cancel = updateButton(android.R.string.cancel) { updates.cancelDownload() }
        val permission = updateButton(R.string.update_open_settings) { updates.requestPermission() }
        val install = updateButton(R.string.update_install, primary = true) { updates.install() }
        views.add(details, status, 8)
        views.add(details, progress, 8)
        views.add(details, download, 4)
        views.add(details, check, 4)
        views.add(details, cancel, 4)
        views.add(details, permission, 4)
        views.add(details, install, 4)

        applyState = { state ->
            val update = state.status
            bindingStartup = true
            startup.isChecked = state.startupCheck
            bindingStartup = false
            status.text = updateMessage(update)
            status.visibility = if (status.text.isEmpty()) View.GONE else View.VISIBLE
            progress.visibility = if (update is UpdateStatus.Downloading) View.VISIBLE else View.GONE
            if (update is UpdateStatus.Downloading) progress.progress = update.progress
            check.visibility = if (update == UpdateStatus.Idle || update == UpdateStatus.Current ||
                update == UpdateStatus.Checking || update is UpdateStatus.Failed || update is UpdateStatus.Available)
                View.VISIBLE else View.GONE
            check.isEnabled = update != UpdateStatus.Checking
            download.visibility = if (update is UpdateStatus.Available || update is UpdateStatus.Failed && update.canRetryDownload)
                View.VISIBLE else View.GONE
            cancel.visibility = if (update is UpdateStatus.Downloading) View.VISIBLE else View.GONE
            permission.visibility = if (update == UpdateStatus.PermissionRequired || update is UpdateStatus.HandoffFailed && update.permission)
                View.VISIBLE else View.GONE
            install.visibility = if (update == UpdateStatus.Ready || update == UpdateStatus.InstallFailed ||
                update is UpdateStatus.HandoffFailed && !update.permission)
                View.VISIBLE else View.GONE
        }
        render(snapshot)
    }

    private fun updateButton(title: Int, primary: Boolean = false, action: () -> Unit) =
        views.button(activity.getString(title), primary) {
            if (!preview) action()
        }.apply {
            isSingleLine = false
            ellipsize = null
        }

    private fun updateMessage(status: UpdateStatus): String = when (status) {
        UpdateStatus.Idle -> ""
        UpdateStatus.Checking -> activity.getString(R.string.update_checking)
        UpdateStatus.Current -> activity.getString(R.string.update_current)
        is UpdateStatus.Available -> activity.getString(R.string.update_available, status.update.version)
        is UpdateStatus.Downloading -> activity.getString(R.string.update_progress, status.progress)
        UpdateStatus.Verifying -> activity.getString(R.string.update_verifying)
        UpdateStatus.Ready -> activity.getString(R.string.update_ready)
        UpdateStatus.PermissionRequired, UpdateStatus.AwaitingPermission -> activity.getString(R.string.update_permission)
        UpdateStatus.AwaitingInstall -> activity.getString(R.string.update_confirm_install)
        UpdateStatus.InstallFinished -> activity.getString(R.string.update_installed)
        UpdateStatus.InstallFailed -> activity.getString(R.string.update_error_install_failed)
        is UpdateStatus.HandoffFailed -> activity.getString(R.string.update_error_installer)
        is UpdateStatus.Failed -> activity.getString(when (status.failure) {
            UpdateFailure.NETWORK -> R.string.update_error_network
            UpdateFailure.RATE_LIMIT -> R.string.update_error_rate_limit
            UpdateFailure.RELEASE_DATA -> R.string.update_error_release
            UpdateFailure.CORRUPT_FILE -> R.string.update_error_corrupt
            UpdateFailure.INCOMPATIBLE_APK -> R.string.update_error_incompatible
            UpdateFailure.SIGNER_MISMATCH -> R.string.update_error_signer
            UpdateFailure.STORAGE -> R.string.update_error_storage
        })
    }
}
