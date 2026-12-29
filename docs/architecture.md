# Архитектура Lassofind

*Версия 0.3, 2026-12-29. Факты и источники: [prior-art.md](prior-art.md).*

**Утверждено:** Tauri 2 + Svelte 5, общий слой `shared/`, лицензия Apache-2.0.

**Приоритет:**
- сначала **десктоп под Windows и Linux** (X11 + Wayland);
- мобильные клиенты (Android и iOS) отложены, но ядро и контракты с самого начала проектируются так, чтобы подключить их без переписывания.

## 1. Принципы

- **Один жест — и вы ищете.** Хоткей → заморозка экрана → выделение → выбор движка. Цели по задержке от хоткея до оверлея: **менее 150 мс** на Windows, X11 и в KDE Plasma. Если на Wayland доступен только портал, задержка зависит от него (см. §6).
- **Любой поисковик:** Яндекс, Google Lens, Bing, SauceNAO, TinEye, плюс OCR и перевод.
- **Приватность:**
  - телеметрии нет;
  - кадры экрана хранятся только в RAM; портал Wayland отдаёт снимок временным файлом, он удаляется сразу после открытия;
  - сеть используется только по действию пользователя и только в сторону выбранного движка;
  - своего сервера нет.
- **Чистое ядро.** Логика без зависимостей от ОС живёт в `vs-core`. Всё платформенное спрятано за traits.
- **Данные вместо кода там, где меняется внешний мир.** Эндпоинты и селекторы поисковиков задаются в `shared/engines/engines.json`.

## 2. Стек

| Часть | Технология |
|---|---|
| Десктоп-оболочка | Tauri 2 (Rust), WebView2 на Windows, WebKitGTK 4.1 на Linux |
| UI | Svelte 5 + TypeScript + Vite |
| Оверлей на Wayland | `wayland-client` + `wlr-layer-shell`, Cairo и Pango. В Windows, X11 и GNOME оверлей остаётся на Svelte |
| Ядро | Rust: `vs-core` (чистое), `vs-platform` (реализации traits для разных ОС) |
| Контракты | Rust-типы в `vs-core` как источник истины → `cargo xtask codegen` генерирует TS-типы (`ts-rs`) и JSON Schema (`schemars`) в `shared/contracts/` |
| Будущий мобильный слой | `vs-core` через UniFFI → Kotlin и Swift. Плюс JSON Schema из `shared/contracts/` и тот же `engines.json` и `handoff.html` |
| CI | PowerShell 7 (`scripts/ci.ps1`, одинаково работает на Windows и Linux) + lefthook; GitHub Actions запускает тот же скрипт |
| Обновления зависимостей | Dependabot, раз в месяц (`.github/dependabot.yml`) |

## 3. Структура монорепы

```
lassofind/
├─ apps/
│  └─ desktop/                 Tauri 2 (Windows + Linux)
│     ├─ src/                  Svelte: overlay, action bar, drawer, settings
│     └─ src-tauri/            оболочка: трей, окна, команды, IPC
│        └─ src/overlay/layer  нативный оверлей для Wayland
├─ crates/
│  ├─ vs-core/                 без зависимостей от ОС; компилируется под любую цель, вкл. Android/iOS
│  │  ├─ engines               типы реестра движков + загрузка/валидация engines.json
│  │  ├─ geometry              виртуальный экран, мониторы, DPI, выделение (прямоугольник/лассо)
│  │  ├─ image                 обрезка, маска лассо, ресайз, кодирование
│  │  ├─ handoff               протокол передачи: план отправки (HandoffPlan) + рендер handoff.html
│  │  ├─ translate             URL переводчиков
│  │  └─ platform              TRAITS: ScreenCapturer, HotkeyService, OcrEngine, DisplayWatcher
│  ├─ vs-platform/             реализации traits: capture (xcap, KWin, портал), ocr, display, session
│  └─ vs-search/               отправка картинки: нативный POST, одноразовый loopback-сервер
├─ shared/
│  ├─ engines/engines.json     реестр движков (валидируется схемой)
│  ├─ handoff/handoff.html     шаблон страницы авто-отправки (один для браузера, WebView2/WebKitGTK и будущих Android/iOS WebView)
│  └─ contracts/               СГЕНЕРИРОВАНО: schema/*.json, ts/*.ts
├─ spikes/                     одноразовые прототипы, вне workspace и CI
├─ xtask/                      codegen, проверки
├─ scripts/                    ci.ps1, check-hygiene.ps1, bootstrap.ps1
├─ packaging/                  иконка, .desktop для deb и rpm
└─ docs/
```

