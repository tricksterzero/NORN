# NORN

[日本語](README.md)

**NORN Overseeing Renewing Neurons**

A resident app that shows the usage (5-hour and weekly limits) of Claude (Claude Code), Codex, and Muse Code as bars inside the Windows taskbar. The bars are larger than a tray icon, so you can check what is left at a glance while you work.

The name is pronounced "norn". It comes from the Norns of Norse mythology, who weave the threads of fate. It also stands for "NORN Overseeing Renewing Neurons".

![Bars inside the taskbar. For each of Claude, Codex, and Muse Code, two bars for the 5-hour and weekly limits and the usage percentages](screenshots/taskbar.png)

## Requirements

- Tested on Windows 11 (64-bit). Not tested on Windows 10
- Follows the display scaling (even when monitors use different scaling)
- The display language is English or Japanese
- Each service you show needs the following. You can hide the bars of a service you do not use in the settings ("[Settings](#settings)")

| Service | Required |
|---|---|
| Claude | Signed in to Claude Code |
| Codex | Signed in to Codex |
| Muse Code | Signed in to Muse Code, with a plan that has usage limits |

## Installation

There is no installer.

1. Right-click the zip (`NORN-<version>-x64.zip`) and choose "Extract All". It contains `NORN.exe`, `README.md`, `README.en.md`, `LICENSE`, and `THIRD-PARTY-NOTICES.md`
2. Put the extracted files in any folder. The settings and the log are stored elsewhere ("[Where data is stored](#where-data-is-stored)"), and NORN does not write to the folder you put them in
3. Double-click `NORN.exe` to start it. The bars appear inside the taskbar

### Starting and uninstalling

- `NORN.exe` has no digital signature (a proof of who made it), so Windows SmartScreen may show a warning the first time you start a downloaded copy
- To start NORN with Windows, turn on "Start with Windows" in the settings
- If you move `NORN.exe` to another folder, turn on "Start with Windows" again. When the registered location differs from the current `NORN.exe`, this item is shown as off
- To uninstall, turn off "Start with Windows" in the settings, exit NORN, and delete the folder where you put `NORN.exe` and `%APPDATA%\NORN`. If you delete them without turning it off, the startup registration remains
- Only one NORN can run at a time. If you start another one while NORN is running, it shows "NORN is already running." and the one started later exits

### False positives from security software

Some security software may wrongly flag NORN as malware (a virus or other harmful software). NORN does the following:

- Places its own window inside the Explorer taskbar (to show the bars)
- Reads the Claude Code sign-in file (to use the token in it for usage requests)
- Starts Claude Code, Codex, and Muse Code without showing a window (to renew the sign-in and to request the usage)

NORN itself connects only to the Anthropic API (`api.anthropic.com`) and, to check for new versions, the GitHub API (`api.github.com`; this can be turned off in the settings). Claude Code, Codex, and Muse Code started by NORN connect to the servers of their own services.

NORN only reads the usage. It sends no requests to the models and does not write to the sign-in files.

## Usage

### Reading the bars

The bars are shown before the clock and the notification area of the taskbar. If other apps also show something inside the taskbar, NORN places the bars where they do not overlap. The bars follow the taskbar position and the light or dark mode as follows:

- When the taskbar is at the top or bottom of the screen (horizontal): one box per service, with a label (Claude, Codex, Muse), two bars, and the usage percentages
- When the taskbar is at the left or right of the screen (vertical): one row per service, with a label (CLD, CDX, MUS), two bars, and the usage percentages

The upper bar is the 5-hour limit and the lower bar is the weekly limit. The percentages of the bars shown are joined with `/` in the order 5-hour, weekly (for example, `17/59`). Decimals are truncated, and the number is capped at 999.

| Display | Meaning |
|---|---|
| Green bar | Usage under 60% |
| Yellow bar | Usage from 60% to under 90% |
| Red bar | Usage of 90% or more. Above 100%, the bar stays full and the number is shown as it is |
| `--` | No value for that limit. A limit whose reset time has passed also shows `--` |
| Dimmed | While fetching fails (sign-in needed, rate limited, and so on). If an earlier value exists, it is shown dimmed |

When Explorer restarts or a monitor is reconnected, NORN places the bars in the taskbar again.

### Popup (left click)

Left-click the bars to show the following for each service. Click anywhere else or press Esc to close it.

![The popup shown by left-clicking the bars (Japanese display). For each service, the usage, the reset date and time, the time left, and the time it was fetched](screenshots/popup.png)

- The usage of the 5-hour and weekly limits, the reset date and time, and the time left until the reset
- Weekly limits per model (for Claude and Codex, when the usage response includes them)
- The time the values were fetched
- When fetching does not succeed, the status (the table below). If an earlier value exists, the time it was fetched is added in the form "As of 14:40"

