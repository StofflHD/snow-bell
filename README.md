# SnowBell

Desktop notifications for the ServiceNow notification bell, for instances where email notifications are turned off. For Linux (AppImage), Windows (single exe) and macOS (app bundle).

- Signs in through Office 365 / SSO in its own login window (`snow-bell-webview`: WebKitGTK on Linux, WebView2 on Windows, WKWebView on macOS). It takes over the ServiceNow web session (cookies and the `g_ck` CSRF token), so no OAuth app or admin rights are needed. The AppImage bundles WebKitGTK 4.1 with all its libraries. If they cannot load (system older than the build host), it uses the system's WebKitGTK, and then a dedicated Firefox profile controlled via WebDriver BiDi (`login = "auto"`; `"webview"` or `"firefox"` force one method).
- Polls the Table API (`/api/now/table/ui_notification_inbox` by default) and shows a desktop notification for each new entry. Clicking the notification opens the record.
- Also reports unread Sidebar discussions (`sidebar = true`). The unread count comes from the same GraphQL query the Sidebar icon uses. Title, author and last message come from the most recently active discussion when it matches the increase. Discussion membership cannot be read by normal users, so otherwise the notification just shows the count.
- Puts a bell in the tray with a red dot while something is unread. The menu has Open, Check now, Mark all as seen, Settings..., Sign in again and Quit.
- Settings window (`snow-bell settings`, also opened on first start): instance URL, interval, Firefox, autostart, advanced table/query, plus Sign in and Test connection. Closing the window keeps SnowBell running in the tray. Starting SnowBell again while it runs opens the settings window, and the running instance picks up the saved config.
- Updates itself from the GitHub releases: checked once a day, installed automatically unless turned off in the settings ("Check for updates" in the menu, or `snow-bell update`). The download is verified against the SHA-256 checksum published with the release.
- When the session expires, it signs in again headless using the stored Microsoft cookies. Only if that fails does the Firefox window open.

## Usage

```bash
chmod +x SnowBell-0.1.0-x86_64.AppImage
./SnowBell-0.1.0-x86_64.AppImage            # first start opens the settings window
./SnowBell-0.1.0-x86_64.AppImage settings   # settings window (Sign in, Test connection)
./SnowBell-0.1.0-x86_64.AppImage check      # list the notifications once
./SnowBell-0.1.0-x86_64.AppImage            # run in the background
./SnowBell-0.1.0-x86_64.AppImage autostart on
```

`snow-bell raw` prints the raw records. Use it to check the field names on your instance. If the default table or query does not fit, adapt `table` / `query` in the config.

Requirements: x86_64 Linux desktop with glibc ≥ 2.38 (Ubuntu 24.04, Debian 13, Fedora 39, Arch and newer). Nothing has to be installed: WebKitGTK is bundled, and the AppImage runtime needs no libfuse2. On older systems (glibc ≥ 2.35, e.g. Ubuntu 22.04) the login needs the system's WebKitGTK 4.1 or Firefox ≥ 129. The tray icon needs a StatusNotifier host: KDE has one, GNOME needs the AppIndicator extension. Desktop notifications work without it.

The bundled webview runs without WebKit's bubblewrap sandbox, because that would need `bwrap` on the host. It only loads the instance and its sign-in pages.

Files: session in `~/.local/state/snow-bell/session.json` (mode 0600), login profile in `~/.local/state/snow-bell/webview` (or `firefox-profile`). `snow-bell logout` deletes the session.

## Windows

`SnowBell-0.1.0-x86_64.exe` is a single file and needs no installation. Double-click it: the first start opens the settings window, after that it runs in the notification area. The login window uses WebView2, which comes with Windows 10 and 11. The exe extracts it, together with `WebView2Loader.dll`, to `%LOCALAPPDATA%\snow-bell\webview-<version>` on first use. Without WebView2 it falls back to Firefox.

- Config: `%APPDATA%\snow-bell\config.toml`
- Session and login profile: `%LOCALAPPDATA%\snow-bell`
- Autostart: registry value `SnowBell` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`

The command line commands (`check`, `login`, ...) work from a terminal too. The exe is not signed, so SmartScreen may warn on first start ("More info" → "Run anyway").

## macOS

`SnowBell-0.1.0-macos-arm64.zip` (Apple silicon) or `-x64.zip` (Intel), macOS 13 or newer. Unzip it and move `ServiceNow Bell.app` to Applications. It runs as a menu bar icon without a Dock icon. The menu has the same entries as on the other systems.

The app is not signed with a Developer ID, so Gatekeeper blocks it the first time. Open it once with right-click ▸ Open, or on macOS 15 and newer via System Settings ▸ Privacy & Security ▸ Open Anyway. Alternatively, run this in Terminal:

```bash
xattr -dr com.apple.quarantine "/Applications/ServiceNow Bell.app"
```

- Config and session: `~/Library/Application Support/snow-bell`
- Autostart: LaunchAgent `~/Library/LaunchAgents/io.github.stofflhd.snowbell.plist`

## Build

```bash
packaging/build-appimage.sh     # -> dist/SnowBell-<version>-x86_64.AppImage
# Bundles WebKitGTK from the build host (needs libwebkit2gtk-4.1-0 installed). The oldest
# supported target glibc is that of the build host. Without the WebKitGTK -dev packages,
# packaging/webkit-sysroot.sh unpacks their pkg-config files into target/sysroot (no root
# needed); the build script does this automatically.
packaging/build-windows.sh      # -> dist/SnowBell-<version>-x86_64.exe (cross-built with MinGW-w64;
                                # unpacks it into target/mingw if missing, no root needed)
packaging/build-macos.sh        # -> dist/SnowBell-<version>-macos-{arm64,x64}.zip (on a Mac, or
                                # cross-built on Linux with cargo-zigbuild, Zig and a macOS SDK)
packaging/release.sh            # builds everything and publishes GitHub release v<version>
                                # with SHA-256 files (what the updater installs)
cargo test -- --include-ignored # includes a real headless Firefox login test
```

## License

GNU General Public License v3.0, see [LICENSE](LICENSE).

© StofflHD and Claude
