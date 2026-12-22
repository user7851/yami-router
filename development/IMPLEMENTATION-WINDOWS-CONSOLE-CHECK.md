# Проверка интерактивной консоли Windows

База `0d149b0`. [Windows first-turn smoke](IMPLEMENTATION-WINDOWS-FIRST-TURN.md) проверяет перенаправленный stdin. Отдельно проверить реальную консоль (Windows Console или ConPTY), без подмены `stdin_lines()` и без перенаправления stdin процесса.

Запустить минимальный first-turn через штатный CLI. Ввести `первая` и Enter, получить `Echo: первая`; затем, пока CLI ждёт следующую строку, отправить Ctrl+C через консоль. Критерий: выход с кодом 0 не позднее 10 секунд и финальная запись `router.stop`. Зафиксировать способ запуска и результат, в том числе если доступная среда не позволяет отличить консольное событие от EOF.

## Результат

**Пройдено на `c77e636`.** Windows 11 x64 (сборка 26100), CPython 3.14.7, `yami` 0.1.1 из свежей установки этой ревизии (`grpcio` 1.86.1, `protobuf` 6.33.6). Использован официальный `yami-router.exe` из `v0.1.1`, извлечённый заново после сверки SHA-256 архива с опубликованным `.sha256`: `bb25aa356e2d65b8662c697c82e9fb3c49db312fb38aa4481de035e03e28cdb9`. Rust, Cargo и IDL совпадают с тегом.

Драйвер вне Git создал отдельную Windows Console (`CREATE_NEW_CONSOLE`). `GetConsoleMode` на stdin драйвера вернул `0x1f7` (включены построчный и обработанный ввод); `GetConsoleProcessList` подтвердил, что CLI прикреплён к той же консоли. CLI унаследовал консольный stdin; stdout и stderr записывались в файлы. Для профиля minimal драйвер заменил только путь к Python в копии конфигурации. Штатный `stdin_lines()` не подменялся.

- После `first_turn.ready` драйвер отправил `первая` и Enter через `WriteConsoleInputW`. Собранный ответ точно равен `Echo: первая`, без хвостового `\r`; получен соответствующий `first_turn.done`.
- Спустя 0,5 с CLI оставался запущен, а очередь ввода была пуста. Драйвер отправил `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)` и зарегистрировал это событие своим обработчиком. EOF и дополнительные клавиши не подавались. CLI вышел с кодом **0 через 0,070 с**, stderr пуст, последняя запись журнала — **`router.stop`**.
- У первого черновика драйвера обнаружилась стартовая запись в очереди новой консоли. После очистки очереди Unicode-ход прошёл, но Ctrl+C без явного сброса наследуемого состояния игнорирования не завершил CLI за 10 с. В зачётном прогоне драйвер перед запуском CLI вызвал `SetConsoleCtrlHandler(NULL, FALSE)` и подтвердил получение события. Отказ в штатно настроенной консоли не воспроизведён; production-код не менялся.

### Команды (PowerShell)

Из отдельного worktree `E:/yami-side-work/task-windows-console-c77e636` (`git worktree add --detach E:/yami-side-work/task-windows-console-c77e636 c77e636`). Драйвер `console_check.py` сохранён в каталоге артефактов, вне Git.

```powershell
$scratch = 'E:/yami-side-work/artifacts-windows-console-c77e636'
$release = 'E:/yami-side-work/artifacts-windows-first-turn'
$zip = "$release/yami-router-windows-x86_64.zip"
$expected = (Get-Content "$zip.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) { throw 'Release SHA256 mismatch' }
Expand-Archive $zip "$scratch/release"
git diff --exit-code v0.1.1 c77e636 -- Cargo.toml Cargo.lock rust-toolchain.toml crates development/protocol
git archive --format=zip --output="$scratch/source.zip" c77e636
Expand-Archive "$scratch/source.zip" "$scratch/source"
$env:UV_CACHE_DIR = "$scratch/uv-cache"
$base = & "$release/venv/Scripts/python.exe" -I -B -c 'import sys; print(sys._base_executable)'
uv venv --python $base "$scratch/venv"
$python = "$scratch/venv/Scripts/python.exe"
uv pip install --python $python "$scratch/source"
uv pip show --python $python yami grpcio protobuf
& $python -I -B -X utf8 "$scratch/console_check.py" "$scratch/release/yami-router.exe" `
  'python/examples/first-turn-minimal.json' "$scratch/run-3"
```

Pipe smoke не повторялся; сборка Rust и Linux VM не использовались.
