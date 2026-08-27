# Windows hotkeys

Started at 2026-08-27T03:01:49+03:00 (system `date`, UTC+3).

Результат: в Windows доступны Caps Lock, Alt + Space и Shift + Space для записи, а macOS-only клавиши не видны.
Канарейка: Windows Settings показывает Caps Lock, Alt + Space, Shift + Space, F13–F15 и Custom record hotkey без Fn/Right Option/Right Command/Right Shift.
Вертикальный срез: отфильтровать options в UI по платформе и зарегистрировать CapsLock/Alt+Space/Shift+Space через Tauri global shortcut.
Не делаем: перехват низкоуровневых клавиш, remap Caps Lock, изменение macOS списка или новый UI.

Статус: готово. `CapsLock`, `ALT+SPACE` и `SHIFT+SPACE` регистрируются вне macOS; macOS сохраняет прежний modifier-monitor путь. Custom record hotkey теперь также применяется после перезапуска.