Мобильные приложения потом добавятся как `apps/android` и `apps/ios`. Они переиспользуют `vs-core` (через UniFFI), `shared/engines` и `shared/handoff`. Ядро при этом не меняется.

## 4. Платформенные абстракции (`vs-core::platform`)

```rust
trait ScreenCapturer {          // заморозка экрана
    fn capabilities(&self) -> CaptureCapabilities;   // silent? per-monitor? needs_portal?
    fn capture_all(&self) -> Result<Vec<MonitorFrame>>;   // кадр + геометрия, в физических px
}
trait HotkeyService {           // глобальный хоткей
    fn capabilities(&self) -> HotkeyCapabilities;    // native | portal | external-only
    fn register(&mut self, accel: &Accelerator) -> Result<HotkeyId, HotkeyError>;
    fn unregister(&mut self, id: HotkeyId) -> Result<()>;
}
trait OcrEngine {
    fn available_languages(&self) -> Vec<LanguageTag>;
    fn recognize(&self, image: &RgbaImage, langs: &[LanguageTag]) -> Result<OcrResult>; // строки + слова + bbox
}
trait DisplayWatcher {          // подключение мониторов и смена DPI
    fn snapshot(&self) -> DisplayLayout;
}
```

| Trait | Windows | Linux X11 | Linux Wayland |
|---|---|---|---|
| ScreenCapturer | xcap (DXGI/GDI); запасной вариант — windows-capture | xcap (XGetImage/XShm) | KDE: `org.kde.KWin.ScreenShot2`, запасной — портал `org.freedesktop.portal.Screenshot`; остальные — через xcap: портал, затем `wlr-screencopy` |
| HotkeyService | `RegisterHotKey` (global-hotkey) | XGrabKey (global-hotkey) | Портал `org.freedesktop.portal.GlobalShortcuts`, если есть; **иначе** CLI-триггер `lassofind capture`, который пользователь вешает на системный шорткат |
| OcrEngine | `Windows.Media.Ocr` (WinRT) | Tesseract (системный пакет, вызов CLI `tesseract … tsv`) | то же |
| DisplayWatcher | `WM_DISPLAYCHANGE` / `WM_DPICHANGED` + enumerate | нет, раскладка сверяется при каждом захвате | то же |

**Универсальный триггер.** На любой ОС работает команда `lassofind capture`: через single-instance IPC она будит уже запущенный экземпляр. Это запасной вариант для Wayland без портала, а заодно удобно для скриптов и тестов.

### OCR на Linux: почему CLI, а не биндинги

- `tesseract` и `tesseract-ocr-rus` ставятся системным пакетом.
- Вызывается с PNG через stdin и выдаёт TSV с координатами слов.
- Плюсы: при сборке не нужны `libtesseract-dev`/`leptonica`, проще AppImage, нет ABI-проблем.
- Для deb пакет tesseract указывается в `Depends`, для AppImage — в `Recommends` с подсказкой в UI.
- Если позже понадобится, можно перейти на `leptess` за тем же trait.

## 5. Мониторы, DPI и окна выделения

- **Координаты.** Всё ядро работает в **физических пикселях виртуального рабочего стола**, включая отрицательные origin. `DisplayLayout` — список мониторов: id, имя, физические bounds, scale factor, признак primary. Перевод в логические px выполняется только на границе UI.
- **Два оверлея.** Описанный ниже пул веб-окон работает в Windows, X11 и GNOME. На Wayland с layer-shell вместо него нативный оверлей: окна создаются на каждый захват, прогревать нечего. Почему так — в [linux-support.md](linux-support.md).
- **Пул прогретых окон.** На каждый монитор заранее создано скрытое окно выделения. Фоном служит замороженный кадр, отдаваемый через custom protocol `vsframe://<monitor>/<epoch>` (без лишнего кодирования). Схема доступна только окнам `overlay-*`: вкладкам поисковиков кадр не отдаётся. Затемнение рисуем сами.
- **Сверка пула (reconcile)** выполняется:
  1. **при каждом нажатии хоткея**: дёшево перечисляем мониторы и сравниваем с пулом;
  2. **по событиям**: смена конфигурации мониторов, `ScaleFactorChanged` (с debounce 300 мс).

  По итогам сверки окна создаются, удаляются, перемещаются и меняют размер. Позиция и размер задаются в `PhysicalPosition`/`PhysicalSize`.
