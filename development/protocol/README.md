# Документы протокола Yami Router

- [Контракт сессии и модулей](routerlink-next.md) — состояние, владение, декларация, подключение, архив и обновление.
- [Семантика RouterTransition по gRPC](routerlink-next-reference.md) — команды роутера, JSON-пути, выдача частями, отмена и публикации по подпискам.
- [Контракт платформы](../router-platform-specification.md) — процессы Linux/Windows, SQLite и копирование.
- [IDL RouterTransition](router_transition.proto) — точные сообщения `yami.router.transition.RouterTransition/Connect`. [Справочник комплекта](router-transition-reference.md) описывает запуск и проверку установленного SDK.

`router_link_next.proto` и `router_link_next_golden.txt` остаются входами и проверочными данными реализации **v2**. Для изучения и сборки v2 используйте [данные одного коммита `743e88e`](https://github.com/user7851/yami-router/tree/743e88eed02aab036e6f24cb2a5083f8b99b6505/development/protocol). Готовность нового комплекта проверяется на одной ревизии IDL, bindings, сервера и SDK.
