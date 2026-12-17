## The English catalog, and the fallback for every other one: a key
## missing from another catalog is shown in English.

## Tempo
tempo-feels-like = Feels like { $value }{ $unit }
tempo-humidity = Humidity
tempo-wind = Wind
tempo-now = Now
tempo-today = Today
tempo-high-low = H { $high }{ $unit } · L { $low }{ $unit }

## Weather conditions (Open-Meteo's WMO codes)
weather-clear-sky = Clear sky
weather-mainly-clear = Mainly clear
weather-partly-cloudy = Partly cloudy
weather-overcast = Overcast
weather-fog = Fog
weather-fog-rime = Depositing rime fog
weather-drizzle-light = Light drizzle
weather-drizzle-moderate = Moderate drizzle
weather-drizzle-dense = Dense intensity drizzle
weather-drizzle-freezing-light = Light freezing drizzle
weather-drizzle-freezing-dense = Dense intensity freezing drizzle
weather-rain-slight = Slight rain
weather-rain-moderate = Moderate rain
weather-rain-heavy = Heavy intensity rain
weather-rain-freezing-light = Light freezing rain
weather-rain-freezing-heavy = Heavy intensity freezing rain
weather-snow-slight = Slight snow fall
weather-snow-moderate = Moderate snow fall
weather-snow-heavy = Heavy intensity snow fall
weather-snow-grains = Snow grains
weather-rain-showers-slight = Slight rain showers
weather-rain-showers-moderate = Moderate rain showers
weather-rain-showers-violent = Violent rain showers
weather-snow-showers-slight = Slight snow showers
weather-snow-showers-heavy = Heavy snow showers
weather-thunderstorm = Slight or moderate thunderstorm
weather-thunderstorm-hail-slight = Thunderstorm with slight hail
weather-thunderstorm-hail-heavy = Thunderstorm with heavy hail
weather-unknown = Unknown weather condition

## Settings
settings-power-suspend = Suspend
settings-power-hibernate = Hibernate
settings-power-reboot = Reboot
settings-power-shutdown = Shutdown
settings-power-logout = Logout
settings-power-full-in = Full in { $duration }
settings-power-empty-in = Empty in { $duration }
settings-power-profile-balanced = Balanced
settings-power-profile-performance = Performance
settings-power-profile-power-saver = Power Saver
settings-power-status-charging = Charging
settings-power-status-not-charging = Not charging
settings-power-status-full = Full
settings-bluetooth = Bluetooth
settings-bluetooth-known-devices = Known devices
settings-bluetooth-available = Available
settings-bluetooth-pair = Pair
settings-bluetooth-no-devices = No devices found
settings-scanning = Scanning...
settings-power = Power
settings-power-lock = Lock
settings-power-mode = Power mode
settings-on = On
settings-off = Off
settings-audio-output = Output
settings-audio-input = Input
settings-bluetooth-off = Bluetooth is off
settings-connected = Connected
settings-disconnected = Disconnected
settings-wifi-secured = Secured
settings-wifi-open = Open
settings-wifi-share = Share
settings-wifi-share-title = Share Wi-Fi
settings-wifi-share-hint =
    Scan this QR code with another device to join
    "{ $ssid }"
settings-wifi-share-password = Wi-Fi password:
settings-wifi-share-open = Open network: no password required.
settings-wifi-share-unavailable = The password for this network is not readable, so it cannot be shared.
settings-wifi-share-unsupported = This network's authentication method cannot be shared via a QR code.
settings-wifi-share-error = Couldn't read the Wi-Fi password.
settings-power-profile-power-saver-description = Reduced performance and power usage
settings-power-profile-balanced-description = Standard performance and power usage
settings-power-profile-performance-description = High performance and power usage
settings-wifi = Wi-Fi
settings-wifi-off = Wi-Fi is off
settings-wifi-no-networks = No networks found
settings-wifi-saved = Saved
settings-wifi-count =
    { $count ->
        [one] { $count } network
       *[other] { $count } networks
    }
settings-wifi-password-required = Authentication required
settings-wifi-password = Password
settings-wifi-connect = Connect
settings-wifi-open-network = Open network
settings-wifi-open-network-warning =
    "{ $ssid }" is an open network. Data sent over this connection may be visible to others.
    Do you want to connect anyway?
settings-wifi-connect-once = Connect only this time
settings-cancel = Cancel
settings-vpn = VPN
settings-vpn-connected =
    { $count ->
        [one] { $count } VPN connected
       *[other] { $count } VPNs connected
    }
settings-airplane = Airplane mode

## The config window
config-settings = Settings
config-page-bar = Bar
config-page-look = Look
config-edge-top = Top
config-edge-bottom = Bottom
config-welcome-title = Welcome to ashell
config-welcome-about = A status bar for Wayland whose every part, from where its groups sit to how its panels open, is written in one file you can read and edit.
config-start-from = Start from one of these bars and make it yours in the next step. Nothing is set in stone: you can come back here whenever you like.
config-look-title = Make it yours
config-look-about = The colours, the shapes and the fonts. This window and the bar show each change as you make it.
config-back = Back
config-next = Next
config-done = Done
config-own = Your bar is written by hand. Choosing a layout keeps it aside, and Custom brings it back.
config-group-layout = Layout
config-group-edge = Edge
config-group-theme = Theme
config-group-shapes = Shapes
config-group-fonts = Fonts
config-layout-ashell = Today's ashell
config-layout-ashell-about = Three islands along the edge
config-layout-solid = Solid bar
config-layout-solid-about = A flat bar from side to side
config-layout-floating = Floating bar
config-layout-floating-about = One island as long as the bar
config-layout-morph = Morphing island
config-layout-morph-about = One island that turns into its panels
config-layout-custom = Custom
config-layout-custom-about = Your bar, written by hand
config-no-main-bar = the config has no [bar.main] to move
config-look-not-imported = it is there already, and the config does not import it