- **Порядок действий на хоткей:**
  1. сначала **захват** — экран замораживается мгновенно;
  2. затем сверка пула;
  3. затем показ окон.

  Если монитор появился в момент нажатия, его окно создаётся по требованию. Это занимает около 100–300 мс, только в этот раз.
- **Смена DPI при открытом оверлее.** Выделение отменяется, кадр снимается заново. Это проще и надёжнее, чем пересчитывать геометрию.
- **Ключ монитора** берётся из стабильного идентификатора (имя устройства или connector), а не из индекса.

## 6. Ограничения Wayland (фиксируем явно)

| Тема | Ограничение | Наше решение |
|---|---|---|
| Скриншот | Нет «тихого» глобального захвата. Портал Screenshot: GNOME при первом запросе может спросить разрешение; результат приходит **файлом** (URI) | Используем `interactive=false`. Файл читаем сразу в память и **удаляем**. В KDE портал отвечает за 120–210 мс, поэтому сначала пробуем `ScreenShot2` (13–31 мс). В остальных сессиях xcap пробует портал, затем `wlr-screencopy` |
| Глобальные хоткеи | Захват клавиш запрещён. Портал GlobalShortcuts есть в KDE Plasma ≥5.27, GNOME ≥48, Hyprland | Портал, если доступен. Иначе инструкция: системный шорткат → `lassofind capture` |
| Позиционирование окон | Клиент не может задать глобальные координаты окна; always-on-top не гарантирован | Окно выделения — поверхность layer-shell на конкретном output, а в GNOME fullscreen (`set_fullscreen` с монитором). Абсолютных координат нет. Drawer — обычное окно, его место выбирает композитор |
| Курсор и координаты | Координаты глобального курсора недоступны | Выделение работает только внутри своих окон. Монитор выбирается по фокусу |
| Трей | GNOME без расширения AppIndicator трей не показывает | Трей необязателен: на Linux есть пункт меню в `.desktop` и CLI |
| Дробное масштабирование | Масштаб 1.25 и т. п. может давать размытые кадры | Кадр берём в физическом разрешении output, scale берём из портала или xcap |

X11 работает как Windows (XGrabKey, абсолютные координаты, override-redirect), но в XWayland-сессии глобальный захват не видит нативные Wayland-окна. Поэтому режим (X11 или Wayland) определяется по `XDG_SESSION_TYPE` и `WAYLAND_DISPLAY`.

## 7. Передача картинки поисковику (handoff)

### 7.1 Реестр движков

Для каждого движка задан **упорядоченный список стратегий**:

| Стратегия | Механика | Кандидаты |
|---|---|---|
| `native_post` | Rust сам отправляет multipart и разбирает ответ (JSON или `Location`) → получает URL результатов → открывает его | Яндекс (`upfile` → `cbir_id`) |
| `form_post` | `handoff.html` строит multipart-форму (файл через `DataTransfer` или base64-поле) и вызывает `submit()`. Это навигация верхнего уровня, CORS не мешает | Lens (`/upload`, `encoded_image`), Bing (`imageBin`) |
| `inject_file_input` | **План Б.** Встроенная webview открывает родную страницу движка, скрипт инициализации кладёт файл в его `<input type=file>` через `DataTransfer` и отправляет `change` | TinEye; запасной вариант для Яндекса и Lens, если они режут POST |
| `url` | `…?url=` по публичному URL. Нужен relay, по умолчанию выключен | — |

Также в реестре хранятся поля, селекторы, маркеры блокировки (`/sorry`, `/showcaptcha`, Cloudflare), лимиты размера и формат.

### 7.2 Режимы показа

- **Браузер.** Одноразовый loopback `127.0.0.1:<порт>/<токен 128 бит>`. Страница отдаётся один раз, TTL 60 секунд. Браузер пользователя отправляет форму сам.
- **Drawer.** Окно-панель с вкладками-webview. Для `form_post` загружается та же handoff-страница, для `inject_file_input` — страница движка со скриптом инициализации.

### 7.3 Решения по итогам спайков S2 и S3

Подробности и замеры: [s2-handoff](spikes/s2-handoff.md), [s3-drawer](spikes/s3-drawer.md).

- **`no-referrer` обязателен.** С ним браузер отправляет `Origin: null`. С `Origin`/`Referer` = `http://127.0.0.1` Google Lens отвечает 403. Закреплено тестом в `vs-core`.
- **Стратегии по умолчанию:**

