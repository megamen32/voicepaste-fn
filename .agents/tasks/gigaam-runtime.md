# GigaAM встроенный runtime

Статус: реализация и macOS-канарейки пройдены; Windows/Ubuntu ждут нативного CI.

Результат: кнопка «Скачать» в VoicePaste устанавливает полноценный GigaAM v3 E2E RNN-T и после этого модель выбирается без внешней команды.

Канарейка: на macOS VoicePaste скачивает `tokenizer.model` и три ONNX-файла, выбирает GigaAM и возвращает русскую транскрипцию тестового WAV.

1. Встроить MIT-совместимый Rust/ONNX runtime из `kpoxo6op/gigatype`, сохранив notice. Проверка: GigaAM вернул русскую транскрипцию официального WAV на macOS.
2. Faster-Whisper large-v3 использует изолированный встроенный runtime и безопасные аргументы `Command`, без Advanced. Проверка: загрузка файлов, runtime и реальная русская транскрипция пройдены на macOS; manifest исправлен с несуществующего `vocabulary.txt` на `vocabulary.json`.
3. Windows/Ubuntu: условные команды созданы, но нативный CI/установщики ещё не проверены; локальный macOS cross-check не заменяет это доказательство.
