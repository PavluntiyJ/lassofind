# Prior art: что уже существует

*Ресёрч Этапа 0, 2026-12-13. Пометка **[не проверено]** означает, что утверждение не подтверждено первоисточником и требует проверки прототипом.*

Правило переиспользования: **код** берём только под MIT / Apache-2.0 / BSD / MPL-2.0 (с сохранением NOTICE и атрибуции). Проекты под GPL используются **только как источник идей и поведения**; их код не копируем и не пересказываем построчно.

---

## 1. Android: аналоги Circle to Search

| Проект | Лицензия | Активность | Подход | Что берём |
|---|---|---|---|---|
| [catch-26/Screenshot-Assistant](https://github.com/catch-26/Screenshot-Assistant) (F-Droid) | **Apache-2.0** | 2026-12, minSdk 34, targetSdk 37 | Минимальный `VoiceInteractionService`: получает скриншот в `onHandleScreenshot` и открывает редактор | **Код.** Обвязка VIS: манифест, `voice_interaction_service.xml`, `InteractionSession`, проверка роли, проверка screen context на API 37, обход «роль есть, а сервис не забинден» после ребута или обновления. NOTICE сохраняем |
| [AKS-Labs/CircleToSearch](https://github.com/AKS-Labs/CircleToSearch) (F-Droid) | GPL-3.0-or-later | 2026-12, minSdk 29 | Ближе всего к нашей идее: VIS, QS-плитка, бабл. PaddleOCR. Движки в WebView через JS-инъекцию multipart POST (Lens `/v3/upload`, Bing `sbiupload`, Yandex, TinEye) | **Идеи.** Схема «WebView + инъекция POST». Чего избегать: аплоада картинок на catbox.moe (у F-Droid за это есть пометка Non-Free Network Services) |
| [parallelcc/MiCTS](https://github.com/parallelcc/MiCTS) | GPL-3.0 | 2026-06 | Только **вызывает Google Circle to Search**. Хук нижней плашки есть лишь на Xiaomi через LSPosed (root) | **Идеи.** Подтверждает, что без root плашку не перехватить |
| [tkuenneth/viewfAInder](https://github.com/tkuenneth/viewfAInder) | MIT | 2026-08 | Использует `ACTION_ASSIST` и скриншота не получает | Проверку роли можно взять как код |
| [DicioTeam/dicio-android](https://github.com/DicioTeam/dicio-android) | GPL-3.0 | 2026-10 | Голосовой ассистент | Идеи |
| [DavidVentura/offline-translator](https://github.com/DavidVentura/offline-translator) | GPL-3.0 | 2026-11 | Оффлайн-перевод на моделях Bergamot | Идеи (сами модели Bergamot, вероятно, под MPL-2.0 **[не проверено]**) |

### Ключевые факты по платформе Android

1. **Зажатие нижней плашки сторонним приложениям недоступно.**
   - В AOSP Launcher3 long-press по плашке вызывает только системный Contextual Search (Google Circle to Search). Если его выключить, запрос **не** переходит к ассистенту по умолчанию ([NavHandleLongPressHandler.java](https://android.googlesource.com/platform/packages/apps/Launcher3/+/refs/heads/main/quickstep/src/com/android/quickstep/inputconsumers/NavHandleLongPressHandler.java)).
   - На OxygenOS 15/16 и One UI плашка так же отдана Circle to Search.
   - Без root рабочие триггеры для ассистента по умолчанию такие:
     - **зажатие кнопки питания** → «Цифровой ассистент»; на OnePlus: *Настройки › Спец. возможности и удобство › Кнопка питания › Нажать и удерживать*;
     - **свайп из угла** (если прошивка его предлагает);
     - **QS-плитка**.
   - Как ведёт себя плашка на OxygenOS с выключенным Circle to Search: **[не проверено]**, нужен тест на устройстве.
2. **Цифровой ассистент (VIS) — основной легальный способ получить скриншот без диалога согласия.**
   - `onHandleScreenshot(Bitmap)` не deprecated. Bitmap бывает `null`, если выключен тумблер «Использовать скриншот» или окно помечено `FLAG_SECURE`.
   - Тег `<voice-interaction-service>` обязан содержать `sessionService` **и** `recognitionService`. Без второго будет ошибка «No recognitionService specified»; решение — заглушка `RecognitionService`.
   - `ROLE_ASSISTANT` нельзя запросить через `RoleManager.createRequestRoleIntent` (`requestable=false`). Пользователя отправляем в `Settings.ACTION_VOICE_INPUT_SETTINGS`, после возврата проверяем `isRoleHeld`.
   - В Android 17 (API 37) появились `VoiceInteractionManager.canReadScreenContext()` и `createRequestReadScreenContextIntent()`. Это функции под фича-флагом, поэтому вызываем их в try/catch.
   - Флаг Android 17 `enable_restrict_vis_self_trigger` может запретить ассистенту доступ к экрану, если сессия запущена из фона без hotword (например, `showSession()` из плитки). Включён ли он на серийных прошивках: **[не проверено]**.
3. **Запасные способы захвата:**
   - **MediaProjection:** согласие пользователя на *каждый* сеанс (Android 14+), foreground service с типом `mediaProjection`, чип в статус-баре (15 QPR1+). Работает надёжно, но UX хуже.
   - **`AccessibilityService.takeScreenshot` (API 30+):** снимает мгновенно, но у Play строгая политика для таких сервисов. Только как opt-in в сборках не для Play.
   - **QS-плитка:** на targetSdk 34+ нужен вызов `startActivityAndCollapse(PendingIntent)`; перегрузка с `Intent` бросает исключение.
4. **OCR и перевод:**
   - **ML Kit Text Recognition v2 не поддерживает кириллицу** (только латиница, китайский, деванагари, японский, корейский). Кроме того, ML Kit отправляет диагностику в Google, что противоречит политике «без телеметрии» и требованиям F-Droid.
   - Альтернативы:
     - [Tesseract4Android](https://github.com/adaptech-cz/Tesseract4Android) (Apache-2.0, `rus`+`eng`);
     - PaddleOCR PP-OCRv5 `eslav`/`cyrillic` mobile (Apache-2.0) через ONNX Runtime (MIT).
5. **Надёжность на OnePlus** (5/5 на [dontkillmyapp](https://dontkillmyapp.com/oneplus), то есть худший результат):
   - VIS должен поддерживать direct boot;
   - нужны ресиверы `LOCKED_BOOT_COMPLETED` и `MY_PACKAGE_REPLACED`;
   - в приложении нужна проверка «ассистент активен?»;
   - в онбординге — гайд по отключению оптимизации батареи.

---

## 2. ПК: захват экрана, оверлеи, OCR

*Аналоги дополнены 2026-12-29. Чем отличается этот проект: снимок не уходит на сторонние хостинги, пять поисковиков (в том числе Яндекс, SauceNAO и TinEye), нативный оверлей на Wayland. Чего нет, а у других есть: чтения QR-кодов (NormCap), лупы, пакетов в AUR и Flathub.*

| Проект | Лицензия | Стек | Что берём |
|---|---|---|---|
| [Text-Grab](https://github.com/TheJoeFin/Text-Grab) | **MIT** | C#/.NET, WPF, Windows.Media.Ocr | Логику использования WinRT OCR и полноэкранного окна выделения как образец (это C#, поэтому переносим идеи; лицензия разрешает и код) |
| [PowerToys](https://github.com/microsoft/PowerToys) (Text Extractor) | **MIT** | C++/C# | Как образец UX оверлея для OCR |
| [ShareX](https://github.com/ShareX/ShareX) | GPL-3.0 | C#/.NET | Идеи: UX выделения области, «магнит» к окнам |
| [Flameshot](https://github.com/flameshot-org/flameshot) | GPL-3.0-or-later | C++/Qt 6 | Идеи: заморозка экрана, панель инструментов у выделения |
| [NormCap](https://github.com/dynobo/normcap) | GPL-3.0-or-later | Python, PySide6, Tesseract | Идеи: OCR-ориентированный UX, пакетирование для 3 ОС |
| [Greenshot](https://github.com/greenshot/greenshot), [Capture2Text](https://sourceforge.net/projects/capture2text/) | GPL-3.0 | C#, C++/Qt | Идеи |
| [OpenCircle](https://github.com/AmerAlreyahi/OpenCircle) | MIT | Rust, iced; Windows и Linux | Самый близкий аналог. Идеи на будущее: лупа у курсора, перевод поверх картинки, захват с прокруткой |
| [gyotaku](https://github.com/xevrion/gyotaku) | GPL-3.0 | Поиск по тексту скриншотов | Идеи: структура README, пакеты с проверкой контрольных сумм |
| Snipping Lens | не проверено | Windows | Чего избегать: загрузки снимков на Litterbox |
| Snipaste | Проприетарная | — | Ничего |
| [Squigit](https://github.com/squigit-org/squigit) | Apache-2.0 | Rust + Qt overlay + PaddleOCR | Идея скачиваемых моделей для кириллицы. Чего избегать: аплоада на ImgBB |
| [Screen Inu](https://github.com/iml1s/screen_inu), [TrayOCR](https://github.com/OSpoon/TrayOCR) | не проверено | Tauri 2 + xcap / нативный OCR | Подтверждают, что связка Tauri 2 + xcap + WinRT OCR рабочая |

### Библиотеки для Rust

| Задача | Крейт | Лицензия | Заметки |
|---|---|---|---|
| Захват экрана | [xcap](https://github.com/nashaofu/xcap) 0.10 | Apache-2.0 | `Monitor::all()`, DXGI/WGC. Открытые issues про DPI (#176, #194) и мультимонитор (#108): **первым делом проверяем на смешанном DPI и отрицательных координатах** |
| Захват (запасной вариант) | [windows-capture](https://github.com/NiiightmareXD/windows-capture) | MIT | WGC/DXGI, только Windows |
| Глобальный хоткей | `tauri-plugin-global-shortcut` / [global-hotkey](https://github.com/tauri-apps/global-hotkey) | MIT/Apache-2.0 | `RegisterHotKey`; если сочетание занято, регистрация падает. Обрабатываем это и предлагаем выбрать другое |
| OCR (Windows) | `windows` → `Windows.Media.Ocr` | системный API | 0 МБ к сборке, возвращает слова с координатами. Нужен языковой OCR-пакет (`ru-RU` ставится как Windows capability) |
| OCR (запасной) | [oar-ocr](https://github.com/GreatV/oar-ocr) (PP-OCRv5, ONNX) | Apache-2.0 | Есть кириллица и восточнославянские модели. ONNX Runtime тяжёлый, поэтому модели качаем по желанию |
| OCR | [ocrs](https://github.com/robertknight/ocrs) | MIT/Apache | Только латиница, нам не подходит |
| Проверка лицензий | [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) | MIT/Apache | licenses, bans, advisories, sources |
| Git-хуки | [lefthook](https://github.com/evilmartians/lefthook) | MIT | Ставится через npm, Python не нужен |

### Известные проблемы Tauri 2 на Windows

- Прозрачные окна дают белую вспышку, тени и рамки (tauri#1564, #9287, #9740).
  - **Решение:** не используем прозрачность. Оверлей — **непрозрачное** окно, фоном которого служит замороженный скриншот, а затемнение рисуем сами.
  - Окна создаём заранее, скрытыми, по одному на монитор.
- Дочерние webview (`Window::add_child`) требуют фичу `unstable` и дают дедлок на Windows при вызове из синхронных команд. Вызываем только из async-команд.
- Холодный старт WebView2 занимает примерно 100–300 мс **[не проверено]**. Это ещё одна причина держать окна оверлея прогретыми.

---

## 3. Поисковики: как передать вырезанный фрагмент

Главный источник фактов — расширение [dessant/search-by-image](https://github.com/dessant/search-by-image). Оно под **GPL-3.0**, поэтому описываем только его поведение. Код можно брать из [kitUIN/PicImageSearch](https://github.com/kitUIN/PicImageSearch) (**MIT**, обновлялся 2026-12-11) и из Chromium (BSD).

| Движок | Поиск по URL | Загрузка байтов | Лучший способ для нас | Капча |
|---|---|---|---|---|
| **Яндекс** | `yandex.ru/images/search?rpt=imageview&url=…` | Нативный POST `upfile` → JSON с `cbirId` → открыть `…/images/search?cbir_id=…&rpt=imageview` | Нативный POST, затем открыть URL с результатами. Запасной вариант — форма в webview | Средняя/высокая (`/showcaptcha`) |
| **Google Lens** | `lens.google.com/uploadbyurl` **устарел**: Google попросил Mozilla убрать его (Firefox 155, [bug 2056669](https://bugzilla.mozilla.org/show_bug.cgi?id=2056669)) | `POST lens.google.com/upload` (поле `encoded_image`), паттерн Chromium NTP (BSD). Существование `/v3/upload`: **[не проверено]** | Multipart-форма с авто-отправкой в контексте браузера (локальная страница + `DataTransfer`) | Высокая (`/sorry`), в ЕС ещё стена согласия |
| **Bing** | `bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:…` | `POST …?view=detailv2&iss=sbiupload` с полем `imageBin` (base64) | Скрытая форма с `imageBin` (base64, без `DataTransfer`) | Низкая/средняя |
| **SauceNAO** | `saucenao.com/search.php?url=…` | Официальный `POST search.php` с полем `file` (+ `api_key`, `output_type=2`) | Форма в браузере или официальный API | Низкая |
| **TinEye** | Формат: **[не проверено]** | Неофициальный `api/v1/result_json/`, есть Cloudflare | Внедрить файл в `#upload-box` в webview или открыть сайт с картинкой в буфере обмена | Средняя (Cloudflare) |

Официальные API:

- Bing Search API **закрыт 2025-08-11**.
- У Яндекса есть **платный** `ImageSearch.SearchByImage` (Yandex Cloud).
- У TinEye API платный.
- SauceNAO даёт бесплатный ключ с лимитами.

Нам API не подходят: требуют бэкенда или аккаунта, поэтому у нас пользовательский сценарий через веб-интерфейс.

**Вывод: ретранслятор (relay) для MVP не нужен.** Все пять движков принимают загрузку байтов из контекста браузера. Relay остаётся опциональной функцией на будущее (поиск по URL, TinEye).

Чего избегать:

- аплоада на публичные хостинги (ImgBB, catbox);
- подмены User-Agent;
- пакетных или повторных запросов;
- молчаливых падений на капче. Вместо этого определяем `/sorry`, `/showcaptcha` и Cloudflare и показываем пользователю страницу.

### Перевод (без бэкенда) [форматы не проверены]

- Google: `translate.google.com/?sl=auto&tl=ru&text=…&op=translate`
- Яндекс: `translate.yandex.ru/?source_lang=auto&target_lang=ru&text=…`
- DeepL: `deepl.com/translator#auto/ru/…`

Безопасный лимит URL — около 2000 символов. Если текст длиннее, кладём его в буфер обмена и открываем переводчик без `text=`.
