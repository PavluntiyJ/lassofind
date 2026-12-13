# Поддержка Linux: X11 и Wayland

*Ожидаемая матрица на 2026-12-13. Всё ниже — **[не проверено на устройстве]**: на машине разработки нет Linux, WSL и Docker. Матрица заполняется результатами на Этапе 3.*

## Как приложение определяет режим

`vs_platform::session::detect()` смотрит переменные окружения по порядку:

1. `XDG_SESSION_TYPE`;
2. `WAYLAND_DISPLAY`;
3. `DISPLAY`.

XWayland-сессия считается Wayland: глобальный захват через X не видит нативные Wayland-окна.

## Матрица возможностей

| Окружение | Захват экрана | Глобальный хоткей | Окно выделения | Трей |
|---|---|---|---|---|
| **X11** (любое DE) | xcap (XShm), без диалога | XGrabKey (`global-hotkey`) | абсолютные координаты, per-monitor окна | AppIndicator / XEmbed |
| **GNOME (Wayland)** | портал Screenshot; **первый раз — диалог разрешения**; кадр приходит файлом → читаем и удаляем | портал GlobalShortcuts (GNOME ≥ 48), иначе CLI-триггер | fullscreen на выбранном output | только с расширением AppIndicator |
| **KDE Plasma ≥ 5.27 (Wayland)** | портал Screenshot (KDE) | портал GlobalShortcuts | fullscreen на output | ✅ StatusNotifierItem |
| **Sway / Hyprland / wlroots** | `wlr-screencopy` без диалога | Hyprland: портал; Sway: биндинг в конфиге → `visual-search capture` | fullscreen на output (layer-shell — позже) | зависит от бара (waybar ✅) |

## Универсальный запасной путь

Повесить на системный шорткат команду:

```sh
visual-search capture
```

Single-instance IPC будит уже запущенный экземпляр. Примеры:

- GNOME: *Настройки → Клавиатура → Свои сочетания*;
- KDE: *Комбинации клавиш → Команда*;
- Sway: `bindsym Mod1+s exec visual-search capture`.

## Ограничения Wayland, которые принимаем

- Клиент не задаёт глобальную позицию окна, поэтому окно выделения открывается в fullscreen на конкретном `wl_output`.
- Always-on-top не гарантирован. В fullscreen это не нужно.
- Координаты курсора вне своих окон недоступны. Активный монитор определяется по фокусу.
- Задержка захвата через портал заметнее, чем на X11 и Windows. Цель < 150 мс на Wayland не ставим, замеряем.
- Дробный масштаб (1.25 и т. п.): кадр берём в физическом разрешении output.

## Пакеты

- **deb:**
  - `Depends: tesseract-ocr`;
  - `Recommends: tesseract-ocr-rus`;
  - WebKitGTK 4.1 подтягивается зависимостями Tauri.
- **AppImage:** Tesseract не встраиваем. Если его нет в системе, UI показывает подсказку.
- **Системные пакеты для сборки:** `pwsh scripts/bootstrap.ps1` (на Linux печатает команду `apt-get`).

## Чек-лист Этапа 3

- [ ] Ubuntu 24.04+ GNOME Wayland: захват, диалог портала, хоткей через портал или CLI.
- [ ] Ubuntu на X11: полный путь, как на Windows.
- [ ] KDE Plasma 6 Wayland: портал GlobalShortcuts.
- [ ] Sway или Hyprland: `wlr-screencopy`, CLI-биндинг.
- [ ] Два монитора с разным масштабом на каждом из окружений.
- [ ] Сборка AppImage и deb, установка на чистую систему.