| Движок | Браузер | Drawer (WebView2) |
|---|---|---|
| Яндекс | `native_post` (1,6 с, результат — обычный URL) | `native_post` → URL; запасной `form_post` |
| Google Lens | `form_post` (в Chrome с сессией капчи не было) | `inject_file_input` первым. В свежем профиле `form_post` получал капчу `/sorry` в 2 случаях из 3. **Lens по умолчанию открывается в браузере** |
| Bing | `form_post` | `form_post` (3/3) |
| SauceNAO | `form_post` | `form_post` |
| TinEye | — | `inject_file_input` |

- **Drawer:**
  - окно без рамки у края рабочей области, с поправкой на невидимую рамку (8, 1) px;
  - панель вкладок и вкладки движков — child webviews;
  - вкладки создаются **лениво**, переключаются через hide/show;
  - `add_child` вызывается только из async-кода: из синхронного контекста подтверждён дедлок;
  - один **общий постоянный профиль** (отдельный профиль на webview стоит ~300 МБ), режим incognito — по желанию;
  - обязательно ставится обработчик `on_new_window`, иначе `_blank` и `window.open` молча теряются.
- **Определение блокировок:** одних маркеров в URL мало. Диалоги согласия и проверки Lens/Bing не меняют адрес, поэтому дополнительно нужна проверка содержимого страницы (DOM).
- **`shared/handoff/inject.js`:** выросший из прототипа `spikes/s3-drawer/inject.js` скрипт, который кладёт картинку в форму на странице движка.

## 8. Локальный CI

```powershell
pwsh scripts/ci.ps1            # полный: fmt, lint, codegen-check, tests, licenses, hygiene
pwsh scripts/ci.ps1 -Quick     # pre-commit: fmt-check + hygiene + clippy
pwsh scripts/ci.ps1 -Package   # + tauri build → dist/
```

Шаги:
- **Rust:** `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `cargo test`, `cargo deny check`.
- **Codegen:** `cargo xtask codegen --check` — сгенерированные контракты должны быть актуальны.
- **Web:** `biome ci`, `svelte-check`, `vitest run`, проверка лицензий npm (только production-зависимости).
- **Гигиена:** `check-hygiene.ps1` ищет секреты, приватные ключи и абсолютные пути пользователя (`C:\Users\…`, `/home/…`).
- **Упаковка:**
  - Windows: NSIS-установщик + portable `.exe`;
  - Linux: `.deb`, `.rpm` и AppImage (собираются только на Linux-хосте).

Хуки lefthook:
- `pre-commit` → `ci.ps1 -Quick`;
- `pre-push` → `ci.ps1`.

## 9. План итераций

| Этап | Содержание |
|---|---|
| **1. Скелет и CI** | git, монорепа, `vs-core` с типами и traits, codegen контрактов, `engines.json` + схема, Tauri-скелет, `ci.ps1` + lefthook |
| **2a. Спайки** | **S1:** захват, мультимонитор, DPI, hotplug, задержка. **S2:** handoff — POST с `127.0.0.1` для Яндекса и Lens, план Б с `DataTransfer` в webview. **S3:** drawer с child webviews в Tauri |
| **2b. MVP Windows** | Трей, хоткей, оверлей, прямоугольник и лассо, панель действий, Яндекс / Lens / Bing, Windows OCR, перевод, drawer |
| **3. Linux** | X11 и Wayland бэкенды, Tesseract OCR, CLI-триггер, портал GlobalShortcuts, AppImage + deb |
| **4. Полировка** | Настройки, переназначение хоткеев, локализация ru/en, SauceNAO и TinEye, пакеты PaddleOCR, опциональный relay |
| **5. Мобильные (позже)** | Android (VIS, см. prior-art), iOS (оценить отдельно). UniFFI-обёртка над `vs-core` |

## 10. Риски

1. **Эндпоинты поисковиков ломаются.** Реестр в данных, цепочка стратегий, детектор блокировок.
2. **DPI, hotplug и баги xcap.** Спайк S1; запасной вариант — windows-capture или прямой DXGI.
3. **Child webviews в Tauri нестабильны.** Спайк S3; основной режим — браузер.
4. **Wayland.** Захват и хоткеи зависят от порталов конкретного DE. Есть CLI-триггер, матрица поддержки по DE ведётся в `docs/linux-support.md`.
5. **Не все сессии Linux проверены вживую.** Список — в `docs/linux-support.md`.
