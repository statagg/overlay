<p align="center">
  <img src="tauri/icons/stata.svg" alt="stata.gg" width="96">
</p>

# Stata.gg Overlay

An overlay for Diablo II: Resurrected. Hover over an item, press **Alt+F1**, and a panel opens next to the
tooltip with the item, its stats and how good each roll is, what it trades for on
[stata.gg](https://stata.gg), and a button to list it there.

## Is it safe to run?

The overlay looks at your screen the way you do. It never reaches into the game.

- **It does not read the game's memory, inject anything into the game, or touch the game's files.** When you
  press Alt+F1 it takes a screenshot, finds the tooltip in the picture and reads the text off it. That is all
  it knows about your item.
- **It does not play for you.** It sends no key presses and no clicks to the game.
- **The reading happens on your PC.** Finding the tooltip and reading its text are done by two small models
  that come with the overlay and run on your own processor. No picture is sent anywhere to be read.
- **Nothing about you leaves your PC until you sign in to stata.gg.** Before that, the overlay only asks GitHub,
  at start and once a day, whether a newer version is out. After you sign in, the overlay sends the item's
  text to ask for its price, and when you press List it sends the item with a picture of its tooltip. It
  never sends a full screenshot. [What it keeps and sends](#what-it-keeps-and-sends) has the whole list.
- **The code is open.** Everything the overlay does is in this repository, and you can
  [build it yourself](#build-from-source).

This is an unofficial tool, not made or endorsed by Blizzard.

<details>
<summary><b>Everything it does around the game, in detail</b></summary>

- **The screenshot.** On each Alt+F1, and on each click of the panel's Copy button, it takes an ordinary
  Windows screenshot of your primary monitor. The picture stays in memory for that one use. Only the
  tooltip, cut out of it, is ever saved (in `captures\`, which you can turn off) or sent (when you press
  List). Copy puts the part with the panel on the clipboard.
- **Is the game in front?** The overlay asks Windows for the title of the window in front, and for the name
  of the program that owns it, to check that it is `D2R.exe`. The access it asks for gives basic facts such
  as the program's name. It cannot read or change the program's memory. The overlay uses the answer as a yes
  or no and sends it nowhere.
- **Its hotkeys.** To notice Alt+F1 while you are in the game, the overlay uses Windows' standard low-level
  keyboard hook. For each key it sees which key it is, whether it went down or up, and whether Ctrl, Alt,
  Shift or the Windows key is held, only to tell whether that is one of its own hotkeys. It does not work out
  what you type, and no key press is stored, logged or sent. The log notes only the overlay's own hotkeys
  when they fire. There is no mouse hook.
- **Keys it keeps for itself.** While the game is in front, the game does not receive Alt+F1: the overlay
  takes that press. Esc reaches the game as always, except for the one press that closes the overlay's panel
  or toast. If you use Alt+F1 in the game, pick another key in Settings. "Pause hotkeys" in the tray menu
  switches all of this off.
- **The mouse pointer.** On Alt+F1 it reads where the pointer is and compares the small picture around it
  with item pictures from stata.gg, on your PC, to tell which look the item has.
- **The panel** is the overlay's own window, shown on top of the game. It is built not to take the keyboard
  from the game. While it is open, clicks on the panel go to the panel.
- **At start** it asks Windows for the list of running programs, to find the terminal it was started from,
  if any. It keeps only their ids, and does not look inside them.
- **After a click on the panel**, if another window comes to the front, the log can note the title, class and
  program name of the window that lost the front and the one that took it. This is there to track down
  focus problems.

</details>

## What it does

Version 0.1 is the first public release. It is early: expect a misread tooltip now and then, and please
[report it](#problems).

- **Names the item** and shows its stats. For uniques, set items, runewords and magic items it shows the
  range a stat can roll, so you can see how good yours is. Rare and crafted items show their stats without
  ranges.
- **Shows what the item trades for on stata.gg**: similar items on sale now, recent sales, and a price when
  the site has one.
- **Lists the item on stata.gg in one click.** The click sends the item, and you confirm the listing on the
  site.
- **Terror zone alerts.** A small toast and a chime when stata.gg announces a terror zone, with the time it
  starts. By default only for zones you starred on the site. The panel's menu has the switches.
- **A pocket wiki.** Press Alt+F1 over nothing: FCR, FHR and FBR breakpoints, Horadric Cube recipes, and
  rune prices from stata.gg.
- Seven skins, an adjustable font size, hotkeys you can change, and a tray icon with the settings and a log
  viewer.

Prices, listing and terror zone alerts need you to [sign in](#first-steps) to stata.gg. Reading items and
the wiki work without it.

> [!NOTE]
> **Prices are only starting to appear.** A price needs enough trades behind it, and the market on stata.gg
> is new. Until an item has been traded enough, the panel shows no price for it. It shows what is listed and
> sold on the site, which at the start will often be "No listings like this on stata.gg yet". Prices will
> fill in as the market grows.
>
> When there is enough data, a price is given for uniques, set items, runewords and plain (white) weapon and
> armour bases. Runes, gems and keys show a value per unit. Magic, rare and crafted items show listings and
> sales, not a price.

## What you need

- **Windows 10 or 11, 64-bit.** Reading items in the game has been tested on Windows 11. On Windows 10 we
  have tested the setup and starting the overlay, but not yet with the game.
- **The game in English, on your primary monitor.** With the game on another monitor, Alt+F1 finds no
  tooltip and opens the wiki instead.
- **Fullscreen or Windowed.** Both display modes are tested and work. If the panel does not show up on your
  PC in Fullscreen, switch the game to Windowed and [tell us](#problems).
- **Tested so far** on a 2560x1440 screen, and with the game in a 1920x1080 window, with HD graphics and the
  mouse and keyboard interface. Other resolutions, ultrawide and 4K screens, Windows display scaling other
  than 100%, Legacy graphics and the controller interface have not been tested. They may work, and we would
  like to hear either way.
- **Microsoft's [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)**, which draws
  the panel. Windows 11 has it, and so do most up-to-date Windows 10 PCs. If it is missing, the overlay asks
  whether to install it. On Yes it downloads Microsoft's installer from microsoft.com and runs it, and
  Windows may ask for your permission. There is nothing else to install.

## Install

The [releases](../../releases) page has two downloads of the same overlay. Take the setup unless you prefer
no installer.

- **`StataOverlay-setup.exe`** installs the overlay for your Windows account only, with no administrator
  prompt. Keep the folder it suggests (`%LOCALAPPDATA%\Stata.gg Overlay\`). It adds a Start menu shortcut, a
  desktop shortcut unless you untick the box on the last page, and an entry in Windows' list of installed
  apps so you can uninstall it.
- **`StataOverlay-portable.zip`** is the same files without a setup. Unpack the whole zip, then run
  `stata-overlay.exe` in the unpacked folder.
  - Put it in a folder inside your user profile, such as Downloads. The overlay keeps its files and your
    sign-in next to the exe. On most PCs any account can write to folders outside your profile, such as
    `C:\Games` or a second drive, and nobody else should be able to change these files. `Program Files` does
    not work either: the overlay cannot write there.
  - Avoid Documents and Desktop if OneDrive syncs them: it would upload the overlay's logs, tooltip pictures
    and sign-in. Controlled Folder Access, if you turned it on, blocks the overlay's writes there.

> [!IMPORTANT]
> **Windows will probably warn you the first time.** The setup and the exe are not code-signed, so Windows
> SmartScreen may show "Windows protected your PC" when you run either one. Click **More info**, then
> **Run anyway**.
>
> **You can check the download first.** Each release's notes link the VirusTotal scans of its files. To be
> sure the file you downloaded is the one that was scanned, compare its SHA-256 with `SHA256SUMS.txt` on the
> release page:
>
> ```
> Get-FileHash .\StataOverlay-setup.exe -Algorithm SHA256
> ```
>
> **Smart App Control (Windows 11).** If Smart App Control is on, Windows may block the setup and the overlay
> outright because they are unsigned. There is no "Run anyway" for it and no exception for a single app: if
> it blocks the overlay, the only way through is to turn Smart App Control off (Windows Security > App &
> browser control). Whether to do that is your call.

### First steps

1. Start the overlay. An icon appears in the tray (on Windows 11 it may be under the arrow by the clock),
   and the first time a notification says the overlay is running.
2. In the game, hover over an item and press **Alt+F1**.
3. For prices and listing, press **Sign in** on the panel. It opens stata.gg in your browser, where you
   sign in (a link by email, no password) and approve the overlay.
4. Pick your realm (softcore or hardcore, ladder or not) in the tray menu. Prices are per realm. The overlay
   does not read the realm from the game, and it starts on softcore ladder.

## Keys

| Key | What it does |
|---|---|
| Alt+F1 | Read the item under the cursor. Over nothing, open the wiki |
| Esc | Close the panel |

Alt+F1 works only while the game is the window in front. Esc closes the panel from any window. You can
change both in Settings: left-click the tray icon.

## What it keeps and sends

In short:

- **On your PC**, in the overlay's own folder: your settings, your stata.gg sign-in, a log, and a small
  picture of each tooltip it read (the newest 500, which you can turn off in Settings).
- **To stata.gg**, only after you sign in: the text of the item you pressed Alt+F1 on, to get its price and
  its listings. When you press List: the item and a picture of its tooltip. In the background it asks for
  rune and currency values, item pictures and terror zone alerts.
- **To Microsoft**, only if WebView2 is missing and you agree to install it.
- **The overlay itself contacts nothing else.** There are no analytics, no ads and no update check.

The overlay does not read the clipboard. It writes to it only when you press a Copy button.

<details>
<summary><b>The files on your PC</b></summary>

The overlay's folder is the one that holds the exe: `%LOCALAPPDATA%\Stata.gg Overlay\` from the setup, or
the folder you unpacked from the zip. In it:

| File or folder | What it is |
|---|---|
| `overlay_settings.json` | The skin, the font size and the panel's switches |
| `stata-token.bin` | Your stata.gg sign-in, encrypted for your Windows account |
| `stata-queue\` | A listing that did not get through, with its tooltip picture, kept to send again |
| `stata-queue\failed\` | A queued listing the site later refused. It is not sent again. The newest 50 are kept |
| `looks-cache\` | Item pictures from the site |
| `tz-shown.json` | Which terror zone alerts were already shown |
| `captures\` | Each tooltip the overlay read, as a JPEG. The newest 500 |
| `logs\` | The log of this run and five earlier log files |
| `data\icons\` | The pictures that came with the download |

Turning the tooltip pictures off in Settings stops new ones. It does not delete the ones already saved, and
List still sends the tooltip's picture.

Elsewhere:

- `%APPDATA%\Stata.gg Overlay\settings.json`: your hotkeys, your realm and a few switches.
- `%LOCALAPPDATA%\gg.stata.overlay\`: the browser profiles of the panel and the log viewer, kept by
  WebView2.
- The game's `Saved Games\Diablo II Resurrected\Settings.json` is read, never written: its HDR brightness
  tells the overlay how to take the picture when Windows HDR is on, and its display settings go with a
  listing (see On List below).
- **Start with Windows** adds the overlay to your account's startup programs (the registry's Run list).
  Unticking it takes it out again.

**The sign-in.** `stata-token.bin` lets the overlay act as you on stata.gg: list items, open the site signed
in, read and send your messages. It is encrypted so that only your Windows account can open it, which also
means any program running under your account could. The site ends a sign-in that has not been used for 90
days. You can end it yourself at any time: **Remove pairing** in the tray menu (under Troubleshooting), or on
stata.gg in your account's list of linked overlays.

**Listings waiting to be sent.** A listing that did not get through is sent again in the background until it
does, also after a restart. Remove pairing deletes the ones still waiting, so nothing you listed under one
account can go out under another.

</details>

<details>
<summary><b>What a log holds (check it before you share it)</b></summary>

- The text read off each tooltip. A personalized item carries a character's name.
- The site's answers about prices and listings, its error messages, and your realm.
- The terror zone alerts it received, marked when the zone is one you starred.
- Sometimes file paths, which include your Windows user name.
- After a click on the panel, possibly the title, class and program name of the window that was in front and
  of the one that replaced it.

It does not hold your sign-in, the sign-in code, or the sign-in links.

</details>

<details>
<summary><b>Exactly what is sent to stata.gg</b></summary>

Nothing is sent until you sign in. Every request carries the overlay's name and version
(`User-Agent: stata-overlay/0.2.0 (windows)`), and after sign-in your sign-in token. The realm is always the
one you picked in the tray: `mode`, `ladder` and `game` (which is `rotw`).

**Signing in**

- `POST /api/v1/pairing` when you press Sign in. It sends the device name "overlay", not your PC's name.
- Your browser opens `https://stata.gg/pair?code=...` with the sign-in code, so the code ends up in your
  browser's history.
- `GET /api/v1/pairing/{id}` every 3 seconds until you approve, refuse, or the code runs out.

**On Alt+F1**

- `POST /api/v1/prices`, the price. Sent for uniques, set items, runewords and white weapon or armour bases.
  It carries the name, the rarity, the base, the stat lines as read, the defense, whether the item is
  ethereal, whether it is unidentified, the sockets, the item's ids in the catalog (`template_id`,
  `catalog_id`) and the realm. For a unique or set item with something in its sockets it adds what fills them
  when the tooltip shows it (`socketed`, `socketed_rolls`). No picture. An item that got an answer is not
  asked again until the overlay restarts. A failed ask is sent again on the next Alt+F1. When the site says
  there were too many asks, none is sent until the wait it names is over.
- `POST /api/v1/market`, the listings and sales of similar items. It carries the same item, without
  `socketed_rolls`. It is sent for the same items, and also for magic, rare and crafted items.
- `GET /api/v1/runes`, the realm's rune values, with the realm as the query. Asked at start, with the first
  item read in a realm, and each time the wiki's Runes tab opens.
- `GET /api/v1/currencies`, the realm's values for runes, gems, keys and other currency, with the realm as
  the query. Asked at start, and the first time one of them is read in a realm.

**On List**

- `POST /api/v1/items`: the lines read off the tooltip, each with its colour and its place in the picture,
  how the overlay understood them, a picture of the tooltip (`crop.webp`), the overlay's version and the
  realm. When it tried to match the item's look it adds the match score (`lookScore`), with the look itself
  (`look`) when it is sure. It also adds a short record of how the picture was taken (`capture`), so a
  misread can be traced to the screen it came from: whether Windows HDR was on and the white it used, the
  screen's size and the tooltip's place on it, your Windows version, the overlay's version and the reading
  models' fingerprints, and the game's display settings (brightness, gamma, contrast, HDR, resolution, window
  mode, colour-blind and low-vision modes). Nothing else from the game's settings file is sent.
- The same request again, in the background, for a listing that did not get through.

**In the background, while signed in**

- `GET /api/v1/looks` at start and every hour: the list of item pictures, then the pictures it names, from
  that same site only.
- `GET /api/v1/tz/alerts` every 45 seconds: the terror zone alerts. It is asked also when the toasts are
  switched off.

**When you ask for it**

- Open stata: `POST /api/v1/web-login`, which returns a sign-in link that opens in your browser.
- Remove pairing: `DELETE /api/v1/token`. The overlay forgets the sign-in on this PC first and deletes the
  listings still waiting to be sent, then tells the site to end the sign-in, and waits about 8 seconds at
  most for the answer. If the site could not be reached, the log
  says so, and you can end the sign-in on stata.gg in your account's list of linked overlays.

**To GitHub.** About 10 seconds after start and then once a day, or 15 minutes after an ask that failed:
`GET https://api.github.com/repos/statagg/overlay/releases/latest`, to see whether a newer version is out.
It sends nothing of yours, only the overlay's `User-Agent`, signed in or not. When one is, the panel says
so, and its Download button opens stata.gg's download page in your browser.

**To Microsoft.** Only when WebView2 is missing and you answer Yes: the overlay downloads Microsoft's
WebView2 installer from microsoft.com and runs it. The overlay's own request carries nothing of yours. What
the installer does after that is Microsoft's.

**Anywhere else.** The overlay itself contacts nothing else, and its panel loads only files that ship with
the overlay. The panel is drawn by WebView2, which is Microsoft's and keeps itself up to date. We have not
measured WebView2's own traffic.

</details>

<details>
<summary><b>For developers: another site, or a token from a file</b></summary>

A `.env` file in the overlay's folder is read for `STATA_URL` and `STATA_TOKEN` only. Other lines are not
used and are not put into the environment, and folders above are not read. A value already set in the
environment wins over the file.

- `STATA_URL` sends every call above to that site instead of https://stata.gg. It must be https, or http for
  localhost only.
- `STATA_TOKEN` signs in with that token on the site `STATA_URL` names. Without `STATA_URL`, the token is
  not sent to https://stata.gg. Remove pairing does nothing for a token from `.env`.
- A sign-in saved by pairing is used only for the site that issued it.

A release build looks for `tooltip.onnx` only in its own folder. A build from source, whose exe is under
`target\`, uses the repository root. A debug build also looks in the folder it was started from and the
folders above it.

</details>

## Known problems

- **RivaTuner / MSI Afterburner (RTSS)** can crash the panel's browser component. The panel rebuilds itself,
  but to stop it: add a profile for `msedgewebview2.exe` in RTSS with the application detection level "None".
- **On-screen monitoring overlays** (frame counters, hardware monitors) drawn over the tooltip spoil the
  reading. Move them away from where tooltips show.
- **Windows HDR** is supported from 0.2.0: the overlay takes an HDR picture and maps it at the game's own HDR
  brightness. If reads still come out wrong with HDR on, turn HDR off with Win+Alt+B while you use Alt+F1,
  and tell us in an issue with the log.
- **A very high game gamma** (the game's gamma slider near its top) pales the item colours; the overlay
  allows for it, but blue and red lines are the first to suffer. The default gamma reads best.
- **OBS** records the panel with a Display Capture, not with a Game Capture.
- **A game run as administrator** does not pass Alt+F1 to an overlay that is not: Windows keeps a program
  from seeing the keys of a window that runs with more rights. Run both the same way. To run the overlay as
  administrator, quit it from the tray first, then start it with "Run as administrator". Start with Windows
  always starts it the normal way.

## Problems?

Open an issue on the [issues](../../issues) page. Say what you did and what you saw, and attach the log if
you can: `logs\stata-overlay.log` in the overlay's folder (tray, Troubleshooting, Open logs folder). Earlier
logs are next to it, `stata-overlay.1.log` (the newest) to `stata-overlay.5.log`. Check a log before you share
it: [what a log holds](#what-it-keeps-and-sends) is above.

For a security problem, see [SECURITY.md](SECURITY.md).

## Uninstall

1. **Remove pairing** (tray, Troubleshooting), so the site ends the sign-in. Uninstalling or deleting the
   folder does not end it: it stays valid on the site until you remove it there, in your account's list of
   linked overlays, or until it has gone 90 days without use.
2. If you use the portable zip, untick **Start with Windows** in the tray menu. The setup's uninstaller does
   this for you.
3. Quit the overlay from the tray.
4. Then:
   - **Installed with the setup:** uninstall **Stata.gg Overlay** in Windows Settings > Apps (Installed apps
     on Windows 11, Apps & features on Windows 10). This removes the program and its shortcuts and leaves
     what the overlay wrote: your sign-in, settings, `captures\`, `logs\`, `stata-queue\`, `looks-cache\` and
     `tz-shown.json` in `%LOCALAPPDATA%\Stata.gg Overlay\` (and a `.env` if you made one), and
     `%APPDATA%\Stata.gg Overlay\settings.json`. The uninstaller's "Delete the application data" box removes
     the browser profiles (`%LOCALAPPDATA%\gg.stata.overlay`) and none of the files above. To remove the
     rest, delete `%LOCALAPPDATA%\Stata.gg Overlay` and `%APPDATA%\Stata.gg Overlay` afterwards.
   - **The portable zip:** delete its folder, `%APPDATA%\Stata.gg Overlay` and
     `%LOCALAPPDATA%\gg.stata.overlay`.

## Build from source

You need Rust (stable 1.88 or newer, MSVC toolchain) on Windows:

```
cargo run -p stata-overlay
```

The first build downloads a prebuilt ONNX Runtime. `tooltip.onnx`, `ocr.onnx` and the item catalog in
`data/` are read from the repository's root at run time. The release downloads include 91 small item
pictures (`data\icons\`) that are Blizzard's art and are not in this repository, so a build from source
shows names without those pictures.

## Licence

Copyright (C) 2026 stata.gg

The complete source is at https://github.com/statagg/overlay.

This program is free software: you can redistribute it and/or modify it under the terms of the GNU Affero
General Public License, version 3, as published by the Free Software Foundation. It is distributed in the hope
that it will be useful, but WITHOUT ANY WARRANTY. See [LICENSE](LICENSE).

The tooltip detector (`tooltip.onnx`) is a YOLO11 model trained with Ultralytics, also under AGPL-3.0.
The text recognizer's weights (`ocr.onnx`) are the form that model is distributed in.
Third-party components are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

The item pictures in the release downloads (`data/icons/`, 91 PNGs) are Blizzard Entertainment's art. They are not
covered by this licence. The source repository does not contain them.

The stata.gg name and logo are not covered by this licence. A fork must use its own name and icon.

Diablo II: Resurrected is a trademark of Blizzard Entertainment, Inc. This project is not affiliated with or
endorsed by Blizzard Entertainment.
