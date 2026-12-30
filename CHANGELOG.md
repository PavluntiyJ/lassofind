# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.1] - 2026-12-30

### Fixed

- On Windows, Alt+F4 cancels selection on every monitor. All monitors remain
  available for the next capture.
- Keyboard shortcuts such as Ctrl+A work before the first click in the
  Windows selection overlay, including on repeated captures.
- When both Windows OCR and Tesseract are installed, settings show the
  languages supported by the recognizer in use.
- On Wayland, the minimize, maximize and close buttons work from the first click
  in a newly opened settings window.

## [0.3.0] - 2026-12-30

### Added

- On Linux, settings show the commands that install Tesseract and missing languages.
- Copying the image from the results panel is confirmed on the button.

### Fixed

- Images are uploaded when an engine redirects to its regional domain, and the
  panel says so when an image could not be uploaded.
- The results panel no longer appears in a capture started from it.
- "Open in browser" no longer opens a used-up local page, and ordinary results
  with "sorry" in the title are not taken for a captcha.
- Ctrl+A in the Wayland overlay works before the pointer moves.
- Settings start one Tesseract process fewer each time they get focus.
- Updated zbus to fix RUSTSEC-2026-0740.

## [0.2.0] - 2026-12-29

### Changed

- Grouped settings by task and added a quick guide for first-time users.
- Added distinct search icons and drag handles for reordering engines.
- Updated the English and Russian guides and the download instructions.
- Updated Svelte, Vite, xcap and other dependencies.

## [0.1.0] - 2026-12-29

### Added

- Rectangle and lasso selection over a frozen screen, on every monitor.
- Search with Yandex, Google Lens, Bing, SauceNAO and TinEye, in a results panel
  or in the browser.
- Text recognition (Windows OCR or Tesseract) and translation with Google,
  Yandex or DeepL.
- Native selection overlay for Wayland compositors with layer-shell, and direct
  screen capture through KWin on KDE Plasma.
- English interface, with Russian as an option.
- Packages: Windows installer and portable build, deb, rpm and AppImage.
