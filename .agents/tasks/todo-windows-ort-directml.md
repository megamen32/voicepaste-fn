# Windows: ort-sys падает на DirectML при сборке релиза

## Что сломано

`cargo tauri build --target x86_64-pc-windows-msvc --bundles msi,nsis` падает на
`ort-sys v2.0.0-rc.10`: build-скрипт скачивает ONNX Runtime и паникует.

## Доказательство

CI-прогон 48561049981, job «Build Windows x64», шаг «Build installer bundle»:

```
error: failed to run custom build command for `ort-sys v2.0.0-rc.10`
--- stdout
onnxruntime not found using pkg-config, falling back to manual setup.
selected feature set: none
cargo:rustc-link-lib=DirectML
cargo:rerun-if-changed=...\target\x86_64-pc-windows-msvc\release\build\DirectML.dll
--- stderr
thread 'main' panicked at ort-sys-2.0.0-rc.10\build.rs:126:57:
called `Result::unwrap()` on an `Err` value: Os { code: 3, kind: NotFound,
message: "The system cannot find the path specified." }
```

Лог: `gh run view --job 149203184407 --log`.

## Влияние

Только Windows-сборка. macOS и Ubuntu собираются, релиз публикуется без Windows.
До этого прогона Windows-джоба была зелёной (v2.0.1), то есть регрессия пришла
с обновлением зависимостей: `Cargo.lock` не был закоммичен, CI резолвил свежие
версии каждый раз.

## Наименьшее следующее действие

Обновить `ort` до `2.0.0-rc.15` (в rc.10 паника в загрузке DirectML) или
собрать Windows без DirectML: убрать фичу, которая тянет `DirectML.dll`, либо
задать `ORT_LIB_LOCATION`/`ORT_PREFER_DYNAMIC_LINK` под скачанный runtime.
Проверять только на Windows-раннере: воспроизвести локально на macOS нельзя.

## Ограничение

`gigaam.rs` использует `ort` безусловно, поэтому вариант «не компилировать ort
на Windows» требует сначала закрыть `gigaam` под `cfg(not(target_os = "windows"))`
вместе с его вызовами.
