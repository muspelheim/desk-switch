package io.github.deskswitch.remote.ui

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.graphics.Typeface
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.Toast
import io.github.deskswitch.remote.R
import io.github.deskswitch.remote.domain.Computer
import io.github.deskswitch.remote.domain.Pairing
import io.github.deskswitch.remote.domain.validManualAddress

internal val Computer.isWorkspaceConnection: Boolean
    get() = workspace != null || advertisedWorkspaceId != null

internal fun Context.connectionName(computer: Computer): String =
    if (computer.isWorkspaceConnection) getString(R.string.workspace_name) else computer.name

internal fun Context.savedHeading(computers: List<Computer>): String =
    getString(if (computers.any { it.workspace != null }) R.string.saved_connections else R.string.saved_computers)

internal class ConnectionScreens(
    private val activity: Activity,
    private val views: RemoteViews,
    private val model: RemoteViewModel,
    private val landscape: Boolean,
) {
    private val colors = views.colors

    fun computers(content: LinearLayout, state: ScreenState) {
        val title = activity.getString(if (landscape) R.string.home_title else R.string.home_title_portrait)
        views.add(content, views.text(title, if (landscape) 26f else 34f, medium = true), 10)
        val hasWorkspace = state.saved.any { it.isWorkspaceConnection } || state.nearby.any { it.isWorkspaceConnection }
        views.add(content, views.text(activity.getString(if (hasWorkspace) R.string.choose_connection else R.string.choose_computer), 15f, colors.muted), 22)
        (state.error?.localized(activity) ?: state.discoveryError?.localized(activity))?.let {
            views.add(content, views.text(it, 14f, colors.danger).apply {
                setPadding(views.dp(15), views.dp(12), views.dp(15), views.dp(12))
                background = RemoteStyle.shape(activity, colors.dangerSurface, 16f, colors.dangerBorder)
            }, 14)
        }
        val list = views.column()
        val known = state.saved
        val nearby = state.nearby
        if (known.isNotEmpty()) {
            views.add(list, views.text(activity.savedHeading(known), 11f, colors.muted, true), 10)
            known.forEach { views.add(list, computerCard(it, activity.getString(R.string.saved_computer)), 10) }
        }
        if (nearby.isNotEmpty()) {
            views.add(list, views.text(activity.getString(R.string.nearby), 11f, colors.muted, true), 10)
            nearby.forEach { views.add(list, computerCard(it, activity.getString(R.string.ready_to_connect)), 10) }
        }
        if (known.isEmpty() && nearby.isEmpty()) {
            val empty = views.column().apply {
                gravity = Gravity.CENTER; setPadding(views.dp(20), views.dp(28), views.dp(20), views.dp(28))
                background = RemoteStyle.shape(activity)
            }
            empty.addView(ImageView(activity).apply { setImageDrawable(GlyphDrawable(activity, Glyph.WIFI, colors.accent)) }, LinearLayout.LayoutParams(views.dp(42), views.dp(42)))
            views.add(empty, views.text(activity.getString(R.string.searching_computers), 16f, medium = true).apply { gravity = Gravity.CENTER; setPadding(0, views.dp(18), 0, 0) }, 8)
            views.add(empty, views.text(activity.getString(R.string.discovery_help), 14f, colors.muted).apply { gravity = Gravity.CENTER }, 0)
            views.add(list, empty, 0)
        }
        views.add(content, ScrollView(activity).apply { isFillViewport = false; overScrollMode = View.OVER_SCROLL_NEVER; addView(list) }, 16, 1f)
        views.add(content, views.button(activity.getString(R.string.add_computer), primary = known.isEmpty() && nearby.isEmpty(), glyph = Glyph.ADD) { address() }.apply { id = R.id.connect }, 0)
    }

    private fun computerCard(computer: Computer, status: String): View = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL
        setPadding(views.dp(16), views.dp(16), views.dp(16), views.dp(16))
        background = RemoteStyle.interactive(activity)
        minimumHeight = views.dp(92); isClickable = true; isFocusable = true
        val name = activity.connectionName(computer)
        val address = if (computer.isWorkspaceConnection) activity.getString(R.string.workspace_via, computer.name) else computer.host
        contentDescription = activity.getString(R.string.connect_to, name, address)
        val art = ImageView(activity).apply {
            setImageDrawable(GlyphDrawable(activity, Glyph.COMPUTER, colors.accent))
            setPadding(views.dp(12), views.dp(12), views.dp(12), views.dp(12))
            background = RemoteStyle.shape(activity, colors.accentSurface, 15f, null)
        }
        addView(art, LinearLayout.LayoutParams(views.dp(54), views.dp(54)).apply { rightMargin = views.dp(14) })
        val titles = views.column()
        views.add(titles, views.text(name, 17f, medium = true).apply { maxLines = if (computer.isWorkspaceConnection) 2 else 1; ellipsize = TextUtils.TruncateAt.END }, 4)
        val savedWorkspace = computer.workspace != null
        views.add(titles, views.text(if (savedWorkspace) activity.getString(R.string.saved_workspace) else status, 12f, colors.muted), 3)
        views.add(titles, views.text(address, 11f, colors.muted).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }, 0)
        addView(titles, LinearLayout.LayoutParams(0, -2, 1f))
        addView(ImageView(activity).apply { setImageDrawable(GlyphDrawable(activity, Glyph.CHEVRON, colors.muted)) }, LinearLayout.LayoutParams(views.dp(22), views.dp(22)))
        RemoteStyle.press(this)
        setOnClickListener { model.connect(computer) }
    }

    fun pairing(content: LinearLayout, pairing: Pairing) {
        val card = FrameLayout(activity).apply {
            background = RemoteStyle.shape(activity, colors.surface, 26f)
            addView(views.column().apply {
                gravity = Gravity.CENTER
                addView(views.text(activity.getString(R.string.pairing_code), 11f, colors.muted, true).apply { gravity = Gravity.CENTER })
                addView(views.text(pairing.code, 44f, colors.accent).apply {
                    typeface = Typeface.MONOSPACE; gravity = Gravity.CENTER
                    isSingleLine = true
                    setAutoSizeTextTypeUniformWithConfiguration(20, 44, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
                    setPadding(views.dp(8), views.dp(20), views.dp(8), views.dp(12))
                })
                addView(views.text(activity.getString(R.string.confirm_both), 13f, colors.muted).apply { gravity = Gravity.CENTER })
            }, FrameLayout.LayoutParams(-1, -2, Gravity.CENTER))
        }
        val approve = views.button(activity.getString(R.string.codes_match), true, Glyph.CHECK) { model.approve(true) }.apply { id = R.id.pair }
        val cancel = views.button(activity.getString(R.string.cancel)) { model.approve(false) }
        if (landscape) {
            val body = LinearLayout(activity).apply { orientation = LinearLayout.HORIZONTAL }
            body.addView(card, LinearLayout.LayoutParams(0, -1, 1f).apply { rightMargin = views.dp(18) })
            val actions = views.column()
            views.add(actions, views.text(activity.getString(R.string.check_code_short, pairing.computer.name), 15f, colors.muted), 16)
            views.add(actions, approve, 10); views.add(actions, cancel, 0)
            body.addView(actions, LinearLayout.LayoutParams(views.dp(210), -2))
            views.add(content, body, 0, 1f)
        } else {
            views.add(content, views.text(activity.getString(R.string.confirm_pairing), 30f, medium = true), 12)
            views.add(content, views.text(activity.getString(R.string.check_code, pairing.computer.name), 16f, colors.muted), 20)
            views.add(content, card, 20, 1f)
            views.add(content, approve, 10); views.add(content, cancel, 0)
        }
    }

    fun connecting(content: LinearLayout, computer: Computer) {
        views.add(content, views.text(activity.getString(R.string.connecting), 29f, medium = true), 12)
        views.add(content, views.text(activity.getString(R.string.confirm_connection, computer.name), 16f, colors.muted), 20)
        views.add(content, FrameLayout(activity).apply {
            addView(ProgressBar(activity).apply { indeterminateTintList = android.content.res.ColorStateList.valueOf(colors.accent) },
                FrameLayout.LayoutParams(views.dp(42), views.dp(42), Gravity.CENTER))
        }, 20, 1f)
        views.add(content, views.button(activity.getString(R.string.cancel)) { model.disconnect() }, 0)
    }

    private fun address() {
        val input = EditText(activity).apply {
            id = R.id.address; hint = "192.168.1.20"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            isSingleLine = true; setPadding(views.dp(20), views.dp(16), views.dp(20), views.dp(16))
        }
        AlertDialog.Builder(activity).setTitle(activity.getString(R.string.add_computer)).setMessage(activity.getString(R.string.address_prompt)).setView(input)
            .setNegativeButton(activity.getString(R.string.cancel), null).setPositiveButton(activity.getString(R.string.connect)) { _, _ ->
                val host = input.text.toString().trim()
                if (validManualAddress(host)) model.connect(Computer(activity.getString(R.string.computer), host))
                else Toast.makeText(activity, activity.getString(R.string.address_prompt), Toast.LENGTH_SHORT).show()
            }.show()
    }
}
