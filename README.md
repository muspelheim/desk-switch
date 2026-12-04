# Desk Switch

**Your computers. One workspace.** Share input, sound, microphones and clipboard across two, three, four or more computers. Manage every member from one place.

![Desk Switch workspace with four connected computers](docs/workspace-four-computers.png)

Download Desk Switch from [Releases](https://github.com/siarheisinelnikau/desk-switch/releases/latest) for **Windows x86-64** or **Ubuntu 24.04/26.04 x86-64**. Link computers with **+ Add a computer** and confirm matching codes on both ends. Device and workspace protocol numbers determine compatibility; application version numbers can differ. Click a computer in the workspace diagram to switch, **F12** to cycle, or **F11** to return input.

## What it does

- An animated workspace diagram: device hosts connect to shared devices, then onward to receiving computers.
- Keyboard/mouse sharing, arranged screen edges, crossing delay, protected corners and pause.
- All computers' sound on one output, with system and relative volume.
- One physical microphone delivered to virtual microphones.
- Shared text/images; file and folder copies or moves start when pasted, with progress, pause and cancel.
- Direct file sends with cancel and resume.
- Shared HDMI/DisplayPort monitor switching.
- Device choices, preferences and updates from any member.

A connected majority can replace an offline coordinator. Two computers need both online for shared changes. See the [setup, upgrades and limits](docs/guide.md).

<details>
<summary>Startup animation</summary>

A short animation leads into the workspace on a foreground launch: two steel monitors joined by a link, a cursor that crosses from one to the other and wakes its screen, then an iris that opens from the cursor onto the workspace. It follows the theme selected in **Settings**. Select this computer to find **Show splash screen on launch** and **Show splash screen when opening from tray** under **Application**. The second option covers Quick controls opened from the icon and the workspace opened with **Open Desk Switch**. It is off by default. Launching at login keeps Desk Switch in the tray. Click or press **Esc** to go straight to the ending. **Reduce motion** and Windows animation preferences also apply.

![Desk Switch startup animation: two steel monitors joined by a link, the cursor arriving on the right screen as it comes on](docs/startup.png)

</details>

## Quick controls

Left-click the tray icon for a compact workspace diagram, direct computer switching, sharing controls and per-computer volume. Right-click opens the native menu. **X** hides the window in the tray; **Quit application** exits.

Drag the Quick Controls header to move the panel. Desk Switch remembers that position separately from the workspace and file transfer windows. The workspace and file transfer windows also remember their last normal size.

Device connections animate briefly when routes change, then settle. Activity indicators fade in and out; renewed activity reverses a fade from its current opacity. Hidden windows stop rendering. On Windows, the visible keyboard and mouse respond to local physical key presses, clicks, scrolling and movement direction. Input feedback is temporary and is never saved or sent over the network. Expand **Sharing & volume** in the main window for source choices and additional controls.

![Desk Switch tray popup with sharing controls and per-computer volume](docs/workspace-quick-controls.png)

On Ubuntu GNOME, native tray controls work on the first launch: left-click opens the device popup and right-click opens the desktop menu. The popup does not require the bundled GNOME companion or a new desktop login. The optional companion still provides GNOME Wayland clipboard and screen-edge integration; those features can require a new desktop session after installation.

<details>
<summary>Settings</summary>

![Settings for a selected workspace computer](docs/workspace-settings.png)

![Application settings with the Light theme selected](docs/workspace-settings-light.png)

</details>

The 0.11 release line ships Windows and Ubuntu installers only. macOS source remains experimental and has not been verified on physical hardware; no macOS build or update is published for this version. Earlier macOS releases remain available in the release history.

## Android phone remote

Use the experimental Android remote as a touchpad, joystick, and keyboard over Wi-Fi. Pair it with the workspace once. Your input follows the selected Windows or Ubuntu PC.

<p>
  <img src="docs/android-remote.png" width="285" alt="Android touchpad with mouse buttons, scrolling, and keyboard controls">
</p>

[Set up the Android remote](android/README.md).
