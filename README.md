<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128.png" width="72" alt="">
</p>
<h1 align="center">Lassofind</h1>
<p align="center">
  Search by image, copy text or translate it straight from your screen on Windows and Linux.
</p>
<p align="center">
  <a href="https://github.com/PavluntiyJ/lassofind/releases"><img src="docs/images/download.svg" alt="Download Lassofind" width="268"></a>
</p>
<p align="center">
  <a href="#download">Which file do I need?</a> ·
  <a href="CHANGELOG.md">Version 0.3.0</a> ·
  <a href="#shortcuts">Shortcuts</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/overlay.png">
  <img src="docs/images/selection.gif" width="940" alt="Selecting a lighthouse and choosing Google Lens on the toolbar">
</picture>

## Download

On the [releases page](https://github.com/PavluntiyJ/lassofind/releases), look for
**Latest**. Under **Assets**, click the file for your system.

If you see only a tag without installers, the release is still pending.
The **Source code** archives are for developers.

| Your system (64-bit) | File to choose | How to start |
| --- | --- | --- |
| **Windows 10 or 11** | **`…x64-setup.exe`** | Run the installer and follow the prompts |
| Windows without installation | `…x64-portable.exe` | Double-click the file |
| Ubuntu 24.04+ or Debian 13+ | `.deb` | Open with your software installer |
| Fedora | `.rpm` | Open with your software installer |
| Other Linux distributions | `lassofind_…AppImage` | Allow execution in file properties, then double-click |

Packages are unsigned, so Windows SmartScreen may show a warning.
Use the release’s `SHA256SUMS` file to verify your download.

**AppImage.** Install Tesseract separately for OCR. On Wayland, assign a system
shortcut to `/path/to/Lassofind.AppImage capture` using the full path to the file.

## First launch

Click **Select an area** or press <kbd>Alt</kbd>+<kbd>S</kbd>. Drag around an object
or hold <kbd>Shift</kbd> to trace its outline. Press <kbd>Enter</kbd> to search
or <kbd>T</kbd> to recognise text.

The interface starts in English. To switch to Russian, choose **Русский** under
**Interface → Language · Язык**. For additional recognition languages on Linux, install the
corresponding Tesseract package and add the language in settings. For example,
German uses `tesseract-ocr-deu` on Debian or Ubuntu and `tesseract-langpack-deu` on Fedora.

## Features

- **Image search.** The toolbar includes Google Lens, Yandex and Bing.
  Enable SauceNAO and TinEye in settings.
- **Text recognition.** Windows OCR or Tesseract reads text offline.
  Lassofind copies it to the clipboard by default.
- **Translation.** Choose Google Translate, Yandex Translate or DeepL.

Searches normally open in your browser. To compare results, enable the side
panel under **Search**. Click **+** to try another engine with the same image.
TinEye only works in the panel. Google Lens defaults to the browser even in panel mode.

## Shortcuts

You can also start a selection from the tray menu with **Search the screen**
or run `lassofind capture` from a script.

| Key | Action |
| --- | --- |
| <kbd>1</kbd>–<kbd>9</kbd> | Choose a search engine by its number on the toolbar |
| <kbd>Enter</kbd> | Run the primary action (Google Lens by default) |
| <kbd>C</kbd> or <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy the image |
| <kbd>T</kbd> | Recognise text |
| <kbd>R</kbd> | Translate text |
| <kbd>L</kbd> | Switch between rectangle and lasso |
| <kbd>Ctrl</kbd>+<kbd>A</kbd> | Select the entire monitor |
| Arrow keys | Move the selection by 1 pixel, or 10 with <kbd>Shift</kbd> |
| <kbd>Esc</kbd> | Cancel |

## Privacy

Lassofind requires no account and collects no telemetry. It captures the screen
only when you ask. On Wayland, the desktop portal may create a temporary screenshot
file. Lassofind removes it after reading it.

Search engines receive only the selected area. Translators receive the recognised text. Each service has its own privacy policy.
See [how Lassofind handles data](SECURITY.md#what-the-app-touches).

## Linux support

| Session | Selection overlay | Shortcut | Test status |
| --- | --- | --- | --- |
| KDE Plasma 6 on Wayland | Native | Configure in KDE settings | Tested on Plasma 6.8 |
| Sway and Hyprland | Native | Bind `lassofind capture` in your config | Untested |
| GNOME on Wayland | Web view | System portal on GNOME 48+, custom shortcut on older versions | Untested |
| X11 | Web view | Built in | Untested |

See [Linux support notes](docs/linux-support.md) (in Russian) for setup details
and measurements on KDE Plasma.

## Troubleshooting

- If a site asks for verification or consent, follow the instructions on the page
  or open it in your browser.
- If an image upload fails, [report the problem](https://github.com/PavluntiyJ/lassofind/issues/new?template=engine_broken.yml).
  Include the engine name and whether you used the browser or the results panel.

## Build from source

Install stable Rust, Node.js 22 or later and PowerShell 7 on Windows or Linux.

```sh
pwsh scripts/bootstrap.ps1     # Install npm dependencies and Git hooks, list Linux prerequisites
npm run dev                    # Run with hot reload
pwsh scripts/ci.ps1 -Package   # Run checks and write packages to dist/
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the project layout and development workflow.

## Alternatives

[OpenCircle](https://github.com/AmerAlreyahi/OpenCircle) offers a magnifier and
scrolling capture. [NormCap](https://github.com/dynobo/normcap) focuses on text
recognition and also runs on macOS. On Windows, try
[Text Grab](https://github.com/TheJoeFin/Text-Grab) or the
[PowerToys](https://github.com/microsoft/PowerToys) Text Extractor for OCR.

## License

[Apache-2.0](LICENSE). Lassofind is independent of Google, Yandex, Microsoft,
SauceNAO and TinEye.
