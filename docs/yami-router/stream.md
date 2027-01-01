# Поток RouterTransition.Connect

Откройте двунаправленный gRPC RPC `yami.router.transition.RouterTransition/Connect` по локальной точке. Первым кадром отправьте `Handshake {participant_id, credential, role}`. Роль `CONTROLLER` или `MODULE` должна совпасть с bootstrap. При успехе получите `HandshakeAck(OK)` с тем же `request_id` и `connection_generation`; неверная идентичность, роль или credential могут завершить RPC с gRPC `UNAUTHENTICATED` без `HandshakeAck`.

Используйте свежий ненулевой `request_id` для каждой команды в пределах потока, включая handshake. Исключение: части одной загрузки используют один и тот же ID. Не переиспользуйте ID после получения результата. Входящие события с ID 0 не привязаны к ожидающему вызову: обработайте `Delivery`, `CheckpointRequest`, `RestoreOffer`, `MigrationCandidate` и `MigrationReview` независимо. Не обещайте SDK-потребителю поток событий присутствия на основании одних только `PeerSnapshot`/`PeerChanged` из IDL.

| Отправили | Ожидаемый ответ |
| --- | --- |
| `Register`, `ModuleReady` | `RegistrationResult`, `ModuleReadyAck` соответственно |
| `StateRead` | Части, возможные `ReadStale`, затем `OperationTerminal` |
| `AtomicWrite`, завершённая последовательность `UploadPart` | `OperationTerminal` |
| `ReadCancel` | `ReadCancelAck`; исходное чтение имеет свой terminal |
| `Publish` | `PublishResult` |
| `ControllerCommand`, `MigrationProposal` | `ControllerEvent`; `STOP` может иметь промежуточное событие |
| `CheckpointResponse`, `RestoreAck` | Отдельного подтверждения в этом потоке нет |

В сгенерированном клиенте `ClientFrame.body` использует поля `handshake`, `register`, `module_ready`, `read`, `write`, `upload_part`, `read_cancel`, `publish`, `controller`, `migration_proposal`, `checkpoint_response` и `restore`. В `ServerFrame.body` ответы идут соответственно через `handshake`, `registration`, `module_ready`, `read_part`/`read_stale`/`terminal`, `terminal`, `terminal`, `read_cancel`, `publish` и `controller`; асинхронные кадры используют `delivery`, `checkpoint`, `restore`, `migration` и `migration_review`. Имена сообщений и имена полей oneof не всегда совпадают.

Приложение должно различать gRPC-ошибку всего потока и `StatusCode` внутри ожидаемого сообщения. При закрытии потока завершайте все ожидающие вызовы; неполные чтения отбрасывайте. Если подтверждение записи или управляющей команды потеряно, исход неизвестен. `request_id` — корреляция, а не дедупликация между вызовами. Сверяйте сохранённое состояние по прикладным ключам, прежде чем повторять действие.

Единственный цикл чтения должен непрерывно демультиплексировать ответы. Не блокируйте его обработчиком публикации или чекпоинта, который сам ждёт ответа из этого потока. При переподключении снова выполните handshake, сбросьте таблицу ожидающих ID и для модуля повторите регистрацию и готовность. Поколения независимы для участников и не являются долговечными номерами за пределами жизни процесса роутера. Закрывайте старый поток перед новым: сервер меняет канал доставки на последнее подключение, но эта поставка не гарантирует, что старый поток сразу перестанет принимать команды. Свежие ID обязан выдавать клиент; не полагайтесь на обнаружение повторяющихся ID сервером.
