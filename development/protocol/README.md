# Протоколы Yami

Текущий контракт отдельного Linux-роутера — [`router_link.proto`](router_link.proto). CLI и модули открывают `RouterLink.Connect` к роутеру. Семантика описана в [спецификации платформы](../router-platform-specification.md), команды проверки — в [плане Linux-проверки](../TRANSITION-LINUX-GATE.md). Изменения полей сопровождаются обновлением Python-генерации и описания гарантии.

[`router_module.proto`](router_module.proto) и [`conformance/`](conformance/) относятся к встраиваемому профилю `router_native`: роутер открывает `ModuleLink.Connect` к модулям. Его [спецификация](../router-core-specification.md) и [план перехода](../ROUTERLINK-NEXT-MIGRATION-PLAN.md) ведутся отдельно. Для воспроизведения исторических прогонов используйте их исходный SHA. Протоколы несовместимы на проводе.