## styletto's words: its components ask for them by these keys
styletto-source-preset = Preset
styletto-source-seed = Seed
styletto-source-wallpaper = Wallpaper
styletto-source-custom = Custom
styletto-mode-light = Light
styletto-mode-dark = Dark
styletto-mode-auto = Auto
styletto-density-compact = Compact
styletto-density-default = Default
styletto-density-comfortable = Comfortable
styletto-shape-square = Square
styletto-shape-soft = Soft
styletto-shape-round = Round
styletto-material-solid = Solid
styletto-material-translucent = Translucent
styletto-material-glass = Glass
styletto-motion-full = Full
styletto-motion-reduced = Reduced
styletto-motion-none = None
styletto-variant-tonal-spot = Tonal spot
styletto-variant-vibrant = Vibrant
styletto-variant-expressive = Expressive
styletto-variant-content = Content
styletto-variant-fidelity = Fidelity
styletto-variant-neutral = Neutral
styletto-variant-monochrome = Monochrome
styletto-variant-rainbow = Rainbow
styletto-variant-fruit-salad = Fruit salad
styletto-contrast-standard = Standard
styletto-contrast-medium = Medium
styletto-contrast-high = High
styletto-setting-colours = Colours
styletto-setting-mode = Mode
styletto-setting-density = Density
styletto-setting-shape = Shape
styletto-setting-material = Material
styletto-setting-motion = Motion
styletto-setting-preset = Preset
styletto-setting-flavour = Flavour
styletto-setting-accent = Accent
styletto-setting-variant = Variant
styletto-setting-contrast = Contrast
styletto-setting-seed = Seed
styletto-setting-wallpaper = Wallpaper
styletto-setting-sans = Sans
styletto-setting-mono = Mono
styletto-group-theme = Theme
styletto-group-layout = Layout
styletto-group-fonts = Fonts
styletto-note-system-preset = System: { $theme } { $flavour }
styletto-note-system-custom-dark = System: your dark colours
styletto-note-system-custom-light = System: your light colours
styletto-note-system-wallpaper-dark = System: the wallpaper's dark colours
styletto-note-system-wallpaper-light = System: the wallpaper's light colours
styletto-note-system-seed-dark = System: the seed's dark colours
styletto-note-system-seed-light = System: the seed's light colours
styletto-note-no-system-preset = No system preference: { $theme } { $flavour }
styletto-note-no-system-custom-dark = No system preference: your dark colours
styletto-note-no-system-custom-light = No system preference: your light colours
styletto-note-no-system-wallpaper-dark = No system preference: the wallpaper's dark colours
styletto-note-no-system-wallpaper-light = No system preference: the wallpaper's light colours
styletto-note-no-system-seed-dark = No system preference: the seed's dark colours
styletto-note-no-system-seed-light = No system preference: the seed's light colours
styletto-note-showing-preset = Showing { $theme } { $flavour }
styletto-note-showing-custom-dark = Showing your dark colours
styletto-note-showing-custom-light = Showing your light colours
styletto-note-showing-wallpaper-dark = Showing the wallpaper's dark colours
styletto-note-showing-wallpaper-light = Showing the wallpaper's light colours
styletto-note-showing-seed-dark = Showing the seed's dark colours
styletto-note-showing-seed-light = Showing the seed's light colours
styletto-side-light = Light
styletto-side-dark = Dark
styletto-side-showing = Showing
styletto-note-no-light-flavour = { $theme } has no light flavour: the dark one shows instead.
styletto-note-no-dark-flavour = { $theme } has no dark flavour: the light one shows instead.
styletto-copy-preset = Copy from the preset
styletto-wallpaper-placeholder = ~/Pictures/wallpaper.jpg
styletto-wallpaper-none = Choose one, or type a path and Enter
styletto-wallpaper-reading = Reading…
styletto-wallpaper-no-colour = No colour found
styletto-wallpaper-unreadable = Can't be read
styletto-font-system = System
styletto-font-not-installed = Not installed
styletto-font-no-semibold = No semibold: the nearest
styletto-font-search = Search the installed fonts

## Clock
tempo-tab-calendar = Calendar
tempo-tab-alarms = Alarms
tempo-tab-timer = Timer
tempo-tab-stopwatch = Stopwatch
tempo-no-alarms = No alarms
tempo-add-alarm = Add alarm
tempo-alarm = Alarm
tempo-repeat-never = Never
tempo-repeat-weekdays = Weekdays
tempo-repeat-weekends = Weekends
tempo-repeat-everyday = Every day
tempo-save = Save
tempo-cancel = Cancel
tempo-snooze = Snooze
tempo-dismiss = Dismiss
tempo-start = Start
tempo-pause = Pause
tempo-add-minute = +1 min
tempo-lap = Lap
tempo-lap-n = Lap { $n }
tempo-timer-finished = Time is up
tempo-minutes = { $n } min
