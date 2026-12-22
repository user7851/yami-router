# RouterLink Next: подготовка релизных артефактов

База: `c14ccb4e5c848e98351dafc3ac8496e8371b8186`. Изменены `.github/publish_release.py` и его тесты.

Publisher принимает семь файлов из объединённых `linux-release` и `windows-release`:

| Источник | Файлы |
| --- | --- |
| Linux | `yami-router-linux-x86_64.tar.gz`, `yami-router-linux-x86_64.tar.gz.sha256` |
| Windows | `yami-router-windows-x86_64.zip`, `yami-router-windows-x86_64.zip.sha256` |
| Контракт (Linux job) | `router_link_next.proto`, `routerlink-next-reference.md`, `MODULE-GUIDE.md` |

До обращения к API `local_digests` проверяет точный состав staging, вычисляет SHA-256 всех файлов и сверяет имена и хеши обоих архивов с файлами `.sha256`. Тест повтора прерывает загрузку после Next IDL и подтверждает, что publisher дозагружает reference и guide в существующий черновик. Отдельный тест подтверждает отказ от комплекта v1 до любых API-вызовов.

**Расхождения в текстах.** Корневой `MODULE-GUIDE.md` ещё направляет читателя к v1 IDL, поэтому существующий `grep -Fq 'router_link_next.proto' dist/MODULE-GUIDE.md` в `release.yml` остановит выпуск. `README.md` ещё ссылается на v1 wire contract, а `development/protocol/routerlink-next-reference.md` описывает состояние на `5a1da9d` и называет production listener v1. Эти тексты следует согласовать перед релизом. Исторический `development/IMPLEMENTATION-RELEASE-RETRY.md` описывает старый комплект из шести файлов. Workflow, тексты и версии не менялись; тег, релиз, запуск GitHub Actions и push не выполнялись.

## Локальные проверки

```powershell
$actionlint = Join-Path $env:LOCALAPPDATA 'Temp/opencode/windows-gate-fc7ec55/actionlint/actionlint.exe'
& $actionlint -version
& $actionlint .github/workflows/release.yml
$python = uv python find 3.14 --no-project
& $python -I -B -c "import ast; from pathlib import Path; paths = sorted(Path('.github').glob('*publish_release.py')); assert len(paths) == 2; [ast.parse(p.read_bytes(), filename=str(p)) for p in paths]"
git -c core.safecrlf=false diff --check
git diff --cached --check
```

Для сборки и тестов использовались собственные `TEMP`, `TMP`, `UV_CACHE_DIR`, `CARGO_HOME`, `CARGO_TARGET_DIR` и venv в scratch под `%LOCALAPPDATA%/Temp/opencode`. В Cargo home скопированы только `registry/cache` и `registry/index`. Команды из корня worktree:

```powershell
uv venv --python 3.14 --no-project (Join-Path $scratch 'venv')
$python = Join-Path $scratch 'venv/Scripts/python.exe'
& $python -I -B -c "import sys, unittest; sys.path.insert(0, '.github'); suite = unittest.defaultTestLoader.discover('.github', pattern='test_publish_release.py'); sys.exit(not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful())"
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked --offline -p yami-router --target x86_64-pc-windows-msvc
```

Результаты: 13/13 тестов прошли на Python 3.14.7 с `FakeAPI`; сообщения о публикации относятся к подставному релизу. `actionlint` 1.7.12, разбор обоих Python-файлов через `ast` и проверки Git прошли.

## Сборка и сверка кандидата

Локально собран Windows release-бинарник, затем дословно выполнен Windows-блок упаковки из `release.yml`. Проверены CRC, точный список и байты обоих файлов в ZIP. SHA-256 ZIP: `3c5d082be5fc54769ef4ccc5b9d5234f52789d1340d1f60fd8f715c540923c55`. Для сверки общего staging использован синтетический Linux tar.gz: шаблоны `upload-artifact` дали ровно семь ожидаемых файлов, оба `.sha256` прошли `local_digests`. Нативная сборка Linux и повтор smoke не входили в этот прогон. Scratch удалён в `finally` и проверен на отсутствие.

На обеих ОС собрать release-бинарник из одной ревизии (`cargo build --release --locked -p yami-router` на Linux; на Windows — команда выше с MSVC и static CRT). С той же ревизии собрать `python -m pip wheel --no-deps --wheel-dir <wheels> .`, установить wheel с extra `tools` в выделенный venv и запустить все три Next smoke на этом бинарнике. Wheel используется для проверки и не входит в набор GitHub Release.

Упаковать согласно `release.yml`: в корне каждого архива должны быть только `yami-router` или `yami-router.exe` и `THIRD-PARTY-NOTICES.txt`; Linux-бинарнику нужен executable bit. Проверить список файлов через `tar -tzvf` и `python -m zipfile -l`, целостность ZIP через `python -m zipfile -t`, содержимое сверить с бинарниками и notices до упаковки. Объединить артефакты jobs в чистый `dist/`; сверить три контрактных файла с той же ревизией. Локальная проверка точного состава и контрольных сумм без API:

```text
python -B -c "import sys; from pathlib import Path; sys.path.insert(0, '.github'); from publish_release import local_digests; print(local_digests(Path('dist')))"
```
