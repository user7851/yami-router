# yami-router 0.2.5: переход на RouterLink v2

**Статус: переход на RouterLink v2 завершён на immutable commit [`5a33fb9c41cef81f6cdbaed496ae62fc55d13798`](https://github.com/user7851/yami-router/commit/5a33fb9c41cef81f6cdbaed496ae62fc55d13798); официальный v0.2.5 release evidence приведён ниже.** Идёт обновление `E:\yami-agent-clean`.

## Сделано

- [x] Переключены роутер, клиент Python и запуск на RouterLink v2. На рабочем порту поддерживается только v2.
- [x] Внедрены маршрутизация JSON-публикаций по вложенным адресам, общее дерево состояния и многочастная передача состояния.
- [x] На `18af9cc` прошли сборка, тесты и smoke-проверки с установленным Python-пакетом на [Linux](https://github.com/user7851/yami-router/actions/runs/51098942081) и [Windows](https://github.com/user7851/yami-router/actions/runs/51098941959).

## Приёмка

- [x] Локализовать [сбой Linux CI на `6c24038`](https://github.com/user7851/yami-router/actions/runs/51101270787): упал шаг сборки и Rust-тестов. Между успешной ревизией и сбоем менялась только документация; Windows на `6c24038` прошёл. Точную команду и причину сбоя нельзя установить по открытым данным — API журналов отвечает HTTP 403 без авторизации.
- [x] Подтвердить успешные GitHub Actions Linux и Windows на точном SHA релиза `5a33fb9c41cef81f6cdbaed496ae62fc55d13798`.
- [x] Проверить при 64 КиБ практические сценарии Windows и Linux: значения от 256 КиБ до 2 МиБ, снимок, завершение и отмену загрузки, доставку на том же Connect и повторные прерывания. Проверка внутренних лимитов и освобождения места дополняет сквозные прогоны.
- [x] Подтвердить воспроизводимость Python bindings: `grpcio-tools==1.81.1` даёт совпадающее содержимое после нормализации переводов строк и побайтно совпадающие дескрипторы.
- [x] Проверить работу кандидата в живой консоли Windows: ввод `первая`, точный ответ `Echo: первая`, настоящий Ctrl+C, код выхода 0 за 0,054 с и финальная запись `router.stop`.
- [x] Проверить целевые релизные архивы Ubuntu 24.04 и Windows x64 по [процедуре выпуска](PLAN-NEXT-RELEASE-VERIFICATION.md): сборка, SHA-256, состав и smoke с распакованными бинарниками прошли в GitHub Actions.

## Рабочие подпланы

1. [Восстановление CI](ROUTERLINK-NEXT-CI-SUBPLAN.md) — анализ открытых данных перенесён в `main` (`6184fbf`). Данных для исправления workflow нет; следующий шаг — CI точной ревизии после локальной приёмки.
2. [Практическая приёмка при 64 КиБ](ROUTERLINK-NEXT-TRANSFER-ACCEPTANCE-SUBPLAN.md) — Windows и NixOS прошли проверки JSON размером 256 КиБ, 1 МиБ и 2 МиБ (4, 16 и 32 части), сохранения соседних заметок, отмены и фиксации загрузки, целостного снимка и доставки на том же Connect. На каждой ОС прошли 100 циклов прерывания; целевые Rust-тесты подтвердили ограничение staging, освобождение операций и повторное использование ёмкости после отключения. Живая телеметрия RSS и очередей не собиралась. Отчёт и уточнённый сценарий в `main` (`67287f8`).
3. [Проверка поставки](ROUTERLINK-NEXT-PACKAGING-SUBPLAN.md) — workflow перенесён в `main` (`36a670f`). На Windows и NixOS прошли сборки, Rust-тесты, проверка архивов и три smoke с распакованным бинарником и установленным wheel; подтверждён набор из семи файлов, прошли 13 офлайн-тестов публикации. Отчёт в `main` (`7591d81`); нативная сборка NixOS не подтверждает архив целевого Ubuntu.
4. [Воспроизводимость и оставшиеся платформенные проверки](ROUTERLINK-NEXT-FINAL-VERIFICATION-SUBPLAN.md) — отчёт в `main` (`62de675`): bindings воспроизводятся, Windows standalone прошёл (69 тестов и 52 субтеста, 54 Rust-теста, три smoke). Локальная среда не предоставила Ubuntu 24.04 и живую консоль Windows; проверка клиента через pipe не заменяет проверку консоли.
5. [Финальная приёмка](IMPLEMENTATION-ROUTERLINK-NEXT-SIGNOFF-RESULT.md) — живой консольный прогон Windows прошёл на `aa65a4c`, отчёт в `4d3ef5f`. Кандидат `4d3ef5ffc2fea1272b86cc056818257633300522` отправлен в `origin/main` fast-forward: [Linux CI](https://github.com/user7851/yami-router/actions/runs/51127198652) и [Windows CI](https://github.com/user7851/yami-router/actions/runs/51127198833) зелёные. В [ручном релизном прогоне](https://github.com/user7851/yami-router/actions/runs/51127355902) Ubuntu 24.04 успешно собрал и проверил архив, включая запуск извлечённого бинарника; [артефакт `linux-release`](https://api.github.com/repos/user7851/yami-router/actions/artifacts/17576044437), SHA-256 контейнера `ea3da205ed87335b34eab6e40750b8634036df1ff69790c22908aa6a4c84f5cf`. Windows собрал и упаковал бинарник, но упал шаг проверки и smoke после упаковки; публикация пропущена. Требуются исправление и повтор всех трёх прогонов на точном SHA исправленного кандидата.

Практические критерии берём из актуальной редакции [приёмки](IMPLEMENTATION-NEXT-MIGRATION-GATE.md). Старые требования к порядку доставки относительно последней части и абсолютные бюджеты p99/RSS полезны для диагностики, но не блокируют приёмку. Успех на `18af9cc` — исходная точка; пригодность нового кандидата подтверждается отдельно.

Связанные документы: [план реализации](IMPLEMENTATION-ROUTERLINK-NEXT.md), [спецификация роутера](router-platform-specification.md), [справочник RouterLink v2](protocol/routerlink-next-reference.md).

На Windows воспроизведена ошибка проверки ZIP: PowerShell подставлял перевод строки в строковый литерал Python. В `38b9eb0` проверка исправлена; валидный ZIP принят, случаи с лишним, пропущенным и повторяющимся файлом отклонены. На точном SHA `38b9eb0d2c8a02651c268aab25af6cd13a44edd8` [Windows CI](https://github.com/user7851/yami-router/actions/runs/51128962873) и [ручная проверка обоих архивов](https://github.com/user7851/yami-router/actions/runs/51129024068) зелёные, публикация пропущена. В [Linux CI](https://github.com/user7851/yami-router/actions/runs/51128962701) прошли сборка и Rust-тесты, упал отдельный прогон Python. Точная причина пока неизвестна; остаются диагностика и повтор Linux CI.

[Повтор Linux CI](https://github.com/user7851/yami-router/actions/runs/51130206339) на том же SHA воспроизвёл сбой: обе параметризации `test_ready_order_disconnect_and_terminals_before_or_after_ack` увидели `first_turn.ready` перед ожидаемым `model_disconnected`. Тест полагался на общий порядок событий двух независимых потоков. В `6f9c9c5` тест проверяет количество событий и гарантированный порядок ответов; поведение CLI не изменено. Весь Python-профиль локально прошёл (69 тестов и 52 субтеста). Для `6f9c9c504847fc9674dd9a72d9c6b07c23e0f009` запущены [Linux CI](https://github.com/user7851/yami-router/actions/runs/51132486255), [Windows CI](https://github.com/user7851/yami-router/actions/runs/51132486680) и [ручная проверка архивов](https://github.com/user7851/yami-router/actions/runs/51132633166).

## После успешной приёмки

- [x] Итоговая документация закоммичена и отправлена в `main` (`5a33fb9`). На точном SHA прошли [Linux CI](https://github.com/user7851/yami-router/actions/runs/51133818781), [Windows CI](https://github.com/user7851/yami-router/actions/runs/51133818974) и [проверка обоих архивов без публикации](https://github.com/user7851/yami-router/actions/runs/51133896297).
- [x] [Релизный прогон](https://github.com/user7851/yami-router/actions/runs/51134746070) прошёл на обеих платформах и опубликовал релиз. Скачанные архивы сверены с опубликованными `.sha256`; этот документ привязывает результат к immutable commit [`5a33fb9c41cef81f6cdbaed496ae62fc55d13798`](https://github.com/user7851/yami-router/commit/5a33fb9c41cef81f6cdbaed496ae62fc55d13798), а не утверждает локальную проверку tag object.
- [ ] Обновить `E:\yami-agent-clean` под выпущенный RouterLink v2, включая документацию и оба бинарника из проверенного релиза; проверить интеграцию, закоммитить и отправить изменения.

SHA-256 опубликованных архивов:

- `yami-router-linux-x86_64.tar.gz`: `3be586abfaab749292b985a6a4287b7ae4db56712ef25861f6295ce2287cce22`.
- `yami-router-windows-x86_64.zip`: `cea226f8a6aa9805abfed495f4be7a341099faf3c2df8807279121667d16fa20`.