| Status | Meaning |
|---|---|
| Fetching | Nothing has been fetched yet since NORN started |
| Rate limited | The number of requests is limited. NORN does not send requests until the wait time given by the server (up to 1 hour) has passed |
| Renewing sign-in | The Claude Code sign-in has expired and NORN is waiting for it to be renewed ("[How the usage is fetched](https://github.com/tricksterzero/NORN/blob/main/DEVELOPMENT.md#claude)", in Japanese) |
| Sign-in needed | Not signed in, or the sign-in could not be renewed |
| No plan | No plan with usage limits |
| CLI not found | The Codex or Muse Code program was not found |
| Cannot connect | Cannot connect to the server |
| Server error | The server, or the Codex or Muse Code program asked, returned an error |
| Unreadable response | The response is not in the expected form |

If a new version is available, it is shown on the last line of the popup ("[Checking for new versions](#checking-for-new-versions)").

### Right-click menu

| Item | Action |
|---|---|
| Refresh now | Fetches the usage of the three services again right away. A rate-limited service is not asked until its wait time has passed |
| Settings... | Opens the settings dialog |
| Exit | Exits NORN |

If a new version is available, a "New version v… available..." item is shown below "Settings...".

### Update interval

NORN fetches the usage every 5 minutes. While there is no keyboard or mouse input for 15 minutes or more, and while the screen is locked, it fetches every 30 minutes.

## Settings

Open the dialog with "Settings..." in the right-click menu. Pressing "OK" saves the settings and applies them right away. The NORN version (for example, `NORN v0.1.0`) is shown at the bottom left of the dialog. You can also check the version on the "Details" tab of the `NORN.exe` properties.

![The settings dialog (Japanese display)](screenshots/settings.png)

| Item | Description |
|---|---|
| Bars to show | Turns each of the six bars (5-hour and weekly for each of Claude, Codex, and Muse Code) on or off. If both bars of a service are off, that service is not shown at all. All are on by default |
| Taskbar | "Main taskbar only" (default), "All taskbars", or one monitor. While the chosen monitor is not connected, the bars are shown on the main taskbar |
| Language | "Automatic (same as Windows)" (default), 日本語, or English. Automatic uses Japanese when the Windows display language is Japanese, and English otherwise |
| Start with Windows | "[Starting and uninstalling](#starting-and-uninstalling)" |
| Check for updates | "[Checking for new versions](#checking-for-new-versions)". On by default |

Turning a bar off does not stop fetching the usage of that service (it only hides the bar).

### Settings file

The settings are saved in `%APPDATA%\NORN\config.toml` (a text file in TOML format). You can also edit it directly with Notepad or another editor. Exit NORN before editing it. A value that cannot be read is replaced with its default for that item only, and a warning is written to the log. The list of keys and values is in [DEVELOPMENT.md](https://github.com/tricksterzero/NORN/blob/main/DEVELOPMENT.md#設定ファイル) (in Japanese; not included in the zip).

## Checking for new versions

While "Check for updates" is on in the settings, NORN checks the latest release of this GitHub repository at startup and every 24 hours after that. If a new version is available, it is shown on the last line of the popup and in the right-click menu. No notifications are shown.

Choosing "New version v… available..." in the menu guides you depending on how you installed NORN. NORN never downloads a new version or replaces `NORN.exe` by itself.

- If you use the zip: opens the release page in your browser
- If you installed with winget: copies the update command (`winget upgrade --id tricksterzero.NORN`) to the clipboard and tells you in a message

## Where data is stored

Everything is in `%APPDATA%\NORN`. NORN does not write to the folder where you put `NORN.exe`.

| File | Contents |
|---|---|
| `config.toml` | The settings. Created when you press "OK" in the settings dialog |
| `norn.log` | A log of what NORN does. Tokens are not written |

## Known limitations

- NORN cannot read the area where the app buttons are placed in the taskbar, so when there are many app buttons, they may overlap the bars
- If you choose a monitor to show the bars on and then connect that monitor to a different port on the PC, Windows treats it as a different monitor, so you need to choose the monitor again in the settings. Unplugging and plugging into the same port, or rearranging the monitors, does not require this
- The text color follows the Windows light or dark setting. NORN does not look at the actual color of the taskbar, so if another app changes the taskbar color, the text may be hard to read
- Only the usage of Muse Code is shown. The usage of the Muse app and muse.ai is not shown
- NORN does not look for Muse Code installed with the official install script (`muse.cmd`)
- Screen readers and high contrast are not supported

## Bug reports and requests

Please send bug reports and requests to any of the following:

- Email to the author: [mail@tszero.jp](mailto:mail@tszero.jp)
- [Issues of this repository](https://github.com/tricksterzero/NORN/issues)
- [The author's X (Twitter) account](https://x.com/tsZ)

## License

NORN is free software under the MIT License ([LICENSE](LICENSE)). The notices for the icon (Phosphor Icons, MIT) and for the Rust crates and the standard library built into NORN are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

The look and the way of showing bars inside the taskbar are based on [winstats](https://github.com/mgvs/winstats) (MIT). No winstats code is used.

## For developers

How to build from source, and detailed explanations of how the usage is fetched, the settings file, the startup registration, and the log, are in [DEVELOPMENT.md](https://github.com/tricksterzero/NORN/blob/main/DEVELOPMENT.md) (in Japanese; not included in the zip).
