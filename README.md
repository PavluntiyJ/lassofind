# Lassofind

**English** · [Русский](README.ru.md)

Circle to Search for your desktop. Press a hotkey, the screen freezes, select
anything on it, and look it up in the engine you choose. You can also copy the
text from the selection or translate it.

![A selected area with the action bar: Google Lens, Yandex, Bing, copy, OCR and translate](docs/images/overlay.png)

- **Five engines:** Google Lens, Yandex Images, Bing, SauceNAO and TinEye.
- **Rectangle or lasso** on any monitor. Move and resize the selection before
  you act on it.
- **Text:** offline recognition with Windows OCR or Tesseract, and translation
  with Google, Yandex or DeepL.
- **Results** open in a side panel, where one click repeats the search in
  another engine, or in your browser.
- **Fast on Wayland.** On KDE Plasma and other compositors with layer-shell the
  overlay is a native surface, not a web page.

The interface is in English; Russian can be chosen in the settings.

## Privacy

There is no telemetry, no account and no server of ours. Many similar tools
upload your screenshot to a public image host first; this one does not. The
selected area goes straight to the engine you pick, and to nobody else. The
screen is captured only when you ask, and frames stay in memory. The exceptions
are listed in [SECURITY.md](SECURITY.md).

The engines are third-party sites with their own privacy policies.

## Install

Packages are on the [releases page](../../releases).

| System | Package |
|---|---|
| Windows 10 and 11 | Installer or portable `.exe` |
| Debian 13, Ubuntu 24.04 and newer | `.deb` |
| Fedora | `.rpm` |
| Other distributions | AppImage; install Tesseract separately for text recognition. On Wayland, bind a system shortcut to `<AppImage path> capture`, because the built-in hotkey needs an installed package |

The packages are not signed, so Windows SmartScreen may warn about them. Each
release has a `SHA256SUMS` file to check the download against.

Text recognition starts with English. For another language on Linux, install its
Tesseract package, such as `tesseract-ocr-deu` (Debian, Ubuntu) or
`tesseract-langpack-deu` (Fedora), and add the language in the settings.

## Use

Press <kbd>Alt</kbd>+<kbd>S</kbd>, or choose **Search the screen** in the tray menu, and drag over what you want to find.

| Key | Action |
|---|---|
| <kbd>1</kbd>–<kbd>9</kbd> | Search with that engine |
| <kbd>Enter</kbd> | Search with the first engine |
| <kbd>C</kbd> or <kbd>Ctrl</kbd>+<kbd>C</kbd> | Copy the image |
| <kbd>T</kbd> | Recognise text |
| <kbd>R</kbd> | Translate |
| <kbd>L</kbd> | Switch between rectangle and lasso |
| <kbd>Ctrl</kbd>+<kbd>A</kbd> | Select the whole monitor |
| Arrow keys, with <kbd>Shift</kbd> for 10 px | Move the selection |
| <kbd>Esc</kbd> | Cancel |

`lassofind capture` starts a selection from a script or a system shortcut.

## Linux support

| Session | Overlay | Hotkey | Status |
|---|---|---|---|
| KDE Plasma 6, Wayland | Native | Set in KDE's shortcut settings | Main Linux target, tested on Plasma 6.8 |
| Sway, Hyprland and other wlroots-like | Native | Bind `lassofind capture` in the config | Not tested yet |
| GNOME, Wayland | Web view | Portal on GNOME 48+, otherwise a custom shortcut | Not tested yet |
| X11 | Web view | Built in | Not tested yet |

Reports about untested sessions are very welcome. Details are in
[docs/linux-support.md](docs/linux-support.md) (in Russian).

## Known limits

- Engines sometimes show a captcha or a consent page. The app shows you that
  page and does not try to get around it. Google Lens opens in the browser by
  default for this reason.
- Engines change their upload forms without notice. If one stops working,
  please [open an issue](../../issues/new/choose); it is usually a small fix in
  [`engines.json`](shared/engines/engines.json).

## Build from source

You need Rust (stable), Node.js 22 or newer and PowerShell 7, on Linux too.

```sh
pwsh scripts/bootstrap.ps1     # npm packages, git hooks; prints the Linux packages to install
npm run dev                    # run with hot reload
pwsh scripts/ci.ps1 -Package   # run every check and put packages in dist/
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the code layout and the rules.

## Alternatives

[OpenCircle](https://github.com/AmerAlreyahi/OpenCircle) has a magnifier and
scrolling capture. [NormCap](https://github.com/dynobo/normcap) focuses on text
recognition and also runs on macOS. On Windows,
[Text Grab](https://github.com/TheJoeFin/Text-Grab) and
[PowerToys](https://github.com/microsoft/PowerToys) Text Extractor cover text
only.

## License

[Apache-2.0](LICENSE). This project is not affiliated with Google, Yandex,
Microsoft, SauceNAO or TinEye.
