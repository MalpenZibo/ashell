---
sidebar_position: 7
---

# Settings

This module provides access to system settings like audio, network, bluetooth,  
battery, power profile and idle inhibitor.

It displays in the status bar indicators about:

- Audio volume
- Microphone volume
- Network status
- Bluetooth connection status
- Battery status
- Peripheral battery status
- Screen brightness
- Power profile
- Idle inhibitor status
- VPN connection status

And lets you interact with these settings:

- Change audio and microphone volume
- Change audio output and input devices
- Toggle network connection
- Enter the Wi-Fi password NetworkManager or IWD asks for
- Toggle VPN connection
- Toggle airplane mode
- Change brightness
- Change the keyboard backlight
- Toggle bluetooth
- Change power profile
- Toggle idle inhibitor
- Lock the screen
- Suspend, hibernate, logout, reboot, or shutdown the system

## Battery Details

Clicking the battery in the settings menu opens a submenu with the battery's
health (its current full capacity compared to the design capacity) and charge
cycles, followed by the batteries of connected peripherals. The battery tooltip
in the bar shows the same health and cycle count.

Health and cycles are shown only when UPower reports them: cycles need a single
system battery and a driver that counts them. To hide them, see
[Battery Health](#battery-health).

You can configure this module.

With the `lock_cmd` option you can set a command to lock  
the system, if not set the related button will not appear.

With the `shutdown_cmd`, `suspend_cmd`, `reboot_cmd`, and `logout_cmd`,
you can change the related commands to
shut down, suspend, reboot, or log out of the system.  
These parameters are optional and have the following default values:

```toml
shutdown_cmd = "shutdown now"
suspend_cmd = "systemctl suspend"
reboot_cmd = "systemctl reboot"
logout_cmd = "loginctl kill-user $(whoami)"
```

The `lock_cmd` parameter is optional. If not set, or set to an empty string, the lock button will not appear.

On systems where the built-in executable is missing, ashell retries the same
power action through `loginctl` once. This only applies while the command is
still the default one shown above, and only when the shell reports the
executable as not found (exit status 127):

| Built-in default | Fallback |
| ---------------- | -------- |
| `shutdown now` | `loginctl poweroff` |
| `systemctl suspend` | `loginctl suspend` |
| `systemctl reboot` | `loginctl reboot` |

Custom commands are always used verbatim, and other failures (permissions,
inhibitor locks, unsupported sleep states) do not trigger the fallback. Set the
`*_cmd` options explicitly when your system needs a different implementation.
Hibernate has no built-in default, so on elogind set
`hibernate_cmd = "loginctl hibernate"` if you want that button.

The `hibernate_cmd` parameter is optional. If not set, or set to an empty string, the hibernate button will not appear.

With the `audio_sinks_more_cmd` and `audio_sources_more_cmd`  
options you can set commands to open the audio settings  
for sinks and sources, if not set the related buttons will not appear.  
When configured, right-clicking the speaker or microphone indicators (or their quick settings buttons) launches the respective command immediately.

With the `audio_sink_post_switch_cmd` and `audio_source_post_switch_cmd` options
you can set commands that are automatically executed after switching the audio output or input device.
This is useful for working around PipeWire or WirePlumber issues where audio doesn't
properly route to the new device without a service restart.

The command is executed asynchronously (fire-and-forget) via `bash -c` once the device
selected in the menu has become the new default. If the audio server picks a different
device instead (for example an output with nothing connected), the command is not run.

```toml
[settings]
audio_sink_post_switch_cmd = "systemctl --user restart wireplumber"
```

With the `wifi_more_cmd`, `vpn_more_cmd` and `bluetooth_more_cmd` options  
you can set commands to open the network, VPN and bluetooth settings.  
Right-clicking the Wi-Fi, VPN, Bluetooth or airplane-mode quick settings buttons (and the Wi-Fi indicator in the bar) triggers these commands directly when they are set.

Optional command fields in this module treat empty or whitespace-only strings as unset.

With the `remove_airplane_btn` option you can remove the airplane mode button.

With the `remove_idle_btn` option you can remove the idle inhibitor button.

With the `remove_dnd_btn` option you can remove the do not disturb button.
The button is only shown when the [Notifications](notifications.md) module is
part of the bar layout, since do not disturb only applies while ashell is the
notification daemon.

## Airplane Mode

Airplane mode is on when every Wi-Fi and Bluetooth radio is blocked through the
kernel rfkill switches, in software or by a hardware switch, whoever blocked them.
Turning it on soft-blocks all of them, like `rfkill block wlan` and
`rfkill block bluetooth`; turning it off unblocks them. A radio blocked by a
hardware switch stays off, and so does airplane mode, until the switch is
released. Other radio types, such as mobile broadband, are left alone.

Only the radios present count. On a machine without Bluetooth, turning Wi-Fi off
also turns airplane mode on.

It does not need NetworkManager or IWD: both follow the rfkill switches. Wi-Fi
that was turned off in NetworkManager before airplane mode stays off after it.
While airplane mode is on, the network indicator in the bar still shows an
active wired connection.

Changing the switches needs write access to `/dev/rfkill`: systemd grants it to
the user of the active seat, on other systems add the user to the `rfkill`
group. Without that access, or without Wi-Fi and Bluetooth rfkill switches,
airplane mode turns the radios off through their own toggles instead: Wi-Fi in
NetworkManager or IWD, Bluetooth in BlueZ. It is then on while both are off.
The button is hidden only when there is neither a Wi-Fi device nor a Bluetooth
adapter to turn off.

## Wi-Fi Passwords

When NetworkManager or IWD needs the password of a Wi-Fi network, for example
because the password of a saved network changed, ashell asks for it in its
password dialog. If the settings menu is open, the dialog shows in it and the
menu stays open. If it is closed, it opens directly on the dialog, where it was
last opened, and closes again once you confirm or cancel. Before the menu was
ever opened, it opens on the first bar: at its left edge when the settings
module is on the left of the bar, at its right edge otherwise. While the bar is
hidden, ashell leaves the question to other agents.

A menu that opens by itself does not take the keyboard: you may be typing in
another application, and your text would end up in the password. Click or tap
the password field to type in it; Escape works from then on too. In a menu
you opened, the field takes the keyboard at once.

The menu only asks the compositor for the keyboard on demand, so a compositor
decides when to hand it over: those that give it on a click, like niri, never
take it from the application you are typing in. A compositor that focuses such
a menu as soon as it appears takes the keyboard then, but the password field
is still not focused, so what you type does not reach it.

Cancelling the dialog stops the connection attempt. So does closing a menu you
opened without answering, with Escape, a click outside, the settings button or
by opening another menu. Closing a menu that opened by itself leaves the
question to the other agents running instead, since a click meant for another
application closes it too: without one, NetworkManager or IWD gives up on the
connection. If another network is waiting for a password, the menu then opens
again with its dialog. A menu that goes away with its bar, when a
monitor is unplugged for example, does not cancel anything: the dialog opens
again on another bar.

With NetworkManager, ashell is a secret agent, like the GNOME and KDE desktops.
It answers only the passwords of WPA, WPA2 and WPA3 Personal networks, and only
when NetworkManager allows asking. VPN, 802.1X enterprise and other secrets are
left to the other agents running, such as nm-applet or the agent of a desktop.
ashell stores no passwords: NetworkManager saves the one you type in the
connection profile, unless the profile marks the password as owned by an agent
or not to be saved, in which case NetworkManager asks again next time.
NetworkManager accepts one ashell per user as an agent: a second ashell of the
same user does not ask for passwords.

With IWD, ashell asks when IWD has no passphrase for a network it joins, for
example when the saved one was rejected the last time.

Passwords are asked for only while the settings module is in the bar and
`network_backend` is not `disabled`. To leave them all to another agent, such as
nm-applet, turn the agent off:

```toml
[settings]
wifi_password_agent = false
```

## Share Wi-Fi

When connected to a Wi-Fi network via NetworkManager, a small QR-code button appears
next to the active network row in the Wi-Fi sub-menu. Clicking it opens a popup
showing the SSID, a QR code encoding a standard `WIFI:T:<auth>;S:<ssid>;P:<password>;;`
payload, and the plaintext password. Scanning the QR code with another device lets it
join the network without typing the password.

The authentication type follows the connection profile's `key-mgmt`: `WPA` for
WPA/WPA2 personal and `SAE` for WPA3 personal. Networks marked as hidden also get an
`H:true;` field, without which a scanner would not find them.

This feature is only available when using the NetworkManager backend. The button is
hidden when ashell falls back to another backend.

The QR code follows the ZXing WIFI URI format. Note that SSID and password are
escaped using the ZXing reserved characters (`\ ; , : "`); non-ASCII characters are
not hex-encoded, so QR scanners may not correctly parse networks whose SSID or
password contains non-ASCII characters.

Notes and limitations:

- The password is fetched via
  `org.freedesktop.NetworkManager.Settings.Connection.GetSecrets`, gated by the
  `org.freedesktop.NetworkManager.settings.modify.system` polkit action. Users in an
  active local session are implicitly authorized; otherwise polkit may prompt for
  authentication or deny the request.
- For open (password-less) networks the QR encodes `WIFI:T:nopass;S:<ssid>;;` and a
  "no password required" notice is shown.
- If the passphrase cannot be read — the secret is owned by an agent, stored with
  `psk-flags` set to not-saved, or polkit denies the request — the dialog says so
  instead of showing a QR code. A secured network is never presented as open.
- Authentication methods that a `WIFI:` URI cannot carry (802.1X enterprise, OWE, and
  static WEP) are reported as unsupported rather than encoded.

## Tooltips

By default, hovering over the status bar indicators shows a tooltip describing
each one. With the `enable_tooltips` option you can disable these hover tooltips.
It only affects the settings indicators: [custom modules](./custom_module.md#tooltip)
show a tooltip whenever their `listen_cmd` sends one.

The default value is `true`.

```toml
[settings]
enable_tooltips = false
```

## Indicator Format Options

With the format options you can customize how different indicators are displayed in the status bar.

Every format option accepts the same set of values, but not every indicator has
something meaningful to show for each of them. The values are:

| Value | Shows |
| --- | --- |
| `Icon` | Only the icon |
| `Percentage` (alias `Value`) | Only the value (percentage, count, or strength) |
| `IconAndPercentage` (alias `IconAndValue`) | The icon followed by the value |
| `Time` | Only the remaining time (battery indicators) |
| `IconAndTime` | The icon followed by the remaining time |
| `Name` | Only the name |
| `IconAndName` | The icon followed by the name |
| `PercentageAndTime` | The value followed by the remaining time (battery indicators) |
| `IconAndPercentageAndTime` | The icon, the value and the remaining time |

:::info
`Name` and `IconAndName` show a name for the **network** (SSID) and
**peripheral** (device name) indicators; every other indicator keeps showing
its value: `Name` behaves like `Percentage` and `IconAndName` like
`IconAndPercentage`.

The defaults are not uniform either: `battery_format` defaults to
`IconAndPercentage`, every other format option defaults to `Icon`.
:::

### Battery Format

With the `battery_format` option you can customize the battery indicator format.

The possible values are:

- `Icon` - Show only the battery icon
- `Percentage` - Show only the battery percentage
- `IconAndPercentage` - Show both the battery icon and percentage (default)
- `Time` - Show smart time display (time to full when charging, time to empty when discharging, the percentage when full)
- `IconAndTime` - Show battery icon with smart time display
- `PercentageAndTime` - Show the battery percentage along with smart time display
- `IconAndPercentageAndTime` - Show battery icon with battery percentage and smart time display
- `Name` - Accepted, but a battery has no name: renders like `Percentage`
- `IconAndName` - Accepted, but renders like `IconAndPercentage`

```toml
[settings]
battery_format = "IconAndPercentage"
```

### Battery Hide When Full

With the `battery_hide_when_full` option you can hide the battery indicator when the battery is fully charged.

The default value is `false`.

```toml
[settings]
battery_hide_when_full = true
```

### Battery Time Display Behavior

The `Time` and `IconAndTime` formats provide intelligent time display:

- **When charging**: Shows time until full (e.g., "45m", "2h 15m")
- **When discharging**: Shows time until empty (e.g., "1h 30m", "3h 45m")
- **When charging or discharging with no estimate yet**: Shows "Calculating..." (translated),
  for both the system battery and peripherals
- **Otherwise** (full or at 100%, not charging, unknown): Shows the plain percentage

`PercentageAndTime` and `IconAndPercentageAndTime` append the same time to the
percentage, and show only the percentage when there is no time to add.

```toml
[settings]
# Show time only for system battery
battery_format = "Time"

# Show icon + time for peripheral batteries
peripheral_battery_format = "IconAndTime"

# Example outputs:
# Charging: "45m" or "🔋 45m"
# Discharging: "2h 15m" or "🔋 2h 15m"
# Full: "100%" or "🔋 100%"
```

### Peripheral Battery Format

In the same way it's possible to customize the peripheral battery indicator
format with the `peripheral_battery_format` option. It accepts the same values;
`Name` and `IconAndName` show the device name.

The default value is `Icon`.

With the `peripheral_indicators` you can decide which peripheral battery indicators
are shown in the status bar.

The possible values are:

- `All` - Show all peripheral battery indicators (default)
- `Specific` - Show only the peripheral battery indicators in the specified categories.
  The possible categories are:
  - `Keyboard`
  - `Mouse`
  - `Headphones`
  - `Gamepad`

```toml
[settings]
battery_format = "IconAndPercentage"
peripheral_battery_format = "Icon"
peripheral_indicators = { Specific = ["Gamepad", "Keyboard"] }
audio_indicator_format = "Icon"
microphone_indicator_format = "Icon"
network_indicator_format = "Icon"
bluetooth_indicator_format = "Icon"
```

### Peripheral Expanded By Default

When set to `true`, the battery submenu (battery details and peripheral batteries) will be open by default when opening the settings menu.

The default value is `false`.

```toml
[settings]
peripheral_expanded_by_default = true
```

### Battery Health

With the `battery_health` option you can hide the battery's health and charge
cycles, from both the battery tooltip and the battery submenu. The battery in
the settings menu then opens the submenu only when peripheral batteries are
connected.

The default value is `true`.

```toml
[settings]
battery_health = false
```

### Audio Format

With the `audio_indicator_format` option you can customize the audio volume indicator format.
The value it shows is the current output volume as a percentage.

The default value is `Icon`.

```toml
[settings]
audio_indicator_format = "IconAndPercentage"
```

### Volume Step

With the `volume_step` option you can configure the increment/decrement step for volume IPC commands (`volume-up` / `volume-down`).

The default value is `5` (percent). Valid range: 1–50.

```toml
[settings]
volume_step = 10
```

### Max Volume

With the `max_volume` option you can allow volume to exceed 100% hardware level. When set above 100, the slider extends beyond normal range and visual overdrive indicators appear (red slider fill, overdrive icon).

The default value is `100`. Valid range: 1–200.

```toml
[settings]
max_volume = 150
```

### Microphone Format

With the `microphone_indicator_format` option you can customize the microphone volume indicator format.

The default value is `Icon`.

```toml
[settings]
microphone_indicator_format = "IconAndPercentage"
```

### Network Format

With the `network_indicator_format` option you can customize the network connection indicator format.
For WiFi connections, this shows the signal strength as a percentage.
You can also use `Name` or `IconAndName` to display the connected network name (the SSID for WiFi
connections, the interface name for wired connections, or the VPN name for VPN connections).

The default value is `Icon`.

```toml
[settings]
network_indicator_format = "IconAndPercentage"
# or, to show the SSID next to the wifi icon:
# network_indicator_format = "IconAndName"
```

### Network Backend

With the `network_backend` option you can control which backend ashell uses for
the network module.

The default value is `auto`: ashell checks whether NetworkManager or IWD owns
its D-Bus name and initializes the first one it finds. If neither service is
present, ashell logs once and waits for one to appear instead of retrying every
few seconds. If the service in use stops, the network indicator and menu are
hidden until one is back. NetworkManager is preferred when both are available,
which is also the case when NetworkManager uses IWD as its Wi-Fi backend.

Set `network_backend = "disabled"` to disable the network service completely. This
is useful on hosts that use systemd-networkd, dhcpcd or another tool, or when
you manage networking elsewhere and do not want ashell to connect to the bus.
With `disabled`, the network indicator and menu are not backed by a service, and
ashell does not answer Wi-Fi password requests. The airplane mode button does not
depend on it and stays available.

```toml
[settings]
network_backend = "auto"  # default
# network_backend = "disabled"
```

### Bluetooth Format

With the `bluetooth_indicator_format` option you can customize the bluetooth indicator format.
The value it shows is the number of connected devices.

The indicator is only rendered while Bluetooth is on. When no device is
connected there is no count to show, so the bar falls back to a plain Bluetooth
icon whatever format you set.

The default value is `Icon`.

```toml
[settings]
bluetooth_indicator_format = "IconAndValue"
```

### Brightness Format

With the `brightness_indicator_format` option you can customize the brightness indicator format.

The default value is `Icon`.

```toml
[settings]
brightness_indicator_format = "IconAndPercentage"
```

## Keyboard Backlight

With the `keyboard_backlight_slider` option you can show a slider for the
built-in keyboard backlight, right below the brightness slider.

The default value is `false`.

```toml
[settings]
keyboard_backlight_slider = true
```

The slider is only rendered when the option is enabled **and** UPower reports a
built-in keyboard backlight, so enabling it on a machine without one changes
nothing. USB and Bluetooth keyboards are not covered: they handle their own
backlight through firmware shortcuts.

Clicking the icon on the left of the slider toggles the backlight off and back
on, restoring the level it had before it was switched off. Scrolling over the
slider changes the level in 5% steps.
## Status Bar Indicators

With the `indicators` option you can customize which status indicators
are displayed in the status bar and in what order they appear.

Available indicators are:

- `IdleInhibitor` - Shows an icon when idle inhibitor is active
- `PowerProfile` - Shows the current power profile icon
- `Audio` - Shows the audio volume level icon
- `Microphone` - Shows the microphone volume level and mute status
- `Network` - Shows the network connection status icon
- `Vpn` - Shows the VPN connection status icon
- `Bluetooth` - Shows a Bluetooth icon when connected to at least one device
- `Battery` - Shows the battery level and charging status
- `PeripheralBattery` - Shows the peripheral battery status
- `Brightness` - Shows the current brightness level

```toml
[settings]
# Customize which indicators to show and their order
indicators = ["Battery", "Bluetooth", "Network", "Audio", "Microphone"]

# The default, for reference (shown in this order):
indicators = ["IdleInhibitor", "PowerProfile", "Audio", "Microphone", "Bluetooth", "Network", "Vpn", "Battery"]
```

## Custom Buttons

You can add custom buttons to the settings panel using the `CustomButton` configuration.
These buttons can execute commands when clicked.

### Button Behavior

- If `status_command` is provided, the button acts as a **toggle** with visual state tracking
- If `status_command` is not provided, the button acts as a **launcher** (simple command execution)

An empty or whitespace-only `status_command` is treated as not provided.

### Configuration

| Field            | Required | Description                                                 |
| ---------------- | -------- | ----------------------------------------------------------- |
| `name`           | Yes      | Display name of the button                                  |
| `icon`           | Yes      | Icon to display (Unicode emoji or Nerd Font symbol)         |
| `command`        | Yes      | Shell command to execute when button is clicked             |
| `status_command` | No       | Command to check if toggle is active (exit code 0 = active) |
| `tooltip`        | No       | Tooltip text shown on hover                                 |

#### Icon Support

The `icon` field accepts:

- **Unicode emoji**: `⌨️`, `🖥️`, `📁`, `🌐`, etc.
- **Nerd Font symbols**: `󰌓`, ``, ``, etc. (requires Nerd Font installed)

Both are rendered using the `Symbols Nerd Font` and will display correctly in the UI.

#### Command Execution

Both `command` and `status_command` are executed through **bash shell** (`bash -c`), which means you can use:

- Shell features: pipes (`|`), redirects (`>`), logical operators (`&&`, `||`)
- Environment variables: `$HOME`, `$USER`, etc.
- Globs: `*.txt`, `~/Documents/*`

:::warning Security Note
Commands are executed with your user privileges. Be careful with commands from untrusted sources, as they have full shell access.
:::

#### Status Command Timeout

Each `status_command` has a **1 second timeout**. If the command doesn't complete within this time:

- The button will be shown as inactive
- The process will be killed automatically
- An error will be logged for debugging

```toml
# Toggle button example (with status_command)
[[settings.CustomButton]]
name = "Virtual Keyboard"
icon = "⌨️"
command = "/path/to/toggle-keyboard.sh"
status_command = "/path/to/check-keyboard-status.sh"
tooltip = "Toggle On-Screen Keyboard"

# Launcher button example (without status_command)
[[settings.CustomButton]]
name = "Terminal"
icon = ""
command = "alacritty"
tooltip = "Open Terminal"
```

## Example

In the following example we use:

- `hyprlock` to lock the screen
- `pavucontrol` to open the audio settings for sinks and sources  
  directly in the correct tab.
- `nm-connection-editor` to open the wifi and VPN settings
- `blueman-manager` to open the bluetooth settings

We also disable the airplane mode button and the idle inhibitor button.

```toml
[settings]
lock_cmd = "hyprlock &"
audio_sinks_more_cmd = "pavucontrol -t 3"
audio_sources_more_cmd = "pavucontrol -t 4"
# audio_sink_post_switch_cmd = "systemctl --user restart wireplumber"
wifi_more_cmd = "nm-connection-editor"
vpn_more_cmd = "nm-connection-editor"
bluetooth_more_cmd = "blueman-manager"
# Optional: show hibernate button
hibernate_cmd = "systemctl hibernate"
remove_airplane_btn = true
remove_idle_btn = true
indicators = ["Battery", "Bluetooth", "Network", "Audio", "Microphone", "Brightness"]

battery_format = "IconAndTime"
peripheral_battery_format = "Time"
peripheral_indicators = "All"


[[settings.CustomButton]]
name = "Virtual Keyboard"
icon = "⌨️"
command = "toggle-onscreen-keyboard.sh"
status_command = "pgrep -x onboard"
tooltip = "Toggle On-Screen Keyboard"

[[settings.CustomButton]]
name = "File Manager"
icon = ""
command = "nautilus"
tooltip = "Open Files"
```
