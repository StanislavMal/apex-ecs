# ApexForge_ECS — Entity Component System Engine

> ⚠ **Заморожено 2026-12-13 (ADR-026).** Публичная документация переезжает в книгу `book/` (английский, код — из
> запускаемых тестов `book/code`). Правки сюда не вносить; файл удаляется по завершении `plans/active/DOCS_BOOK.md`.

### Руководство пользователя
> **Версия 0.1.0** | Rust Edition 2021

---

## Содержание

1. [Введение](#1-введение)
   - [1.4 Быстрый старт — рабочий мир за 20 строк](#14-быстрый-старт--рабочий-мир-за-20-строк)
2. [Основные концепции](#2-основные-концепции)
   - [2.4 Миграция с Bevy — таблица соответствий](#24-миграция-с-bevy--таблица-соответствий-d2-8)
3. [Архетипы и хранилище](#3-архетипы-и-хранилище)
4. [Query API](#4-query-api)
5. [Ресурсы и события](#5-ресурсы-и-события)
6. [Системы и планировщик](#6-системы-и-планировщик)
   - [6.0 Регистрация систем — `add_systems()`](#60-регистрация-систем--add_systems-рекомендуемый-способ)
   - [6.0a Run Conditions — условное выполнение систем](#60a-run-conditions--условное-выполнение-систем)
   - [6.0b Scope Conditions — условия на группу систем](#60b-scope-conditions--условия-на-группу-систем)
   - [6.0c Apply Deferred — применение команд в том же кадре](#60c-apply-deferred--применение-команд-в-том-же-кадре)
   - [6.1 `system!` макрос](#61-system-макрос)
   - [6.8 `SystemParam` — типобезопасные параметры систем](#68-systemparam--типобезопасные-параметры-систем)
7. [Commands](#7-commands)
8. [Relations (связи между entity)](#8-relations-связи-между-entity)
9. [EntityTemplate](#9-entitytemplate)
10. [Сериализация](#10-сериализация)
11. [Hot Reload](#11-hot-reload)
12. [Изолированные миры (IsolatedWorld)](#12-изолированные-миры-isolatedworld)
13. [Параллелизм](#13-параллелизм)
14. [Советы по производительности](#14-советы-по-производительности)
15. [Полный пример](#15-полный-пример)
16. [Быстрый справочник](#16-быстрый-справочник)
17. [Lua Scripting](#17-lua-scripting)
---

## 1. Введение

**ApexForge_ECS** — это высокопроизводительный движок Entity Component System (ECS), написанный на Rust. Он разработан для применения в игровых движках и симуляциях, где требуется обработка сотен тысяч объектов с минимальными накладными расходами.

> **О продукте.** Продуктовое имя движка — **ApexForge_ECS**. Крейты называются `apex-core`,
> `apex-scheduler`, `apex-serialization` и т.д. (импорты `use apex_core::prelude::*;`) — имена крейтов
> не меняются. В тексте руководства «ApexForge_ECS» и «движок» — синонимы.

### 1.1 Ключевые возможности

- **Архетипное хранилище компонентов (SoA layout)** — данные одного типа хранятся рядом в памяти, что максимизирует использование CPU-кеша
- **Параллельное выполнение систем** — планировщик автоматически находит системы без конфликтов и запускает их параллельно через Rayon; решение SEQ/PAR принимает cost-model по замеренной работе стадии (не по числу entity)
- **Change Detection** — каждая строка данных хранит тик последнего изменения, запросы `Changed<T>`/`Added<T>` работают без overhead
- **Композиция Bundle** — вложенные `#[derive(Bundle)]`, кортежи Bundle до 12 элементов, одиночные компоненты напрямую в `spawn()`
- **Relations (связи между entity)** — иерархии, ownership и произвольные связи в выделенных индексах мира (O(1) добавление, без влияния на архетипы; cascade delete при despawn target)
- **Сериализация мира** — снэпшот/восстановление состояния: читаемый текстовый документ (JSON, значения по имени типа) или компактная бинарная форма (`postcard`); инкрементальный diff (с ресурсами); префабы
- **Hot Reload** — файловый watcher перезагружает JSON-конфиги, Lua-скрипты и префабы без перезапуска
- **Lua-скриптинг** — игровая логика на Lua 5.4 с хот-релоадом `.lua`-файлов, sandbox-изоляцией и доступом к ECS через query/spawn/resource/event API
- **Детерминированный спавн** — опциональный record/replay-детерминизм присвоения entity-id run-to-run
- **Run Conditions** — условное выполнение систем: `.run_if(closure)` для простых проверок и `.run_if_cond(typed)` для условий, чей доступ виден планировщику (авто-порядок); AND/OR-комбинация, scope conditions, готовые условия из модуля `conditions`
- **Event Pipeline** — конвейерная обработка событий (Producer → Consumer; звено, превращающее события в другие, — потребитель одного конвейера и производитель следующего) с порядком по именам
- **Изолированные миры** — `IsolatedWorld` + `WorldBridge`: полноценный 2-поточный параллелизм между независимыми мирами

> **Крейты пока не опубликованы на crates.io.** Добавляйте зависимость через `path = "..."` или
> `git = "..."` (см. §1.3).
### 1.2 Структура крейтов

| Крейт | Назначение |
|---|---|
| `apex-core` | Ядро ECS: entity, component, archetype, query, world, events, relations, resources, EntityTemplate, TemplateRegistry |
| `apex-scheduler` | Планировщик систем: компиляция графа зависимостей, параллельные Stage, typed Run Conditions (condition access → авто-порядок), apply_deferred + HAS_DEFERRED auto-apply, Event Pipeline |
| `apex-graph` | Граф зависимостей: топологическая сортировка, обнаружение циклов |
| `apex-serialization` | Сериализация мира: WorldSnapshot, snapshot/restore, PrefabManifest, PrefabLoader |
| `apex-hot-reload` | Горячая перезагрузка: FileWatcher, HotReloadPlugin, PrefabPlugin |
| `apex-macros` | Процедурные макросы: `#[derive(Component)]` (реализация трейта + авторегистрация), `#[derive(Bundle)]` (бандлы с поддержкой вложенности), `#[derive(Scriptable)]` для интеграции с Lua-скриптингом |
| `apex-scripting` | Lua-скриптинг: ScriptEngine, регистрация компонентов/ресурсов/событий, хот-релоад `.lua`-скриптов |
| `apex-isolated` | Изолированные ECS-миры: IsolatedWorld, WorldBridge, CloneableBridge |

### 1.3 Установка

Крейты **ещё не опубликованы на crates.io**. Используйте один из способов ниже.

**Вариант A — локальный путь (разработка):**

```toml
[dependencies]
apex-core          = { path = "path/to/apex-ecs/crates/apex-core" }
apex-scheduler     = { path = "path/to/apex-ecs/crates/apex-scheduler" }
apex-serialization = { path = "path/to/apex-ecs/crates/apex-serialization" }
apex-hot-reload    = { path = "path/to/apex-ecs/crates/apex-hot-reload" }
apex-macros        = { path = "path/to/apex-ecs/crates/apex-macros" }
apex-scripting     = { path = "path/to/apex-ecs/crates/apex-scripting" }
apex-isolated      = { path = "path/to/apex-ecs/crates/apex-isolated" }

```

**Вариант B — git-зависимость (потребитель):**

> ⚠️ **Внимание:** `latest-revision-hash` — это **заглушка**. Замените её на реальный хеш
> коммита из репозитория (узнать: `git ls-remote https://github.com/StanislavMal/apex-ecs HEAD`).

```toml
[dependencies]
apex-core          = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-scheduler     = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-serialization = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-hot-reload    = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-macros        = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-scripting     = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
apex-isolated      = { git = "https://github.com/StanislavMal/apex-ecs", rev = "latest-revision-hash" }
```

> **Минимальная версия Rust:** 2021 Edition. Rayon всегда скомпилирован — параллелизм доступен
> без feature-флагов. Решение SEQ/PAR принимает **cost-model** (замеренная работа стадии), а не
> число entity: тривиальные стадии не платят rayon-оверхед, тяжёлые — параллелятся даже при малом
> числе entity (см. §13).

> **Браузер (`wasm32-unknown-unknown`).** В браузер собираются и **исполняются** `apex-core`,
> `apex-scheduler`, `apex-serialization`, `apex-graph` и `apex-isolated`. Исполнение проверяет CI:
> крейт `apex-wasm-smoke` запускается под Node, и его хеш состояния совпадает с нативным (ADR-020).
> `apex-scripting` (Lua на C) и `apex-hot-reload` (файловый наблюдатель) работают только нативно.
> Особенности платформы:
> - часов нет, поэтому `apex_core::clock::Instant` показывает ноль. Cost-model не прогревается, и
>   SEQ/PAR выбирает эвристика по числу entity; потоков тоже нет, и rayon исполняет параллельные стадии
>   на вызывающем потоке;
> - компоненты регистрируются лениво, при первом использовании, поэтому `ComponentId` зависит от
>   порядка первого использования. Если id должны совпадать с нативной сборкой (общий хеш состояния,
>   сетевая игра), регистрируйте компоненты явно и в фиксированном порядке при старте.

### 1.4 Быстрый старт — рабочий мир за 20 строк

Минимальная программа: объявить компоненты, создать мир, заспавнить entity, прогнать систему.

```rust
use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component, Clone, Copy)]
struct Position { x: f32, y: f32 }

#[derive(Component, Clone, Copy)]
struct Velocity { x: f32, y: f32 }

// Система — обычная функция с типизированными параметрами (Bevy-стиль).
// Планировщик выводит доступ из типов параметров и распараллеливает бесконфликтные системы.
fn movement(mut q: Query<(&Velocity, &mut Position)>) {
    q.for_each_mut(|_, (vel, mut pos)| {
        pos.x += vel.x;
        pos.y += vel.y;
    });
}

fn main() {
    let mut world = World::new();

    // #[derive(Component)] регистрирует тип автоматически.
    world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 1.0, y: 0.0 }));

    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, movement);
    sched.compile().unwrap();

    for _ in 0..60 {
        sched.run(&mut world);   // один кадр: сам продвигает тик и флашит события
    }

    println!("entities: {}", world.entity_count());
}
```

Дальше в руководстве — концепции (§2–3), затем золотой путь по задачам (запросы §4, ресурсы и события
§5, системы §6, команды §7), козыри движка (relations §8, шаблоны §9, сериализация §10, изолированные
миры §12) и справочник (§16).

---

## 2. Основные концепции

### 2.1 Entity

Entity — это уникальный идентификатор объекта в мире. Он не хранит данные напрямую, только указывает на строку в архетипе.

```rust
// Entity — generational index: index + generation
// Generational counter защищает от use-after-free
pub struct Entity {
    index:      u32,   // позиция в аллокаторе
    generation: u32,   // инкрементируется при повторном использовании
}

// Проверка жизни entity:
world.is_alive(entity)   // -> bool

// Проверка наличия компонента (начиная с v0.1.0, O(1)):
world.has_component::<Position>(entity) // -> bool
entity.index()           // -> u32
entity.generation()      // -> u32
```

> **Примечание:** Entity никогда не хранит компоненты напрямую. Все данные живут в Column-буферах архетипа. Entity — это только ключ для поиска.

### 2.2 Component

Компонент — это чистые данные без логики. Трейт `Component` (маркерный: `Send + Sync + 'static`)
**обязательно требует явной реализации** — через `#[derive(Component)]` или manual `impl Component for Type {}`.

`#[derive(Component)]` генерирует:
- `impl Component for Type {}` — реализацию трейта
- статический регистратор через `linkme::distributed_slice` для авторегистрации при `World::new()`

```rust
use apex_core::prelude::*;
// `Component` derive доступен из prelude (ре-экспорт из apex_macros).
// Альтернативно: `use apex_macros::Component;`

// #[derive(Component)] генерирует impl Component + авторегистрацию:
#[derive(Component, Clone, Copy, Debug)]
struct Position { x: f32, y: f32 }

// Для сериализации нужен register_component_serde:
#[derive(Component, Clone, Copy, Debug, Serialize, Deserialize)]
struct SaveablePos { x: f32, y: f32 }
// ... world.register_component_serde::<SaveablePos>(); // ← всё ещё нужен

// Ручная реализация (если не используется derive):
impl Component for MyDynamicType {}
world.register_component::<MyDynamicType>();

// Регистрация с сериализацией:
world.register_component_serde::<Position>();
```

> **Авторегистрация:** `#[derive(Component)]` генерирует статический регистратор через `linkme::distributed_slice`. При создании `World::new()` вызывается `ComponentRegistry::register_all_auto()` — все зарегистрированные компоненты готовы к использованию без ручных вызовов.
>
> **Важно:** Blanket impl `impl<T: Send + Sync + 'static> Component for T` **убран**. Каждый тип должен явно реализовать `Component` (через `#[derive(Component)]` или manual `impl`). Это необходимо для корректной работы рекурсивной композиции Bundle (кортежи не должны наследовать `Component`).
>
> **Сериализация:** `#[derive(Component)]` даёт только базовую реализацию трейта (без serde-функций). Для компонентов с `Serialize + Deserialize` по-прежнему вызывайте `world.register_component_serde::<T>()` — метод идемпотентен и только добавляет сериализацию.
>
> **`linkme`:** Ре-экспортирован через `apex_core::linkme` — не нужно добавлять в `Cargo.toml` отдельно. Ручной вызов `world.register_component::<T>()` остаётся рабочим для динамических компонентов (скриптинг, hot-reload).
>
> **Внешние типы (`cgmath::Matrix4<f32>`):** Для использования внешних типов как компонентов, включите feature-флаг `cgmath` в `apex-core` — он предоставляет `impl Component for cgmath::Matrix4<f32>`.

### 2.2.1 Required components — `#[require(...)]` (аналог Bevy 0.15+)

Компонент может объявить, какие компоненты ему нужны рядом — спавн/insert
сам дотягивает недостающие дефолтами:

```rust
#[derive(Component)]
#[require(LocalTransform, GlobalTransform)]
struct MeshRenderer { /* … */ }

// Никакого GlobalTransform::IDENTITY-бойлерплейта:
let e = world.spawn((MeshRenderer::new(mesh, mat),));
assert!(world.has_component::<GlobalTransform>(e));

// Для типов с ручным impl Component — ручной API (идемпотентная декларация):
world.require_component::<Camera, LocalTransform>();
```

Семантика:
- требуемый тип обязан реализовывать `Default`; **явно заданное значение
  всегда выигрывает** у дефолта (`spawn((MeshRenderer…, LocalTransform::at(…)))`);
- требования **транзитивны** (если требуемый компонент сам что-то требует);
- **требования приходят вместе со spawn/insert, а не после них** (ADR-019): архетип бандла уже содержит
  недостающие требования (транзитивно), их значения по умолчанию пишутся в ту же строку — ни одного лишнего
  переезда архетипа; так на всех дорогах — `spawn`, `spawn_many`, пакетный спавн команд, `insert`, пакетная
  вставка команд. К моменту пользовательского `on_add` и к возврату из `spawn` состав полный, `on_add`
  самого требования срабатывает как раньше. Требование, объявленное после первого спавна бандла, доходит до
  следующего спавна;
- объявление идемпотентно: повтор `require_component::<C, R>()` ничего не меняет;
- движок объявляет requires для `MeshRenderer`/`Camera`/светов
  (LocalTransform + GlobalTransform) в `RenderPlugin::build`;
- **работает на всех платформах, включая wasm** — требования регистрируются через
  `Component::register_requires` при первой регистрации типа (`linkme`-авторегистрация
  на нативе — лишь оптимизация старта; на wasm требования дотягиваются лениво, без linker-магии).

### 2.3 World

World — центральный контейнер, который хранит всё: entity, компоненты, ресурсы, события, relations.

```rust
use apex_core::prelude::*;

let mut world = World::new();

// Компоненты с #[derive(Component)] регистрируются автоматически
// (иначе — вручную: world.register_component::<Position>())

// Создание entity с набором компонентов — кортеж (Bundle):
let player = world.spawn((
    Position { x: 0.0, y: 0.0 },
    Velocity { x: 1.0, y: 0.0 },
    Health { current: 100.0, max: 100.0 },
));

// Одиночный компонент — работает напрямую (blanket impl: Component → Bundle):
let marker = world.spawn(Position { x: 100.0, y: 100.0 });

// Пустая entity:
let empty = world.spawn(());

// ── Именованные Bundle — #[derive(Bundle)] ─────────────────

// Плоский бандл (любое число полей):
#[derive(Bundle)]
struct PlayerBundle {
    pos: Position,
    vel: Velocity,
    hp: Health,
    armor: Armor,
    team: Team,
    inventory: Inventory,
}
let player = world.spawn(PlayerBundle {
    pos: Position { x: 0.0, y: 0.0 },
    vel: Velocity { x: 1.0, y: 0.0 },
    hp: Health { current: 100.0, max: 100.0 },
    armor: Armor { value: 10.0 },
    team: Team::Red,
    inventory: Inventory::default(),
});

// ── Вложенные Bundle (композиция) ─────────────────────────

// Один Bundle может содержать другой Bundle как поле:
#[derive(Bundle)]
struct PlayerBase {
    pos: Position,
    hp:  Health,
}

#[derive(Bundle)]
struct ArmedPlayer {
    base:   PlayerBase,  // ← вложенный Bundle (рекурсивно разворачивается)
    weapon: Weapon,
    armor:  Armor,
}

let warrior = world.spawn(ArmedPlayer {
    base: PlayerBase {
        pos: Position { x: 10.0, y: 20.0 },
        hp:  Health { current: 100.0, max: 100.0 },
    },
    weapon: Weapon { name: "Меч", damage: 25.0 },
    armor:  Armor(50.0),
});
// Множество компонентов: [Position, Health, Weapon, Armor]

// ── Кортежи Bundle ────────────────────────────────────────

// Bundle-структура + одиночный компонент + ещё один компонент:
world.spawn((
    PlayerBase { pos: Position { x: 0.0, y: 0.0 }, hp: Health { current: 100.0, max: 100.0 } },
    Speed(5.0),
    Team(2),
));
// Поддерживается до 12 элементов в кортеже

// Добавление компонента после создания — через EntityWorldMut (полный мутабельный доступ).
// `entity(e)` даёт read-only EntityRef; для мутаций берём `entity_mut(e)`:
world.entity_mut(player).insert(Armor { value: 10.0 });

// Batch-спавн одинаковых бандлов (самый быстрый способ):
let entities = world.spawn_many(1000, |i| (
    Position { x: i as f32, y: 0.0 },
    Velocity { x: 0.1, y: 0.0 },
));

// Batch-спавн из итератора (разные бандлы):
world.spawn_batch([
    (Health(100.0), Armor(10.0), Player),
    (Health(50.0),  Armor(5.0),  Enemy),
    (Health(25.0),  Armor(2.0),  Enemy),
]);

// Уничтожение entity:
world.despawn(player);

// Удаление всех entity с сохранением ресурсов:
world.clear_entities();

// Добавление/удаление компонентов:
world.insert(entity, Health { current: 50.0, max: 100.0 });
world.remove::<Velocity>(entity);

// Чтение компонента:
if let Some(pos) = world.get::<Position>(entity) {
    println!("pos: ({}, {})", pos.x, pos.y);
}

// Мутабельное чтение:
if let Some(hp) = world.get_mut::<Health>(entity) {
    hp.current -= 10.0;
}
```

### 2.4 Миграция с Bevy — таблица соответствий

Типичная Bevy-**ECS**-система компилируется после механической замены имён: идиомы Bevy работают
1:1, наши преимущества — сверху. Ниже — только ECS-соответствия; движковые типы (`Transform`,
`Camera`, `Color`, `Handle`, `Input` и т.п.) описаны в руководстве движка.

#### Что переносится 1:1 (только импорты)

| Bevy | ApexForge_ECS | Примечание |
|---|---|---|
| `fn sys(time: Res<Time>, q: Query<(&A, &mut B)>)` | то же | plain-fn системы; `ResMut<T>`, `&mut Commands`, `EventReader<E>`/`EventWriter<E>` — те же параметры |
| `Query<(&A, &mut B), (With<C>, Changed<A>)>` | то же | двухпараметрическая форма; `Added`/`Changed`/`With`/`Without`/`Or<>` — те же фильтры |
| `for (a, mut b) in &mut q { … }` | то же | итерация выдаёт item без навязанной entity; `Query<(Entity, &A)>` — entity явной формой |
| `q.single()` / `q.single_mut()` | то же | `Result<_, QuerySingleError>` (Bevy 0.15+) |
| `q.get(entity)` / `q.get_mut(entity)` | то же | random-access O(1), фильтры применяются |
| `app.add_systems(Update, (a, b))` | то же | bare-метки стадий в prelude; `movement.run_if(in_state(...))` работает на bare-fn |
| `#[derive(Component)]` `#[require(A, B)]` | то же | required components; плюс наш derive **авто-регистрирует** компонент (linkme) — `register_component` не нужен |
| `App::new().add_plugins((DefaultPlugins, MyPlugin))` | то же | группы плагинов и кортежи, включая вложенные |
| `commands.spawn(bundle)` / `despawn` / `insert` | то же | `Commands` — bump-arena (без per-command Box) |
| `EventReader::read()`, `EventWriter::send()` | то же | итерация 1:1 Bevy: `for e in r.read()`; регистрация типов событий не нужна (авто) |
| `State<S>` / `NextState<S>` / `in_state(...)` | то же | `app.add_state(initial)`; `on_enter`/`on_exit` — условия, а не отдельные schedule |
| `FixedUpdate` | то же | стадия с аккумулятором `FixedTime` |
| `RemovedComponents<T>` | то же | трекинг **opt-in**: `world.track_removals::<T>()` — нулевая стоимость по умолчанию |
| `Single<Q>` / `Option<Single<Q>>` | то же | skip-семантика (система пропускается при ≠1 матче), как Bevy `validate_param` |
| `commands.insert_resource(r)` | то же | отложенная вставка ресурса в sync-точке |

#### Что называется иначе (и почему)

| Bevy | ApexForge_ECS | Почему |
|---|---|---|
| стадии `PreUpdate`/`Update`/`PostUpdate`/… | те же имена | у нас это `StageLabel`-стадии планировщика, а не вложенные schedule |
| `mut commands: Commands` | `cmd: &mut Commands` | параметр берётся по `&mut` (bump-arena живёт в контексте системы) |

Ключевая семантическая разница внутри `system!`: там `&T` означает **ресурс** (не компонент запроса,
как в Bevy) — ловушка мигранта; компоненты в `system!` пишутся `&T`/`&mut T`. В plain-fn
системах этой ловушки нет: `&T`/`&mut T` внутри `Query` — компоненты, как в Bevy (см. §6).

#### `Local<T>` — НЕ переносим (намеренно)

Вместо Bevy `Local<T>` используйте **state-системы** `system!` — состояние объявляется
структурой с полями (без обязательного `Default`), доступно как `s: &mut Self`:

```rust
system! {
    struct WaveSpawner { cfg: SpawnConfig, timer: f32 = 0.0 }
    fn run(s: &mut Self, time: Res<Time>, cmd: Cmd) {
        s.timer += time.delta_seconds;
        // …
    }
}
// cfg без дефолта ⇒ Default не генерируется, поля pub — конструируем литералом:
app.add_systems(Update, WaveSpawner { cfg, timer: 0.0 });
```

Это строго мощнее `Local<T>`: именованные поля вместо кортежа локалов, конструктор
с параметрами, состояние видно в сигнатуре регистрации. Plain-fn системы остаются
stateless — это осознанная граница двух диалектов.

#### Чего в Bevy нет (наши козыри)

- **Relations a-la Flecs** (§8): `ChildOf`/wildcard-запросы/cascade delete — иерархии
  без Parent/Children-компонентов и их рассинхрона.
- **state-системы `system!`** — см. выше.
- **`IsolatedWorld` + `WorldBridge`** (§12): настоящий 2-поточный main↔render
  параллелизм (Bevy делит один поток).
- **Авто-регистрация** компонентов (derive+linkme) — нет `app.register_type::<T>()`. Типы
  событий для систем регистрируются явно, `world.add_event::<E>()` (как у Bevy); сам регистрирует
  только `world.send_event` (см. §5.2).
- **Детерминированный compile-time access-вывод**: расписание строится из деклараций,
  а не рантайм-наблюдения — важно для replay/netcode; конфликты диагностируются
  именованно (`ConflictKind`).
- **`EntityTemplate`/prefabs, snapshot/restore, hot-reload** (§9–11).

---

## 3. Архетипы и хранилище

ApexForge_ECS использует архетипное хранилище (Archetype Storage). Entity с одинаковым набором компонентов хранятся в одном архетипе — это обеспечивает cache-friendly итерацию.

### 3.1 Как работает хранилище

```
Archetype [Position, Velocity, Health]
┌─────────────┬─────────────┬─────────────────┐
│  Position   │  Velocity   │     Health      │
├─────────────┼─────────────┼─────────────────┤
│ (0.0, 0.0)  │ (1.0, 0.0)  │ {100.0, 100.0}  │ entity 0
│ (5.0, 3.0)  │ (0.5, 0.0)  │ {75.0, 100.0}   │ entity 1
│ (10.0, 0.0) │ (0.0, -1.0) │ {50.0, 100.0}   │ entity 2
└─────────────┴─────────────┴─────────────────┘

Данные одного компонента — contiguous в памяти → SIMD-friendly
```

> **Примечание:** При добавлении или удалении компонента entity перемещается в другой архетип. Используйте `add_edges`/`remove_edges` кеш для O(1) поиска нужного архетипа при повторных операциях.

**Стоимость фрагментации.** Число архетипов — это цена, которую платит каждый
`Query::new` (выбор архетипов-кандидатов), планировщик (маппинг систем на архетипы)
и кэш-профиль итерации: мир из множества мелких архетипов теряет contiguous-преимущество.
На больших мирах (>128 архетипов) `Query::new` берёт кандидатов из индекса по самому
редкому обязательному компоненту, но архетип-на-горстку-строк всё равно дороже плотного
хранения. Фрагментацию создаёт только РАЗНООБРАЗИЕ СОСТАВОВ компонентов — следите за
ним на реальных сценах через `world.archetype_stats()`. **Relations фрагментацию НЕ
создают**: пара `(kind, target)` не входит в идентичность архетипа — иерархия
из десятков тысяч уникальных родителей живёт в считанных архетипах (см. §8 и §14).

### 3.2 Граф переходов архетипов

Каждый архетип хранит карту переходов: при добавлении компонента A — в какой архетип перейти, при удалении A — в какой вернуться.

```mermaid
stateDiagram-v2
    direction LR
    state "empty" as empty
    state "[Position]" as p
    state "[Position, Velocity]" as pv
    state "[Position, Health]" as ph
    state "[Position, Velocity, Health]" as pvh

    empty --> p : add Position
    p --> empty : remove Position
    p --> pv : add Velocity
    pv --> p : remove Velocity
    p --> ph : add Health
    ph --> p : remove Health
    pv --> pvh : add Health
    pvh --> pv : remove Health
    ph --> pvh : add Velocity
    pvh --> ph : remove Velocity

    note right of p
        add_edges / remove_edges кеш
        обеспечивает O(1) поиск
        целевого архетипа
    end note
```

```rust
// Внутренняя логика (для понимания):
// world.insert(entity, NewComponent { ... })
//   → find_or_create_archetype_with(current_arch, component_id)
//   → проверяем add_edges cache (O(1) при повторе)
//   → move_entity: копируем общие компоненты, swap_remove из старого
//   → записываем новый компонент в новый архетип
```

---

## 4. Query API

Query — основной способ итерации по компонентам. ApexForge_ECS предоставляет несколько уровней Query API.

### 4.1 Параметры запроса

| Параметр | Bevy-эквивалент | Выдаёт | Описание |
|---|---|---|---|
| `Entity` | — | `Entity` | Id сущности в составе item (iter/for-цикл больше НЕ выдают entity сами) |
| `&T` | `&T` | `&T` | Чтение компонента |
| `&mut T` | `&mut T` | **`Mut<T>`** | Запись (smart-pointer, стампит change-tick) |
| `With<T>` | — | `()` | Фильтр: entity должен иметь T |
| `Without<T>` | — | `()` | Фильтр: entity не должен иметь T |
| `Changed<T>` | — | `()` | Фильтр: изменённые с прошлого запуска; комбинируется с `&T` |
| `Added<T>` | — | `()` | Фильтр: компонент ДОБАВЛЕН entity с прошлого запуска (§4.3.4) |
| `Maybe<T>` | `Option<&T>` | `Option<&T>` | Чтение, если компонент есть |
| `MaybeWrite<T>` | `Option<&mut T>` | `Option<Mut<T>>` | Запись, если компонент есть |
| `Or<(F1, F2, …)>` | `Or<…>` | `()` | Дизъюнкция фильтров: строка проходит, если проходит хотя бы одна ветка (§4.3) |

> **Два словаря данных.** Компоненты в запросе можно писать двумя эквивалентными способами: маркерами
> `&T`/`&mut T` **или** ссылками `&T`/`&mut T` — обе формы дают идентичный Item. `&T`/`&mut T` —
> идиома plain-fn систем (1:1 Bevy); `&T`/`&mut T` — идиома `system!` (там `&T` занят под
> ресурсы). Прежний алиас `Ref<T>` **удалён** (в Bevy `Ref` = read + change-detection — другая
> семантика; чтобы не путать, у нас его нет).

> **`Mut<T>` и `mut`-биндинг (важно!).** `&mut T`/`&mut T` выдают smart-pointer **`Mut<T>`** (как в
> Bevy): на `DerefMut` он автоматически стампит change-tick строки → `Changed<T>` достоверен на всех
> путях мутации (через Query и через `World::get_mut`). Поэтому связка требует `mut`:
> `q.for_each_mut(|_, (vel, mut pos)| pos.x += vel.x)`. Чистое чтение через `&mut T` без мутации
> **не** помечает изменённым (стамп — только на `DerefMut`).

> **Read/write split (borrow-модель, как Bevy).** Итерация делится по типу заёма:
> - **read-only аксессоры** (`for_each`/`iter`/`par_for_each`/`for_each_chunk`) берут `&self` и требуют
>   `Q: ReadOnlyWorldQuery` (только `Read`/`&T`/`With`/`Without`/`Maybe`/фильтры);
> - **write-аксессоры** (`for_each_mut`/`iter_mut`/`par_for_each_mut`/`for_each_chunk_mut`) берут
>   `&mut self` и работают с любой формой, включая `&mut T`.
>
> Прямые конструкторы: `Query::new(&world)` — только read-only-формы; `Query::new_mut(&mut world)` —
> любая форма (эксклюзивный заём ⇒ выдаваемые `&mut` заведомо не алиасят). Аналогично
> `world.query::<Q>()` (read-only) / `world.query_mut::<Q>()` (любая форма) и `QueryState::query` /
> `query_mut`. Внутри систем `Query`-параметр выдаёт планировщик, уже проверивший доступы на конфликты.

### 4.1.1 Bevy-форма `Query<Data, Filter>`, for-итерация и `single()`

Второй параметр `Query` — фильтр (по умолчанию `()`); item фильтра не попадает в выдачу.
`iter()`/for-цикл/`single()` выдают **только item** — Bevy 1:1; `Entity` при необходимости
включается в запрос явной формой:

```rust
// Данные и фильтрация разнесены (1:1 перенос с Bevy):
let mut q = Query::<(&Hp, &mut Pos), (With<Boss>, Changed<Hp>)>::new_mut_with_tick(&mut world, last_run);
for (hp, mut pos) in &mut q { /* … */ }          // write-форма → итерируем по `&mut q`

// Read-only форма — по `&q`:
let q = Query::<(Entity, &Hp)>::new(&world);
for (e, hp) in &q { /* … */ }                    // Entity — явной формой запроса

// Ровно одна entity (Result, как Bevy 0.15+):
let hp = q.single()?;                            // NoMatches / MultipleMatches

// Random-access внутри запроса: O(1), фильтры применяются:
if let Some(hp) = q.get(boss_entity) { /* … */ }
let mut q = Query::<&mut Hp>::new_mut(&mut world);
q.get_mut(boss_entity).unwrap().0 -= 10;
```

> `for_each(|entity, item|)` / `for_each_mut(...)` — НАШ диалект (горячий путь, entity всегда
> передаётся первым аргументом); это не Bevy-API, поэтому конфликта ожиданий нет. Bevy-идиомы
> (`iter`, for-цикл, `single`, `get`) ведут себя ровно как в Bevy.

Единый кортеж остаётся как вторая форма: `Query<(&Hp, With<Boss>)>` эквивалентен.
Плотная итерация (`for_each_chunk`) требует **архетипного** фильтра
(`()`/`With`/`Without`/их кортежи — маркер `ArchetypeFilter`); построчные
`Changed`/`Added` в позиции фильтра с chunk-методами не компилируются.

### 4.2 `Query<Q>`

```rust
use apex_core::prelude::*;

// Простой запрос — итерация по Position:
Query::<&Position>::new(&world)
    .for_each(|_, pos| {
        println!("pos: ({}, {})", pos.x, pos.y);
    });

// Запрос с Entity + мутацией (&mut Position → Mut<Position> → `mut pos`).
// Write-форма ⇒ new_mut + for_each_mut (эксклюзивный заём):
Query::<(&Velocity, &mut Position)>::new_mut(&mut world)
    .for_each_mut(|entity, (vel, mut pos)| {
        pos.x += vel.x * 0.016;   // DerefMut → стампит change-tick
        pos.y += vel.y * 0.016;
        println!("entity {:?} moved", entity);
    });

// То же в Bevy-синтаксисе (&T / &mut T) — для прямых Query:
Query::<(&Velocity, &mut Position)>::new_mut(&mut world)
    .for_each_mut(|_, (vel, mut pos)| { pos.x += vel.x * 0.016; });

// Фильтрация по маркерному компоненту:
Query::<(&Health, With<Player>)>::new(&world)
    .for_each(|_, hp| {
        println!("player HP: {}/{}", hp.current, hp.max);
    });

// Исключение компонента:
Query::<(&Position, Without<Enemy>)>::new(&world)
    .for_each(|_, pos| { /* только не-Enemy */ });

// Change detection (фильтр — Changed<T> не возвращает данные, только фильтрует).
// Базу берите increment_change_tick(), а не current_tick(): он возвращает текущий тик и продвигает
// часы, так что запись, сделанная после отметки, строго новее её. С current_tick() запись на том же
// тике не видна ни следующему запросу, ни какому-либо ещё (ADR-016).
let last_tick = world.increment_change_tick();
// ... (следующий тик) ...
// Changed<Position> в составе кортежа — выбирает только изменённые entity:
Query::<(&Position, &Velocity, Changed<Position>)>::new_with_tick(&world, last_tick)
    .for_each(|_, (pos, vel, ())| {
        println!("moved: pos=({},{}), vel=({},{})", pos.x, pos.y, vel.x, vel.y);
    });

// Changed<T> отдельно (без данных — только считать количество изменившихся):
let changed_count = Query::<(Changed<Position>,)>::new_with_tick(&world, last_tick)
    .iter()
    .count();

// Итератор (стандартный Iterator trait):
let count = Query::<&Health>::new(&world)
    .iter()
    .filter(|(_, hp)| hp.current < 25.0)
    .count();
```

> **Примечание:** `Query::new()` собирает список подходящих архетипов при создании. `world.query::<Q>()`
> использует **кэш архетипов мира** (переиспользует список между вызовами), а для долгоживущих горячих
> запросов есть инкрементальный `QueryState<Q>` (§4.3.2).
> 
> **`Maybe<T>`** — опциональный компонент: возвращает `None` если компонент отсутствует, без фильтрации entity:
> ```rust
> // Все entity с Position, Health опционально — один проход:
> Query::<(&Position, Maybe<Health>)>::new(&world)
>     .for_each(|entity, (pos, hp)| {
>         match hp {
>             Some(hp) => println!("HP: {}/{}", hp.current, hp.max),
>             None     => println!("без Health"),
>         }
>     });
> 
> // MaybeWrite<T> — опциональная мутация (write-форма → new_mut + for_each_mut):
> Query::<(&Position, MaybeWrite<Speed>)>::new_mut(&mut world)
>     .for_each_mut(|_, (pos, speed)| {
>         if let Some(mut speed) = speed {   // Option<Mut<Speed>>
>             speed.0 *= 0.9;  // замедлить, если есть Speed
>         }
>     });
> ```

`world.query::<Q>()` возвращает `Query`, кэширующий список архетипов мира; кэш инвалидируется только при
изменении состава архетипов. Для read-only-формы — `query`, для write-формы — `query_mut`.

```rust
// Read-only запрос через кэш мира (Bevy: world.query::<Q>()):
world.query::<&Position>()
    .for_each(|_, pos| { /* ... */ });

// С мутацией и change detection — query_mut_changed (write-форма) + for_each_mut:
world.query_mut_changed::<(&Velocity, &mut Position)>(last_tick)
    .for_each_mut(|entity, (vel, mut pos)| {
        // Обрабатываются только entity с изменённым Position или Velocity
    });

// Changed<T> как фильтр (read-only: mut-данных нет → query_changed):
world.query_changed::<(&Velocity, Changed<Position>)>(last_tick)
    .for_each(|_, (vel, ())| {
        // vel только для изменившегося Position
    });

// Стандартный Iterator через .iter() — выдаёт только item:
let far = world.query::<(Entity, &Position)>()
    .iter()
    .filter(|(_, pos)| pos.x > 100.0)
    .count();

// Параллельная итерация (rayon всегда доступен):
world.query::<&Position>()
    .par_for_each(|_, pos| {
        /* CPU-bound расчёты */
    });
```

> **Внутри систем** запросы декларируются параметром `q: Query<…>` (плановщик выдаёт `Query` над
> per-system SubWorld — индексы архетипов предвычислены, вызов не делает ни аллокаций, ни локов).
> Read-only-доступ есть и через `ctx.query::<Q>()` (`Q: ReadOnlyWorldQuery`); для мутаций объявляйте
> `Query<&mut T>`-параметр, а не тянитесь за `ctx` (см. §6). В теле, которое получает `ctx` само (ручной
> `AutoSystem`, `par`/`par_access`, динамическая система), каждая читаемая через `ctx` компонента должна
> быть объявлена — иначе паника с именами системы и типа (CTX-READS, §6.7).
>
> **Незарегистрированные компоненты.** Каждая форма запроса вносит в список ids ровно своё число записей;
> не зарегистрированный ещё компонент кодируется сентинелом `ComponentId::INVALID`. Следствия: обязательная
> форма (`&T`/`&mut T`/`With`/`Changed`) с незарегистрированным T даёт честно пустой запрос; `Maybe<T>`
> выдаёт `None`; `Without<T>` пропускает всех; позиция формы в кортеже не влияет на корректность.

### 4.3 `Or<>` — дизъюнкция фильтров

`Or<(F1, …, F8)>` пропускает строку, если проходит **хотя бы одна** ветка. Главный паттерн —
«изменился любой из» вместо двух запросов с dedup-набором:

```rust
// Entity, у которых изменился Transform ИЛИ Visibility:
Query::<(&Transform, &Visibility, Or<(Changed<Transform>, Changed<Visibility>)>)>
    ::new_with_tick(&world, last_tick)
    .for_each(|e, (tf, vis, ())| { /* пересинхронизировать */ });

// Союз маркеров: With<A> ИЛИ With<B>:
Query::<(&Position, Or<(With<Player>, With<Npc>)>)>::new(&world)
    .for_each(|_, (pos, ())| { /* персонажи обоих видов */ });
```

Семантика:
- архетип матчится, если матчится хотя бы одна ветка; per-row проверяются только живые ветки;
- ветка с незарегистрированным компонентом просто мертва (не опустошает запрос);
- ветки — фильтры (`With`/`Without`/`Changed`/вложенный `Or`/кортежи-конъюнкции из них);
- `Or` не сужает кандидатов запроса — строка может пройти по любой ветке.

### 4.3.1 Плотная chunk-итерация — `for_each_chunk`

Для массовых не-фильтрующих проходов колонки выдаются **слайсами** — без per-row обвязки,
дружелюбно к автовекторизации (скорость уровня Legion, но с change-тиками):

```rust
// |entities, (vel: &[Velocity], pos: &mut [Position])|  — write-форма → for_each_chunk_mut
Query::<(&Velocity, &mut Position)>::new_mut(&mut world)
    .for_each_chunk_mut(|_entities, (vel, pos)| {
        for (p, v) in pos.iter_mut().zip(vel) { p.x += v.x * 0.016; }
    });

// Параллельно — те же диапазоны, что у par_for_each_mut:
world.query_mut::<(&Velocity, &mut Position)>()
    .par_for_each_chunk_mut(|_, (vel, pos)| { /* ... */ });
```

Правила:
- доступно формам `Read`/`Write`/`&T`/`&mut T`/`Maybe`/`MaybeWrite`/`With`/`Without` и кортежам
  (трейт `DenseQuery`); **`Changed<T>` и `Added<T>` не компилируются** — построчные фильтры
  несовместимы со слайсами, для них остаётся `for_each`;
- **контракт change-detection**: write-слайс стампит change-tick **всему выданному диапазону**
  в момент выдачи («взял слайс на запись = весь диапазон changed»); точечный стампинг через
  `Mut<T>` в обычном `for_each` не изменился;
- `Maybe<T>` выдаёт `Option<&[T]>` — `None` для архетипов без компонента.

Ориентир (10k строк × 2 колонки, criterion): `for_each` ~9.2µs → `for_each_chunk` ~6.8µs
(Legion без тиков — ~6.0µs; разрыв — полоса памяти на запись тиков).

### 4.3.2 `QueryState<Q>` — per-system стейт запроса

Долгоживущий стейт в духе Bevy `QueryState`: список матчащих архетипов хранится у владельца и
дополняется **инкрементально** только новыми архетипами. В устоявшемся состоянии вызов —
одна проверка счётчика: ни локов, ни hash-lookup'ов, ни аллокаций (конструктор ~9ns против
~32ns у `world.query::<Q>()` через глобальный кэш).

```rust
struct ExtractMeshes {
    q: QueryState<(&Mesh, &GlobalTransform)>,
}

// в горячем цикле:
self.q.query(&world).for_each(|e, (mesh, gt)| { /* ... */ });
// с собственной базой Changed:
self.q.query_with_tick(&world, last_run).for_each(|e, item| { /* ... */ });
```

Стейт привязан к миру по `World::id()`: применение к другому миру (main/render/isolated)
прозрачно перестраивает его; ленивая регистрация компонентов доразрешается сама.

### 4.3.4 `Added<T>` и наблюдение за составом

`Added<T>` — фильтр «компонент **добавлен** entity после `last_run`» (паритет Bevy). Каждая
строка хранит отдельный added-tick рядом с change-tick'ом:

```rust
// Только что получившие PhysicsBody (spawn или insert):
Query::<(Added<PhysicsBody>, &PhysicsBody)>::new_with_tick(&world, last_run)
    .for_each(|e, ((), body)| { /* инициализация */ });

// Внутри систем база last_run подставляется автоматически (как у Changed).
```

Семантика added-тика:
- ставится при **появлении** компонента у entity (spawn / insert нового);
- **переживает archetype move**: insert/remove соседних компонентов entity не «обновляет» Added;
- `insert` поверх существующего компонента (replace) — это `Changed`, но **не** `Added` (как Bevy);
- мутации (`Mut<T>`) added-tick не трогают;
- построчный фильтр: с `for_each_chunk`/`DenseQuery` не компилируется (как `Changed`).

Помимо фильтра, есть **хуки состава** и **события удаления** — см. §5.2.10 (`Removed<T>`),
§16 (быстрый справочник API `on_add`/`on_remove`/`track_removals`) и §8 (хуки relations).

### 4.4 `QueryBuilder` (динамический запрос)

Когда типы компонентов не известны статически (инспектор редактора, скриптинг,
agent-IPC) — используйте `QueryBuilder`. Компоненты выбираются на этапе
выполнения: типом (`read::<T>()`), по `ComponentId` (`read_id`) или по полному
имени типа (`read_name` — то же разрешение, что `world.component_id_by_name`).

```rust
// Собрать запрос и пройтись по результатам без знания типов на этапе компиляции:
let hp_id = world.component_id_by_name("my_game::Hp").unwrap();
let q = world.query_builder()
    .read_id(hp_id)                     // доступ на чтение по runtime-id
    .with_name("my_game::Boss")         // фильтр наличия по имени
    .exclude::<Dead>()                  // фильтр отсутствия типом
    .build()?;                          // Err: неизвестное имя / write-термы

for item in &q {
    // DynItem { entity, archetype, row } + untyped/typed доступ:
    let entity = item.entity();
    let hp: &Hp = item.get::<Hp>(hp_id).unwrap();      // typed (тип сверяется с реестром)
    let ptr: *const u8 = item.get_ptr(hp_id).unwrap(); // untyped (для биндингов)
}

// Точечный lookup (инспектор): None если entity мертва или не матчится.
if let Some(item) = q.get(entity) { /* ... */ }
```

Правила громкости: неизвестное имя — `DynQueryError::UnknownComponent`
при `build()`; НЕзарегистрированный *типовой* терм — запрос честно не матчит
ничего (никто не может иметь незарегистрированный компонент); несоответствие
`T` и `id` в `item.get::<T>(id)` — throttled-warn + `None`.

**Динамическая ЗАПИСЬ** — через `query_builder_mut()` (эксклюзивный заём мира
⇒ выдаваемые `&mut T` заведомо не алиасят, B1(в)):

```rust
let mut q = world.query_builder_mut()
    .read_id(hp_id)          // чтение по id
    .write_id(mana_id)       // мутация по id (write_name / write::<T> — тоже)
    .with::<Boss>()
    .build()?;               // Err: неизвестное имя / компонент записан дважды

q.for_each_mut(|mut item| {
    let hp = item.get::<Hp>(hp_id).unwrap().0;          // read
    item.get_mut::<Mana>(mana_id).unwrap().0 *= hp;     // &mut T — помечает Changed
    // item.get_mut_ptr(id) — untyped *mut для биндингов
});

// Точечная мутация (инспектор редактора):
if let Some(mut item) = q.get_mut(entity) { /* item.get_mut::<T>(id) */ }
```

`DynItemMut` выдаёт мутабельный доступ по одному за раз (аксессоры берут
`&mut self`), запись помечает компонент `Changed`, повтор write-id ловится как
`DynQueryError::AliasedWrite` (аналог C2). Read-`build()` по-прежнему отвергает
write-термы (`WriteNotSupported`, указывает на `query_builder_mut`).
`matching_archetype_ids()` (индексы подходящих архетипов) работает у обоих
билдеров — для низкоуровневых консумеров.

---

## 5. Ресурсы и события

### 5.1 Resources

Ресурс — это глобальный синглтон, доступный из любой системы. Типичные примеры: конфиг физики, delta time, статистика кадра.

```rust
#[derive(Clone, Copy)]
struct PhysicsConfig { gravity: f32, dt: f32 }

#[derive(Default)]
struct FrameStats { frame: u32, total_entities: usize }

// Вставка ресурса:
world.insert_resource(PhysicsConfig { gravity: 9.8, dt: 0.016 });
world.insert_resource(FrameStats::default());

// Чтение (паникует если не найден):
let cfg = world.resource::<PhysicsConfig>();
println!("gravity: {}", cfg.gravity);

// Мутабельный доступ — ЛЕНИВЫЙ `ResMut<T>` (ADR-012, Bevy-паритет):
// взятие хэндла НЕ помечает ресурс изменённым, штамп ставит только запись
// (deref_mut). Читать через него можно без следа в change-детекции.
world.resource_mut::<PhysicsConfig>().gravity = 1.62;

// Пер-кадровым писателям — set_if_neq: равное значение не пишет и не штампит,
// Changed-гейты по ресурсу молчат (паритет компонентного Mut::set_if_neq).
world.resource_mut::<PhysicsConfig>().set_if_neq(PhysicsConfig { gravity: 1.62, dt: 0.016 });

// Сознательный выход в &mut T (например, вернуть его из функции) — into_inner():
// это штамп «изменён» при взятии, ленивость дальше не отслеживается.
let cfg: &mut PhysicsConfig = world.resource_mut::<PhysicsConfig>().into_inner();

// Безопасное чтение (Option):
if let Some(stats) = world.try_resource::<FrameStats>() {
    println!("frame: {}", stats.frame);
}

// Безопасный мутабельный доступ (Option<ResMut<T>>):
if let Some(mut stats) = world.try_resource_mut::<FrameStats>() {
    stats.frame += 1;
}

// Изменился ли ресурс — у ресурса, как у компонента, два тика: добавления и записи.
// В системе Res<T>/ResMut<T> отвечают в окне САМОЙ системы (с её прошлого запуска,
// как её Changed<T>-запросы; первый запуск видит всё новым):
fn apply_gravity(cfg: Res<PhysicsConfig>, mut log: ResMut<FrameStats>) {
    if cfg.is_changed() { /* записан (insert, замена, deref_mut, set_if_neq с другим значением) */ }
    if cfg.is_added()   { /* добавлен в мир, где его не было; insert поверх — НЕ добавление */ }
}
// Ресурс, которого может не быть, — параметром Option<Res<T>> / Option<ResMut<T>>
// (простой Res<T> на отсутствующем ресурсе паникует).
// Эксклюзивная система и условие-замыкание спрашивают мир (окно мира = их окно):
let changed = world.is_resource_changed::<PhysicsConfig>();
// Условие на целую систему — typed-условия conditions::resource_changed::<T>() /
// resource_exists_and_changed::<T>() / resource_added::<T>() (см. §6.0).

// В системах — те же методы через ctx (см. раздел 6.6):
let cfg   = ctx.resource::<PhysicsConfig>();       // Res<T>
let stats = ctx.try_resource::<FrameStats>();       // Option<Res<T>>

// Проверка наличия:
world.has_resource::<PhysicsConfig>() // -> bool

// Удаление:
let old_cfg = world.remove_resource::<PhysicsConfig>();

// ЗАЁМ: забрать ресурс из мира на время вызова и вернуть ТО ЖЕ значение обратно.
// Обычный insert_resource штампует текущий тик — «значение пришло», — и читатель,
// который пропускает работу, пока значение стоит, перестраивается оттого, что на
// мир посмотрели. Заём возвращает ресурс с тем тиком, с которым его забрали:
let taken_at = world.resource_changed_tick::<PhysicsConfig>().unwrap();
let borrowed = world.remove_resource::<PhysicsConfig>().unwrap();
// ... вызов, внутри которого &mut World не должен алиасить этот ресурс ...
world.insert_resource_with_tick(borrowed, taken_at);   // заём невидим change-детекции
// Если заёмщик ПИСАЛ — класть обычным insert_resource, иначе запись не увидит никто.
```

### 5.2 Events

События используют двойную буферизацию: `pending` (куда пишут в текущем тике) и `events` (доступно для чтения, данные предыдущего тика).

> **Важно:** `world.tick()` **только инкрементирует счётчик тика** и не переключает буферы событий. Flush событий выполняет Scheduler после каждого Stage автоматически. При работе с `World` **без `Scheduler`** используйте самодостаточный **`world.advance_frame()`** (= флаш всех событий + продвижение change-tick) один раз в конце каждой итерации цикла — это заменяет ручную пару `flush_all_events()` + `tick()`.
>
> **Change detection в системах:** планировщик продвигает change-tick на границе кадра (`advance_change_tick`), поэтому `Changed<T>` **внутри систем** достоверно детектирует мутации текущего кадра (а не «всё подряд»).

Внутренний тип очереди — [`Events<T>`](crates/apex-core/src/events.rs:63). Доступ к нему осуществляется через `world.events::<T>()` (immutable) и `world.events_mut::<T>()` (mutable).

> **Регистрация типа события.** Каждый тип, который читает или пишет система (параметр
> `EventReader<E>` / `EventWriter<E>`, `Listen<E>` / `Emit<E>`, в `system!` — `&[E]` / `&mut Vec<E>`),
> регистрируется явно — `world.add_event::<E>()` до первого запуска планировщика. Сам регистрирует
> тип только `world.send_event::<T>()` (и `world.event_reserve::<T>()`): отправка снаружи систем
> идёт через эксклюзивный `&mut World`. `world.event_reader()` / `world.event_writer()` /
> `world.events()` не регистрируют. Незарегистрированный тип — паника с именем типа и готовым
> вызовом: ``call `world.add_event::<my_game::Alarm>()` ``. Проверку по декларациям системы
> (имя системы + тип, до запуска первой системы) даёт `world.check_event_access(name, &access)` →
> `Result<(), UnregisteredEvent>` и паникующая пара `world.assert_event_access(name, &access)`.

#### 5.2.1 Базовая отправка и чтение через `EventReader`

Для чтения событий используется [`EventReader<T>`](crates/apex-core/src/system_param.rs:110) с per-reader курсором. `EventReader::new()` безопасно создаёт читателя, автоматически регистрируя его через `add_reader()`.

**Два способа создать EventReader:**
- `EventReader::new(world.events_mut::<T>())` — низкоуровневый
- `world.event_reader::<T>()` — convenience-метод на `&mut World` (эксклюзивный путь; из
  системы благословенный путь — параметр `EventReader<E>`, см. §6.7)

> **Важно:** [`iter()`](crates/apex-core/src/events.rs:294) **не продвигает** курсор — события
> будут повторно видны при следующем вызове. Для однократного чтения используйте
> [`read()`](crates/apex-core/src/system_param.rs:137) (RAII-автопродвижение при `Drop`).
> При уничтожении `EventReader` его курсор автоматически удаляется из очереди событий
> (через `remove_reader()` в `Drop`), что предотвращает утечку и позволяет корректно
> очищать буфер.

> **«Запуск = прочтение» (ADR-010).** Для ДЕКЛАРИРОВАННЫХ ридеров систем (параметр
> `EventReader<E>`, событийный параметр `system!`, `Listen<E>`) курсор продвигается до конца
> буфера в конце КАЖДОГО запуска системы — даже если тело сделало ранний `return` и не вызвало
> `read()` (запуск = использованный шанс; поведение идентично «прочитал и проигнорировал»).
> «Дренить» ридеры на ранних выходах не нужно — система, которая запустилась, не может
> удержать retention. No-loss-удержание работает ровно для систем, которые планировщик
> **не запускал** (run-condition, выключенная стадия): их курсор стоит, события ждут — при
> пробуждении система получит всё. «Хочу накапливать» выражается декларативным гейтом, а не
> ранним `return`; осознанное частичное чтение — `Events::read_partial`/`advance_reader_by`
> (queue-уровень, владелец сам несёт удержание). Буфер, удерживаемый ≥64 тиков подряд, громко
> предупреждает в лог (`Events::retained_ticks()` — диагностический аксессор).

```rust
#[derive(Clone, Copy)]
struct DamageEvent { target: Entity, amount: f32 }

#[derive(Clone, Copy)]
struct DeathEvent { entity: Entity }

// Регистрация типа события (обязательна для систем и для EventReader до первой отправки):
world.add_event::<DamageEvent>();
world.add_event::<DeathEvent>();

// Создание читателя событий (safe — сам вызывает add_reader()):
let mut reader = EventReader::new(world.events_mut::<DamageEvent>());

// Отправка события снаружи систем (send_event зарегистрировал бы тип и сам):
world.send_event(DamageEvent { target: enemy, amount: 35.0 });

// Просмотр непрочитанных без продвижения курсора: iter() — обычный итератор
// (.map/.filter/.sum работают), as_slice() — срез:
for ev in reader.iter() {
    println!("damage: {} → entity {:?}", ev.amount, ev.target);
}

// RAII-чтение с авто-продвижением курсора — главная идиома (1:1 Bevy):
for ev in reader.read() {
    process(ev);
} // ← курсор автоматически продвинут (drop итератора; break тоже продвигает до конца)

// Эквивалент через guard (когда нужны len()/is_empty() или итерация по ссылке):
{
    let guard = reader.read();  // -> EventReadGuard<DamageEvent>
    if !guard.is_empty() {
        for ev in &guard {
            process(ev);
        }
    }
} // ← курсор автоматически продвинут

// Переключение буферов — при использовании Scheduler flush происходит автоматически.
// Без Scheduler: вызывать world.flush_all_events() после world.tick().
world.tick();
world.flush_all_events();   // ← только если НЕ используется Scheduler

// После flush события из pending стали доступны для чтения:
for ev in reader.iter() {
    println!("new tick: {:?}", ev);
}
```

> **При использовании Scheduler:** `sched.run(&mut world)` автоматически флашит события после каждого Stage — ручной вызов `flush_all_events()` не нужен. События, отправленные на Stage N, видны на Stage N+1 того же кадра.

#### 5.2.2 Per-reader чтение (низкоуровневое)

[`Events<T>`](crates/apex-core/src/events.rs:63) поддерживает произвольное количество независимых читателей, каждый со своим курсором [`EventCursor`](crates/apex-core/src/events.rs:574). Для типовых сценариев используйте [`EventReader`](#521-базовая-отправка-и-чтение-через-eventreader), а низкоуровневый API — для максимального контроля:

```rust
let queue = world.events_mut::<DamageEvent>();

// Создаём читателя вручную:
let reader_a = queue.add_reader();   // -> EventCursor
let reader_b = queue.add_reader();

// Отправляем несколько событий:
queue.send(DamageEvent { target: e1, amount: 10.0 });
queue.send(DamageEvent { target: e2, amount: 25.0 });

// Каждый читатель видит только непрочитанные события:
for ev in queue.iter(&reader_a) {
    println!("reader_a: {:?}", ev);
}

// Ручное продвижение курсора:
queue.advance_reader_mut(&reader_a);

// reader_b всё ещё видит все события (его курсор не двигали):
for ev in queue.iter(&reader_b) { /* ... */ }

// Удаление читателя:
queue.remove_reader(reader_b);

// Количество непрочитанных событий:
let n = queue.len_pending();
```

#### 5.2.3 RAII-чтение с автоматическим продвижением (`EventReadGuard`)

[`EventReadGuard<T>`](crates/apex-core/src/events.rs:248) — RAII-обёртка, которая при Drop автоматически продвигает курсор до конца буфера. Исключает забытые `advance_reader_mut()`.

```rust
let queue = world.events_mut::<DamageEvent>();

// read() возвращает EventReadGuard — итерация напрямую (IntoIterator →
// владеющий EventIterator, отдаёт &T; курсор продвигается при дропе):
for ev in queue.read(&reader_a) {
    process(ev);
}

// ...или через scope с guard'ом:
{
    let guard = queue.read(&reader_a);  // -> EventReadGuard<DamageEvent>
    for ev in &guard {
        process(ev);
    }
} // ← здесь cursor автоматически продвигается

// ⚠️ Важно: всегда привязывайте результат .read() к переменной
// (начиная с v0.1.0 — #[must_use] предотвращает случайный дроп):
// queue.read(&reader_a);  // ← предупреждение компилятора!
let guard = queue.read(&reader_a);  // ✓ правильно

// Можно использовать Deref к срезу:
let guard = queue.read(&reader_a);
if !guard.is_empty() {
    let first: &DamageEvent = &guard[0];
}
```

#### 5.2.4 Просмотр без продвижения (`PeekGuard`) и частичное чтение

[`PeekGuard<T>`](crates/apex-core/src/events.rs:544) — самостоятельная структура (не обёртка над `EventReadGuard`), которая **не** продвигает курсор при Drop. Создаётся через [`EventReadGuard::peek()`](crates/apex-core/src/events.rs:450):

```rust
let queue = world.events_mut::<DamageEvent>();

// Посмотреть события, но не отмечать их как прочитанные:
let peek = queue.read(&reader_a).peek();  // -> PeekGuard<DamageEvent>
println!("{} pending events", peek.len());
// курсор не сдвинулся — следующий read() покажет те же события
```

[`read_partial(&cursor, max_count)`](crates/apex-core/src/events.rs:347) — прочитать не более N событий и продвинуть курсор ровно на прочитанное. В отличие от `read()` (drop → конец буфера), `read_partial` при дропе продвигает курсор на `guard.len()` — остальные события не теряются:

```rust
// Обрабатываем по 32 события за тик, не теряя остальные:
loop {
    let guard = queue.read_partial(&reader_a, 32);
    if guard.is_empty() { break; }
    for ev in guard.iter() { process(ev); }
    // При дропе курсор продвинется ровно на guard.len()
}
```

#### 5.2.5 Пакетная отправка (`send_batch`)

Для массовой отправки событий используйте [`send_batch`](crates/apex-core/src/events.rs:98):

```rust
let queue = world.events_mut::<DamageEvent>();

// Вектор событий:
let batch: Vec<DamageEvent> = (0..100).map(|i| {
    DamageEvent { target: entity, amount: i as f32 }
}).collect();
queue.send_batch(batch);

// Или итератор:
queue.send_batch((0..50).map(|i| DamageEvent { target: entity, amount: i as f32 }));
```

#### 5.2.6 Сводка методов `Events<T>`

| Метод | Описание |
|-------|----------|
| `send(event)` | Отправить одно событие в текущий тик |
| `send_batch(events)` | Отправить пачку событий (любой `IntoIterator`) |
| `send_sync(event)` | *advanced* (`#[doc(hidden)]`): thread-safe отправка через `&self`. Золотой путь — декларировать `EventWriter<T>`-параметр |
| `send_batch_sync(events)` | *advanced*: thread-safe пакетная отправка (один lock на пачку) |
| `flush_sync()` | *advanced*: слить thread-safe буфер (`sync_pending`) в основной `pending` |
| `reserve(n)` | Предаллоцировать `pending` буфер для N событий (избежать реаллокаций) |
| `add_reader() -> EventCursor` | Зарегистрировать нового читателя |
| `remove_reader(reader_id)` | Удалить читателя |
| `iter(reader_id) -> &[T]` | Непрочитанные события для reader (без продвижения курсора) |
| `read(reader_id) -> EventReadGuard<T>` | Чтение с auto-advance на Drop (весь буфер); guard итерируется напрямую: `for e in queue.read(&c)` (`IntoIterator` → `EventIterator`) |
| `read_partial(reader_id, max_count) -> PartialReadGuard<T>` | Чтение с продвижением ровно на N событий |
| `advance_reader_mut(reader_id)` | Ручное продвижение курсора до конца буфера |
| `advance_reader_by(reader_id, count)` | Ручное продвижение курсора на N событий |
| `len_pending() -> usize` | Количество событий в буфере записи |
| `clear()` | Очистить оба буфера и сбросить все курсоры |
| `update()` | Переключить буферы: pending → events. Вызывается Scheduler'ом после каждого Stage (sequential и parallel), либо вручную через `world.flush_all_events()` |

**`EventWriter<T>`** (декларируется как параметр системы `name: EventWriter<T>` — планировщик
валидирует доступ):

| Метод | Описание |
|-------|----------|
| `send(event: T)` | Отправить одно событие |
| `send_batch(events)` | Отправить пачку событий (любой `IntoIterator<Item=T>`) |
| `reserve(additional)` | Предаллоцировать буфер для отправки |

**`EventReader<T>`** (рекомендуемый высокоуровневый API):

| Метод | Описание |
|-------|----------|
| `new(events: &mut Events<T>) -> Self` | Создать читателя (авто-регистрация через `add_reader()`) |
| `iter(&self) -> &[T]` | Непрочитанные события в виде среза (без продвижения курсора) |
| `read(&mut self) -> EventReadGuard<T>` | Чтение с auto-advance на Drop; итерация напрямую — `for e in reader.read()` (1:1 Bevy, рекомендуется) |
| `len(&self) -> usize` | Количество непрочитанных событий |
| `is_empty(&self) -> bool` | Проверить, есть ли непрочитанные события |
| `Drop` | Автоматически вызывает `remove_reader()` — предотвращает утечку курсоров |

#### 5.2.7 Декларативное резервирование буфера через `AccessDescriptor`

Для систем с массовой отправкой событий планировщик может автоматически предаллоцировать буфер `pending` перед запуском системы, избегая реаллокаций `Vec` в hot-пути `send()`. Достаточно указать ожидаемую ёмкость в `AccessDescriptor`:

```rust
// Для system! — резервируем через writer.reserve() прямо в теле:
system! {
    fn collision_system(
        q: (&Collider,),
        writer: &mut Vec<DamageEvent>,
    ) {
        writer.reserve(10000);  // предаллоцировать буфер под 10000 событий
        q.for_each(|entity, _| {
            writer.send(DamageEvent { target: entity, amount: 25.0 });
        });
    }
}

// Для par_access — через access_desc!:
sched.add_systems(StageLabel::Update, par_access(
    "collision",
    access_desc!(write_event::<DamageEvent>)
        .event_reserve::<DamageEvent>(10000),
    |ctx| { /* массовая отправка DamageEvent */ },
));
```

Планировщик вызывает `world.event_reserve::<T>(capacity)` перед выполнением системы, что позволяет `EventWriter::send()` работать без аллокаций внутри цикла. В `system!` макросе можно вызвать `writer.reserve()` напрямую.

> **Примечание:** `world.event_reserve::<T>(cap)` и `world.event_reserve_by_type(type_id, cap)` доступны и для ручного вызова вне планировщика.

#### 5.2.8 Отложенная доставка через `DelayedQueue<T>`

[`DelayedQueue<T>`](crates/apex-core/src/events.rs:636) — отдельная очередь для событий, которые должны быть доставлены с задержкой в N тиков. Внутри — `BinaryHeap` для O(log N) вставки и O(K log N) извлечения готовых. События с одинаковым `deliver_at` доставляются в порядке вставки (FIFO).

```rust
use apex_core::DelayedQueue;   // advanced — не в prelude

let mut delayed = DelayedQueue::new();

// Отправить событие с задержкой в тиках:
delayed.send_delayed("boom", 3, world.current_tick().0);  // взрыв через 3 тика

// Перенести готовые события в основную очередь:
delayed.flush_delayed(world.current_tick().0, world.events_mut::<&str>());

// события теперь в pending — станут доступны после flush_all_events() (или Scheduler.run())
```

Очередь — самостоятельная утилита: ни мир, ни планировщик ею не владеют и `flush_delayed` сами не
вызывают. Владелец держит её (в ресурсе, в состоянии системы, в локальной переменной) и раз в кадр
вызывает `flush_delayed` с теми же часами, по которым отправлял (тик мира или свой счётчик кадров), и
целевой очередью (`world.events_mut::<T>()`).

| Метод | Описание |
|-------|----------|
| `new() -> Self` | Создать пустую очередь |
| `send_delayed(event, delay, current_tick)` | Отправить с задержкой в N тиков (O(log N)) |
| `flush_delayed(tick, &mut Events<T>)` | Извлечь все готовые события в `pending` (O(K log N)) |
| `len() -> usize` | Количество отложенных событий |
| `is_empty() -> bool` | Пуста ли очередь |
| `clear()` | Очистить очередь и сбросить sequence |
| `reserve(n)` | Предаллоцировать память под N будущих событий |

#### 5.2.9 Thread-safe отправка (`send_sync` / `send_batch_sync`) — *advanced*

> **Золотой путь — декларировать `EventWriter<T>`-параметр системы** (планировщик валидирует доступ и
> сериализует писателей). Методы ниже (`#[doc(hidden)]`) — низкоуровневый escape для случаев, когда
> доступен только `&Events<T>`.

Методы `send_sync` и `send_batch_sync` пишут во внутренний `Mutex<Vec<T>>`, который лениво инициализируется через `OnceLock` (нулевой overhead для однопоточных сценариев).

Содержимое `sync_pending` автоматически сливается в основной `pending` при вызове `update()` (т.е. при каждом флаше событий: планировщиком после стадии, `world.advance_frame()` / `world.flush_all_events()`; `world.tick()` событий не трогает), либо вручную через `flush_sync()`.

`Events<T>` — `Send` и `Sync`, когда `T: Send + Sync` (выводится автоматически: буферы — обычные `Vec`,
общий буфер — `Mutex`). Все методы, меняющие очередь, берут `&mut self`, кроме `send_sync` /
`send_batch_sync`: через общий `&Events<T>` (например, `Arc<Events<T>>` в нескольких потоках) можно
одновременно отправлять ими и читать `&self`-методами (`iter`, `len`) — и только это.

```rust
let queue: &Events<DamageEvent> = world.events::<DamageEvent>();

// Поштучная отправка — каждый вызов берёт lock:
queue.send_sync(DamageEvent { target: e, amount: 10.0 });
queue.send_sync(DamageEvent { target: e, amount: 20.0 });

// Пакетная отправка — один lock на пачку:
queue.send_batch_sync((0..100).map(|i| DamageEvent { target: e, amount: i as f32 }));
```

| Метод | Описание |
|-------|----------|
| `send_sync(&self, event)` | Thread-safe отправка одного события |
| `send_batch_sync(&self, events)` | Thread-safe пакетная отправка (один lock) |
| `flush_sync(&mut self)` | Слить `sync_pending` в основной `pending` |

> **Примечание:** `update()` вызывается Scheduler'ом после каждого Stage (или через `world.flush_all_events()`). Ручной вызов `flush_sync()` нужен только если требуется прочитать события до следующего flush.

#### 5.2.10 `Removed<T>` — события удаления компонентов + хуки состава

Аналог Bevy `RemovedComponents`, реализованный поверх обычных событий (per-reader курсоры —
без дублей и пропусков, обычная дисциплина флаша):

```rust
world.track_removals::<PhysicsBody>();   // включить (идемпотентно)

// ... remove::<PhysicsBody>(e) или despawn(e) где-то в кадре ...

// Чтение — как любое событие: &[Removed<PhysicsBody>] в system! или reader:
let mut reader = world.event_reader::<Removed<PhysicsBody>>();
for r in reader.read() {
    physics.remove_body(r.entity);       // при despawn entity уже мертва
}
```

Для невключённых типов удаления не записываются — нулевая стоимость.
Bevy-совместимое имя — алиас `RemovedComponents<'w, T>` (= `EventReader<Removed<T>>`),
работает и параметром plain-fn системы.

**Хуки состава** — синхронные наблюдатели (`fn(&mut World, Entity)`, без захватов; один хук
на компонент на вид события — для нескольких подписчиков используйте события). Видов четыре
(как в Bevy):

```rust
world.on_add::<MeshRenderer>(|w, e| { /* T появился у e (spawn / insert нового) */ });
world.on_insert::<MeshRenderer>(|w, e| { /* значение T записано: новое или поверх старого */ });
world.on_replace::<MeshRenderer>(|w, e| { /* значение T сейчас уйдёт: перезапись или удаление */ });
world.on_remove::<MeshRenderer>(|w, e| { /* T сейчас уйдёт с e (remove / despawn) */ });
```

Дисциплина вызова:

- `on_add` и `on_insert` — **после** структурной операции, на консистентном мире с новым
  значением; на spawn и insert нового компонента — сначала все `on_add`, потом `on_insert`.
  `on_add` НЕ дёргается на replace существующего компонента (это `Changed`, см. §4.3.4), а
  `on_insert` — дёргается.
- `on_replace` и `on_remove` — **до** того, как значение уйдёт: оно ещё читается
  `world.get::<T>(e)`, а при `despawn` entity ещё жива (`is_alive == true`) со всеми компонентами и
  связями. `on_replace` — на перезапись значения insert'ом и на удаление (тогда перед `on_remove`);
  `on_remove` — только на удаление. Дороги удаления все: `remove`, `despawn`, каскад despawn'а
  родителя (`ChildOf`), команды (`remove`/`remove_raw`/`despawn`/вставка-перезапись пачкой),
  `clear_entities`.
- Хук может делать любые операции, включая структурные: операция после хуков перечитывает мир
  заново. Повторная та же операция над той же парой (entity, компонент) изнутри её собственного
  `on_replace`/`on_remove` хуки не зовёт снова (нет бесконечной рекурсии); компонент, который хук
  выдал умирающей entity, получает свои `on_replace`/`on_remove` тоже. Вложенные `on_add`/
  `on_insert` встают в общую очередь, без рекурсии. Паника в хуке не отключает последующие.

`on_replace` + `on_insert` держат индекс по ЗНАЧЕНИЮ компонента в ногу с миром — переименование
обычным `insert` поверх старого значения: `on_replace` видит старое имя, `on_insert` — новое
(пример `component_hooks`).

> **Миграция (2026-12-14).** Раньше `on_remove` звался после удаления (значения уже нет, при
> despawn entity мертва). Хук, который проверял «компонента уже нет» / «entity мертва», теперь
> видит их на месте; хук, который искал индекс по entity за неимением значения, может читать
> значение. Обход «remove + insert заново, чтобы хуки сработали на переименование» больше не
> нужен — `on_replace`/`on_insert`.

### 5.3 Event Pipeline — конвейерная обработка событий

`EventPipelineBuilder` — надстройка над механизмом явных зависимостей (`add_dependency`), которая декларативно описывает **цепочку обработки одного события**. Позволяет гарантировать порядок: `Producer → [Consumer, Consumer (parallel)]` без ручного вызова `add_dependency` между каждой парой систем; цепочки разных типов событий стыкуются через систему, которая потребляет один тип и производит другой.

#### 5.3.1 Мотивация

Автоматическое правило `Emit<E> → Listen<E>` даёт гарантию: все отправители — до всех слушателей. Но внутри группы `Listen<E>` порядок не определён. Конвейер устраняет этот пробел.

**Без конвейера:**
```text
Emit<Damage> → [ArmorSystem, HealthSystem, SoundSystem] (все Listen — без порядка)
```

**С конвейерами:**
```text
CollisionSystem (Emit<Damage>) → ArmorSystem (Listen<Damage> + Emit<Wound>) → [HealthSystem, SoundSystem] (Listen<Wound>)
```

#### 5.3.2 Роли в конвейере

| Роль | Требования к доступу | Описание |
|------|---------------------|----------|
| `produced_by` | `Emit<E>` | Только отправляет событие |
| `consumed_by` | `Listen<E>` | Только читает событие |

Роли «читает и перевыпускает то же событие» нет (до 2026-12-14 была — `transformed_by`). Система с
`Listen<E>` и `Emit<E>` одного типа отказывается при регистрации (PARAM-SELF-CONFLICT, §6): читатель
очереди и писатель в неё — два живых заимствования одного значения, а сама система на следующем
запуске читала бы всё, что выпустила, — в прежнем примере число событий удваивалось каждый кадр.
Звено, превращающее события в другие, читает один тип и пишет другой: оно — потребитель одного
конвейера и производитель следующего.

#### 5.3.3 Базовое использование

```rust
use apex_scheduler::{Scheduler, sys};

let mut sched = Scheduler::new();

// Системы регистрируются по именам (не SystemId)
sched.add_systems(StageLabel::Update, (
    sys("collision", CollisionSystem),  // Emit<DamageEvent>
    sys("armor",     ArmorSystem),      // Listen<DamageEvent> + Emit<WoundEvent>
    sys("health",    HealthSystem),     // Listen<WoundEvent>
    sys("sound",     SoundSystem),      // Listen<WoundEvent>
));

// Конвейеры: collision → armor → [health, sound]
Scheduler::event_pipeline::<DamageEvent>()
    .produced_by("collision")     // ← только имя, без SystemId
    .consumed_by("armor")
    .build(&mut sched);
Scheduler::event_pipeline::<WoundEvent>()
    .produced_by("armor")
    .consumed_by("health")
    .consumed_by("sound")
    .build(&mut sched);

sched.compile().unwrap();
```

Планировщик сгенерирует 3 Stage: `collision → armor → [health + sound]`. Несколько `consumed_by` подряд образуют параллельную группу (если нет компонентных конфликтов).

#### 5.3.4 Валидация ролей

`build_validated()` проверяет, что AccessDescriptor каждой системы соответствует заявленной роли:

```rust
let result = Scheduler::event_pipeline::<DamageEvent>()
    .produced_by("bad_producer")
    .build_validated(&mut sched);

if let Err(errors) = result {
    for e in &errors {
        eprintln!("{}", e);
        // Pipeline: система 'bad_producer' объявлена как Producer для 'DamageEvent',
        // но не имеет Emit<DamageEvent>.
    }
}
```

#### 5.3.5 Особенности double-buffered events

Конвейер управляет **порядком выполнения**, а не потоком данных. Flush событий происходит после каждого Stage (через `world.flush_events_by_type()`), что означает: события, отправленные на Stage N, видны на Stage N+1 **того же кадра** (без задержки в 1 тик).

При этом:
- Звено между конвейерами может модифицировать **компоненты** — изменения видны консьюмерам того же кадра
- Его события другого типа консьюмеры **следующего Stage** увидят в том же кадре
- Два `consumed_by` без компонентных конфликтов выполняются параллельно

```text
Кадр N:
  Stage 0 (Collision): Emit<Damage> → pending
  flush → DamageEvent в events
  Stage 1 (Armor):     Listen<Damage> + Emit<Wound> → pending
  flush → Wound в events
  Stage 2 (Health, Sound): Listen<Wound> → чтение из events
```

---

## 6. Системы и планировщик

ApexForge_ECS предоставляет **единый макрос** `system!` для объявления систем — параллельных и
эксклюзивных (`world: &mut World`) — и единый API регистрации через `add_systems()`.

### 6.0 Регистрация систем — `add_systems()` (рекомендуемый способ)

Единая точка регистрации. Принимает **обычные функции с Bevy-параметрами**
(plain-fn системы), **bare-идентификаторы** систем из `system!` (имя
выводится из `fn`) — как параллельные, так и эксклюзивные — в одном кортеже:

```rust
use apex_scheduler::{Scheduler, StageLabel};

// Plain-fn система — Bevy-стиль 1:1, БЕЗ макроса. Параметры:
// Res<T> / ResMut<T> / Query<Q> / EventReader<E> / EventWriter<E> /
// &mut Commands / Single<Q> / Option<Single<Q>>.
// Access выведен, имя — из имени функции. Single — ровно один матч:
// система ПРОПУСКАЕТСЯ в кадрах с 0 или >1 матчами (Bevy 1:1);
// Option<Single> — None при нуле, пропуск только при >1.
// Write-форма запроса ⇒ параметр `mut q` + for_each_mut:
fn movement(dt: Res<DeltaTime>, mut q: Query<(&Velocity, &mut Position)>) {
    q.for_each_mut(|_, (vel, mut pos)| pos.x += vel.x * dt.0);
}

let mut sched = Scheduler::new();

// move_player — параллельная (system!), load_level — эксклюзивная (system! + world:&mut World).
// Имена выведены из fn; маркер-дизамбигуация различает их автоматически.
sched.add_systems(StageLabel::Update, (movement, move_player, load_level));
sched.add_systems(StageLabel::Update, WaveSpawner::default());   // стейтфул, значением
```

> **Plain-fn vs `system!` — где какая семантика.** В plain-fn пути семантика
> Bevy 1:1: `Res<T>`/`ResMut<T>` — ресурсы, компоненты живут внутри
> `Query<…>` (включая `&T`/`&mut T`-формы), `&mut Commands` — отложенные
> команды (планировщик сам ставит apply-точку). В `system!` же `&T` означает
> РЕСУРС — ловушка для Bevy-мигранта; в plain-fn её нет. `system!` остаётся
> рекомендованным диалектом для систем с состоянием (`struct {…}` удобнее
> Bevy `Local<T>`). Plain-fn системы без захватов — кандидаты ASD row-split
> (как stateless `system!`); замыкания с захватами планируются целиком.

Для условий/имён/доступа-замыканий доступны конструкторы `sys`/`seq`/`par`/`par_access` из `apex_scheduler`:

```rust
use apex_scheduler::{sys, seq, par, par_access};

sched.add_systems(StageLabel::Update, (
    sys("movement", movement_system),                     // явное имя + AutoSystem
    sys("ai", ai_system).run_if(|w| !is_paused(w)),       // с условием
    seq("cleanup", |world: &mut World| { /* ... */ }),    // sequential замыкание
    par("log", |_: SystemContext| println!("tick")),      // closure без доступа (advanced)
    // par_access — advanced: доступ объявлен в access_desc!, поэтому write-запрос берётся через
    // ctx.query_unchecked (escape для закрытых-по-декларации замыканий):
    par_access("physics", access_desc!(read<Vel>, write<Pos>),
        |ctx| unsafe { ctx.query_unchecked::<(&Vel, &mut Pos)>() }.for_each_mut(|_, (v, mut p)| p.x += v.x)),
));
```

| Способ | Тип системы |
|---|---|
| bare `movement` (plain-fn) | обычная `fn` с Bevy-параметрами — имя из fn, access из параметров |
| bare `move_player` | `system!` (параллельная) — имя из fn |
| bare `load_level` | `system!` + `world:&mut World` (эксклюзивная) — имя из fn |
| `sys(name, struct)` | AutoSystem / `system!` struct с явным именем |
| `seq(name, fn)` | эксклюзивное замыкание `FnMut(&mut World)` |
| `par(name, closure)` | parallel-замыкание без доступа *(advanced)* |
| `par_access(name, access, closure)` | parallel-замыкание с явным `AccessDescriptor` *(advanced)* |

Кортежи принимают до 12 элементов. Имена используются для `chain()`, `before()`/`after()`, event
pipeline и `apply_deferred()`. **`add_systems(label, …)` — единственный вход регистрации**
(ревизия API 2026-06-12: зоопарк `add_auto_system`/`add_par*`/`add_*_to_stage`/`add_startup_*`
удалён — всё выражается конструкторами `sys`/`seq`/`par`/`par_access` + bare-идентификаторами).

### 6.0a Run Conditions — условное выполнение систем

Система может быть пропущена в зависимости от состояния мира. Apex предлагает два способа задания условий:

| Метод | Для чего | Планировщик видит доступ? |
|---|---|---|
| `.run_if(closure)` | 90% случаев — простые проверки | Нет (opaque) |
| `.run_if_cond(typed_cond)` | Нужен автопорядок систем | Да — `access()` → dependency edges |

**Closures** — простой и быстрый способ (тот же API что и раньше):

```rust
sched.add_systems(StageLabel::Update, (
    sys("movement", movement_system)
        .run_if(|w| !w.resource::<GameState>().paused)   // AND-композиция
        .run_if(|w| w.try_resource::<u32>().is_some()),   // оба должны быть true
));
```

**Typed conditions** — планировщик знает какие данные читает условие. Если система B пишет в ресурс, который читает условие системы A — планировщик автоматически поставит их в разные Stage (WriteRead конфликт):

```rust
use apex_scheduler::{sys, conditions};

sched.add_systems(StageLabel::Update, (
    // Одно typed-условие — планировщик видит read<GamePhase>
    sys("movement", movement_system)
        .run_if_cond(conditions::resource_equals(GamePhase::Playing)),

    // AND-комбинация typed условий — оба должны быть true
    sys("ai", ai_system)
        .run_if_cond(conditions::resource_equals(GamePhase::Playing))
        .run_if_cond(conditions::any_with_component::<Enemy>()),

    // Tuple AND — оба условия typed, access автоматически мержится
    sys("damage", damage_system)
        .run_if_cond((
            conditions::resource_exists::<Player>(),
            conditions::resource_equals(GamePhase::Playing),
        )),

    // Инвертирование через .not()
    sys("idle_ai", idle_ai)
        .run_if_cond(conditions::resource_exists::<Paused>().not()),

    // Смешанный подход — opaque closure для простого, typed для access
    sys("physics", physics_system)
        .run_if(|w| w.try_resource::<Config>().map(|c| c.enabled).unwrap_or(true))
        .run_if_cond(conditions::any_with_component::<PhysicsBody>()),
));
```

**OR-комбинация** — `.or_else()` (closure) и `.or_else_cond()` (typed):

```rust
sys("respawn", respawn_system)
    .or_else(|w| w.try_resource::<u32>().map(|&n| n == 0).unwrap_or(false))
    .or_else(|w| w.try_resource::<u32>().map(|&n| n > 100).unwrap_or(false));
// Выполнится если n == 0 ИЛИ n > 100
```

> **`or_else` первым условием** — это всё условие системы: `respawn.or_else(a).or_else(b)` = `a ИЛИ b`.
> У системы без условий дерево «всегда истина», и `or_else` его заменяет, а не дописывает альтернативу
> к «всегда» (раньше такая система выполнялась каждый кадр). `run_if_cond`, `or_else`, `or_else_cond`
> и `par_for_each_used` вызываются прямо на функции-системе; готовые условия и трейт `Condition`
> (`.not()`) — в `apex_scheduler::prelude`.
>
> **Порядок проверки.** Условия проверяются по порядку и останавливаются на первом решающем. Условие
> со счётчиком (`every_n_frames`, `run_until`) считает кадры, на которых его СПРОСИЛИ: после ложного
> условия его не спрашивают, и счётчик стоит. Если оно должно считать каждый кадр — ставьте его первым.

**Условия** (opaque и typed) оцениваются на **главном потоке до** запуска stage'а. Когда `false` — система пропускается целиком (не создаются ASD-таски, ноль CPU).

**Встроенные условия** (модуль `conditions`) — **все возвращают typed struct с `access()`** (используйте с `run_if_cond`):

| Функция | Тип условия | `access()` |
|---|---|---|
| `resource_exists::<T>()` | typed | `read<T>` |
| `resource_equals(value)` | typed | `read<T>` |
| `resource_changed::<T>()` | typed — ресурс записан с прошлой проверки условия (паника с именем, если ресурса нет) | `read<T>` |
| `resource_exists_and_changed::<T>()` | typed — то же, `false` без ресурса | `read<T>` |
| `resource_added::<T>()` | typed — ресурс добавлен с прошлой проверки (`false` без ресурса) | `read<T>` |
| `any_with_component::<T>()` | typed | `read<T>` |
| `run_until(n)` | typed (opaque access) | empty |
| `every_n_frames(n)` | typed (opaque access) | empty |
| `not(cond)` | typed (наследует access) | = `cond.access()` |

### 6.0b Scope Conditions — условия на группу систем

Условие применяется ко всем системам, зарегистрированным внутри `scoped()`-блока
(по выходе из блока скоуп восстанавливается; вложенные скоупы комбинируются по AND):

```rust
sched.scoped(|s| {
    // Все системы внутри наследуют это условие (AND с их собственными)
    s.run_condition(|w| !w.resource::<GameState>().paused);

    s.add_systems(StageLabel::Update, (
        sys("movement", movement),
        sys("ai", ai)
            .run_if_cond(conditions::any_with_component::<Enemy>()),
        sys("damage", damage),
    ));
    // movement: paused=false
    // ai:      paused=false AND any_enemy
    // damage:  paused=false
});
```

### 6.0c Apply Deferred — применение команд в том же кадре

Обычно команды (spawn/despawn/insert) применяются **после** завершения stage'а. `apply_deferred()` создаёт точку синхронизации внутри stage'а:

```rust
sched.add_systems(StageLabel::Update, seq("spawner", |world| { world.spawn(...); }));
sched.apply_deferred();  // ★ команды spawner'а применены к миру

sched.add_systems(StageLabel::Update, (
    sys("camera", camera),   // ✅ видит только что созданные entity
    sys("ai", ai),           // ✅ видит только что созданные entity
));
```

`apply_deferred()` работает на этапе **compile()** — Stage разбивается на под-Stage. Горячий цикл `run()` не знает о split'е — **ноль runtime overhead**.

#### 6.0c.1 Авто-apply через `HAS_DEFERRED` + `chain()`

`system!` макрос автоматически выставляет `const HAS_DEFERRED = true` при обнаружении параметра `cmd: Cmd`. Если такие системы объединены в `chain()` — планировщик **сам** вставляет точку синхронизации (compile-time split). Ручной `apply_deferred()` не нужен:

```rust
system! {
    fn spawner(cmd: Cmd) {
        cmd.spawn((Enemy, Position { x: 0.0, y: 0.0 }));
    }
}

let mut sched = Scheduler::new();
sched.add_systems(StageLabel::Update, (
    spawner,    // bare-идентификатор system! (имя из fn)
    seq("camera", move |world: &mut World| {
        // ✅ видит заспавненные Enemy — Commands уже применены
        let count = Query::<&Enemy>::new(world).iter().count();
        assert!(count > 0);
    }),
));
sched.chain(&["spawner", "camera"]).unwrap();
// ↑ compile() видит has_deferred + explicit_ordering → авто-split
```

| Способ | Когда | Что делать |
|---|---|---|
| Ручной `apply_deferred()` | sequential системы, `world.spawn()` | Вызвать явно |
| Авто-apply | `system!` + `cmd: Cmd` + `chain()` | Ничего — compile сам вставит split |
| `run_sequential()` | Тесты, отладка | Commands работают (per-stage apply) |
| `run()` | Production | Commands работают (per-thread + per-stage apply) |

### 6.0d FixedUpdate — фиксированный шаг симуляции

Стадия `StageLabel::FixedUpdate` шагает по аккумулятору ресурса
`apex_scheduler::FixedTime` (0..N раз за кадр, остаток переносится; каждый шаг
со своим применением команд и флашем событий):

```rust
use apex_scheduler::FixedTime;

world.insert_resource(FixedTime::from_hz(60.0));   // в движке App вставляет сам
// раз в кадр, до run():
world.resource_mut::<FixedTime>().accumulate(frame_dt); // App кормит Time.delta_seconds

sched.add_systems(StageLabel::FixedUpdate, physics_step); // dt шага = FixedTime.dt
```

- `max_steps_per_frame` (default 8) — защита от «спирали смерти», излишек
  отбрасывается; `overstep_fraction()` — коэффициент интерполяции рендера;
- БЕЗ ресурса `FixedTime` стадия выполняется один раз за кадр (как раньше);
- DtConditioner (apex-window) кондиционирует ВХОДНОЙ dt — аккумулятор работает
  поверх него штатно, `FixedTime.dt` независим.

### 6.0e App-состояния — `State<S>` / `NextState<S>`

Состояния поверх run conditions: `in_state` / `on_enter` / `on_exit`
(переход применяется в начале кадра — кадр видит одно состояние;
enter/exit-условия истинны ровно один кадр):

```rust
use apex_scheduler::{init_state, in_state, on_enter, on_exit, NextState};

#[derive(Clone, Copy, PartialEq, Eq)]
enum GameState { Menu, Playing }

init_state(&mut world, &mut sched, GameState::Menu); // или app.add_state(GameState::Menu)

sched.add_systems(StageLabel::Update, (
    SystemConfig::fn_sys(menu_ui).run_if(in_state(GameState::Menu)),
    SystemConfig::fn_sys(spawn_level).run_if(on_enter(GameState::Playing)),
    SystemConfig::fn_sys(save_game).run_if(on_exit(GameState::Playing)),
));

// Переход — из любой системы:
world.resource_mut::<NextState<GameState>>().set(GameState::Playing);
```

### 6.1 `system!` макрос — единый для всех систем

`system!` — **единственный** макрос объявления систем (параллельных и эксклюзивных).
Доступен через `use apex_core::prelude::*`. Режим выбирается по параметрам:

- **Параллельная система** — доступ выведен из параметров (`Read`/`Write`/ресурсы/события);
  генерируется `impl AutoSystem`. Планировщик сам распараллеливает её с непересекающимися системами.
- **Эксклюзивная система** — если среди параметров есть `world: &mut World`, генерируется
  `impl ExclusiveSystem` с полным `&mut World`. Объявляет **FULL access** (конфликтует со всем) и
  исполняется планировщиком в одиночку (sync-точка). `world: &mut World` **нельзя комбинировать** с
  другими data-параметрами — макрос даёт понятную compile-ошибку.

> Это замена удалённого `sequential_system!`: один макрос на оба режима. Имя системы выводится из
> идентификатора `fn` (не нужно дублировать строкой).

> **Как выводится доступ:** макрос анализирует типы параметров:
> - `q: (&A, &mut B)` → `type Query = (...)`
> - `name: Res<T>` → `ResRead<T>` · `name: ResMut<T>` → `ResWrite<T>` — **как в plain-fn**
>   (bare `&T`/`&mut T` как ресурс — compile-ошибка с подсказкой; у Bevy `&T` означает
>   компонент запроса, двойная семантика была ловушкой мигранта)
> - `name: &[E]` / `EventReader<E>` → `Listen<E>` (чтение) · `name: &mut Vec<E>` / `EventWriter<E>` → `Emit<E>` (`.send()`)
> - `name: Cmd` → отложенные команды (буфер системы), не конфликтует; в системе — не больше одного
> - `world: &mut World` → **эксклюзив (FULL)**
>
> Планировщик автоматически выводит `AccessDescriptor`. Для событий `Emit<E>`→`Listen<E>` гарантирует порядок.

#### Параллельная система — без состояния

```rust
use apex_core::system;
use apex_core::prelude::*;

system! {
    fn movement_system(
        q: (&Velocity, &mut Position),
        keys: Res<Input<KeyCode>>,
    ) {
        // ВАЖНО: &mut T выдаёт smart-pointer Mut<T> → нужен for_each_mut и `mut pos`
        // (как `for mut x in &mut q` в Bevy); на DerefMut стампится change-tick.
        q.for_each_mut(|_, (vel, mut pos)| {
            if keys.pressed(KeyCode::A) { pos.x -= vel.x; }
        });
    }
}
// Регистрация (имя выведено из fn):
//   sched.add_systems(StageLabel::Update, movement_system);
```

#### Эксклюзивная система — `world: &mut World`

```rust
system! {
    fn load_level(world: &mut World) {
        world.spawn((Position::default(), Player));
        world.insert_resource(LevelLoaded(true));
        // полный доступ: world.query::<_>(), world.get_mut::<_>(), world.send_event(...)
    }
}
// Регистрация — bare-идентификатором (имя из fn), в т.ч. в общем кортеже
// с параллельными; условия — через SystemConfig::exclusive(load_level).run_if(…):
//   sched.add_systems(StageLabel::PostUpdate, (move_player, load_level));
```

> `world: &mut World` нужен для структурных операций, требующих немедленной видимости
> (рекурсивный despawn, массовая перестройка архетипов, Lua-скриптинг, snapshot/restore). Внутри
> тела используйте методы `world` напрямую. Для отложенных операций из параллельной системы —
> предпочитайте `cmd: Cmd`.

#### Полный набор параметров (параллельная)

```rust
system! {
    fn full_featured(
        q: (&Position, &mut Velocity),   // query
        keys: Res<Input<KeyCode>>,               // resource read (bare &T — ошибка)
        exit: ResMut<Exit>,                      // resource write
        events: &[CollisionEvent],               // event reader (биндится EventReader'ом)
        out: &mut Vec<DamageEvent>,              // event writer (.send())
        cmd: Cmd,                                // commands (отложенные)
        crew: Related<ChildOf>,                  // связи вида ChildOf (чтение)
        __whole: WholeWorld,                     // NEEDS_WHOLE_WORLD
    ) {
        for ev in events.iter() { /* ... */ }
        out.send(DamageEvent { target: e, amount: 10.0 });
        cmd.despawn(e);
        log::info!("Crew of {:?}: {}", e, crew.targets_of(e).count());
    }
}
```

`ctx: Ctx` в этот набор не входит: контекст читает **весь мир** (любой ресурс и любую компоненту), поэтому
система с `Ctx` объявляет весь мир — планировщик не ставит её рядом ни с одной системой, у которой есть
доступ, — и **не может иметь пишущего параметра**: `Ctx` рядом с `ResMut<T>` или `(&mut T,)` отказывается
при регистрации (CTX-READS, как `&World` рядом с изменяемым параметром в Bevy). Где стоит `Ctx` среди
параметров — не важно (раньше `Ctx` последним параметром не объявлял ничего и шёл рядом с писателем того,
что читал). Что тело читает через `ctx`, берите параметрами: ресурс — `Res<T>`, сущности — запросом,
связи — `Related<R>`.

#### Система со состоянием

```rust
// Все поля с дефолтами → генерируется Default, регистрируется значением.
system! {
    struct WaveSpawner {
        wave: u32 = 1,
        enemies_spawned: u32 = 0,
    }
    fn run(s: &mut Self, cmd: Cmd, dt: Res<Time>) {
        if s.wave <= 5 {
            cmd.spawn((Enemy, Position::default()));
            s.enemies_spawned += 1;
        }
    }
}
// Регистрация: sched.add_systems(StageLabel::Update, WaveSpawner::default());

// Поля БЕЗ дефолтов (U.5) → Default НЕ генерируется, поля `pub` — конструируйте сами.
system! {
    struct Accumulator { cfg: SpawnConfig }      // нет `= ...`
    fn run(s: &mut Self, cmd: Cmd) {
        cmd.spawn((Enemy, s.cfg.spawn_point));
    }
}
// Регистрация: sched.add_systems(StageLabel::Update, Accumulator { cfg });
```

#### Видимость, атрибуты и что именно объявляет макрос (ADR-022)

Каждая форма принимает внешние атрибуты (в том числе doc-комментарии и `#[cfg]`) и видимость.
Поэтому системы можно разложить по модулям, а расписание собрать в другом месте:

```rust
// combat/systems.rs
system! {
    /// Интегрирует скорость корабля.
    pub fn integrate(q: (&mut Body, &Pilot)) {
        q.for_each_mut(|_, (mut b, p)| { b.x += p.cmd; });
    }
}

// lib.rs
sched.add_systems(StageLabel::tag("sim"), combat::systems::integrate);
```

**Форма без состояния объявляет функцию**, которая возвращает систему:
`fn integrate() -> impl AutoSystem` (эксклюзивная форма — `impl ExclusiveSystem`). Её передают по
имени, как и раньше: `add_systems(stage, integrate)`, `sys("имя", integrate)`,
`.after(integrate)`. Типизированной целью `.before`/`.after` может быть и эксклюзивная система.
Под каким именем система зарегистрирована и упорядочивается (`chain(&["integrate", …])`), решает имя
функции.

Имя функции не занимает пространство образцов, поэтому система `pilot` не мешает привязке
`|_, (mut body, pilot)|` или `let pilot = …` где угодно в модуле. До 2026-10-16 макрос объявлял
unit-структуру `pilot`, и такие привязки не компилировались (E0530).

> **Миграция.** Код, который обращался к системе как к значению или типу (`integrate.run(ctx)`,
> `<integrate as AutoSystem>::name()`), теперь вызывает функцию: `integrate()`. Регистрация,
> упорядочивание и `sys(…)` не меняются.

> **Публичная система с состоянием** может быть видна не шире своих компонентов: её
> `impl AutoSystem` называет их в `type Query`, и `pub struct` с приватным компонентом — ошибка
> E0446. Сделайте структуру `pub(crate)` или компоненты публичными. Форма без состояния прячет
> компоненты за `impl AutoSystem`, поэтому `pub fn` годится и для приватных компонентов.

#### Полная таблица параметров `system!`

| Параметр | Семантика / associated type | Примечание |
|----------|------------------------------|------------|
| `q: (&A, &mut B, With<C>, Without<D>, MaybeWrite<E>)` | `type Query` | `&mut T` → итерация `Mut<T>` (нужен `mut`-биндинг) |
| `q: (&A,)` (1-кортеж) | `type Query = (&A,)` | одиночный компонент — ВСЕГДА кортеж; bare `q: &A`/`q: &mut A` — compile-ошибка (ловушка «ресурс», см. ниже) |
| `name: Res<T>` | `ResRead<T>` | ресурс (чтение); bare `&T` — compile-ошибка |
| `name: ResMut<T>` | `ResWrite<T>` | ресурс (запись); bare `&mut T` — compile-ошибка |
| `name: &[E]` / `EventReader<E>` | `Listen<E>` | чтение событий; в обоих написаниях тело получает `EventReader<E>`: `.read()` — прочитать, `.iter()` — итератор без продвижения (`.iter().map(..)` работает), `.as_slice()` — срез |
| `name: &mut Vec<E>` / `EventWriter<E>` | `Emit<E>` | запись событий (`.send()`) |
| `name: Cmd` | `const HAS_DEFERRED = true` | отложенные команды, не конфликтует |
| `name: Related<R>` | *(none — связи меняются только между стадиями)* | связи вида `R`, чтение |
| `name: Ctx` | `NEEDS_WHOLE_WORLD`, `CONTEXT_READS = Whole` | `&SystemContext`; читает весь мир, пишущие параметры рядом — отказ |
| `__whole: WholeWorld` | `const NEEDS_WHOLE_WORLD = true` | весь SubWorld (без ASD-чанков) |
| `world: &mut World` | **ExclusiveSystem (FULL)** | **только один**; не комбинируется с другими |
| `s: &mut Self` (+ `struct {…}`) | состояние системы | с/без дефолтов |

При нераспознанном параметре (или `world` + другие) макрос выдаёт `compile_error!` с подсказкой.

> **HAS_DEFERRED и авто-apply:** `system!` с `cmd: Cmd` автоматически выставляет `const HAS_DEFERRED = true`. Если такая система в `chain(&["spawner", "reader"])`, планировщик на `compile()` сам вставляет точку синхронизации — ручной `apply_deferred()` не нужен. Подробнее: [секция 6.0c](#60c-apply-deferred--применение-команд-в-том-же-кадре).

### 6.2 Эксклюзивные системы (миграция с `sequential_system!`)

> ⚠️ **`sequential_system!` удалён.** Используйте `system!` с параметром `world: &mut World`
> (см. §6.1). Один макрос — оба режима.

**Когда нужен `world: &mut World`:**
- рекурсивный despawn, массовые structural changes (немедленная видимость);
- Lua-скриптинг, hot-reload, snapshot/restore;
- редактор / любая логика, которой нужен полный мир.

**Миграция** (было → стало):

```rust
// БЫЛО (удалено):
// sequential_system! {
//     fn cleanup(world: &mut World, events: &[DeathEvent], cmd: Cmd) {
//         for ev in events.iter() { cmd.despawn(ev.entity); }
//         cmd.apply(world); // ручной apply
//     }
// }
// app.add_sequential_system(PostUpdate, "cleanup", cleanup);

// СТАЛО — события/ресурсы читаем напрямую из world, команды не нужны:
system! {
    fn cleanup(world: &mut World) {
        let dead: Vec<DeathEvent> = {
            let mut reader = world.event_reader::<DeathEvent>();
            reader.read().into_iter().copied().collect()
        };
        for ev in dead { world.despawn(ev.entity); }
    }
}
sched.add_systems(StageLabel::PostUpdate, cleanup);
```

**Стейтфул-эксклюзив** (например, Lua-раннер):

```rust
system! {
    struct LuaRunner { engine: ScriptEngine }   // без дефолта — поле pub
    fn run(s: &mut Self, world: &mut World) {
        s.engine.run(world);
    }
}
// let runner = LuaRunner { engine: ScriptEngine::with_dir("scripts/") };
// sched.add_systems(StageLabel::Update, runner);
```

**Регистрация эксклюзивных систем** — bare-идентификатором в
`add_systems(label, (par_sys, excl_sys))` (имя выводится из fn); с условиями —
`SystemConfig::exclusive(sys).run_if(…)`; именованное замыкание — `seq("имя", |world| …)`.

> **Единый вход для эксклюзива.** Bare-идентификатор принимает **любой
> `FnMut(&mut World)`**: struct-маркеры из `system!`, обычные функции
> (`fn name(world: &mut World)` — напр. `propagate_transforms`) и инлайн-замыкания —
> через blanket `impl ExclusiveSystem for FnMut(&mut World)`. Так `propagate_transforms`
> регистрируется так же, как макрос-системы:
> `app.add_systems(StageLabel::PostUpdate, propagate_transforms)`.

> Большинство бывших sequential-систем после исправления change-detection (`Changed<T>` достоверен) и `Cmd` становятся **параллельными** `system!`. Оставляйте `world: &mut World` только там,
> где реально нужен немедленный структурный доступ ко всему миру.

### 6.3 `AutoSystem` — ручная реализация (для понимания)

`AutoSystem` — трейт для параллельных систем. `system!` макрос генерирует его автоматически; ниже показана ручная реализация для понимания механики.
> **Упорядочивание по событиям:** Если система A объявляет `type Events = Emit<CollisionEvent>`, а система B — `type Events = Listen<CollisionEvent>`, то планировщик автоматически гарантирует, что A выполнится до B (A → ребро в графе зависимостей → B). Два `Listen<E>` не конфликтуют и могут выполняться параллельно. Два `Emit<E>` — конфликтуют (порядок записи неопределён).
>
> Поведение можно отключить через [`enable_event_ordering(false)`](#651-управление-упорядочиванием-по-событиям) для обратной совместимости.
>
> **BidirectionalWriteRead:** Если система A пишет T (компонент, читаемый B), а B пишет U (компонент, читаемый A) — планировщик детектит взаимный конфликт чтения-записи. Без явного упорядочивания это приводит к ошибке `CircularDependency` с подсказкой. Для разрешения используйте одно из:
> - `scheduler.chain(&["a", "b"])` — цепочка A → B
> - `scheduler.before("a", "b")` — A до B
> - `scheduler.after("b", "a")` — B после A
> 
> Явный порядок имеет приоритет над авто-детектом: при наличии `before`/`after`/`chain` рёбра, противоречащие указанному направлению, подавляются, и цикла не возникает.

**Только компоненты** (для понимания устройства; рекомендуемый способ — макрос `system!`):

```rust
// Ручная реализация (для понимания):
struct MovementSystem;
impl AutoSystem for MovementSystem {
    type Query = (&'static Velocity, &'static mut Position);
    type Resources = ();
    type Events = ();
    // HAS_DEFERRED = false по умолчанию — система не использует Commands
    // Установите true вручную или используйте system! с cmd: Cmd для авто-обнаружения
    fn run(&mut self, ctx: SystemContext<'_>) { ... }
}

// Рекомендуемый способ — макрос system!:
system! {
    fn movement_system(
        q: (&Velocity, &mut Position),
    ) {
        q.for_each_mut(|_, (vel, mut pos)| {   // &mut Position → Mut<Position>
            pos.x += vel.x * 0.016;
            pos.y += vel.y * 0.016;
        });
    }
}

let mut sched = Scheduler::new();
sched.add_systems(StageLabel::Update, movement_system);
```

**Компоненты + ресурсы + события** (ручная реализация и макрос):

```rust
// Ручная реализация:
struct PhysicsSystem;
impl AutoSystem for PhysicsSystem {
    type Query     = (&Mass, &mut Velocity, &mut Position);
    type Resources = ResRead<PhysicsConfig>;
    type Events    = Emit<CollisionEvent>;
    const HAS_DEFERRED: bool = false;  // не использует Commands
    fn run(&mut self, ctx: SystemContext<'_>) {
        // Ручная реализация — advanced: доступ объявлен в associated-типах, поэтому
        // write-запрос/writer берутся через *_unchecked (declared-access escape).
        let cfg = ctx.resource::<PhysicsConfig>();
        // SAFETY: объявлено в associated-типах; больше никто здесь не заимствует.
        let mut writer = unsafe { ctx.event_writer_unchecked::<CollisionEvent>() };
        unsafe { ctx.query_unchecked::<Self::Query>() }.for_each_mut(|entity, (mass, mut vel, pos)| {
            vel.y -= cfg.gravity * mass.0 * cfg.dt;   // &mut Velocity → Mut → mut
            if pos.y < 0.0 { writer.send(CollisionEvent { entity }); }
        });
    }
}

// Рекомендуемый способ — макрос system!:
system! {
    fn physics_system(
        q: (&Mass, &mut Velocity, &mut Position),
        cfg: Res<PhysicsConfig>,
        writer: &mut Vec<CollisionEvent>,
    ) {
        q.for_each_mut(|entity, (mass, mut vel, pos)| {
            vel.y -= cfg.gravity * mass.0 * cfg.dt;
            if pos.y < 0.0 { writer.send(CollisionEvent { entity }); }
        });
    }
}

sched.add_systems(StageLabel::Update, physics_system);
```

#### 6.1.1 Глобальный доступ (`NEEDS_WHOLE_WORLD`)

Некоторым системам нужен доступ **ко всем entity** мира — например, гравитация (сбор позиций всех тел) или построение пространственных структур. Такие системы несовместимы с ASD-чанкованием — если планировщик разрежет систему на чанки, каждый чанк увидит лишь часть entity и логика сломается.

```rust
// Ручная реализация:
struct OrbitalSystem;
impl AutoSystem for OrbitalSystem {
    type Query = (&'static Position, &'static mut Velocity, &'static Mass, Maybe<Orbits>);
    type Resources = ResRead<SpaceSettings>;
    type Events = ();
    /// Гравитация собирает позиции ВСЕХ тел — ASD-чанкование запрещено.
    const NEEDS_WHOLE_WORLD: bool = true;
    fn run(&mut self, ctx: SystemContext<'_>) { ... }
}

// Рекомендуемый способ — макрос system! с __whole:
system! {
    fn orbital_system(
        q: (&Position, &mut Velocity, &Mass, Maybe<Orbits>),
        __whole: WholeWorld,
    ) {
        // Фаза 1: собираем глобальные данные (все entity). Запрос содержит &mut Velocity
        // ⇒ итерируем через for_each_mut (даже когда фаза только читает):
        let mut bodies: Vec<(Entity, Position, f32)> = Vec::new();
        q.for_each_mut(|entity, (pos, _, mass, _)| {
            bodies.push((entity, *pos, mass.0));
        });
        // Фаза 2: применяем гравитацию
        q.for_each_mut(|_, (pos, vel, mass, orbits)| {
            // ... расчёт сил через bodies ...
        });
    }
}

sched.add_systems(StageLabel::Update, orbital_system);
// ↑ NEEDS_WHOLE_WORLD выставляется макросом автоматически.
```

**Что происходит:** система получает полный SubWorld (все entity), ASD не чанкует. Внутрисистемный `par_for_each` при этом остаётся доступен.

**Для `par_access`-замыканий** — через `.whole_world()`:

```rust
sched.add_systems(StageLabel::Update, par_access(
    "grav",
    access_desc!(write<Velocity>, read<Position>).whole_world(),
    |ctx| { /* глобальный доступ */ },
));
```

> **Когда включать:** система собирает данные ВСЕХ entity (гравитация, BVH, статистика). **Когда НЕ включать:** каждый entity обрабатывается независимо (физика, рендер) — ASD безопасен.

### 6.4 Параллельные системы-замыкания (`par` / `par_access`) — *advanced*

> **Низкоуровневый путь.** Приоритет — типизированные системы (`system!` / plain-fn) через
> `add_systems` (§6.0–6.1). Конструкторы `par(...)`/`par_access(...)` нужны для **сырых
> замыканий с динамическим доступом**; регистрируются тем же `add_systems`.

**Без доступа к компонентам** (логирование, отладка):

```rust
use apex_scheduler::par;

sched.add_systems(StageLabel::Update, par("debug", |_| {
    println!("tick");
}));
```

**С явным доступом** — используйте `access_desc!` для компактного `AccessDescriptor`:

```rust
use apex_core::access_desc;
use apex_scheduler::par_access;

sched.add_systems(StageLabel::Update, par_access(
    "enemy_ai",
    access_desc!(read<Enemy>, write<Velocity>),
    |ctx| {
        // доступ объявлен в access_desc! ⇒ write-запрос через ctx.query_unchecked + for_each_mut
        unsafe { ctx.query_unchecked::<(&Enemy, &mut Velocity)>() }
            .for_each_mut(|_, (_, mut vel)| {   // &mut T → Mut<T> → `mut`
                vel.x *= 0.99;
                vel.y *= 0.99;
            });
    },
));
```

**Система с внутренним `par_for_each`** — пометьте её, чтобы ASD не создавал
дополнительных чанков (избегает oversubscribe rayon thread pool):

```rust
// Для par_access — флаг прямо на AccessDescriptor:
sched.add_systems(StageLabel::Update, par_access(
    "heavy_physics",
    access_desc!(write<Pos>, read<Vel>).par_for_each_used(),
    |ctx| {
        unsafe { ctx.query_unchecked::<(&Vel, &mut Pos)>() }
            .par_for_each_mut(|_, (v, mut p)| { /* CPU-bound расчёты */ });
    },
));

// Для типизированных систем — декларативно, методом .par_for_each_used() на конфиге:
sched.add_systems(StageLabel::Update, sys("heavy_physics", HeavyPhysSys).par_for_each_used());
```

> **`access_desc!(read<T>, write<T>, read_event<T>, write_event<T>)`** — макрос,
> сокращающий `AccessDescriptor::new().read::<T>().write::<T>()`.

### 6.5 Эксклюзивная система-замыкание (вручную)

> **Рекомендуется:** `system!` с `world: &mut World` (§6.2). Ниже — замыкание-вариант для случаев,
> когда удобнее inline-closure.

Эксклюзивная система получает `&mut World` и выполняется строго одна в своём Stage — используется для structural changes (spawn/despawn).

```rust
// Эксклюзивные замыкания — seq("имя", |world| …) в add_systems:
use apex_scheduler::seq;

sched.add_systems(StageLabel::PostUpdate, seq("despawn_dead", |world: &mut World| {
    let deaths: Vec<Entity> = {
        let mut reader = world.event_reader::<DeathEvent>();
        reader.read().into_iter().map(|ev| ev.entity).collect()
    };

    for entity in deaths {
        world.despawn(entity);
    }
}));
```

> **Автоматическое упорядочивание:** Планировщик сам:
> - Группирует параллельные системы в более ранних топологических уровнях, а Sequential — в более поздних, независимо от порядка регистрации.
> - Обеспечивает порядок событий: все `Emit<E>` выполняются до `Listen<E>` (разные Stage), несколько `Listen<E>` — параллельно.
> - **Sequential барьеры используют один dummy-узел** (N+M рёбер вместо N×M) — результат тот же, но `debug_plan_verbose()` чище.
> - **Предупреждение о позднем Startup:** `add_systems(Startup, …)` после завершения Startup-этапа пишет `log::warn!` (система не выполнится).
>
> Регистрируйте системы в любом порядке — `compile()` выстроит оптимальную группировку. Явный порядок (`chain`/`before`/`after`) имеет приоритет над автоматическим.

### 6.6 Компиляция и запуск планировщика

```rust
let mut sched = Scheduler::new();

// Регистрация — порядок не важен, планировщик сам переупорядочит:
sched.add_systems(StageLabel::Update, (
    sys("physics", PhysicsSystem),
    sys("health_clamp", HealthClampSystem),
    sys("movement", MovementSystem),
    damage_apply,     // bare-идентификаторы system! — имя из fn
    despawn_dead,
    stats_update,
));

// Явное упорядочивание (рекомендуется):
sched.chain(&["damage_apply", "health_clamp", "despawn_dead", "stats_update"]).unwrap();
// damage_apply → health_clamp → despawn_dead → stats_update

// Точечное упорядочивание:
sched.before("ai", "render").unwrap();   // ai до render
sched.after("render", "input").unwrap(); // render после input

// Компиляция — строит граф, проверяет циклы, группирует в Stage:
sched.compile().expect("circular dependency detected");

// Диагностика плана:
println!("{}", sched.debug_plan());

// Игровой цикл: run сам продвигает тик (на каждую стадию) и флашит события после каждой стадии
sched.run(&mut world);

// Последовательный запуск (тесты/отладка):
sched.run_sequential(&mut world);
```

> **`compile_with_world()`:** Доступен метод `compile_with_world(&mut self, world: &World)`, который заполняет имена компонентов в диагностике планировщика до компиляции:
>
> ```rust
> sched.compile_with_world(&world).expect("circular dependency detected");
> ```
>
> Разница с `compile()`: `compile_with_world()` также заполняет имена типов мира — компонентов и ресурсов, — так что `debug_plan_verbose()` пишет `Position`, `Gravity` вместо `<unnamed type>`. Типы, появившиеся позже, именуются при следующем `run()`.
>
> В выводе плана строка **`Group N [...] (Update)`** — это группа систем, которые могут выполняться одновременно; стадия (`Update` и др.) состоит из одной или нескольких групп. Для кода, а не для глаз: `plan_groups()` отдаёт имена систем по группам в порядке выполнения, `system_name(id)` — имя системы по её `SystemId`.

#### 6.4.1 Группировка систем по этапам (StageLabel)

Этапы (`StageLabel`) — механизм группировки систем с гарантированным порядком выполнения. В отличие от явных `add_dependency()` между каждой парой систем, этапы задают порядок **групп** одной строкой.

**Краткий конструктор `StageLabel::tag()`:**

```rust
use apex_scheduler::StageLabel;

// Вместо:
StageLabel::Custom("physics".to_string());

// Теперь:
StageLabel::tag("physics");
```

**Регистрация в свой этап** — явная метка в `add_systems`:

```rust
sched.add_systems(StageLabel::tag("input"), (
    sys("read_keys", ReadKeys),
    sys("parse", Parse),
));

sched.add_systems(StageLabel::tag("sim"), (
    sys("physics", Physics),
    sys("ai", AI),
));
```

**Порядок этапов (`configure_stages()`):**

```rust
sched.configure_stages(vec![
    StageLabel::tag("input"),
    StageLabel::tag("sim"),
    StageLabel::tag("render"),
]);
// input → sim → render → остальные (включая default)
```

**Пример: два плагина, независимые друг от друга:**

```rust
// Plugin A — знает только свой этап
fn plugin_a(sched: &mut Scheduler) {
    sched.add_systems(StageLabel::tag("input"), sys("read_keys", ReadKeys));
    sched.add_systems(StageLabel::tag("render"), sys("draw", Draw));
}

// Plugin B — тоже знает только свой этап
fn plugin_b(sched: &mut Scheduler) {
    sched.add_systems(StageLabel::tag("sim"), (
        sys("physics", Physics),
        sys("ai", AI),
    ));
}

// App — одна строка порядка:
sched.configure_stages(vec![
    StageLabel::tag("input"),
    StageLabel::tag("sim"),
    StageLabel::tag("render"),
]);

// Результат: input → sim (physics + ai параллельно) → render
```

> **Как это работает:** `StageLabel` — это enum (Startup, First, PreUpdate, FixedUpdate, Update, PostUpdate, Last, Custom). `StageLabel::tag()` — краткий конструктор для `Custom`. `configure_stages()` задаёт порядок этапов — системы с неуказанными этапами выполняются после всех указанных. **Значит, список выше ставит и стандартные `Startup`/`First`/`Update` ПОСЛЕ `render`** — `configure_stages` перечисляет все этапы, чьё место важно. Скоуп-условий это не касается — см. `scoped()` (§6.0b).
>
> **Свой этап рядом со стандартным** — `insert_stage_before` / `insert_stage_after`: остальные этапы остаются на местах (основа — заданный порядок или `StageLabel::standard_order()`):
> ```rust
> sched.insert_stage_before(StageLabel::Update, StageLabel::tag("ai")); // ... PreUpdate → ai → Update ...
> ```
> Без места свой этап выполняется после `Last`.

**Порядок этапов — сам по себе упорядочивание (ADR-021).** Этапы исполняются строго друг за
другом, и между ними всегда сброс. Поэтому две системы из этапов, которые порядок ранжирует, уже
упорядочены, какие бы данные они ни делили:

```rust
sched.add_systems(StageLabel::tag("sim"), integrate);   // пишет Body, читает Pilot
sched.add_systems(StageLabel::tag("ai"), steer);        // пишет Pilot, читает Body
sched.configure_stages(vec![StageLabel::tag("sim"), StageLabel::tag("ai")]);
sched.compile()?;   // integrate → steer, без chain/before
```

Ранжированы:
- **с `configure_stages`** — любые два разных этапа: перечисленные идут в порядке списка,
  неперечисленные после них, по имени;
- **без него** — этапы с разным приоритетом (`Startup → First → PreUpdate → FixedUpdate → Update →
  PostUpdate → Last → Custom`).

Два этапа `Custom` **без** `configure_stages` не ранжированы. Они делят приоритет, и планировщик
перемежает их системы по графу зависимостей. Там конфликт между этапами требует явного порядка, как
внутри одного этапа (§6.4.2).

Конфликт с системой более раннего этапа не дробит этап: системы этапа, которые не делят данных
между собой, остаются в одной параллельной группе.

#### 6.4.2 Явное упорядочивание систем

Планировщик автоматически строит рёбра на основе access-дескрипторов (`&T`, `&mut T`, etc.). Но когда две системы «пинг-понг» читают/пишут компоненты друг друга (гравитация читает Position и пишет Velocity, физика читает Velocity и пишет Position), возникает `BidirectionalWriteRead` — планировщик не может автоматически определить порядок и сигнализирует об ошибке.

Для разрешения конфликтов используется явное упорядочивание, которое имеет **приоритет** над авто-детектом:

```rust
sched.add_systems(StageLabel::Update, (
    sys("gravity", GravitySystem),
    sys("physics", PhysicsSystem),
));

// Способ 0: ТИПИЗИРОВАННЫЕ цели на конфиге (golden path) — цель = сама
// система (fn-item или AutoSystem-значение), имя ребра выводится из ТИПА:
// опечатка ломает компиляцию, а не молча теряет ребро. Работает для систем,
// зарегистрированных под своим типовым именем (bare add_systems); для
// переименованных `sys("имя", …)`-регистраций цель остаётся строкой.
sched.add_systems(StageLabel::Update, (GravitySystem, PhysicsSystem.after(GravitySystem)));

// Способ 1: .chain() — цепочка систем (рекомендуется)
sched.chain(&["gravity", "physics"]).unwrap();

// Способ 2: .before() — «a до b»
sched.before("gravity", "physics").unwrap();

// Способ 3: .after() — «a после b»
sched.after("physics", "gravity").unwrap();

// Все три эквивалентны: gravity всегда выполняется до physics
```

**API явного упорядочивания:**

| Метод | Пример | Семантика |
|---|---|---|
| `chain(names)` | `sched.chain(&["a", "b", "c"])` | Цепочка: a → b → c (основной способ) |
| `before(name, name)` | `sched.before("a", "b")` | a выполняется до b |
| `after(name, name)` | `sched.after("b", "a")` | b выполняется после a |
| `independent(names)` | `sched.independent(&["a","b"])` | Порядко-независимы: не падать на BidirectionalWriteRead, сериализовать детерминированно (§6.6) |

Все методы принимают строковые имена систем (имена из `sys("имя", …)`/`seq("имя", …)` или
выведенные из fn для bare-идентификаторов). При отсутствии системы с указанным именем
возвращается `SchedulerError::SystemNotFound`.

**Как это работает:** при вызове `.before("a", "b")` планировщик сохраняет пару `(a, b)` во внутреннем множестве `explicit_orderings`. При обнаружении `BidirectionalWriteRead` между `a` и `b` на шаге построения графа — рёбра, противоречащие явному порядку, **подавляются** (не добавляются в граф). Цикл не возникает, системы выполняются в указанном порядке.

Всё это — про системы **одного этапа** (или этапов `Custom` без `configure_stages`). Системы
ранжированных этапов упорядочивает сам порядок этапов (§6.4.1), и явный порядок между ними не нужен.
Если же явный порядок **противоречит** порядку этапов, `compile()` возвращает
`SchedulerError::OrderingAgainstStages` с именами обеих систем и обоих этапов: такой порядок
исполнить нельзя, а молча его не выполнить было бы хуже (до 2026-10-16 так и было). Пары из
`independent()` порядка не просят, поэтому порядок этапов их не нарушает.

**Сообщение об ошибке** при `BidirectionalWriteRead` без явного порядка:

```
grav <-> phys, phys <-> grav
  Hint: resolve with scheduler.chain(&["a", "b"]),
  scheduler.before("a", "b"), or scheduler.after("b", "a")
```

**`independent(&[...])` — когда порядок не важен (2026-06-16).** Если перекрёстный конфликт реальный,
но порядок выполнения для логики **безразличен** (и не хочется выдумывать искусственный
`before`/`after`), объявите системы порядко-независимыми:

```rust
sched.independent(&["grav", "phys"]);  // компилируется; порядок детерминирован (по регистрации)
```

Планировщик не падает, а сериализует пару в **детерминированном порядке регистрации** (конфликт по
данным всё равно исключает параллельный запуск — гонок нет; `independent` лишь снимает требование
*явно выбрать* направление). В отличие от Bevy `ambiguous_with` (произвольный порядок) детерминизм
сохраняется — важно для replay/netcode. Строгость по умолчанию НЕ ослабляется: без явного указания
`BidirectionalWriteRead` по-прежнему ошибка.

#### 6.5.1 Управление упорядочиванием по событиям

По умолчанию планировщик автоматически гарантирует, что системы с `Emit<E>` выполняются до систем с `Listen<E>`. Это поведение можно отключить:

```rust
// Отключить событийное упорядочивание:
sched.enable_event_ordering(false);

// Включить обратно (по умолчанию true):
sched.enable_event_ordering(true);
```

При `enable_event_ordering(false)` порядок Emit/Listen не определён планировщиком — системы могут выполняться параллельно, если нет других конфликтов. Используйте для:
- Обратной совместимости со старым кодом
- Максимизации параллелизма, если порядок событий не важен

> **Важно:** `enable_event_ordering(false)` не влияет на компонентные и ресурсные конфликты — только на событийные (`Emit<E>` / `Listen<E>`). После вызова метода планировщик автоматически перекомпилирует граф при следующем `compile()`.

### 6.6a Детерминированный параллельный спавн — `set_deterministic_spawn`

По умолчанию при параллельном выполнении несколько систем, спавнящих entity через `Commands`,
резервируют id из общего атомарного счётчика — порядок id зависит от того, в каком порядке rayon-потоки
успели дёрнуть резерв, т.е. **недетерминирован** run-to-run (как и в Bevy). Для record/replay,
rollback-netcode и детерминированных golden-тестов это включается опцией:

```rust
sched.set_deterministic_spawn(true);
```

Как это работает: каждой command-системе стадии выдаётся приватный **блок** id-пространства с
детерминированной базой (по рангу системы в стадии). Внутри блока система резервирует id приватным
счётчиком — без contention и детерминированно. Вместе с rank-упорядоченным применением команд это даёт
**идентичное присвоение entity-id run-to-run** при одинаковом стартовом snapshot + входах. Присвоение
не зависит от того, выбрал ли планировщик SEQ- или PAR-путь (блоки сеются в обоих). Приятный бонус:
приватный счётчик убирает contention общего атомика → массовый параллельный спавн становится **быстрее**.

Блоки **reuse-aware**: `reserve_block` сперва переиспользует освобождённые слоты (в детерминированном
порядке), затем добирает свежие; незаспавненный хвост блока возвращается в reuse-пул после стадии. Поэтому
детерминизм держится и под **despawn+respawn churn**, а id-пространство остаётся ограниченным (не растёт).

**Граница гарантии (продаём ровно то, что держим):**
- ✅ **Гарантируем: single-binary детерминизм, включая churn** — один и тот же бинарь при одинаковом старте
  + входах воспроизводит идентичное присвоение id (в т.ч. переиспользование освобождённых слотов при
  spawn+despawn), идентичный порядок применения команд и iteration-independent результат. Достаточно для
  record/replay и rollback на одной машине/бинаре; id-пространство ограничено (без утечки под churn).
- ✅ **Спайки в пределах эскроу — тоже детерминированы.** Каждый сеемый блок = адаптивный размер
  (пик × 2) плюс **эскроу-margin** (половина блока) — приватный rank-детерминированный хвост. Спайк,
  превысивший адаптивный блок, тянет детерминированные id из эскроу вместо общего пути. Так гарантия
  покрывает не только steady-state, но и реалистичные спайки (примерно до 3× наблюдённого пика).
  Неиспользованный эскроу возвращается в reuse-пул (id-пространство ограничено).
- ⚠ **Граница — спайк за пределами блок+эскроу:** если система за кадр спавнит больше, чем вместили
  блок И эскроу (очень крупный всплеск), избыток берётся из общего пути — недетерминирован **тот
  кадр**. Но это теперь **громко**: печатается предупреждение и растёт счётчик
  `Scheduler::deterministic_overflow_count` (не молчаливая деградация). Следующий кадр блок растёт и
  детерминизм восстанавливается. Бесконечный детерминированный overflow сознательно не реализован —
  эскроу покрывает практические спайки.
- ❌ **Вне scope:** битовая FP-идентичность и кросс-платформенный/кросс-компиляторный детерминизм
  (отдельная ось: `fma`/денормали/`fast-math`) — НЕ заявляем.

По умолчанию опция **выключена** — обычные проекты платят ноль (путь резерва не меняется).

### 6.7 `SystemContext` — *advanced*

> **Золотой путь — типизированные параметры системы** (`Query`, `Res`/`ResMut`, `EventReader`/
> `EventWriter`, `&mut Commands` — см. §6.0–6.1). `SystemContext` нужен только в ручной реализации
> `AutoSystem` и в `par`/`par_access`-замыканиях. Мутабельный доступ через `ctx` **не декларируется**
> планировщику, поэтому идёт через `#[doc(hidden)]`-методы `*_unchecked` — `unsafe fn` (UNCHECKED-ESCAPES):
> их можно звать ТОЛЬКО когда доступ уже объявлен (типами `AutoSystem` или `access_desc!`) и никакое
> другое заимствование того же значения из `ctx` не живо, иначе это гонка или два `&mut`.
>
> **Чтение через `ctx` тоже сверяется с объявленным (CTX-READS).** Планировщик ставит системы рядом по
> тому, что они ОБЪЯВИЛИ; необъявленное чтение через `ctx.resource`/`ctx.query` шло рядом с системой,
> которая это пишет. Теперь в теле ручного `AutoSystem`, `par`/`par_access`-замыкания и динамической
> системы каждый безопасный читатель (`query`, `query_changed`, `query_relation`, `query_wildcard`,
> `resource`, `try_resource`) проверяет тип по объявленному доступу и паникует с именем системы и
> типа. Фильтры `With`/`Without` данных не читают и объявления не требуют; `entity_count` и чтение связей
> (`targets_of`, `target_of`, `has_relation`) — тоже. Объявить всё сразу — `NEEDS_WHOLE_WORLD = true`
> (`AccessDescriptor::whole_world()`): система читает что угодно и идёт одна. `#[doc(hidden)]`
> `world_ref` (отдаёт `&World` мимо проверки) — `unsafe fn`.

`SystemContext` даёт read-only доступ к Query, ресурсам и событиям; write-доступ — через
declared-access escape (`*_unchecked`).

```rust
fn run(&mut self, ctx: SystemContext<'_>) {
    // Read-only Query (Q: ReadOnlyWorldQuery):
    ctx.query::<&Velocity>()
        .for_each(|entity, vel| { /* ... */ });

    // Write-запрос — только через declared-access escape (доступ объявлен в type Query):
    unsafe { ctx.query_unchecked::<(&Vel, &mut Pos)>() }
        .for_each_mut(|_, (v, mut p)| { /* ... */ });

    // Ресурсы (чтение — обычный API):
    let cfg = ctx.resource::<PhysicsConfig>();          // Res<T> — паникует если нет
    if let Some(stats) = ctx.try_resource::<FrameStats>() {  // Option<Res<T>>
        println!("frame: {}", stats.frame);
    }
    // Запись ресурса — declared-access escape:
    let mut s = unsafe { ctx.resource_mut_unchecked::<FrameStats>() };  // ResMut<T>
    s.frame += 1;

    // События (чтение И запись из ctx — declared-access escape; благословенный
    // путь из системы — параметры EventReader<E> / EventWriter<E>):
    let reader     = unsafe { ctx.event_reader_unchecked::<DamageEvent>() };  // EventReader<T>
    let mut writer = unsafe { ctx.event_writer_unchecked::<DeathEvent>() };   // EventWriter<T>
    writer.send(DeathEvent { entity });

    ctx.entity_count(); // -> usize

    // Thread-local Commands (unsafe: два живых `&mut` одного буфера — UB; в системе берите
    // параметр `&mut Commands` / `cmd: Cmd`):
    let commands = unsafe { ctx.commands() };
    commands.despawn(entity);
    commands.insert(entity, NewComponent { value: 42 });
}
```

> **`ctx.commands()`** (`unsafe fn`: два вызова — два живых `&mut` одного буфера) возвращает `&mut Commands` для текущего потока. В параллельных системах каждая
> система получает собственный экземпляр `Commands` (безопасно — `Commands` не `Sync`); команды применяет
> планировщик после Stage. Метод устраняет необходимость вручную создавать `Commands` внутри `par_for_each`.

### 6.9 `EventPipelineBuilder`

`EventPipelineBuilder` — строитель конвейера событий. Создаётся через `Scheduler::event_pipeline::<E>()`, применяется через `.build()`.

**Методы:**

| Метод | Описание |
|-------|----------|
| `produced_by(name)` | Добавить систему-производитель по имени (требует `Emit<E>`) |
| `consumed_by(name)` | Добавить систему-потребитель (требует `Listen<E>`) |
| `build(sched)` | Применить зависимости к планировщику |
| `build_validated(sched) -> Result<(), Vec<PipelineValidationError>>` | Применить с проверкой ролей |

**Правила построения зависимостей:**

- `Producer` → зависит от предыдущей не-Consumer стадии, становится новым барьером
- `Consumer` → зависит от последнего Producer-барьера, НО не от других Consumer — они параллельны

**Пример:** `cargo run -p apex-examples --example events` — цепочка «столкновение → урон → броня → рана → здоровье и звук» без построителя конвейера: планировщик сам ставит писателя события перед его читателями (построитель называет системы строками и ничего к этому не добавляет).

---

### 6.8 `SystemParam` — типобезопасные параметры систем

`SystemParam` — трейт, стоящий **за** типизированными параметрами систем: именно он превращает
`Res<T>`/`Query<Q>`/`EventReader<E>`-параметры plain-fn и `system!` в доступ к миру. Его можно
использовать и напрямую — объявить набор параметров типом-кортежем и извлечь одним вызовом. Это
**advanced**-механизм (полезен для портирования Bevy-рендера, где `RenderCommand::Param: SystemParam`);
в обычных системах пишите параметры напрямую.

#### Базовое использование

```rust
use apex_core::prelude::*;
// QueryParam / CommandsParam — не в prelude: их единственное применение — небезопасное извлечение.
use apex_core::{CommandsParam, QueryParam};

// Набор параметров как тип-кортеж из маркеров:
type MyParams = (
    ResRead<DeltaTime>,                            // → Res<'_, DeltaTime>
    QueryParam<(&Vel, &mut Pos)>,           // → Query<'_, '_, (&Vel, &mut Pos)>
    Listen<CollisionEvent>,                        // → EventReader<'_, CollisionEvent>
);

fn my_system(ctx: &SystemContext<'_>) {
    // fetch_unchecked — declared-access escape (#[doc(hidden)]): сверки декларации нет,
    // вызывать только когда доступ объявлен (тип MyParams и есть декларация).
    let (dt, mut q, events) = unsafe { ctx.fetch_unchecked::<MyParams>() };
    // ... используем dt, q, events
}
```

#### Маркеры параметров

| Маркер | Что возвращает `fetch_unchecked()` | Соответствует |
|--------|--------------------------|--------|
| `ResRead<T>` | `Res<'w, T>` (иммутабельная ссылка) | `Res<T>`-параметр |
| `ResWrite<T>` | `ResMut<'w, T>` (мутабельная ссылка) | `ResMut<T>`-параметр |
| `Listen<E>` | `EventReader<'w, E>` (чтение событий) | `EventReader<E>`-параметр |
| `Emit<E>` | `EventWriter<'w, E>` (отправка событий) | `EventWriter<E>`-параметр |
| `QueryParam<Q>` | `Query<'w, '_, Q>` (запрос компонентов) | `Query<Q>`-параметр |
| `CommandsParam` | `&'w mut Commands` (структурные изменения) | `&mut Commands`-параметр |
| `Extract<QueryParam<Q>>` | `Query<'w, '_, Q>` (read-only, из MainWorld) | доступ к MainWorld (§12.1.1) |
| `Extract<ResRead<T>>` | `Res<'w, T>` (из MainWorld) | доступ к MainWorld |
| `Extract<Listen<E>>` | `EventReader<'w, E>` (из MainWorld) | доступ к MainWorld |

#### Кортежи

Маркеры комбинируются в кортежи до 12 элементов. `access()` автоматически сливает декларации доступа от всех элементов — планировщик видит полную картину.

```rust
// 1 элемент
type P1 = ResRead<DeltaTime>;

// 2 элемента
type P2 = (ResRead<DeltaTime>, QueryParam<(&Vel, &mut Pos)>);

// 4 элемента
type P4 = (
    ResRead<DeltaTime>,
    ResWrite<FrameStats>,
    QueryParam<(&Vel, &mut Pos)>,
    Emit<CollisionEvent>,
);

// Пустой набор (нет параметров)
type P0 = ();

// Использование:
fn my_system(ctx: &SystemContext<'_>) {
    let (dt, stats, mut q, mut writer) = unsafe { ctx.fetch_unchecked::<P4>() };
    // dt: Res<'_, DeltaTime>
    // stats: ResMut<'_, FrameStats>
    // q: Query<'_, '_, (&Vel, &mut Pos)>
    // writer: EventWriter<'_, CollisionEvent>
}
```

#### Параметры одной системы не пересекаются (PARAM-SELF-CONFLICT)

Все параметры системы строятся на один запуск, поэтому два из них не могут брать одно значение, если
хоть один его пишет: два `ResMut<T>`, `Res<T>` рядом с `ResMut<T>`, `Query<&mut A>` рядом с `Query<&A>`,
читатель и писатель одного типа событий (и два читателя — у системы один курсор на тип), `Commands`
дважды. Такая система отказывается **при регистрации** — паника называет систему, оба параметра и общее
значение (как `error[B0001]` в Bevy). Проверяются plain-fn системы (по `SystemParam::param_accesses`,
один `ParamAccess` на параметр, кортеж — по элементу) и `AutoSystem`/`system!` (запрос, каждый ресурс,
каждый тип событий); второй `cmd: Cmd` в `system!` — ошибка компиляции.

Два запроса по одной компоненте допустимы, если их фильтры не могут выполняться вместе: `With<M>` (или
терм `&M`/`&mut M`) у одного и `Without<M>` у другого — общей сущности у них нет. `Changed<T>`/`Added<T>`
читают тики, которые пишет `&mut T`, и считаются чтением `T`; `Or` разводит только тем, что требуют все
его ветви.

```rust
// Отказ: на сущности с Player оба запроса берут её Position.
fn chase(mut hunters: Query<&mut Position>, prey: Query<&Position, With<Player>>) { /* ... */ }
// Допуск: Without<Player> разводит запросы.
fn chase_apart(mut hunters: Query<&mut Position, Without<Player>>, prey: Query<&Position, With<Player>>) { /* ... */ }
```

Своя реализация `SystemParam` по умолчанию сообщает доступ из `access()` без границ сущностей: проверка
с ней может отказать лишнее, но не пропустит пересечения; точнее — переопределить `param_accesses`.

#### Использование в Bevy RenderCommand (портирование)

`SystemParam` — ключ к портированию Bevy `RenderCommand<P>` трейта:

```rust
trait RenderCommand<P: PhaseItem> {
    type Param: SystemParam;  // ← типы ресурсов, нужные команде

    fn render<'w>(
        item: &P,
        pass: &mut wgpu::RenderPass<'static>,
        param: <Self::Param as SystemParam>::Item<'w>,
    ) -> RenderCommandResult;
}

// Конкретная команда:
impl<P: PhaseItem> RenderCommand<P> for DrawMesh {
    type Param = (ResRead<GpuResourceCache>, ResRead<Assets<Mesh>>);

    fn render<'w>(
        item: &P,
        pass: &mut wgpu::RenderPass<'static>,
        (cache, meshes): (Res<'w, GpuResourceCache>, Res<'w, Assets<Mesh>>),
    ) -> RenderCommandResult { /* ... */ }
}
```

#### Отличия от Bevy SystemParam

| Bevy | ApexForge_ECS |
|------|------|
| `SystemParam` с разделением `State`/`Fetch` | `fetch_unchecked(ctx)` напрямую (declared-access escape) |
| `#[derive(SystemParam)]` proc-макрос | Типы-маркеры + кортежи (без макроса) |
| `Query<&T, &mut U>` через SystemParam | `QueryParam<(&T, &mut U)>` |
| Интегрирован в планировщик | Ортогонален: `system!` (параллельный/эксклюзивный) работает независимо |

#### `Extract<P>` — Bevy-совместимый доступ к MainWorld

`Extract<P>` позволяет extract-системам **прозрачно читать данные из другого мира** (MainWorld),
временно вставленного как ресурс (§12.1.1). Это порт Bevy `Extract<T>` SystemParam; извлекается тем же
`ctx.fetch_unchecked`. Доступ read-only.

```rust
use apex_core::prelude::*;

// Extract-система: читает камеры и ресурс из MainWorld, пишет результат в текущий мир.
type ExtractCams = (
    Extract<QueryParam<(&Camera, &GlobalTransform)>>,  // → Query из MainWorld
    Extract<ResRead<ShadowQuality>>,                             // → Res из MainWorld
);

fn extract_cameras(ctx: &SystemContext<'_>) {
    let (q, shadow) = unsafe { ctx.fetch_unchecked::<ExtractCams>() };
    let mut out = unsafe { ctx.resource_mut_unchecked::<ExtractedCamera>() };
    for (_, (cam, transform)) in q.iter() {   // iter() выдаёт item
        *out = ExtractedCamera::new(cam, transform, *shadow);
    }
}
```

**Как это работает:** во время extract-стадии render-мир содержит временный ресурс `MainWorld` (§12.1.1).
`Extract<P>` читает `Res<MainWorld>` из текущего мира и применяет внутренний `SystemParam P` к main-миру —
прозрачно для вызывающего кода.

**Доступные комбинации `Extract<P>`:**

| P | Что читает из MainWorld |
|---|---|
| `QueryParam<(&A, &B)>` | Компоненты (любой WorldQuery) |
| `ResRead<T>` | Ресурс |
| `Listen<E>` | События |

---

## 7. Commands

### 7.1 Commands

`Commands` буферизуют structural changes (spawn/despawn/insert/remove) для применения после завершения текущей итерации.

```rust
let mut cmds = Commands::new();

// Буферизация команд во время Query:
Query::<(&Health, &Position)>::new(&world)
    .for_each(|entity, (hp, pos)| {
        if hp.current <= 0.0 {
            cmds.despawn(entity);
        }
    });

// Применение всех команд за один проход:
cmds.apply(&mut world);

// Все поддерживаемые операции:
cmds.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 1.0, y: 0.0 }));
cmds.despawn(entity);
cmds.insert(entity, NewComponent { value: 42 });
cmds.remove::<OldComponent>(entity);

// Relations:
cmds.add_relation(entity, ChildOf, parent);
cmds.remove_relation(entity, Owns, target);
cmds.add_relation_batch(vec![e1, e2, e3], ChildOf, root);

// Произвольная команда:
cmds.add(|world: &mut World| { world.insert_resource(MyRes(42)); });
```

> **Совет:** `Commands::with_capacity(n)` — предаллоцирует буфер для `n` команд. Используйте, когда заранее знаете примерное количество команд.

### 7.1.1 `EntityCommands` — id сразу + декларативные иерархии (2026-06-16)

`spawn()` возвращает **`EntityCommands`** — билдер, дающий настоящий `Entity` сразу (через атомарную
резервацию, 1:1 Bevy `Commands::spawn`) и позволяющий цепочкой довешивать компоненты, связи и
**детей** — декларативно, в plain-fn системах, без эксклюзивного `&mut World`:

```rust
fn setup(cmd: &mut Commands) {
    // id() — настоящий cross-frame Entity (можно сохранить в ресурс/компонент).
    let player = cmd.spawn((Transform::default(), Health(100))).id();

    // Иерархия декларативно: каждый child получает связь ChildOf → родитель.
    cmd.spawn((Transform::default(), Name("ring")))
        .with_children(|c| {
            c.spawn((Transform::default(), Sprite));
            c.spawn((Transform::default(), Sprite));
        })
        .insert(Visible);             // цепочка: довесить компонент родителю

    // Билдер для уже существующей entity:
    cmd.entity(player).set_parent(root).insert(Armed);

    // Перепривязка СУЩЕСТВУЮЩИХ entity (для редактора/геймплея):
    cmd.entity(squad).add_children(&[soldier_a, soldier_b]); // усыновить имеющиеся
    cmd.entity(soldier_a).remove_parent();                   // отвязать от родителя
    cmd.entity(squad).clear_children();                      // отвязать всех детей (не удаляя)

    // Массовый спавн ОДНИМ резервированием — возвращает id (для частиц/толпы):
    let bullets: Vec<Entity> = cmd.spawn_batch((0..100).map(|_| (Transform::default(), Bullet)));
}
```

Методы `EntityCommands`: `id()`, `insert(c)`, `remove::<T>()`, `add_relation(kind, target)`,
`set_parent(parent)` (связь `ChildOf`), `add_child(e)`/`add_children(&[…])` (усыновить существующие),
`remove_parent()`/`clear_children()` (отвязать; резолв на apply), `with_children(|c| …)` (спавн детей,
вложенность любой глубины), `despawn()`. `ChildSpawner::spawn` внутри `with_children` сам навешивает
`ChildOf` → родитель. `Commands::spawn_batch(iter) -> Vec<Entity>` — массовый спавн однотипных Bundle
одним атомарным резервированием (1:1 Bevy `spawn_batch`, но с возвратом id).

> **Когда id валиден.** В системе (через `&mut Commands`/`CommandsParam`) резерватор привязывается
> автоматически — `id()` отдаёт настоящий `Entity`. У standalone `Commands::new()` (ручной/тестовый
> путь) привяжите его: `cmds.set_reserver(world.entity_reserver())`; без него `id()` = `Entity::PLACEHOLDER`,
> а `spawn` аллоцирует id на `apply` (старое поведение; `cmd.spawn(x);` без чтения результата работает
> всегда). Зарезервированная entity «не жива» до `apply` (как Bevy до sync-точки) — в запросах
> появится после применения команд.

> **Резервация переиспользует освобождённые слоты.** `cmd.spawn()` не растит память
> безгранично под churn'ом: резерватор сперва переиспользует слоты, освобождённые `despawn`'ом
> (аренда свободных слотов, переарендуется на sync-точке), а свежие индексы выдаёт лишь при их
> исчерпании — `EntityAllocator.records` ≈ ПИК одновременных entity, а не сумма-всех-спавнов. Спавн
> тысяч пуль/частиц через `Commands` + despawn безопасен по памяти.

> **Группировка insert-бёрстов.** Бёрст ПОДРЯД идущих `insert`'ов на одну entity
> (`cmds.insert(e, A); cmds.insert(e, B); cmds.insert(e, C)`) применяется группой — **один**
> archetype move на всю пачку вместо move-на-компонент (~1.4× быстрее apply на бёрст-паттерне).
> Порядок применения команд сохраняется; дубликат компонента в пачке — выживает последний.
> Вывод для кода: добавляете несколько компонентов одной entity — кладите команды подряд.

> **Перезапись существующего компонента дропает старое значение.** До 2026-06-11
> `world.insert(e, X)` поверх уже существующего `X` молча терял старое значение —
> Drop-типы (String, Vec, Arc, хэндлы) утекали. Теперь старое значение корректно
> дропается на всех путях (одиночном, групповом, `insert_raw`).

> **Параллелизм:** В параллельных системах (см. [раздел 13](#13-параллелизм)) каждая система получает собственный экземпляр `Commands` — это безопасно, т.к. `Commands` не `Sync`. Два `despawn()` одного entity — второй вызов будет no-op. `Commands` не должен пересекать границу параллельного вызова — применяйте `cmds.apply()` после завершения параллельного блока.

> **`DeferredQueue` удалён.** Ранее существовал отдельный тип `DeferredQueue` для динамических операций с raw `ComponentId`. Теперь вся функциональность объединена в `Commands`: используйте `cmds.remove_raw(entity, component_id)` и `cmds.insert_raw(entity, component_id, value)` для динамических случаев.

---

## 8. Relations (связи между entity)

Relations позволяют создавать иерархии, ownership и произвольные связи между entity.

**Модель хранения (с рефакторинга 2026-06-11):** пара `(kind, target)` НЕ
является компонентом и не входит в состав архетипа. Связи живут в двух индексах мира:
subject-индекс (`entity → её пары`, target хранится целиком — index + generation) и
target-индекс (`(kind, target) → subjects`). Следствия:

- `add_relation`/`remove_relation` — O(1)-вставки в индексы, БЕЗ архетипного перехода
  и без влияния на кэш запросов; иерархия любого размера не плодит архетипов;
- `targets_of(kind, parent)` — O(числа детей);
- **связь никогда не переживает свой target**: `despawn(target)` вычищает все пары,
  где entity — target, а generation в индексах гарантирует, что переиспользованный
  `entity.index` не вернёт чужие связи;
- `add_relation` с МЁРТВЫМ subject или target — no-op с `warn` в лог (такая связь
  никогда не была бы вычищена корректно).

### 8.1 Встроенные виды связей

```rust
// Встроенные RelationKind:
// ChildOf — иерархия (cascade delete при уничтожении parent)
// Owns    — ownership
// Likes   — произвольная связь

// Добавление связи:
world.add_relation(child, ChildOf, parent);
world.add_relation(player, Owns, sword);

// Проверка:
world.has_relation(child, ChildOf, parent) // -> bool

// Получение target:
let parent_entity = world.target_of(child, ChildOf); // -> Option<Entity>

// Итерация по дочерним entity:
for child in world.targets_of(ChildOf, parent) {
    println!("child: {:?}", child);
}

// Удаление связи:
world.remove_relation(child, ChildOf, parent);

// Уничтожение иерархии: для cascade-видов (ChildOf) достаточно обычного despawn —
// все subjects уничтожаются каскадом (итеративно, без рекурсии):
world.despawn(root);

// Явный рекурсивный вариант работает для ЛЮБОГО вида связи (включая не-cascade):
world.despawn_recursive(ChildOf, root); // удаляет root + всех потомков
```

**Семантика despawn(target):** для видов с
`cascade_delete_on_target_despawn() == true` (например, `ChildOf`) subjects
уничтожаются вместе с target; для остальных видов (например, `Owns`) subjects
живут дальше, но связь вычищается из индексов — `target_of` вернёт `None`.

### 8.1a Порядок детей (sibling order) — гарантия и управление (ADR-008)

Список subjects каждой пары `(kind, target)` **упорядочен**, и порядок — публичная
гарантия для ВСЕХ видов связей:

- `add_relation` добавляет в КОНЕЦ; удаление сохраняет порядок остальных;
- `targets_of` выдаёт детей ровно в этом порядке;
- snapshot/restore воспроизводит порядок точно (см. §10);
- эксклюзивный re-parent (`ChildOf` на нового родителя) добавляет в конец списка
  нового родителя.

Явное управление порядком (UI z-order, «переместить ребёнка вверх/вниз» в
редакторе, детерминированная сборка сцены):

```rust
// Вставить/переставить на позицию (clamp по длине списка):
world.insert_relation_at(child, ChildOf, parent, 0);      // ensure-at: нет связи — создаст,
                                                          // есть — чистая перестановка
let moved = world.set_relation_index(child, ChildOf, parent, 2); // только перестановка;
                                                          // false, если связи нет (не создаёт)
let pos = world.relation_index(child, ChildOf, parent);   // -> Option<usize>
```

Перестановка — чистое изменение порядка: хуки `on_relation_add/remove` НЕ
вызываются (набор рёбер не меняется).

> **Исключение (осознанное):** `query_relation`/`query_wildcard` порядок детей НЕ
> сохраняют — они перегруппировывают subjects по архетипам ради скорости выборки.
> Нужны и порядок, и данные — итерируйте `targets_of` + точечный `get`.

### 8.1.1 Массовое добавление Relations

```rust
// Массовое добавление одинаковой relation от множества субъектов к одному target.
let subjects = vec![entity1, entity2, entity3];
world.add_relation_batch(&subjects, ChildOf, parent);
```

> **Производительность:** `add_relation` не делает структурных изменений,
> поэтому batch — это просто bulk-вставка в индексы (O(N)); отдельный цикл
> `add_relation()` стоит столько же. API сохранён для удобства и обратной совместимости.

### 8.2 Пользовательские RelationKind

```rust
// Создание своего типа связи:
#[derive(Clone, Copy)]
struct Targets;  // "атакует"

impl RelationKind for Targets {
    // Опционально: cascade delete — удалять subject при удалении target?
    fn cascade_delete_on_target_despawn() -> bool { false }
}

world.add_relation(archer, Targets, goblin);
```

### 8.3 Query по Relations

```rust
// Найти всех entity с ChildOf-связью к конкретному parent:
for (entity, pos) in world.query_relation::<ChildOf, &Position>(ChildOf, parent) {
    println!("child {:?} at ({}, {})", entity, pos.x, pos.y);
}

// Wildcard — все entity с любым ChildOf-target:
for (entity, hp) in world.query_wildcard::<ChildOf, &Health>(ChildOf) {
    println!("entity with parent: {:?}", entity);
}
```

### 8.4 Relations через `system!` макрос

Внутри `system!` связи читаются параметром `Related<R>`, пишутся через `cmd: Cmd`. `Related` не объявляет
доступа — индексы связей меняются только через `&mut World` (команды между стадиями, эксклюзивные
системы), — поэтому стоит рядом с любыми пишущими параметрами. В plain-fn системе — тот же
`Related<R>`.

```rust
system! {
    fn parent_system(
        roots: (&Root,),
        children: Related<ChildOf>,
        owners: Related<Owns>,
        cmd: Cmd,
        speed: ResMut<Speed>,
    ) {
        roots.for_each(|root, _| {
            for child in children.targets_of(root) {
                // Чтение и запись связей в одной системе:
                if owners.has_relation(child, root) {
                    cmd.remove_relation(child, Owns, root);
                }
            }
        });
        speed.0 += 1.0;
    }
}
```

`query_relation`/`query_wildcard` (сущности со связью + их компоненты) есть у `ctx: Ctx` — но `Ctx`
читает весь мир и не сочетается с пишущими параметрами (§6).

В эксклюзивной системе (`system!` с `world: &mut World`) — те же методы прямо на `world`:

```rust
system! {
    fn cleanup_orphans(world: &mut World) {
        let orphans: Vec<_> = world.targets_of(ChildOf, root)
            .filter(|&child| !world.has_relation(child, Owns, root))
            .collect();
        for child in orphans {
            world.despawn_recursive(ChildOf, child);
        }
    }
}
```

### 8.5 Чтение Relations через SystemContext / World

Методы доступны на `World`, на `SystemContext` (через `ctx: Ctx` в `system!`) и — `targets_of`,
`target_of`, `has_relation`, без аргумента вида — на параметре `Related<R>`:

| Метод | Возвращает | Описание |
|-------|-----------|----------|
| `query_relation<R, Q>(kind, target)` | `RelationIter<Q>` | Entity с relation R к target + компоненты Q |
| `query_wildcard<R, Q>(kind)` | `RelationIter<Q>` | Entity с любым relation R + компоненты Q |
| `targets_of<R>(kind, parent)` | `impl Iterator<Item = Entity>` | Все субъекты relation R к parent |
| `has_relation<R>(subject, kind, target)` | `bool` | Проверка наличия связи |
| `target_of<R>(subject, kind)` | `Option<Entity>` | Найти target для subject |

### 8.6 Запись Relations через Commands

| Метод Commands | Тип команды | Аллокация |
|---------------|-------------|-----------|
| `add_relation(subject, kind, target)` | Function pointer | Нет |
| `remove_relation(subject, kind, target)` | Function pointer | Нет |
| `add_relation_batch(subjects, kind, target)` | Замыкание (Box) | Box |

---

### 8.7 Хуки связей

Наблюдатели за появлением/исчезновением/перестановкой пар вида `R`. На каждый вид и событие
можно регистрировать **несколько** хуков (fan-out) — они вызываются в порядке регистрации
(например, UI-раскладка и редактор независимо наблюдают `ChildOf`):

```rust
world.on_relation_add::<ChildOf>(|w, subject, target| {
    /* пара (subject ─ChildOf→ target) добавлена */
});
world.on_relation_remove::<ChildOf>(|w, subject, target| {
    /* пара исчезла: явный remove_relation ИЛИ вычистка при despawn
       subject'а/target'а (включая каскад) — entity могут быть уже мертвы */
});
world.on_relation_reorder::<ChildOf>(|w, subject, target| {
    /* ЧИСТАЯ перестановка среди сиблингов (§8.1a): set_relation_index или
       insert_relation_at существующей пары; add/remove при этом НЕ вызываются
       (набор рёбер не изменился) — новая позиция: w.relation_index(...) */
});
```

Дисциплина та же, что у хуков компонентов (§5.2.10): вызов после завершения операции на
консистентном мире, структурные операции из хука разрешены. Без подписчиков — нулевая
стоимость на горячих путях `add_relation`/despawn (один bool-гейт). Отличие от хуков
компонентов: у `on_add::<T>` — один хук на тип (fan-out через события), у relation-хуков —
несколько (у иерархии несколько независимых подписчиков — доказанный кейс).

## 9. EntityTemplate

EntityTemplate — программные шаблоны сущностей. Позволяют определить многократно используемый «рецепт» создания entity с заданными компонентами, параметрами и родительской связью.

### 9.1 Трейт `EntityTemplate`

```rust
use apex_core::template::{EntityTemplate, TemplateParams, TemplateRegistry};

// Определение шаблона для врага:
struct MonsterTemplate {
    base_hp: f32,
}

impl EntityTemplate for MonsterTemplate {
    fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
        // Параметры вызова могут переопределить поля:
        let hp = params.get::<HpParam>().copied().unwrap_or(self.base_hp);

        let entity = world.spawn((
            Position { x: 0.0, y: 0.0 },
            Health { current: hp, max: self.base_hp },
            Enemy,
        ));
        entity
    }

    // Опционально: привязать к родителю
    fn parent(&self) -> Option<Entity> {
        None
    }
}
```

### 9.2 `TemplateRegistry` и регистрация

`TemplateRegistry` хранится в `World` и управляет всеми зарегистрированными шаблонами.

```rust
// Регистрация:
let template = MonsterTemplate { base_hp: 100.0 };
world.register_template("Monster", template);

// Проверка:
assert!(world.template_registry().has("Monster"));
```

### 9.3 Параметры шаблонов (`TemplateParams`)

Параметры позволяют переопределять значения при каждом спавне. `TemplateParams` использует **типизированные ключи** вместо строковых — ошибки в именах и типах обнаруживаются на этапе компиляции.

```rust
use apex_core::template::{TemplateParams, TemplateParam};

// Определение типизированных параметров:
struct HpParam;
impl TemplateParam for HpParam { type Value = f32; }

// Создание параметров:
let params = TemplateParams::new()
    .set::<HpParam>(150.0);

// Спавн из шаблона:
let boss = world.spawn_template_with("Monster", &params)
    .expect("template not found");
```

#### 9.3.1 Параметры, задающие компонент префаба

Параметр, у которого `component_type_name()` называет компонент, задаёт значение этого компонента у **корневой** entity префаба — и в `PrefabLoader::instantiate(.., Some(&params))`, и при спавне префаба, зарегистрированного как шаблон (`spawn_template_with`). Имя — полное имя типа, как его пишет `std::any::type_name` и файл префаба; значение должно сериализоваться в JSON-форму компонента, поэтому `Value` обычно — сам тип компонента:

```rust
struct MonsterHealth;
impl TemplateParam for MonsterHealth {
    type Value = Health;
    fn component_type_name() -> &'static str {
        std::any::type_name::<Health>()  // "my_game::Health" — как type_name в префабе
    }
}

let params = TemplateParams::new().set::<MonsterHealth>(Health { current: 200.0, max: 200.0 });

let boss = loader.instantiate(&mut world, &monster, &[], None, Some(&params))?;  // через загрузчик
let boss2 = world.spawn_template_with("MonsterPrefab", &params);               // через шаблон
```

Правила:
- параметр **заменяет** компонент, который у корня префаба есть, и **никогда не добавляет** новый: параметр, назвавший компонент, которого у корня нет, пропускается с предупреждением в логе (добавить компонент — per-copy override, аргумент `overrides`);
- параметры действуют **только на корень**; дети сохраняют свои значения и overrides, записанные для них в родительском префабе;
- приоритет на корне, от младшего: компоненты префаба → параметры → per-copy `overrides`.

Значение сериализуется в JSON в момент `set::<P>()`. Параметры без `component_type_name()` (по умолчанию `""`) префабом не применяются — их читают шаблоны через `get::<P>()`. `json_overrides_iter()` возвращает пары `(&str, &serde_json::Value)` параметров, называющих компонент.

### 9.4 Спавн через `Commands`

`Commands` поддерживает отложенный спавн из шаблона — полезно внутри систем, когда нельзя делать структурные изменения напрямую.

```rust
let mut cmds = Commands::new();
cmds.spawn_template("Monster");
cmds.spawn_template_with("Monster", params.clone());
cmds.apply(&mut world);
```

### 9.5 `EntityTemplate::parent()` — иерархии через шаблоны

Если шаблон переопределяет `parent()`, entity автоматически получает `ChildOf`-связь при спавне:

```rust
struct ChildTemplate {
    parent_entity: Entity,
}

impl EntityTemplate for ChildTemplate {
    fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
        world.spawn((Position { x: 10.0, y: 0.0 },))
    }

    fn parent(&self) -> Option<Entity> {
        Some(self.parent_entity)
    }
}

// При спавне child сразу получает ChildOf к parent:
let child = world.spawn_template_with("Child", &TemplateParams::new());
```

### 9.6 Макрос `impl_entity_template!`

Реализует `EntityTemplate` для типа телом-замыканием (`this` — сам шаблон, `world`, `params`); регистрация — как обычно, `register_template`:

```rust
use apex_core::impl_entity_template;

impl_entity_template!(MonsterTemplate, |this, world, params| {
    let hp = params.get::<HpParam>().copied().unwrap_or(this.base_hp);
    world.spawn((Health { current: hp, max: this.base_hp },))
});
world.register_template("Monster", MonsterTemplate { base_hp: 100.0 });
```

---

## 10. Сериализация

`apex-serialization` предоставляет механизм сохранения/загрузки состояния мира. Сериализуются только компоненты, явно зарегистрированные через `register_component_serde`.

### 10.1 Настройка

```rust
use apex_serialization::{WorldSerializer, WorldSnapshot};
use serde::{Serialize, Deserialize};

// Только Serialize + Deserialize компоненты:
#[derive(Serialize, Deserialize, Clone, Copy)]
struct Position { x: f32, y: f32 }

#[derive(Serialize, Deserialize, Clone, Copy)]
struct Health { current: f32, max: f32 }

// Не сериализуемый компонент (runtime данные):
struct RenderHandle(u64);  // нет derive Serialize

// Регистрация:
world.register_component_serde::<Position>(); // → в снэпшот
world.register_component_serde::<Health>();   // → в снэпшот
world.register_component::<RenderHandle>();   // → НЕ в снэпшот
```

### 10.2 Сохранение

```rust
// Создать снэпшот текущего состояния мира:
let snapshot = WorldSerializer::snapshot(&world)
    .expect("serialization failed");

// Сериализовать в JSON:
let json = snapshot.to_json().expect("json failed");

// Записать на диск:
std::fs::write("savegame.json", &json).unwrap();

// Информация о снэпшоте:
println!("entities: {}", snapshot.entities.len());
println!("relations: {}", snapshot.relations.len());
```

#### 10.2.1 Текстовый документ

`to_json()` пишет документ, который читают и диффают люди (wire-версия 4, ядро ADR-018):

```json
{
  "format": "apex-world",
  "version": 4,
  "tick": 17,
  "entities": [
    { "id": 3, "components": { "game::Name": "Door", "game::Health": {"hp":50.0}, "game::Frozen": null } }
  ],
  "relations": [ { "subject": 3, "target": 1, "kind": "apex_core::relations::ChildOf" } ],
  "resources": { "game::Settings": {"volume":0.5} }
}
```

- Компонент или ресурс с JSON-регистрацией записан своим значением **байт в байт**, как его выдали
  serde-функции: загрузка и повторное сохранение не меняют ни одного числа.
- Маркер без данных (голое присутствие) — `null`.
- Компонент или ресурс с бинарной регистрацией у документа нет JSON-написания — он лежит в
  `binary_components` / `binary_resources` массивом байт. Для документов, которые читает человек,
  регистрируйте типы через `register_component_serde_json` / `register_resource_serde_json`.
- Неизвестное поле и тип, названный у сущности дважды, — ошибка чтения, а не молча выброшенные данные.

#### 10.2.2 Бинарная форма (postcard)

Бинарная форма компактнее и быстрее на разборе — для сохранений, которые не читает человек:

```rust
let binary = snapshot.to_binary().expect("binary failed");
std::fs::write("savegame.bin", &binary).unwrap();

let data = std::fs::read("savegame.bin").unwrap();
let restored = WorldSnapshot::from_binary(&data).expect("invalid binary save");
```

Файл начинается магией `APXW` (дифф — `APXD`), затем `postcard` 1.x, первым полем — версия. Более
новая версия — `SerializationError::VersionMismatch`, а не мусорный разбор.

Также доступен универсальный метод `WorldSerializer::write_to_file()`:

```rust
// Сохранение — явное указание формата:
WorldSerializer::write_to_file("savegame.json", &snapshot, SaveFormat::Json).unwrap();
WorldSerializer::write_to_file("savegame.bin", &snapshot, SaveFormat::Binary).unwrap();

// Загрузка — авто-определение по расширению:
let loaded = WorldSerializer::read_from_file("savegame.json").unwrap();
```

> **Размеры и цена** — стенд `cargo run --release -p apex-bench --bin serialization_load`
> (20 000 entity: текст и бинарная форма, restore, дифф, события мостов).

#### 10.2.3 Формат нагрузки, бинарное сохранение, канонический снимок, не-конечные числа (ядро ADR-024, ADR-025)

**Формат нагрузки выбирает запись.** Регистрация называет формат по умолчанию, но тип с обычной
регистрацией умеет все три: текст (`Payloads::Text`), бинарный с именами полей
(`Payloads::Named`) и компактный бинарный (`Payloads::Binary`). Один и тот же мир можно записать
документом для человека и компактным снимком для памяти:

```rust
use apex_serialization::{Payloads, SnapshotOptions, WorldSerializer};

let text = WorldSerializer::snapshot_opts(
    &world,
    &mut apex_core::NoContext,
    &SnapshotOptions { payloads: Payloads::Text, ..Default::default() },
)?;
let compact = WorldSerializer::snapshot_opts(
    &world,
    &mut apex_core::NoContext,
    &SnapshotOptions { payloads: Payloads::Binary, ..Default::default() },
)?;
```

`restore` читает нагрузку функциями её формата, как бы тип ни был зарегистрирован. Тип с
контекст-зависимыми функциями (§10.3.2) существует в одном формате: запрос другого — ошибка
`PayloadFormat`.

> **`Payloads::Binary` — не формат файла сохранения.** `postcard` не хранит имён полей: добавьте
> компоненту поле — и старая нагрузка не прочитается (или прочитается со сдвигом значений). Это
> формат снимка, живущего внутри одного запуска. Сохранение, которое должно пережить обновление
> типов, — текстовый документ или бинарное сохранение с `Payloads::Named` (ниже).

**Бинарное сохранение (ADR-025).** `Payloads::Named` пишет нагрузки в MessagePack, где структура —
словарь имён своих полей (`apex_core::named`). В бинарном контейнере это сохранение, которое
переживает обновление типов и при этом в несколько раз меньше и быстрее текстового:

```rust
// Запись
let opts = SnapshotOptions { payloads: Payloads::Named, ..Default::default() };
let bytes = WorldSerializer::snapshot_opts(&world, &mut apex_core::NoContext, &opts)?.to_binary()?;

// Чтение — как любой бинарной формы; регистрация типов может быть любой
let snap = WorldSnapshot::from_binary(&bytes)?;
WorldSerializer::restore(&mut world, &snap)?;
```

Что можно менять в типе, не теряя старых сохранений:

| Изменение | Старое сохранение |
|---|---|
| Добавить поле с `#[serde(default)]` | читается, поле — значение по умолчанию |
| Добавить поле без `default` | ошибка, называющая поле |
| Убрать или переставить поле | читается |
| Добавить или переставить вариант перечисления | читается |
| Переименовать поле или вариант | не читается — оставьте старое имя через `#[serde(alias = "…")]` |
| Переименовать или перенести сам тип | нагрузка не найдёт типа — нужна миграция документа |

Правила те же, что у текстового документа: имена — в байтах. `inf` и `NaN` здесь пишутся числами
как есть; написание `text::non_finite` на поле не мешает. Одно общее с JSON ограничение: `None` и
`()` — одно и то же пустое значение, поэтому `Option<Option<T>>` не отличит `Some(None)` от `None`.

Стенд ядра, 20 000 сущностей, сохранение целиком: текст — 7,8 МБ, запись 47 мс, чтение с
восстановлением 61 мс; с именами — 2,7 МБ, 17 и 25 мс; `postcard` — 1,7 МБ, 12 и 21 мс. Сжатие
(zstd) почти стирает разницу размеров на диске, но не разницу времени.

**Канонический снимок.** Обычный снимок зависит от истории мира: номера сущностей — индексы
аллокатора, порядок — порядок архетипов. Канонический зависит только от состояния: равные миры дают
равные байты, а мир после загрузки пишет тот же документ, из которого загружен. Нужен для сверки
«сохранил → загрузил → тот же мир», хеша состояния, диффа сохранений.

```rust
// Ключ — то, что вы сами храните стабильным; уникален среди сущностей снимка.
let key = |e: Entity| world.get::<UnitId>(e).unwrap().0;
let snap = WorldSerializer::snapshot_opts(
    &world,
    &mut apex_core::NoContext,
    &SnapshotOptions { canonical: Some(&key), ..Default::default() },
)?;
```

Сущности идут в порядке ключа с номерами 0, 1, 2…; ссылки `Entity` в компонентах с `MapEntities` и
концы связей пишутся этими номерами; компоненты — по имени типа; такт — 0. Ключ, назвавший две
сущности, и ссылка на сущность вне снимка — ошибки (`CanonicalKeyTwice`, `CanonicalOutsideRef`);
`Entity::PLACEHOLDER` сохраняется.

**Не-конечные числа.** JSON не умеет `inf`, `-inf` и `NaN`, а `serde_json` пишет их как `null` —
документ записывается и не открывается. Ядро пишет текстовые нагрузки через
`apex_core::text::to_vec`, и такое число — **ошибка записи**. Полю, где оно законно («никогда»,
«без предела»), дайте написание:

```rust
#[derive(Component, Serialize, Deserialize)]
struct Deadline {
    #[serde(with = "apex_core::text::non_finite")]
    at: f64, // в тексте — число или "Infinity" / "-Infinity" / "NaN"
}
```

#### 10.2.4 Документы старых версий

Документы wire-версий 0–3 читаются (`from_json` / `from_binary` различают версию сами). В них
ресурсы и бинарные компоненты записаны устаревшим `bincode`: restore декодирует их читателем типа,
как бы тип ни был зарегистрирован сегодня. **Чтение `bincode` удаляется 2026-12-17** — документ,
последний раз сохранённый до версии 4, нужно до этой даты открыть и сохранить. Записать снимок, в
котором ещё лежат `bincode`-байты, нельзя (`SerializationError::LegacyPayload`): сначала restore в
мир, затем новый снимок.

### 10.3 Загрузка

```rust
// Прочитать с диска (JSON):
let json = std::fs::read("savegame.json").unwrap();
let snapshot = WorldSnapshot::from_json(&json).unwrap();

// Или из бинарной формы:
let binary = std::fs::read("savegame.bin").unwrap();
let snapshot = WorldSnapshot::from_binary(&binary).unwrap();

// Подготовить новый мир (зарегистрировать те же типы):
let mut world = World::new();
world.register_component_serde::<Position>();
world.register_component_serde::<Health>();

// Восстановить — НЕ очищает мир (merge семантика):
let entity_map = WorldSerializer::restore(&mut world, &snapshot)
    .expect("restore failed");

// entity_map: HashMap<old_index, new_Entity>
// Используйте для патча внешних ссылок:
let new_player_entity = entity_map[&old_player_index];
```

> **Примечание:** Relations восстанавливаются автоматически на шаге 2 `restore` — после того как все entity уже созданы. Если тип `RelationKind` не зарегистрирован в мире — relation пропускается с предупреждением в лог.

### 10.3.1 WorldDiff и дельта-сериализация

`WorldDiff` — структура, представляющая разницу между двумя состояниями мира. Используется для инкрементальных сохранений — вместо полного snapshot сохраняются только изменённые компоненты.

```rust
use apex_serialization::{WorldSerializer, snapshot::WorldDiff};

// Создать два snapshot:
let snap1 = WorldSerializer::snapshot(&world).unwrap();
// ... изменения в мире ...
let snap2 = WorldSerializer::snapshot(&world).unwrap();

// Вычислить diff (byte-level сравнение компонентов) — ассоциированный метод хаба:
let diff = WorldSerializer::diff_snapshots(&snap1, &snap2).unwrap();

// diff.modified_components — только изменённые данные
// Неизменённые компоненты исключены из диффа
println!("modified components: {}", diff.modified_components.len());
```

> **Преимущество:** При частичных изменениях (например, изменилось 10% entity) размер диффа в ~10× меньше полного snapshot. Поле `modified_components` содержит только побайтово изменённые компоненты.

### 10.3.2 Контекст-зависимая (де)сериализация — `SerdeContext`

Компонент с **внешней ссылкой** (хэндл ассета, `Entity`-референс, путь ресурса) нужно (де)сериализовать
**через резолвер**: при сохранении ссылка → стабильный идентификатор (например путь), при загрузке обратно.
Для этого serde-функции принимают непрозрачный **контекст** `&mut dyn SerdeContext`. Ядро **не знает** его
содержимого — хост (движок/редактор) реализует свой тип и **даункастит** его. Так apex-ecs остаётся
самостоятельным (никаких внешних типов в ядре).

```rust
use apex_core::{ComponentSerdeFns, SerdeContext};
use std::any::Any;

// Контекст хоста (например резолвер Handle↔путь). Живёт в движке/редакторе, не в ядре.
struct AssetCtx { /* resolver … */ }
impl SerdeContext for AssetCtx {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}

// Компонент с внешней ссылкой — регистрируем КОНТЕКСТ-ЗАВИСИМЫЕ serde-функции:
world.register_component_serde_with::<MyRef>(ComponentSerdeFns {
    serialize_fn: |ptr, ctx| {
        let me = unsafe { &*(ptr as *const MyRef) };
        let ctx = ctx.as_any().downcast_ref::<AssetCtx>().unwrap(); // резолвим ссылку
        /* … вернуть байты со стабильным идентификатором … */
        Ok(bytes)
    },
    deserialize_fn: |bytes, ctx| { /* резолвим обратно через ctx */ Ok(buf) },
    format: apex_core::SERDE_FORMAT_JSON, // или любое другое имя — тогда байты считаются бинарными
});

// Снэпшот/восстановление С контекстом:
let mut ctx = AssetCtx { /* … */ };
let snap = WorldSerializer::snapshot_with(&world, &mut ctx)?;
WorldSerializer::restore_with(&mut new_world, &snap, &mut ctx)?;
```

Обычные компоненты (`register_component_serde`) контекст **игнорируют** — `WorldSerializer::snapshot`/
`restore` это обёртки над `*_with` с пустым `NoContext`, поэтому существующий код не меняется.

Контекст прокинут **консистентно через ВСЕ пути сериализации** — у каждого есть `*_with`-вариант
(без него — обёртка с `NoContext`), так что контекст-зависимый компонент резолвит ссылки одинаково везде:

```rust
// Инкрементальный diff:
let diff = WorldSerializer::diff_with(&old_snapshot, &world, &mut ctx)?;
// Префабы (сериализация и инстанцирование):
let manifest = WorldSerializer::entity_to_prefab_with(&world, entity, &mut ctx)?;       // + hierarchy_to_prefab_with
loader.instantiate_with(&mut world, &manifest, &[], None, None, &mut ctx)?;
```

### 10.3.3 Версия формата, ресурсы и Entity-ссылки

**Версия снапшота.** Формат `WorldSnapshot` версионирован: `WorldSnapshot::CURRENT_VERSION` (сейчас `2`)
пишется в поле `version`. При загрузке старого снапшота вызывайте `migrate()` — он поднимает данные до
текущей версии (v1→v2 — no-op, поле `resources` добавляется пустым); `is_version_compatible()` проверяет
совместимость до восстановления:

```rust
let mut snapshot = WorldSnapshot::from_json(&json)?;
if !snapshot.is_version_compatible() {
    snapshot.migrate().expect("несовместимая версия снапшота");
}
WorldSerializer::restore(&mut world, &snapshot)?;
```

**Ресурсы в снапшоте (v2).** Ресурсы сериализуются отдельно от компонентов — зарегистрируйте их через
`register_resource_serde::<R>()` (`R: Serialize + DeserializeOwned`). Тогда `snapshot`/`restore`
сохраняют и восстанавливают их вместе с миром.

```rust
world.register_resource_serde::<GameConfig>();   // → ресурс попадает в снапшот
```

**Entity-ссылки внутри компонентов.** Компонент, хранящий `Entity` другого объекта, после `restore`
получил бы устаревший id (restore перенумеровывает entity). Реализуйте `MapEntities` и зарегистрируйте
через `register_map_entities::<T>()` — restore автоматически перепишет ссылки на новые id:

```rust
#[derive(Component, Serialize, Deserialize)]
struct Target(Entity);

impl MapEntities for Target {
    fn map_entities(&mut self, f: &mut dyn FnMut(Entity) -> Entity) {
        self.0 = f(self.0);
    }
}

world.register_map_entities::<Target>();   // ссылки чинятся при restore
```

### 10.4 Prefabs (файловые префабы)

Prefabs — это JSON-формат для описания и переиспользования entity и их иерархий. В отличие от `EntityTemplate`, префабы загружаются из файлов и могут изменяться без перекомпиляции.

#### 10.4.1 Формат `PrefabManifest` и регистрация компонентов

Для инстанциирования префаба компоненты должны быть зарегистрированы через `register_component_serde_json<T>()` — PrefabLoader читает JSON и использует `serde_json::from_slice` для десериализации. `register_component_serde<T>()` (бинарный `postcard`) НЕ подходит — он не разбирает JSON.

```rust
// ✅ ПРАВИЛЬНО: для префабов
world.register_component_serde_json::<Position>();
world.register_component_serde_json::<Health>();

// ❌ НЕПРАВИЛЬНО: бинарная регистрация не читает JSON
// world.register_component_serde::<Position>();
```

Компонент записывается полным именем типа — как его пишет `std::any::type_name` (путь модуля крейта, где объявлен тип). Ниже типы объявлены в крейте `my_game`:

```json
{
  "name": "Orc",
  "components": [
    { "type_name": "my_game::Position", "value": { "x": 0.0, "y": 0.0 } },
    { "type_name": "my_game::Health",   "value": { "current": 100.0, "max": 100.0 } },
    { "type_name": "my_game::Enemy",    "value": null }
  ],
  "children": [
    { "prefab": "Weapon", "overrides": [
      { "type_name": "my_game::Damage", "value": 15 }
    ]}
  ]
}
```

- `name` — уникальное имя префаба
- `components` — список компонентов с типом (полное имя) и значением
- `children` — дочерние элементы (вложенность через `ChildOf`). Каждый ребёнок — **либо ссылка** на именованный под-префаб `{ "prefab": "Weapon", "overrides": [...] }` (под-префаб должен быть загружен в `PrefabLoader`), **либо встроенный (inline)** манифест `{ "name", "components", "children" }` — самодостаточное поддерево. Формат `untagged`: ссылку отличает поле `prefab`, встроенный — `name`+`components`. Обратно совместимо со старыми файлами-ссылками.
- `overrides` — переопределение полей у ссылочных детей (для inline не нужно — манифест и так буквальный)
- Для unit-компонентов (маркеров) указывать `"value": null`

#### 10.4.2 `PrefabLoader`

```rust
use apex_serialization::prefab::PrefabLoader;

let mut loader = PrefabLoader::new();

// Загрузка из JSON-строки (клон — `load_json` возвращает ссылку в кэш загрузчика):
let manifest = loader.load_json(r#"{
    "name": "Orc",
    "components": [
        { "type_name": "my_game::Position", "value": { "x": 10.0, "y": 0.0 } },
        { "type_name": "my_game::Health",   "value": { "current": 100.0, "max": 100.0 } },
        { "type_name": "my_game::Enemy",    "value": null }
    ]
}"#).expect("invalid prefab").clone();

// Инстанциирование: (world, manifest, overrides, parent, params)
let orc = loader.instantiate(&mut world, &manifest, &[], None, None)
    .expect("prefab instantiation failed");
```

- `overrides: &[PrefabComponent]` — значения компонентов корня ЭТОЙ копии: заменяют компонент префаба с тем же `type_name` или добавляют его;
- `parent: Option<Entity>` — копия становится ребёнком (`ChildOf`);
- `params: Option<&TemplateParams>` — параметры, называющие компонент корня, заменяют его значение (§9.3.1). Приоритет на корне: префаб → параметры → `overrides`.

#### 10.4.3 `PrefabManifest` как `EntityTemplate`

`PrefabManifest` реализует трейт `EntityTemplate`, поэтому префаб можно зарегистрировать в `TemplateRegistry`:

```rust
world.register_template("Orc", manifest);
world.spawn_template_with("Orc", &params);  // параметры применяются как в instantiate (§9.3.1)
```

У такого шаблона нет загрузчика: дети-ссылки (`{ "prefab": ... }`) не найдутся, и спавн упадёт с паникой, называющей префаб и причину. Детей шаблона-префаба пишите inline.

#### 10.4.4 Экспорт entity в префаб

```rust
use apex_serialization::WorldSerializer;

// Экспорт одного entity:
let prefab = WorldSerializer::entity_to_prefab(&world, entity).unwrap();

// Экспорт entity с иерархией (дети встроены inline — префаб самодостаточен):
let hierarchy = WorldSerializer::hierarchy_to_prefab(&world, root).unwrap();
```

`hierarchy_to_prefab` встраивает всех детей как **inline**-манифесты, поэтому полученный префаб **самодостаточен**: его можно сохранить в один `.prefab.json`-файл и инстанцировать через `PrefabLoader` **без предзагрузки** под-префабов:

```rust
let loader = PrefabLoader::new();            // пустой кэш — под-префабы не нужны
let root = loader.instantiate(&mut world, &hierarchy, &[], None, None).unwrap();
```

Сохраните полученный `PrefabManifest` в файл `<имя>.prefab.json` для последующей загрузки через `PrefabLoader`/`PrefabPlugin` (watcher берёт только `*.prefab.json`). (Обходится только `ChildOf`; ZST-компоненты-маркеры `entity_to_prefab` пропускает.)

---

## 11. Hot Reload

ApexForge_ECS поддерживает три вида горячей перезагрузки:

- **JSON-конфиги** — через `apex-hot-reload` (ресурсы мира)
- **Lua-скрипты** — через `apex-scripting` (игровая логика)
- **Prefab-файлы** — через `PrefabPlugin` (entity и иерархии)

### 11.1 Hot Reload конфигураций (JSON)

`apex-hot-reload` позволяет изменять JSON-конфиги без перезапуска приложения. Изменения применяются в game loop без блокировки потока.

### 11.1.1 Настройка

```rust
use apex_hot_reload::HotReloadPlugin;
use serde::{Serialize, Deserialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone)]
struct PhysicsConfig { gravity: f32, dt: f32 }

#[derive(Serialize, Deserialize, Clone)]
struct AudioConfig { master_volume: f32, music_volume: f32 }
```

### 11.1.2 Инициализация

```rust
// Создать plugin — следит за директорией assets/:
let mut hot = HotReloadPlugin::with_default_debounce(Path::new("assets/"))
    .expect("watcher init failed");

// Зарегистрировать конфиг — немедленно загружает файл:
hot.watch_config::<PhysicsConfig>(
    Path::new("assets/physics.json"),
    &mut world,
).expect("watch_config failed");

hot.watch_config::<AudioConfig>(
    Path::new("assets/audio.json"),
    &mut world,
).expect("watch_config failed");

// После watch_config ресурсы уже доступны в мире:
let cfg = world.resource::<PhysicsConfig>();
println!("gravity: {}", cfg.gravity);
```

### 11.1.3 Game loop

```rust
// В game loop — вызывать каждый кадр:
loop {
    // apply_changes < 1µs если нет изменений (non-blocking poll):
    let changed = hot.apply_changes(&mut world);
    for c in &changed {
        log::info!("reloaded: {:?}", c.path);
    }

    // Планировщик использует уже обновлённые ресурсы:
    scheduler.run(&mut world);
    world.tick();

    if should_exit { break; }
}
```

> **Формат файлов:** JSON. Структура файла должна точно соответствовать полям Rust struct (serde_json десериализация). При ошибке чтения/десериализации предыдущее значение ресурса остаётся в мире, ошибка пишется в `log::error!`.

### 11.1.4 Кастомный загрузчик

Если вам нужен нестандартный формат — реализуйте `ConfigLoader`:

```rust
use apex_hot_reload::ConfigLoader;

struct TomlConfigLoader;

impl ConfigLoader for TomlConfigLoader {
    fn reload(&self, path: &Path, world: &mut World) -> Result<(), HotReloadError> {
        let text = std::fs::read_to_string(path)?;
        let cfg: MyConfig = toml::from_str(&text)?;
        world.insert_resource(cfg);
        Ok(())
    }
}

hot.watch_config_with_loader(
    Path::new("assets/config.toml"),
    &mut world,
    TomlConfigLoader,
);
```

### 11.2 Hot Reload Lua-скриптов

`apex-scripting` поддерживает горячую перезагрузку `.lua`-файлов. При изменении файла на диске скрипт автоматически перекомпилируется и применяется в следующем кадре.

```rust
use apex_scripting::ScriptEngine;

// Следить за директорией scripts/:
let mut engine = ScriptEngine::with_dir("scripts/");

// В game loop:
loop {
    engine.poll_hot_reload();  // проверить изменения
    engine.run(dt, &mut world);
    world.tick();
}
```

Подробнее — в разделе [Lua Scripting](#17-lua-scripting).

### 11.3 Hot Reload префабов (PrefabPlugin)

`PrefabPlugin` из крейта `apex-hot-reload` отслеживает изменения `*.prefab.json`-файлов и автоматически пересоздаёт entity при изменении.

#### 11.3.1 Инициализация

```rust
use apex_hot_reload::prefab_plugin::PrefabPlugin;
use apex_hot_reload::asset_registry::AssetRegistry;

let mut registry = AssetRegistry::new();
let mut prefab_plugin = PrefabPlugin::new();

// Загрузить все `*.prefab.json`-файлы из директории (берутся только они):
prefab_plugin.load_directory(Path::new("assets/prefabs/"), &mut registry)?;

// Трекинг entity: после спавна префаба привяжите entity к AssetId
prefab_plugin.track_entity(asset_id, entity);
```

#### 11.3.2 Пересоздание entity

При изменении файла префаба на диске, `PrefabPlugin` может пересоздать все сущности, созданные из этого префаба:

```rust
// В game loop:
for change in hot.apply_changes(&mut world) {
    // Пересоздать entity для изменённого префаба:
    prefab_plugin.reapply_asset(&mut world, change.id)
        .expect("reapply failed");
}

// Или пересоздать всё сразу:
prefab_plugin.reapply_all(&mut world);
```

`reapply_asset` деспавнит старые entity (рекурсивно, включая детей через `ChildOf`) и создаёт новые из обновлённого кеша префаба.

---

## 12. Изолированные миры (IsolatedWorld)

`apex-isolated` предоставляет возможность создавать изолированные ECS-миры с собственной логикой и планировщиком, а также организовывать коммуникацию между ними через каналы.

### 12.1 `IsolatedWorld`

`IsolatedWorld` — самодостаточный мир со встроенным `Scheduler`:

```rust
use apex_isolated::IsolatedWorld;

let mut sub = IsolatedWorld::new();

// Компоненты, ресурсы и системы — как в обычном мире:
sub.world_mut().insert_resource(Steps::default());
sub.scheduler_mut().add_systems(StageLabel::Update, step);  // fn step(mut steps: ResMut<Steps>)

// Один кадр: один scheduler.run() над миром
sub.tick();

// P2c: обмен миров для pipelined rendering
// Используется когда render_world путешествует между main и render потоками
let mut temp = World::new();
sub.swap_world(&mut temp);
// sub.world теперь пуст, temp содержит GPU-ресурсы
sub.swap_world(&mut temp);
// sub.world снова имеет GPU-ресурсы, temp опустошён
```

### 12.1.1 `MainWorld` — временный ресурс для extract

`MainWorld(pub World)` — Send+Sync wrapper для временного хранения main-мира как ресурса в render-мире во время extract-стадии. Используется вместе с `Extract<P>` SystemParam (см. [раздел 6.8](#68-systemparam--типобезопасные-параметры-систем)):

```rust
use apex_core::world::MainWorld;

// Main-поток: временно вставить main мир в render мир
render_world.insert_resource(MainWorld(std::mem::take(main_world)));

// Запустить extract-системы (читают MainWorld через Extract<P>)
render_scheduler.run_extract(&mut render_world);

// Вернуть main мир обратно
*main_world = render_world.remove_resource::<MainWorld>().unwrap().0;
```

### 12.2 `WorldBridge`

`WorldBridge` — двунаправленный канал для обмена событиями между мирами.
Предоставляет три способа отправки:

| Метод | Сериализация | Требуется `register_event`? | Тип данных |
|---|---|---|---|
| `send_action_event(event)` | Нет (closure) | Нет | `Send + Sync + 'static` |
| `send_event(event)` | Да (`postcard`) | Да | `Serialize + Send + Sync + 'static` |

#### 12.2.1 `send_action_event` (без сериализации)

Самый простой и эффективный способ — отправляет замыкание, которое вызовет `world.send_event()` на другой стороне. Не требует регистрации типа.

```rust
use apex_isolated::WorldBridge;

let (bridge_a, bridge_b) = WorldBridge::new();

// Отправить действие — любое Send + Sync + 'static:
bridge_a.send_action_event("Hello from main!".to_string());

// На принимающей стороне:
bridge_b.apply_incoming(&mut world);
// Вызовет world.send_event("Hello from main!".to_string())
```

#### 12.2.2 `send_event` + `register_event` (с сериализацией)

Сериализует событие через `postcard` и десериализует на принимающей стороне. Перед отправкой нужно вызвать `register_event`, который:
1. Регистрирует тип в `EventQueue` принимающего мира (`world.add_event::<T>()`)
2. Сохраняет десериализатор в реестре моста

```rust
#[derive(serde::Serialize, serde::Deserialize)]
struct ScoreEvent(u32);

let (bridge_a, bridge_b) = WorldBridge::new();
let mut world = World::new();

// Шаг 1: зарегистрировать на ПРИНИМАЮЩЕЙ стороне
bridge_b.register_event::<ScoreEvent>(&mut world);

// Шаг 2: отправить
bridge_a.send_event(&ScoreEvent(42));

// Шаг 3: применить — десериализуется и вызовет world.send_event(ScoreEvent(42))
bridge_b.apply_incoming(&mut world);

assert_eq!(world.events::<ScoreEvent>().len(), 1);
```

> **Внимание:** Без `register_event` сериализованное событие будет отброшено с предупреждением в лог. `send_action_event` не требует регистрации и предпочтителен для внутрипроцессной передачи.

#### 12.2.3 Два конца

`WorldBridge::new()` возвращает два конца; каждый отправляет другому, а `apply_incoming` на конце применяет то, что прислал другой:

```rust
let (main_end, sim_end) = WorldBridge::new();
main_end.send_action_event(Ping);          // в мир, к которому применяют sim_end
sim_end.apply_incoming(sim.world_mut());   // Ping доходит сюда
sim_end.send_action_event(Pong);           // обратно
main_end.apply_incoming(&mut world);       // Pong доходит сюда
```

Конец `WorldBridge` используется снаружи миров: `apply_incoming` требует `&mut World`, поэтому тот же конец не может быть ресурсом этого мира, через который шлют системы. Для этого — `CloneableBridge` (§12.3).

#### 12.2.4 `send_action` (низкоуровневый)

Отправить произвольное замыкание:

```rust
bridge_a.send_action(Box::new(|world: &mut World| {
    world.spawn(());
}));
```

### 12.3 `CloneableBridge` — отправка из систем

Конец `CloneableBridge` клонируем (клоны делят те же очереди, реестр и счётчики), поэтому он может быть ресурсом мира: системы шлют через `Res<CloneableBridge>`, а эксклюзивная система `sync_bridge_cloneable` применяет пришедшее (из клона). `CloneableBridge::pair()` делает два конца, каждый шлёт другому — перепутать направления нельзя (`pair_with_config(BridgeConfig)` — с явной ёмкостью и политикой переполнения). API конца тот же, что у `WorldBridge`: `send_action`, `send_action_event`, `send_event`, `register_event`, `apply_incoming`, `stats`.

```rust
use apex_isolated::{sync_bridge_cloneable, CloneableBridge, IsolatedWorld};

struct Hit(u32); // симуляция -> основной мир

fn strike(bridge: Res<CloneableBridge>) {
    bridge.send_action_event(Hit(3)); // система шлёт через конец своего мира
}

fn take_hits(mut hits: EventReader<Hit>, mut hp: ResMut<Hp>) {
    for hit in hits.read() {
        hp.0 -= hit.0;
    }
}

let (main_end, sim_end) = CloneableBridge::pair();

let mut world = World::new();
world.add_event::<Hit>();
world.insert_resource(Hp(20));
world.insert_resource(main_end);
let mut scheduler = Scheduler::new();
scheduler.add_systems(StageLabel::First, sync_bridge_cloneable); // применяет пришедшее
scheduler.add_systems(StageLabel::Update, take_hits);

let mut sim = IsolatedWorld::new();
sim.world_mut().insert_resource(sim_end);
sim.scheduler_mut().add_systems(StageLabel::Update, strike);

for _ in 0..2 {
    sim.tick();                 // шлёт удар
    scheduler.run(&mut world);  // применяет его в First, читает в Update
}
assert_eq!(world.resource::<Hp>().0, 14);
```

`sync_bridge_cloneable` ставится в планировщик того мира, который принимает, — в `First`, чтобы системы того же кадра прочли пришедшее. Ресурс `CloneableBridge` в мире один, значит и такой мост — один на мир. `CloneableBridge::new(outgoing, incoming)` собирает конец из сырых каналов crossbeam; там направления легко перепутать — используйте `pair()`.

Полный пример — `crates/apex-examples/examples/isolated_world.rs` (`cargo run -p apex-examples --example isolated_world`).

### 12.4 Типизированные события через `CloneableBridge`

`send_event` сериализует событие (`postcard`); тип регистрируется на ПРИНИМАЮЩЕМ конце, для мира, к которому этот конец применяют:

```rust
#[derive(serde::Serialize, serde::Deserialize)]
struct ScoreEvent(u32);

let (main_end, sim_end) = CloneableBridge::pair();
main_end.register_event::<ScoreEvent>(&mut world); // main_end принимает
sim_end.send_event(&ScoreEvent(100));
main_end.apply_incoming(&mut world);
assert_eq!(world.events::<ScoreEvent>().len(), 1);
```

### 12.5 Важные ограничения

- `send_event::<T>()` требует `T: Serialize + Send + Sync + 'static`
- `send_action_event::<T>()` требует только `T: Send + Sync + 'static` (без сериализации)
- `register_event::<T>()` требует `T: Serialize + DeserializeOwned + Send + Sync + 'static`
- Без вызова `register_event` сериализованные события отбрасываются (warning в лог)
- Изолированный мир использует собственный `Scheduler` — зависимости между мирами не отслеживаются
- Канал `CloneableBridge`/`WorldBridge` гарантирует FIFO-порядок

---

## 13. Параллелизм

### 13.1 Параллельный запуск систем

Планировщик автоматически группирует совместимые параллельные системы в одну Stage и запускает их параллельно через Rayon. Используется алгоритм **ASD (Adaptive Scope Distribution)** — адаптивное распределение чанков по worker'ам. Rayon всегда скомпилирован, feature-флаг не требуется.

```bash
# Запуск (параллелизм включён по умолчанию):
cargo run --release
```

#### 13.1.1 Как работает ASD (Adaptive Scope Distribution)

```
# Размер чанка вычисляется адаптивно (не жёсткая константа):
per_system_entity = total_entity_count / num_systems
target_chunk = adaptive_chunk_size(per_system_entity, num_workers)
                         # clamp(per_sys/n, 64..65536)
# Cache-line alignment:
effective_chunk = (target_chunk / 8) * 8

for each system:
    if entity_count <= effective_chunk or system has events:
        → 1 задача (per-system scope, без row-level ranges)
    else:
        → N задач чанками ~effective_chunk
        → arch_indices сужается до нужных каждому чанку
        → сортировка по archetype_id для cache locality
```

> **Важно:** формула выше — это **размер чанка ПОСЛЕ** того, как стадия выбрана параллельной. Само
> решение SEQ vs PAR принимает **cost-model по замеренной работе** (§13.1.3), а не entity-count;
> entity-порог здесь — cold-start первого кадра.

- **Мало entity** → per-system scope (одна задача на систему, без overhead)
- **Много entity** → чанки равномерно заполняют все ядра, даже если архетип один (row-level split)
- **Событийные системы** (Emit/Listen) не чанкуются — для записи из параллельных систем используйте `send_sync` / `send_batch_sync`
- Запуск через `rayon::scope` + `s.spawn(|_| ...)` (не `par_iter` — избегает двойного chunking Rayon)

#### 13.1.2 Ключевое улучшение v0.1.0: Query через SubWorld

`ctx.query::<Q>()` маршрутизируется через `SubWorld`, а не напрямую через `World`. Это означает:
- Query итерирует только архетипы SubWorld'а, а не весь мир
- Query уважает `row_ranges` SubWorld'а — безопасное чанкование внутри одного архетипа
- Одиночные архетипы режутся на чанки без data race (раньше это было невозможно)

> **Row-level splits (разбиение строк архетипа)** создаются только для систем,
> находящихся в **одном `all_parallel` Stage**. Системы в разных Stage (последовательные)
> всегда видят все entity своих архетипов — каждый SubWorld содержит полный набор строк.
>
> **Системы с глобальным доступом:** `const NEEDS_WHOLE_WORLD = true` (или `.whole_world()`
> на `AccessDescriptor` у `par_access`) запрещает ASD-чанкование. Подробнее: [раздел 6.1.1](#611-глобальный-доступ-needs_whole_world).

#### 13.1.3 Как планировщик решает SEQ vs PAR — cost-model

Решение о параллельном запуске стадии принимает **cost-model по замеренной работе**, а НЕ по числу
entity. Планировщик ведёт per-stage **EMA** (экспоненциальное скользящее среднее, α=0.2) фактического
wall-time диспетча стадии и сравнивает с порогом `T_STAGE_SEQ_NS` (≈40µs) с гистерезисом ±20% (против
дребезга на границе). Это наше преимущество: ни Bevy (ручной `par_iter`), ни Legion (всегда DAG)
замеренной стоимостью не управляются.

**Иерархия решения (в порядке приоритета):**
1. **Жёсткий пол** `stage_parallel_min_entities` — стадия с < `n` total entity **всегда** sequential
   (пользовательский оверрайд, суперсидит всё).
2. **Cost-model (основной механизм, steady-state).** После первого прогона стадии (есть история EMA)
   решает **замеренная работа**: тяжёлая стадия параллелится даже при малом числе entity; тривиальная
   (swap-подобная) сериализуется, даже если entity много. Замеренная стоимость **суперсидит**
   entity-count.
3. **Cold-start эвристика (первый кадр, истории нет).** Пока EMA не накоплена, работает старая
   entity-эвристика (порог зависит от числа систем: 15 000 / 25 000 / 80 000 entity/system).
   Управляется `auto_disable_stage_parallel` (по умолчанию `true`). Худший случай первого кадра =
   прежнее поведение; со второго кадра решает cost-model.

**Единая точка настройки — `ChunkConfig` на World** (`world.set_chunk_config(...)`); планировщик читает
из `world.chunk_config()`. Прежние глобальный atomic `set_par_chunk_size` и методы Scheduler
`set_parallel_min_entities`/`set_parallel_auto_disable` **сняты** — все ручки теперь поля `ChunkConfig`:

```rust
use apex_core::world::ChunkConfig;   // не в prelude — импортируется явно

world.set_chunk_config(ChunkConfig {
    stage_parallel_min_entities: 10_000, // жёсткий пол PAR; usize::MAX = полностью sequential
    auto_disable_stage_parallel: true,   // cold-start entity-эвристика (по умолчанию)
    max_chunk_size: 65536,               // потолок размера чанка (env APEX_PAR_CHUNK_SIZE)
    ..Default::default()
});
// Один env-вход для всех оверрайдов из окружения:
world.set_chunk_config(ChunkConfig::from_env());
```

| Поле `ChunkConfig` | По умолчанию | Описание |
|-------|-------------|----------|
| `stage_parallel_min_entities` | `0` (без пола) | Жёсткий пол: < `n` total entity в Stage → всегда sequential. `usize::MAX` = полностью sequential |
| `auto_disable_stage_parallel` | **`true`** | Cold-start entity-эвристика (только первый прогон стадии). После прогрева решает cost-model |
| `max_chunk_size` | `65536` | Максимальный размер чанка (env `APEX_PAR_CHUNK_SIZE`) |

> **Единой ручки-политики (`ParallelPolicy`) пока нет** — пороги cost-model захардкожены как константы;
> настраиваемая политика/принудительный Fixed-режим — в `plans/TECH_DEBT.md`. Дизайн — `decisions/ADR-003`.

#### 13.1.4 Правила параллелизма

Аналог Rust borrow checker:

| Комбинация | Результат |
|---|---|
| `Read` + `Read` | Нет конфликта → параллельны |
| `Write` + `Read` | Конфликт → разные Stage |
| `Write` + `Write` | Конфликт → разные Stage |
| `Listen<E>` + `Listen<E>` | Нет конфликта → параллельны |
| `Emit<E>` + `Listen<E>` | Конфликт → разные Stage (Emit раньше) |
| `Emit<E>` + `Emit<E>` | Конфликт → разные Stage |

> Правила для событий активны по умолчанию. Отключить: [`sched.enable_event_ordering(false)`](#651-управление-упорядочиванием-по-событиям).

#### 13.1.5 Безопасность

Параллелизм безопасен благодаря четырём архитектурным решениям:

1. **SubWorld-aware Query.** `ctx.query()` маршрутизируется через `SubWorld`, ограничивая итерацию до архетипов и row_ranges, выделенных системe. Это предотвращает data race при чанковании внутри одного архетипа.
2. **Archetype-level sharing.** Параллельные системы получают `SubWorld` — shared borrow на уровне архетипов.
3. **Deferred structural changes.** `Commands::apply()` вызывается вне параллельного контекста.
4. **Thread-local Commands.** Каждая параллельная система получает собственный `Commands` через `ctx.commands()`.

#### 13.1.6 Результаты (12 потоков, i5-12400F, 200k entities)

| Сценарий | До оптимизаций | После | Ускорение |
|---|---|---|---|
| 3 независимые read-only системы | 0.92x (PAR медленнее) | **3-5x** | +400% |
| Внутрисистемный PAR (1 архетип) | 0.80x (PAR медленнее) | **2.5x** | +312% |
| 4 архетипа (фрагментация) | PAR нестабилен | **2.6x** | исправлено |
| Full pipeline (6 систем) | 1.2x | **3.4x** | +183% |

### 13.2 Параллельная итерация внутри системы

`par_for_each` использует chunk-level параллелизм: архетип разбивается на chunks, каждый chunk обрабатывается независимо в Rayon thread pool. Размер чанка вычисляется динамически функцией `adaptive_chunk_size`:

```
chunk = entity_count / max(num_threads, 1)
# Абсолютный максимум — пользовательская настройка или 65536
if chunk > MAX_CHUNK_SIZE → chunk = MAX_CHUNK_SIZE
# Динамический минимум:
if   entity_count < 100   → min = 128   # очень мало entity → крупные чанки
elif entity_count < 1000  → min = 32    # средний размер → умеренное дробление
else                      → min = 64    # много entity → баланс
if chunk < min → chunk = min
chunk = min(chunk, entity_count)
```

```rust
system! {
    fn physics_system(
        q: (&Mass, &mut Velocity, &mut Position),
    ) {
        q.par_for_each_mut(|_, (mass, mut vel, mut pos)| {   // write-форма → par_for_each_mut
            vel.y -= 9.8 * mass.0 * 0.016;
            pos.x += vel.x * 0.016;
            pos.y += vel.y * 0.016;
        });
    }
}

// par_for_each — read-only с Entity:
ctx.query::<&Position>().par_for_each(|entity, pos| {
    /* обрабатывается параллельно */
});
```

> **Флаг `.par_for_each_used()`:** Для `par_access`-замыканий — через `AccessDescriptor`:
> ```rust
> sched.add_systems(StageLabel::Update, par_access("heavy_sys",
>     access_desc!(read<A>, write<B>).par_for_each_used(),
>     |ctx| { ctx.query_unchecked::<(&A, &mut B)>().par_for_each_mut(|_, (a, mut b)| { /* … */ }); },
> ));
> ```
> Для типизированных систем — декларативно, `.par_for_each_used()` на конфиге:
> ```rust
> sched.add_systems(StageLabel::Update, sys("heavy_sys", MyAutoSys).par_for_each_used());
> ```
> Планировщик не будет дополнительно чанковать такую систему через ASD, избегая oversubscribe rayon thread pool.

> **Настройка `max_chunk_size`:** По умолчанию 65536. Меняется полем `ChunkConfig` (`world.set_chunk_config`)
> или env `APEX_PAR_CHUNK_SIZE=n` (через `ChunkConfig::from_env()`). Увеличение уменьшает число задач для
> больших миров (меньше overhead), уменьшение — более равномерная загрузка ядер.

> **Примечание:** Выигрыш от `par_for_each` достигается когда вычисления CPU-bound (не memory-bandwidth bound), а overhead Rayon оправдан сложностью расчётов. Для маленьких датасетов (entity_count < 100) chunk-size = 128, что минимизирует overhead.

### 13.3 Ограничения параллелизма

#### Nested `par_for_each`

Вызов `par_for_each` внутри callback'а другого `par_for_each` **запаникует** — Rayon не поддерживает вложенные вызовы `scope()` в одном thread pool. Используйте последовательную итерацию (`for_each`) внутри параллельного блока.

#### Structural changes внутри `par_for_each`

Прямой вызов `world.insert()` / `world.remove()` / `world.despawn()` внутри `par_for_each` — **UB** (меняет мапу архетипов во время итерации). Используйте `Commands` для буферизации:
```rust
ctx.query::<&Health>()
    .par_for_each(|entity, hp| {
        // ✅ Безопасно: Commands буферизует изменения
        if hp.current <= 0.0 { cmds.despawn(entity); }
    });
// Применение вне параллельного контекста:
cmds.apply(world);
```
Подробнее о `Commands` — в [разделе 7](#7-commands-и-deferredqueue).

#### Lua-скриптинг

`ScriptEngine` использует `Rc<RefCell<>>` и **не** реализует `Send`. Скрипты выполняются в главном потоке через `engine.run(dt, &mut world)`. Для использования внутри планировщика — поместите вызов в **эксклюзивную** систему.

> **⚠️ Lua-скриптинг однопоточный.** `ScriptEngine::run()` выполняет скрипт последовательно, без параллелизма. `ScriptEngine` не `Send` — он привязан к потоку, в котором создан.

**В эксклюзивной системе (рекомендуемый способ):**
```rust
// ✅ ПРАВИЛЬНО: ScriptEngine через system! с world: &mut World.
// Примечание: world нельзя комбинировать с другими параметрами —
// dt читаем из world напрямую.
system! {
    struct ScriptedSystem {
        engine: ScriptEngine = ScriptEngine::with_dir("scripts/"),
    }
    fn run(s: &mut Self, world: &mut World) {
        let dt = world.resource::<Time>().0;
        s.engine.run(dt, world);
    }
}
// Регистрация:
sched.add_systems(StageLabel::PostUpdate, ScriptedSystem::default());
```

**В параллельной системе (`AutoSystem`/`par_access`) — НЕЛЬЗЯ.** ScriptEngine требует `&mut World`, который недоступен в параллельном контексте.

Подробнее — в [разделе 17](#17-lua-scripting).

---

## 14. Советы по производительности

### 14.0 Где мы стоим относительно эталонов (замер 2026-08-30)

Полный прогон `tools/bench_baseline.ps1 -Run "."` на коммите `274b09b`, чистое дерево, одна и та
же машина, criterion (медиана 100 выборок). **Отношение больше 1× значит, что мы БЫСТРЕЕ**: это
время эталона, делённое на наше.

**ВПЕРЕДИ эталона.**

| группа | apex | bevy | legion | vs bevy | vs legion |
|---|---|---|---|---|---|
| `changed_iter_static` | 14.1 нс | 3.4 мкс | — | **240.37×** | — |
| `changed_iter_frag` | 432.2 нс | 4.1 мкс | — | **9.57×** | — |
| `despawn_recursive` | 21.7 мкс | 49.8 мкс | — | **2.30×** | — |
| `events_frame_loop` | 283.8 мкс | 618.8 мкс | — | **2.18×** | — |
| `events` | 12.5 мкс | 26.5 мкс | — | **2.12×** | — |
| `commands_spawn` | 223.2 мкс | 447.4 мкс | — | **2.00×** | — |
| `add_remove_component` | 514.6 мкс | 795.4 мкс | 2447.3 мкс | **1.55×** | 4.76× |
| `schedule` | 30.7 мкс | 39.3 мкс | 30.4 мкс | **1.28×** | 0.99× |
| `relations` | 565.7 мкс | 607.9 мкс | — | **1.07×** | — |
| `get_component` | 32.3 мкс | 34.4 мкс | 47.5 мкс | **1.06×** | 1.47× |
| `commands_insert` | 438.0 мкс | 459.6 мкс | — | **1.05×** | — |
| `spawn_wide` | 621.2 мкс | 628.7 мкс | — | **1.01×** | — |
| `despawn` | 270.8 мкс | 272.9 мкс | 443.2 мкс | **1.01×** | 1.64× |
| `simple_iter` | 8.5 мкс | 8.5 мкс | 5.6 мкс | **1.00×** | 0.66× |
| `propagate` | 256.5 мкс | — | — | — | — |
| `propagate_static` | 99.6 нс | — | — | — | — |

**ПОЗАДИ эталона.**

| группа | apex | bevy | legion | vs bevy | vs legion |
|---|---|---|---|---|---|
| `fragmented_iter` | 177.0 нс | 126.8 нс | 168.0 нс | **0.72×** | 0.95× |
| `events_frame_idle` | 46.5 мкс | 34.8 мкс | — | **0.75×** | — |
| `simple_insert` | 385.6 мкс | 306.1 мкс | 211.2 мкс | **0.79×** | 0.55× |
| `changed_iter` | 8.0 мкс | 6.9 мкс | — | **0.85×** | — |
| `heavy_compute` | 545.4 мкс | 492.3 мкс | 406.2 мкс | **0.90×** | 0.74× |
| `wide_iter` | 3.4 мкс | 3.4 мкс | 2.1 мкс | **0.97×** | 0.62× |

**Как эту таблицу читать — три оговорки, без которых она врёт.**

1. **`changed_iter_static` (240×) и `changed_iter_frag` (9,6×) — не трофей, а разные механики.**
   У нас выборка, в которой ничего не менялось, отвечает по счётчику тиков и не обходит данные
   вовсе; у эталона такой ранний выход отсутствует, и он платит обход. Число честное, но оно
   измеряет наличие механизма, а не то, что «мы в 240 раз лучше пишем циклы».
2. **Длинный набор греет машину.** `heavy_compute/bevy` в полном прогоне читается на ~19 % выше,
   чем в отдельном (проверено тремя прогонами подряд 2026-08-30: 467/474/471 мкс против 554 мкс
   в наборе). Поэтому отдельные строки полного прогона стоит перепроверять точечным запуском,
   прежде чем делать из них вывод.
3. **Одно число — не вердикт.** Стенд судит по своему правилу (регресс = медиана хуже на 20 %) и
   сам отказывается судить группу, чей эталон нестабилен. Числа выше — снимок, а не гарантия.

**Где мы уверенно впереди:** удаление поддерева, события (и их пустой кадр), запись `Commands`,
добавление/снятие компонента, планировщик. **Где позади:** чистая итерация по плотным данным
(`simple_iter`/`wide_iter` против legion), вставка (`simple_insert`), фрагментированный обход и
`heavy_compute`. Отставание на итерации — известное и названное: у legion другая раскладка
хранилища, и это предмет отдельной линии, а не забытая мелочь.

⚠ Таблица снимается СТЕНДОМ и живёт в `tools/baselines/core_bench.baseline.json`. Если правки
ядра меняют числа — переснимите байзлайн (`-Record`, только на чистом дереве: стенд откажется
записать файл, который назвал бы коммит, которого он не мерил) и обновите этот раздел ТЕМ ЖЕ
коммитом.


### 14.1 Spawn

- Используйте `spawn_many()` вместо цикла `spawn()` — один batch-аллокатор вместо N отдельных
- `spawn_many_silent()` — то же что `spawn_many`, но без возврата `Vec<Entity>` — экономит heap-аллокацию
- `spawn_batch()` — для спавна из итератора с разными типами бандлов (удобно в тестах/примерах)
- **`spawn_many` и не-Copy компоненты:** для бандлов, содержащих типы с Drop (String, Vec<T>, Arc<T>), `spawn_many` автоматически переключается на per-entity цикл, безопасный для некопируемых данных. Для `Copy`-бандлов используется bulk-copy — самый быстрый путь.
- Определяйте компоненты для entity сразу при спавне — структурные изменения после спавна дороже

### 14.2 Query

- `world.query::<Q>()` переиспользует список архетипов мира — дешевле `Query::new()` в hot path
- Для ДОЛГОЖИВУЩИХ горячих запросов (системы, extract) — `QueryState<Q>` (§4.3.2): инкрементальный стейт у владельца, ноль локов/аллокаций на вызов (~9ns конструктор против ~32ns у `world.query::<Q>()`)
- Массовые не-фильтрующие проходы — `for_each_chunk` (§4.3.1): слайсы колонок, автовекторизация, ~1.4× быстрее per-row `for_each`
- «Изменился любой из» — `Or<(Changed<A>, Changed<B>)>` вместо двух запросов + dedup-set (§4.3)
- Используйте `With<T>`/`Without<T>` для фильтрации вместо `if` внутри closure
- `for_each(|_, ...)` — единый метод; если entity не нужна, используйте `_` (компилятор оптимизирует загрузку entity)

### 14.3 Structural changes

- Минимизируйте `insert`/`remove` в hot path — каждый вызов перемещает entity между архетипами
- Группируйте изменения через `Commands.apply()` — один проход вместо N структурных изменений; бёрст `insert`'ов на одну entity кладите ПОДРЯД — он применится одним archetype move
- Маркерные компоненты (ZST) бесплатны по памяти, но всё равно вызывают переход архетипа

### 14.4 Планировщик

- **Порядок регистрации не важен** — планировщик автоматически группирует параллельные системы перед Sequential. Явный порядок (`chain`/`before`/`after`) имеет приоритет.
- Один `compile()` при старте, потом только `run()` — повторный `compile()` при `graph_dirty=false` возвращается мгновенно (~0µs)
- **Cost-model** (замеренная работа стадии, EMA) решает SEQ/PAR в steady-state: тривиальные стадии не платят rayon-оверхед, тяжёлые параллелятся даже при малом числе entity (§13.1.3). Entity-пороги (15K/25K/80K) — лишь cold-start первого кадра. Диспетчер в steady-state **не аллоцирует** (персистентный план)
- Чем больше параллельных систем без конфликтов — тем лучше масштабируется на N ядер
- `par_for_each` (внутрисистемный) эффективнее межсистемного параллелизма для CPU-bound нагрузок
- **Event ordering:** Если порядок `Emit<E>` / `Listen<E>` не критичен, отключите его через `sched.enable_event_ordering(false)` — это уберёт лишние барьеры и увеличит параллелизм.

### 14.5 Intra-system Parallelism

`par_for_each` на `Query` даёт реальный прирост только когда:
- **Размер чанка** — вычисляется динамически `adaptive_chunk_size`: по умолчанию создаётся `2×threads` задач (work-stealing Rayon). Нижний лимит `dynamic_min_chunk=64` entity, верхний `max_chunk_size=65536`. Настраивается через `ChunkConfig`:
  ```rust
  world.set_chunk_config(ChunkConfig {
      task_multiplier: 2.0,  // 1.0 = ровно threads задач, 2.0 = вдвое больше (default)
      dynamic_min_chunk: 64, // мин. размер чанка
      max_chunk_size: 65536, // макс. размер чанка
      ..Default::default()
  });
  ```
- **Вычисления CPU-bound** (atan2, физика, AI) — memory-bound задачи упираются в шину памяти
- **Флаг `.par_for_each_used()`** — для `par_access` через `access_desc!(...).par_for_each_used()`, для типизированных систем — `sys("имя", S).par_for_each_used()` при регистрации.

```rust
// Хорошо: CPU-bound, много entity (write-форма через declared-access escape + par_for_each_mut)
ctx.query_unchecked::<(&Mass, &mut Velocity)>()
    .par_for_each_mut(|_, (mass, mut vel)| {
        vel.y -= 9.8 * mass.0 * 0.016; // CPU-bound
    });

// Плохо: memory-bound, мало entity
ctx.query::<&Position>()
    .par_for_each(|_, pos| {
        let _ = pos.x.sqrt(); // memory-bound
    });
```

### 14.6 Релизная сборка

```toml
# В Cargo.toml (уже настроено):
[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
```

```bash
# Запуск с параллелизмом:
cargo run --release
```

### 14.7 Эталонные метрики производительности

Измерения на **i5-12400F (6P+4E, 12 потоков) + RTX 4060 Ti**, release + LTO, пример
старым стендом `perf` из `apex-examples` (медиана из 7 прогонов, warmup).
Актуализировано **2026-06-16**.

> ⚠ **Таблицы этого раздела сняты старыми стендами** (`perf`, `parallel_diagnostics` из
> `apex-examples`). 2026-12-14 стенды перенесены в `apex-bench` и исправлены: в части замеров `perf`
> в отсчёт попадали сборка планировщика и сброс мира, конфигурация чанков печаталась, но не
> применялась; `parallel_diagnostics` делил время кадра на число кадров дважды в строке прогресса и
> мерил окнами по 20 кадров. Числа ниже — не перемерены; сравнимы только между собой. Перемерить:
> `cargo run -p apex-bench --release --example perf` и `... --example parallel_diagnostics`
> (`-- --quick` — короткий прогон).

> ⚠ **Разброс машины.** На i5-12400F (P/E-ядра без пиннинга) абсолютные числа гуляют ±20-40%
> между сессиями в зависимости от фоновой нагрузки. Абсолютная таблица ниже — снимок текущей
> сессии; **робастный сигнал — относительное сравнение с Bevy/Legion в §14.9** (мерится в одном
> прогоне на одной машине, поэтому к разбросу устойчиво).

| Операция | ns/op | Throughput | Масштабирование |
|----------|:-----:|:----------:|:---------------:|
| `spawn` loop (baseline) | 91.9 | **10.9 M ops/s** | 🟢 O(N) |
| `spawn_many` (batch+collect) | 31.2 | **32.1 M ops/s** | 🟢 O(N) |
| `spawn_many_silent` (1 comp) | 17.1 | **58.5 M ops/s** | 🟢 O(N) |
| `spawn_many_silent` (4 comp) | 29.2 | **34.3 M ops/s** | 🟢 O(N) |
| `allocate_batch` (ZST) | 11.6 | **86.5 M ops/s** | 🟢 O(N) |
| `Query::for_each` | 9.2 | **109 M ops/s** | 🟢 O(N) |
| `world.query` `for_each` (кэш) | 9.0 | **111 M ops/s** | 🟢 O(N) |
| `Query<(&Vel, &mut Pos)>` | 9.2 | **109 M ops/s** | 🟢 O(N) |
| `Query<With<_>>` 0 результатов | 8.3 | **121 M ops/s** | 🟢 O(N) |
| insert component (archetype-move) | 78.0 | **12.8 M ops/s** | 🟢 O(N) |
| despawn | 37.5 | **26.7 M ops/s** | 🟢 O(N) |
| `Commands::despawn` + apply | 43.0 | **23.2 M ops/s** | 🟢 O(N) |
| event send → tick → iter | 6.6 | **152 M ops/s** | 🟢 O(N) |
| resource read | 3.0 | **330 M ops/s** | 🟢 O(1) |
| resource write | 2.9 | **343 M ops/s** | 🟢 O(1) |
| `has_resource` | 2.0 | **491 M ops/s** | 🟢 O(1) |
| `has_relation` (SubjectIndex) | 162 | **6.2 M ops/s** | 🟢 O(1) |
| Scheduler `run()` 1 система (100k) | 10.3 | **97 M ops/s** | 🟢 O(N) |
| Scheduler `run()` 2 системы (1 stage) | 8.8 | **114 M ops/s** | 🟢 O(N) |

**Параллельное ускорение (speedup = seq/par, 12 потоков; `parallel_diagnostics`, 12 ядер,
обновлено 2026-06-17). ЛЁГКАЯ нагрузка (movement write — memory-bound), полная N-кривая
показывает «долину смерти» и точку пересечения:**

| Сценарий | 5K | 10K | 25K | 50K | 100K | 200K |
|----------|:--:|:---:|:---:|:---:|:----:|:----:|
| 3 независимые системы | 0.87× | 1.04× | 1.64× | **2.70×** | **2.90×** | **3.41×** |
| 1 система intra-par (1 архетип) | 0.95× | 0.97× | 0.99× | 0.99× | **2.82×** | **4.65×** |
| 1 система intra-par (4 архетипа) | 0.95× | 0.96× | 1.09× | 0.98× | **2.38×** | **2.56×** |

> Потолок ~3.4× (3 системы) / ~4.6× (intra) на 12 потоках — это **bandwidth-предел лёгкой
> memory-bound работы** (упор в пропускную способность памяти раньше, чем в счёт), НЕ дефект
> планировщика. intra-par имеет резкий порог: ≈паритет до 50K, затем скачок (par_for_each
> включает адаптивный chunking). *Замер однократный (1µs-гранул) — отдельные ячейки шумны; для
> 4arch@200K=2.56× это вероятный недо-замер, тренд: PAR выигрывает 2.5–4.6× на 100K+.*

**На РЕАЛЬНОЙ CPU-нагрузке (atan2/cos/инверсии, отдельный CPU-heavy probe — НЕ из лёгкого прогона выше):**

| Сценарий | speedup @100K | Комментарий |
|----------|:-------------:|-------------|
| CPU-bound, изолир. архетипы (2-3 sys) | **5.0–5.2×** | 🟢 Межсистемный, реальная работа |
| CPU-bound `par_for_each` (внутрисистемный) | **3.5×** | 🟢 atan2+cos, >> PAR_CHUNK |
| 12 solo-систем, 12 архетипов | **4.4×** | 🟡 Насыщение ~8 потоков |

> **Ключевой вывод:** ASD дробит каждую систему на чанки по воркерам — это даёт **до 5× на реальной
> CPU-нагрузке** и тонкую балансировку неравномерных систем. На лёгкой/тривиальной работе дробление
> overhead'но (см. `schedule` §14.9, valley-of-death выше) — для малых/лёгких миров автоотключатель
> (ниже) переводит stage на sequential. Это и есть наш сознательный trade-off: проигрыш на синтетике
> с мелкой работой ради выигрыша на настоящей.

**Event pipeline — стабильный throughput (M ops/s)** *(`parallel_diagnostics`, 12 потоков, обновлено 2026-06-17):*

| N entity | 5K | 10K | 25K | 50K | 100K | 200K |
|----------|:--:|:---:|:---:|:---:|:----:|:----:|
| Emit→Listen (2 системы) | 535 | 563 | 598 | 512 | 414 | 498 |
| Полный пайплайн (6 систем) | 311 | 313 | 281 | 345 | 509 | 509 |

> **Вывод:** Event pipeline готов к production. Throughput держится в здоровой полосе **~280–600 M ops/s**
> на всём диапазоне, overhead минимален даже при 6 системах. Emit→Listen пик ~600 M ops/s в среднем
> диапазоне (25K); полный пайплайн из 6 систем **растёт с масштабом** (281→509 M ops/s к 200K) —
> лучшее распределение работы по ядрам на больших мирах. *Замер однократный, гранулярность таймера 1µs ⇒
> на малых N (<5K) Meps зашумлён; робастная зона — 5K+.*

**Автоотключение PAR — эмпирические пороги** *(подтверждены прогоном 2026-06-17):*

| Систем | Порог (entity/system) | Обоснование (свежие числа) |
|--------|:---------------------:|-------------|
| 3+ систем | 15 000 | 10K=1.04× (наравне), 25K=**1.64×**, 50K=**2.70×** — порог 15K попадает в зону входа в выигрыш |
| 2 системы | 25 000 | Пересечение PAR/SEQ около 25K (не перемерялось в этом прогоне — 1 и 3 системы) |
| 1 система | 80 000 | 50K=0.99× (паритет), 100K=**2.82×** — пересечение ~80–100K |

> **«Valley of death» (уточнено по свежим данным):** долина **глубже всего на малых N** — при <1K
> PAR до **2.4–3.6× медленнее** SEQ (3 системы @100 = 0.28×; 1 система @100 = 0.42×). При **5K–50K
> PAR ≈ паритет** (0.87–0.99×) — overhead есть, но выгоды ещё нет. Прежняя формулировка «2-3× медленнее
> при 5000–50000» была переоценкой. Автоотключатель гасит PAR в этой зоне (порог per-system выше),
> переводя stage на sequential.

**Фрагментированный мир (бенч `frag_world`):**

Профиль ~ many_foxes @1000: 28k entity, 1000 цепочек root→26 узлов→prim через `ChildOf`
→ 27k уникальных родителей. **ДО** рефакторинга (модель «пара = компонент архетипа») мир
фрагментировался на **27 005 архетипов**; **ПОСЛЕ** (2026-06-11) тот же мир —
**5 архетипов**. Все таблицы выше меряны на мирах из единиц архетипов и фрагментированный
профиль не ловили. Числа (i5-12400F, release + LTO, медиана из 9):

| Операция | ДО (27k архетипов) | ПОСЛЕ (5 архетипов) | Δ |
|----------|:------------------:|:-------------------:|:--:|
| `Query::new` Read×1 (28k строк) | 549 µs | **~0.2-0.3 µs** | ~2000× |
| `Query::new` Read×2 (1k строк) | 185 µs | **~0.15 µs** | ~1200× |
| `Query::new` Read×3 (27k строк) | 1.42 ms | **~0.2-0.4 µs** | ~4000× |
| `Query::new` (Read, Maybe) | 912 µs | **~0.15-0.2 µs** | ~5000× |
| `Query::new` (Read, Without) | 477 µs | **~0.15 µs** | ~3000× |
| `Query::new` (Read, With) (1k) | 222 µs | **~0.17 µs** | ~1300× |
| `Query::new` редкий комп. (8 строк) | 173 µs | **~0.12 µs** | ~1400× |
| `Query::new` Changed (with_tick) | 974 µs | **~0.13 µs** | ~7000× |
| `targets_of` ×27k родителей | 264 µs (9.8 ns/вызов) | **~190 µs (7 ns)** | 1.4× |
| `target_of` ×27k | 1.64 ms (61 ns/вызов) | **80 µs (3 ns)** | 20× |
| random `get_mut` ×28k (shuffle) | 3.25 ms (116 ns/вызов) | **195 µs (7 ns)** | 16× |
| random `get_mut_by_id` ×28k | — | **172 µs (6.1 ns)** | 19× от ДО-get_mut |
| `has_component` ×28k | 425 µs (15 ns/вызов) | **120 µs (4.3 ns)** | 3.5× |
| extract-цикл (18 `Query::new` + iter) | **15.1 ms** | **~0.21 ms** | **73×** |
| spawn поддерева (28 spawn + 27 `add_relation`) | 86.8 µs (3.2 µs/add_relation) | **~14 µs (0.5 µs)** | 6× |
| построение мира 28k | 47.5 ms | **~7 ms** | 6× |

> Причина ускорения: relations вынесены из идентичности архетипа (27k архетипов → 5), кандидаты
> Query::new берутся из индекса по компоненту, доступ по ComponentId с линейным поиском колонки при ≤8 компонентах.
> Бенч-страж: `cargo run --release -p apex-bench --bin frag_world` — падение >20% на нём
> блокирует мерж.
>
> **ECS-атрибутируемый выигрыш** здесь — extract-цикл 15.1 ms → 0.21 ms (73×) и времена `Query::new`
> выше: это чистая работа ядра. Downstream-эффект на реальной 3D-сцене движка (стресс скиннинга
> `many_foxes`) измеряется в FPS, но FPS определяется рендером/GPU, а не ECS — эти числа живут в
> руководстве **движка** (apex-engine), не в ядровом.

### 14.8 Сравнение с Bevy 0.18 и Legion 0.4

Микро-бенчи `apex-bench` (criterion) против **современных** движков: `bevy_ecs 0.18.1`
(фича `multi_threaded`) и `legion 0.4.0`. Запуск:
`cargo bench -p apex-bench --bench benchmarks --features "bevy legion"`. Методология честная:
apex использует **персистентный `QueryState`** там же, где Bevy (иначе сравнивали бы наш
ergonomic-путь с кэширующим Bevy); фильтрованные/событийные бенчи имеют **стражи честности**
(`tests/*_fairness.rs` — apex и Bevy обязаны выполнять одинаковую работу, напр. прочитать
одинаковое число событий / увидеть одинаковое число changed). Меньше = лучше.

Числа ниже — **полный 3-way прогон 2026-08-27** (все движки в одном процессе ⇒ дрейф машины
канселится, ratio apex/bevy надёжен; абсолютные значения ±10-40 % между прогонами). Прогон снят
на фиксе `BENCH-REGRESS-0824` (реестр `plans/TECH_DEBT.md`) — том самом заходе, который вернул
`schedule`/`wide_iter`/`fragmented_iter` к записанным числам. Машина: Windows 11, 12 логических
ядер. Снимок этих же чисел закоммичен как байзлайн-гейт
(`tools/baselines/core_bench.baseline.json` + `tools/bench_baseline.ps1`).

> **Как читать абсолютные числа.** Между двумя прогонами ОДНОГО дня на этой машине эталоны
> (bevy/legion) разошлись на 2-11.5 %. Поэтому колонка «Итог» (отношение) — надёжна, а абсолютные
> микросекунды сравнимы только внутри одного прогона. Именно поэтому компаратор байзлайна смотрит
> на эталоны ПЕРВЫМИ и отказывается сравнивать, если они уехали: тогда прогон говорит о машине,
> а не о ядре.

| Бенч | apex | bevy 0.18 | legion 0.4 | Итог vs Bevy |
|------|:----:|:---------:|:----------:|------|
| changed_iter_static (10k, НИЧЕГО не изменилось) | **15 ns** | 3.54 µs | — | 🟢 **×241** |
| changed_iter_frag (26 арх, Changed) | **473 ns** | 4.29 µs | — | 🟢 **×9.1** |
| despawn_recursive (поддерево 1k) | **22.4 µs** | 52.4 | — | 🟢 **×2.3** |
| events (send+read 10k) | **13.4 µs** | 29.2 | — | 🟢 **×2.2** |
| add_remove (10k) | **520 µs** | 832 | 2627 | 🟢 ×1.6 (vs legion ×5.1) |
| schedule (3 sys / 40k) | **26.3 µs** | 39.5 | 30.7 | 🟢 **×1.5** (и ×1.16 vs legion) |
| commands_spawn (10k) | **398 µs** | 457 | — | 🟢 ×1.15 |
| get_component (random ×10k) | **34.9 µs** | 37.9 | 50.6 | 🟢 ×1.09 (vs legion ×1.45) |
| despawn (10k) | **280 µs** | 295 | 474 | ≈ паритет (vs legion ×1.7) |
| or_iter | **5.01 µs** | 5.16 | — | ≈ паритет |
| simple_iter (10k) | 8.74 µs · dense **6.38** | 8.67 | 5.76 | ≈ паритет (dense ×1.36) |
| wide_iter (5 comp: 4R+1W) | 3.69 µs | 3.66 | **2.13** | ≈ паритет |
| commands_insert (10k) | 510 µs | **467** | — | 🟡 −8 % |
| heavy_compute (par) | 548 µs | **506** | **410** | 🟡 −8 % |
| changed_iter (Changed, 10 % dirty) | 8.47 µs | **7.56** | — | 🟡 −11 % |
| simple_insert (10k×4 comp) | 371 µs | **329** | **227** | 🟡 −11 % |
| events_frame_loop (кадровая петля) | 134 µs | **107** | — | 🔴 −20 % |
| relations (build+iter 10k ChildOf) | 855 µs | **622** | — | 🔴 −27 % |
| fragmented_iter (26 арх) | 175 ns | **126** | 174 | 🔴 −28 % (≈ legion) |

Группы без аналога у эталонов (apex-фокус): `propagate` 281 µs, **`propagate_static` 103 ns**
(10k узлов, ничего не движется — PE-C1), `query_relation` 43.9 µs, `par_split`/`par_split_ab`/
`par_uniform_ab` (A/B диспетчера, `decisions/ADR-003`).

**Итог: 8 побед / 4 паритета / 7 отставаний** против современного Bevy. Главное изменение с
прошлой редакции таблицы: **`schedule` перевернулся в победу ×1.5** (cost-model планировщик,
§13.1.3 и `ADR-003`), а **семейство `changed_*` стало нашим самым большим отрывом** — ×241 на
статичной сцене и ×9.1 на фрагментированной, потому что поколонный агрегат тиков (`ADR-011`)
позволяет `Changed<T>` скипать целые архетипы за O(1), тогда как Bevy сканирует построчно. Это
не микро-тюнинг, а другая асимптотика, и она — ровно про то, как выглядит кадр редактора:
статичная сцена с живыми потребителями изменений.

**Природа отставаний (не баги):**
- **fragmented_iter** — 26 архетипов по 20 строк: доминирует пер-архетипная работа, а не итерация.
  Мы вровень с Legion и позади Bevy на микро-тюнинге его codegen. Алгоритмически обход тот же.
- **relations** — архитектурная цена ДВУСТОРОННЕГО индекса (у Bevy его нет; за это мы берём
  `despawn_recursive` ×2.3 и `query_relation`, которых у него нет вовсе).
- **simple_insert / heavy_compute / commands_insert** — диффузные 8-11 %: bound на archetype-move
  из разбросанных строк и микро-тюнинг codegen. Где Legion впереди
  (simple_insert/simple_iter/wide_iter/heavy_compute) — у него **нет change detection**; iter-выигрыш
  Legion apex уже берёт своим dense-путём (`for_each_chunk`: simple_iter dense 6.38 ≈ legion 5.76).
- **changed_iter (10 % dirty)** — на «горячей» сцене агрегат не спасает (архетип не скипается), и
  остаётся построчный скан; −11 % — цена нашего более дорогого `Mut`. Обратная сторона тех самых
  ×241/×9.1 на холодной и фрагментированной сцене.
- **events_frame_loop** — единственная событийная группа, где мы позади (при том что `events`
  ×2.2): кадровая петля платит за персистентные курсоры ридеров (`ADR-010` «запуск = прочтение»),
  которых у Bevy нет. Осознанная цена семантики, не дефект.

> Полная история бенч-кампаний и «коррекции честности» — в архивах планов (`plans/archive/`).

---

## 15. Полный пример

Минимальный рабочий пример, демонстрирующий все основные концепции:

```rust
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};
use serde::{Serialize, Deserialize};

// Компоненты — #[derive(Component)] обязателен (авто-регистрация через linkme)
#[derive(Component, Clone, Copy, Serialize, Deserialize)]
struct Position { x: f32, y: f32 }

#[derive(Component, Clone, Copy, Serialize, Deserialize)]
struct Velocity { x: f32, y: f32 }

#[derive(Component, Clone, Copy, Serialize, Deserialize)]
struct Health { current: f32, max: f32 }

#[derive(Component, Clone, Copy)]
struct Player;

// Ресурс
#[derive(Clone, Copy, Serialize, Deserialize)]
struct DeltaTime(f32);

// Событие
#[derive(Clone, Copy)]
struct DeathEvent { entity: Entity }

system! {
    fn movement_system(
        q: (&Velocity, &mut Position),
        dt: Res<DeltaTime>,
    ) {
        q.for_each_mut(|_, (vel, mut pos)| {   // &mut Position → Mut<Position>
            pos.x += vel.x * dt.0;
            pos.y += vel.y * dt.0;
        });
    }
}

system! {
    fn cleanup_dead(world: &mut World) {
        let dead: Vec<Entity> = world
            .query::<(Entity, &Health)>()
            .iter()
            .filter(|(_, hp)| hp.current <= 0.0)
            .map(|(e, _)| e)
            .collect();
        for e in dead {
            world.despawn(e);   // эксклюзив → немедленное structural-изменение
        }
    }
}

fn main() {
    let mut world = World::new();

    // Регистрация
    world.register_component_serde::<Position>();
    world.register_component_serde::<Velocity>();
    world.register_component_serde::<Health>();
    // Player авторегистрируется через #[derive(Component)]; serde ему не нужен
    world.insert_resource(DeltaTime(0.016));
    world.add_event::<DeathEvent>();  // до запуска систем, читающих или пишущих DeathEvent

    // Спавн
    let player = world.spawn((
        Position { x: 0.0, y: 0.0 },
        Velocity { x: 1.0, y: 0.0 },
        Health   { current: 100.0, max: 100.0 },
        Player,
    ));

    world.spawn_many(500, |i| (
        Position { x: i as f32, y: 0.0 },
        Velocity { x: 0.1, y: 0.0 },
        Health   { current: 50.0, max: 50.0 },
    ));

    // Планировщик: единый вход add_systems + явные этапы
    let mut sched = Scheduler::new();

    sched.add_systems(StageLabel::tag("sim"), movement_system);
    sched.add_systems(StageLabel::tag("cleanup"), cleanup_dead); // эксклюзивная

    // sim → cleanup → остальные
    sched.configure_stages(vec![
        StageLabel::tag("sim"),
        StageLabel::tag("cleanup"),
    ]);

    sched.compile().unwrap();

    // Game loop
    for _ in 0..3 {
        sched.run(&mut world);
    }

    println!("entities: {}", world.entity_count());

    // Сохранение
    use apex_serialization::WorldSerializer;
    let snap = WorldSerializer::snapshot(&world).unwrap();
    std::fs::write("save.json", snap.to_json().unwrap()).unwrap();
    println!("saved {} entities", snap.entities.len());
}
```

> **Вариант с Lua-скриптингом:** Тот же пример, но логика движения вынесена в `.lua`-скрипт:
>
> ```rust
> use apex_scripting::{ScriptEngine, WorldScriptingExt};
> use apex_macros::Scriptable;
>
> // Компоненты — добавляем Scriptable для доступа из Lua
> #[derive(Component, Clone, Scriptable)]
> struct Position { x: f32, y: f32 }
>
> #[derive(Component, Clone, Scriptable)]
> struct Velocity { x: f32, y: f32 }
>
> #[derive(Component, Clone, Scriptable)]
> struct Health { current: f32, max: f32 }
>
> #[derive(Component, Clone, Scriptable)]
> struct Player;
>
> #[derive(Component, Clone, Scriptable)]
> struct DeltaTime(f32);
>
> fn main() {
>     let mut world = World::new();
>
>     // Настройка ScriptEngine — используем WorldScriptingExt (один вызов)
>     let mut engine = ScriptEngine::new();
>     world.register_scriptable::<Position>(&mut engine);
>     world.register_scriptable::<Velocity>(&mut engine);
>     world.register_scriptable::<Health>(&mut engine);
>     world.register_scriptable::<Player>(&mut engine);
>     world.register_scriptable_resource::<DeltaTime>(&mut engine);
>
>     engine.load_script_str("move", r#"
> function run()
>     local dt = delta_time()
>     for entity in query({"Read:Velocity", "Write:Position"}) do
>         entity.position.x = entity.position.x + entity.velocity.x * dt
>         entity.position.y = entity.position.y + entity.velocity.y * dt
>         commit(entity)
>     end
> end
>     "#).unwrap();
>     engine.set_active("move").unwrap();
>
>     // Спавн
>     let _player = world.spawn((
>         Position { x: 0.0, y: 0.0 },
>         Velocity { x: 1.0, y: 0.0 },
>         Health   { current: 100.0, max: 100.0 },
>         Player,
>     ));
>
>     world.spawn_many(500, |i| (
>         Position { x: i as f32, y: 0.0 },
>         Velocity { x: 0.1, y: 0.0 },
>         Health   { current: 50.0, max: 50.0 },
>     ));
>
>     // Game loop
>     for _ in 0..3 {
>         engine.run(0.016, &mut world);
>         world.tick();
>     }
>
>     println!("entities: {}", world.entity_count());
> }
> ```

---

## 16. Быстрый справочник

### World API

| Метод | Описание |
|---|---|
| `spawn(bundle)` | Создать entity с набором компонентов (принимает Bundle; `spawn(())` для пустой entity; одиночный компонент — напрямую; кортеж `(A, B)` до 12 элементов; `#[derive(Bundle)]` с вложенностью) |
| `spawn_many(n, \|i\| bundle)` | Batch-спавн N одинаковых бандлов (возвращает Vec; bulk-copy для 2+ компонентов без Drop) |
| `spawn_many_silent(n, \|i\| bundle)` | Batch-спавн N одинаковых бандлов (без возврата Vec) |
| `spawn_batch(iter)` | Спавн из итератора бандлов (разные типы) |
| `entity(entity)` | `EntityRef` (read-only): `get`, `has_relation`, `target_of`/`targets_of`; паникует если entity мертва (`get_entity` → `Option`) |
| `entity_mut(entity)` | `EntityWorldMut` (полный доступ): `insert`/`remove`/`despawn`/`get_mut` + иерархия `set_parent`/`add_child`/`with_children` (`get_entity_mut` → `Option`) |
| `despawn(entity)` | Уничтожить entity |
| `insert(entity, component)` | Добавить компонент |
| `remove::<T>(entity)` | Удалить компонент |
| `get::<T>(entity)` | Прочитать компонент → `Option<&T>` |
| `get_mut::<T>(entity)` | Изменить компонент → `Option<&mut T>` |
| `component_id::<T>()` | ComponentId типа → `Option<ComponentId>` |
| `get_by_id::<T>(entity, cid)` | `get` по заранее взятому ComponentId — без TypeId-hash на вызов (горячие циклы) |
| `get_mut_by_id::<T>(entity, cid)` | `get_mut` по ComponentId (стампит change-tick) |
| `insert_resource(value)` | Вставить ресурс (поверх имеющегося — замена значения: изменение, не добавление) |
| `resource::<T>()` | Прочитать ресурс (panic если нет) |
| `is_resource_changed::<T>()` / `is_resource_added::<T>()` | Записан / добавлен ли ресурс после начала окна мира (`last_run_tick`: в эксклюзивной системе и условии — их собственное окно) → `bool` (`false`, если ресурса нет) |
| `resource_changed_tick::<T>()` / `resource_added_tick::<T>()` | Тик последней записи / добавления ресурса → `Option<Tick>` |
| `resource_mut::<T>()` | Изменить ресурс → ленивый `ResMut<T>` (штамп на записи, не на взятии; ADR-012) |
| `try_resource::<T>()` | Безопасное чтение ресурса → `Option<Res<T>>` |
| `try_resource_mut::<T>()` | Безопасное мутабельное чтение → `Option<ResMut<T>>` (та же ленивость) |
| `has_resource::<T>()` | Проверить наличие ресурса → `bool` |
| `remove_resource::<T>()` | Удалить ресурс → `Option<T>` |
| `add_event::<T>()` | Зарегистрировать тип события — обязательно до запуска систем, которые его читают или пишут (сам регистрирует только `send_event`) |
| `check_event_access(system, &access)` | Все ли типы событий из декларации системы зарегистрированы → `Result<(), UnregisteredEvent>` (ошибка называет систему, тип и вызов `add_event`); `assert_event_access` — то же с паникой |
| `send_event(event)` | Отправить событие (авторегистрация, не паникует) |
| `event_reserve::<T>(cap)` | Предаллоцировать буфер для событий типа T (избежать реаллокаций) |
| `event_reserve_by_type(type_id, cap)` | То же по `TypeId` (для планировщика) |
| `events::<T>()` | Получить `Events<T>` (иммутабельно) |
| `events_mut::<T>()` | Получить `Events<T>` (мутабельно) |
| `event_reader::<T>()` | Создать `EventReader<T>` (`&mut World`, эксклюзивный путь) |
| `event_writer::<T>()` | Создать `EventWriter<T>` (`&mut World`) |
| `tick()` | Инкрементировать счётчик тика (flush событий — Scheduler) |
| `query::<Q>()` | Кешированный read-only запрос (`Q: ReadOnlyWorldQuery`) над архетип-кэшем мира |
| `query_mut::<Q>()` | Кешированный запрос с write-формами (`&mut self`) |
| `query_changed::<Q>(tick)` | Read-only запрос с базой change detection (`Changed`/`Added` как фильтр) |
| `query_mut_changed::<Q>(tick)` | То же для write-форм |
| `query_builder()` / `query_builder_mut()` | Динамический запрос по runtime-`ComponentId` (скриптинг/инспектор) |
| `query_relation::<K, Q>(kind, target)` | Query по relation |
| `query_wildcard::<K, Q>(kind)` | Query по relation (любой target) |
| `add_relation(s, kind, t)` | Создать связь subject→target (O(1), без структурных изменений; мёртвые s/t — no-op+warn) |
| `add_relation_batch(&subjects, kind, target)` | Массовое добавление relation (bulk-вставка в индексы) |
| `has_relation(s, kind, t)` | Проверить наличие связи |
| `target_of(s, kind)` | Получить target связи → `Option<Entity>` (generation-честно) |
| `targets_of(kind, parent)` | Итерация по дочерним entity — O(числа детей) |
| `despawn_recursive(kind, e)` | Удалить entity + потомков (для cascade-видов хватает обычного `despawn`) |
| `iter_relations()` | Все связи мира `(subject_index, kind_idx, target)` — сериализация |
| `add_relation_by_kind_idx(s, kind_idx, t)` | Низкоуровневое добавление по kind_idx (restore/горячие циклы) |
| `register_component::<T>()` | Зарегистрировать компонент |
| `register_component_serde::<T>()` | Зарегистрировать + бинарная сериализация (`postcard`) |
| `register_component_serde_json::<T>()` | Зарегистрировать + JSON-сериализация (для префабов) |
| `require_component::<C, R>()` | Объявить: C требует R — спавн дотягивает `R::default()` (§2.2.1; derive-атрибут `#[require(…)]`) |
| `on_add::<T>(fn)` | Хук «компонент T появился у entity» (§5.2.10); один хук на компонент, fn-pointer без захватов |
| `on_insert::<T>(fn)` | Хук «значение T записано» — spawn, insert нового или поверх старого (после `on_add`) |
| `on_replace::<T>(fn)` | Хук «значение T сейчас уйдёт» — перезапись insert'ом или удаление; старое значение ещё читается |
| `on_remove::<T>(fn)` | Хук «entity сейчас потеряет T» (remove/despawn/каскад/команды); вызывается ДО удаления — значение читается, при despawn entity жива |
| `track_removals::<T>()` | Включить эмиссию событий `Removed<T>` при потере компонента (аналог Bevy `RemovedComponents`) |
| `on_relation_add::<R>(fn)` | Хук появления пары вида R: `fn(&mut World, subject, target)` (§8.7) |
| `on_relation_remove::<R>(fn)` | Хук исчезновения пары (явный remove ИЛИ despawn-вычистка, вкл. каскад) |
| `entity_count()` | Количество живых entity → `usize` |
| `archetype_stats()` | Сводка по архетипам → `ArchetypeStats` (всего/пустых/строк/максимум + память: `component_bytes`/`tick_bytes`/`entity_bytes`, `total_bytes()`) |
| `is_alive(entity)` | Проверить, жив ли entity → `bool` |
| `has_component::<T>(entity)` | Проверить наличие компонента у entity → `bool` |
| `clear_entities()` | Удалить все entity, сохранив ресурсы и события |
| `current_tick()` | Текущий тик мира → `Tick` |
| `advance_frame()` | Конец кадра (без планировщика): флаш событий + продвижение change-tick |
| `advance_change_tick()` | Продвинуть change-tick на границе кадра (база `Changed<T>`); делает планировщик |
| `last_run_tick()` | База change-detection для систем → `Tick` |
| `register_template(name, tmpl)` | Зарегистрировать EntityTemplate по имени |
| `spawn_template_with(name, params)` | Создать entity из шаблона с параметрами |
| `template_registry().has(name)` | Проверить наличие шаблона → `bool` |
| `id()` | Уникальный id мира в процессе (привязка `QueryState`) |
| `check_change_ticks()` | Кламп старых change-тиков к окну `Tick::MAX_CHANGE_AGE`; автозапуск из `tick()`/`advance_change_tick()` раз в ~67M тиков — вручную нужен только при собственном цикле без них |

**`QueryState<Q>`**: per-system стейт запроса — `new()`, `query(&world)`,
`query_with_tick(&world, last_run)`; инкрементальное дополнение новыми архетипами,
ноль локов/аллокаций на вызов; привязка к миру по `World::id()` (§4.3.2).

**Плотная итерация:** `for_each_chunk`/`par_for_each_chunk` (read) и `for_each_chunk_mut`/
`par_for_each_chunk_mut` (write) на `Query` — слайсы колонок (`&[T]`/`&mut [T]`/`Option<&[T]>`),
write-слайс стампит change-tick всему диапазону; `Changed<T>`/`Added<T>` не компилируются (§4.3.1).

**`Or<(F1,…)>`**: дизъюнкция фильтров в запросе (§4.3).

**`Added<T>`**: фильтр «компонент добавлен после last_run»; переживает archetype
move, replace не перезапускает; с плотной итерацией не компилируется (§4.3.4).

**Итерация:** `iter()`/for-цикл/`single()`/`get(entity)` выдают `Q::Item`
(Bevy 1:1); entity — формой запроса `Query<(Entity, …)>`; `for_each(|e, item|)` —
наш диалект с явной entity. `q.get(e)`/`q.get_mut(e)` — random-access O(1);
`movement.run_if(...)` работает прямо на bare-fn (`FnSystemExt`).

**Generation-wrap:** слот entity, чей generation дошёл до `u32::MAX`, ретируется
(не переиспользуется) — застрявший хэндл прошлой «жизни» слота никогда не укажет на чужую
entity (ABA исключён; цена — одна запись на 2³² переиспользований слота).

**Stateful-системы и ASD:** системы с состоянием (`system!` со `struct {…}`,
замыкания с захватами) не делятся row-split'ом — один вызов `run` на кадр на весь
SubWorld (внутри можно `par_for_each`). Параллельность МЕЖДУ системами не ограничена.

**Утилита `apex_core::IndexStamp`**: генерационная «карта посещений» по
`entity.index()` — O(1) `mark`/`contains` без хэширования, очистка — `next_generation()`.
Замена `FxHashSet<Entity>`-на-кадр для ПЛОТНЫХ кадровых множеств (тысячи отметок;
generation entity не участвует — НЕ использовать для множеств, переживающих кадр).

### Scheduler API

| Метод | Описание |
|---|---|
| `add_systems(label, systems)` | **Единственный вход регистрации**: plain-fn системы, bare `system!`-идентификаторы (параллельные и эксклюзивные), `SystemConfig` (`sys`/`seq`/`par`/`par_access` + `.run_if*`) и кортежи до 12 — см. §6.0 |
| `FixedTime` (ресурс) | Фиксированный шаг для `StageLabel::FixedUpdate`: `from_hz`/`accumulate`/`overstep_fraction`, кап шагов (§6.0d) |
| `init_state(world, sched, s)` / `in_state`/`on_enter`/`on_exit` | App-состояния поверх run conditions; переход через `NextState<S>` (§6.0e) |
| `scoped(\|s\| { ... })` | Скоуп условий: `run_condition` внутри блока применяется ко всем регистрациям; по выходе восстанавливается (§6.0b) |
| `run_condition(f)` | Scope condition внутри `scoped()` (AND с собственными условиями систем) |
| `chain(names)` | Цепочка систем: `chain(&["a","b","c"])` — каждая после предыдущей |
| `before(a, b)` | `a` выполняется до `b` (по именам). Явный порядок приоритетнее авто-конфликтов |
| `after(a, b)` | `a` выполняется после `b` (по именам). Явный порядок приоритетнее авто-конфликтов |
| `independent(names)` | Объявить системы порядко-независимыми: при `BidirectionalWriteRead` не падать, сериализовать в порядке регистрации (детерминированно) |
| `configure_stages(order)` | Задать порядок этапов (вместо порядка по приоритету) |
| `apply_deferred()` | Sync-point после последней зарегистрированной системы (§6.0c) |
| `compile()` | Скомпилировать план → `Result` (возвращает мгновенно если граф не изменился) |
| `compile_with_world(&world)` | Компиляция с заполнением имён компонентов для диагностики |
| `enable_event_ordering(bool)` | Вкл/выкл автоматическое упорядочивание по `Emit`/`Listen` (по умолч. `true`) |
| `event_pipeline::<E>()` | Создать строитель конвейера для типа события E |
| `run(&mut world)` | Запустить (параллельно если возможно) |
| `run_sequential(&mut world)` | Запустить последовательно |
| `debug_plan()` | Краткий план выполнения |
| `debug_plan_verbose()` | Подробная диагностика плана |

> **Настройка параллелизма — на World, не на Scheduler.** PAR-gating (`stage_parallel_min_entities`,
> `auto_disable_stage_parallel`, `max_chunk_size`) — поля `ChunkConfig` (`world.set_chunk_config(...)`,
> §13.1.3). Пометка «система использует внутренний `par_for_each`» — метод конфига `.par_for_each_used()`
> (`sys("имя", S).par_for_each_used()`), а не метод Scheduler.

**Pipeline API:**

| Метод | Описание |
|-------|----------|
| `EventPipelineBuilder::produced_by(name)` | Добавить Producer по имени (Emit<E>) |
| `EventPipelineBuilder::consumed_by(name)` | Добавить Consumer (Listen<E>) |
| `EventPipelineBuilder::build(sched)` | Применить зависимости к планировщику |
| `EventPipelineBuilder::build_validated(sched)` | Применить с проверкой ролей |

### `AccessDescriptor` API (builder-методы)

| Метод | Описание |
|---|---|
| `AccessDescriptor::new()` | Создать пустой дескриптор |
| `.read::<T>()` | Декларировать чтение компонента T |
| `.write::<T>()` | Декларировать запись компонента T |
| `.read_event::<T>()` | Декларировать чтение событий T |
| `.write_event::<T>()` | Декларировать запись событий T |
| `.event_reserve::<T>(cap)` | Зарезервировать буфер на cap событий T |
| `.par_for_each_used()` | Пометить, что система использует `par_for_each` внутри |
| `.whole_world()` | Пометить, что системе нужен глобальный доступ ко всем entity (ASD-чанкование запрещено) |
| `.merge(&other)` | Слить с другим дескриптором (max по резервам) |

### `StageLabel` API

| Метод | Описание |
|---|---|
| `StageLabel::tag("name")` | Краткий конструктор `StageLabel::Custom("name".into())` |
| `StageLabel::Update` | Этап по умолчанию (основная логика) |
| `StageLabel::Startup` | Однократный запуск при первом `run()` |
| `StageLabel::First` | Выполняется до всех остальных |
| `StageLabel::PreUpdate` | Обработка ввода |
| `StageLabel::FixedUpdate` | Фиксированный временной шаг (физика, детерминированная логика, 60 Hz) |
| `StageLabel::PostUpdate` | Пост-обработка (трансформации, коллизии) |
| `StageLabel::Last` | Финальная обработка, статистика |
| `StageLabel::Custom("name")` | Пользовательский этап |
| `StageLabel::standard_order()` | Стандартный порядок: Startup→First→PreUpdate→FixedUpdate→Update→PostUpdate→Last |
| `StageLabel::priority()` | Числовой приоритет (меньше = раньше) |

> **`App` API — в движке, не в ядре.** Тип `App` (`add_plugins`/`DefaultPlugins`/`add_state`/`run`/
> `update`) живёт в umbrella-крейте `apex-engine`, а не в `apex-ecs`. Его справочник — в руководстве
> движка. Ядро использует напрямую `World` + `Scheduler` (см. выше).

### Макрос `system!` (раздел 6)

**Единый макрос** для параллельных и эксклюзивных систем (`sequential_system!` удалён).

**Параллельная** (`impl AutoSystem`) — параметры:
`q: (&A, &mut B)` (Write→`Mut<T>`, нужен `mut`-биндинг), `q: &A`, `name: Res<T>`, `name: ResMut<T>`,
`name: &[E]`, `name: &mut Vec<E>`, `name: Cmd`, `name: Related<R>`, `name: Ctx` (весь мир, без пишущих
параметров), `__whole: WholeWorld`.

**Эксклюзивная** (`impl ExclusiveSystem`, FULL access, alone) — параметр `world: &mut World`
(**только он**, не комбинируется с другими). Регистрация — bare-идентификатором в
`add_systems(...)`; с условиями — `SystemConfig::exclusive(sys).run_if(…)`.

**Со состоянием** — `struct {…}` + `fn run(s: &mut Self, …)`; поля с `= default` → генерируется
`Default`; поля без дефолтов → `pub`, конструируйте значением.

### SystemContext API (раздел 6.7)

| Метод | Описание |
|---|---|
| `query::<Q>()` | Read-only `Query` над per-system SubWorld (`Q: ReadOnlyWorldQuery`) |
| `query_changed::<Q>(tick)` | То же с change detection (Changed<T> как фильтр) |
| `resource::<T>()` | Чтение ресурса (panic если нет) → `Res<T>` |
| `try_resource::<T>()` | Безопасное чтение ресурса → `Option<Res<T>>` |
| `entity_count()` | Количество entity |
| `commands()` | Thread-local `&mut Commands` |
| `query_unchecked::<Q>()` / `resource_mut_unchecked::<T>()` / `event_reader_unchecked::<T>()` / `event_writer_unchecked::<T>()` | *advanced* (`#[doc(hidden)]`): доступ через declared-access escape (§6.7); благословенный путь чтения событий — параметр `EventReader<E>` |
| `fetch_unchecked::<P>()` | *advanced*: извлечь `SystemParam`-кортеж `P` (§6.8) |
| `query_relation::<R, Q>(kind, target)` | Query по relation R к target + компоненты Q |
| `query_wildcard::<R, Q>(kind)` | Query по relation R (любой target) + компоненты Q |
| `targets_of::<R>(kind, parent)` | Итератор по дочерним entity |
| `has_relation::<R>(subject, kind, target)` | Проверить наличие связи |
| `target_of::<R>(subject, kind)` | Получить target связи → `Option<Entity>` |

### Commands API

| Метод | Описание |
|---|---|
| `spawn(bundle) -> EntityCommands` | Создать entity; билдер даёт `id()` сразу + `with_children`/связи (§7.1.1) |
| `spawn_batch(iter) -> Vec<Entity>` | Массовый спавн однотипных Bundle одним резервированием; возвращает id |
| `entity(e) -> EntityCommands` | Билдер для существующей entity (insert/set_parent/add_child/…) |
| `despawn(entity)` | Уничтожить entity (отложенно) |
| `insert(entity, component)` | Добавить компонент (отложенно) |
| `remove::<T>(entity)` | Удалить компонент (отложенно) |
| `remove_raw(entity, component_id)` | Удалить компонент по динамическому ComponentId |
| `insert_raw(entity, component_id, value)` | Добавить компонент по динамическому ComponentId |
| `add(fn)` | Произвольная команда `\|world: &mut World\|` |
| `spawn_template(name)` | Создать entity из шаблона (без параметров) |
| `spawn_template_with(name, params)` | Создать entity из шаблона с параметрами |
| `add_relation(subject, kind, target)` | Добавить relation (отложенно, без аллокации) |
| `remove_relation(subject, kind, target)` | Удалить relation (отложенно, без аллокации) |
| `add_relation_batch(subjects, kind, target)` | Массовое добавление relation |
| `apply(&mut world)` | Применить все буферизованные команды |

### EntityTemplate API

| Метод | Описание |
|---|---|
| `EntityTemplate::spawn(world, params)` | Создать entity из шаблона |
| `EntityTemplate::parent()` | Опционально: вернуть Entity родителя |
| `TemplateParams::new()` | Создать пустые параметры |
| `TemplateParams::set::<P>(value)` | Установить значение типизированного параметра |
| `TemplateParams::get::<P>()` | Получить значение параметра |
| `TemplateParams::json_overrides_iter()` | Пары `(type_name, serde_json::Value)` параметров, называющих компонент (их применяет префаб к корню) |
| `TemplateParam` | Трейт для типизированного параметра (`type Value = ...`) |
| `TemplateParam::component_type_name()` | Полное имя типа компонента, который параметр задаёт у корня префаба |
| `impl_entity_template!(T, \|this, world, params\| body)` | Макрос: реализовать `EntityTemplate` замыканием |

### Prefab API

| Метод | Описание |
|---|---|
| `PrefabLoader::new()` | Создать загрузчик префабов |
| `PrefabLoader::load_json(json)` | Загрузить префаб из JSON-строки |
| `PrefabLoader::load_file(path)` | Загрузить префаб из файла |
| `PrefabLoader::instantiate(world, manifest, overrides, parent, params)` | Создать entity из префаба (приоритет на корне: префаб → `params` → `overrides`) |
| `WorldSerializer::entity_to_prefab(world, e)` | Экспорт entity в префаб |
| `WorldSerializer::hierarchy_to_prefab(world, e)` | Экспорт entity + children в префаб |

### Hot-reload PrefabPlugin API

| Метод | Описание |
|---|---|
| `PrefabPlugin::new()` | Создать плагин префабов |
| `PrefabPlugin::load_directory(dir, reg)` | Загрузить все `.prefab` из директории |
| `PrefabPlugin::load_file(path, reg)` | Загрузить один prefab-файл |
| `PrefabPlugin::prefab_name(path)` | Получить имя префаба по пути файла |
| `PrefabPlugin::track_entity(id, entity)` | Привязать entity к AssetId префаба |
| `PrefabPlugin::reapply_asset(world, id)` | Пересоздать entity при изменении префаба |
| `PrefabPlugin::reapply_all(world)` | Пересоздать все отслеживаемые префабы |
| `PrefabPlugin::on_asset_changed(change)` | Обработать изменение файла |

### IsolatedWorld API

| Метод | Описание |
|---|---|
| `IsolatedWorld::new()` | Создать изолированный мир |
| `IsolatedWorld::tick()` | Выполнить один кадр (один `scheduler.run` над миром) |
| `IsolatedWorld::read_resource::<T>()` | Прочитать ресурс → `Option<&T>` |
| `WorldBridge::new()` | Создать два конца моста; каждый шлёт другому |
| `WorldBridge::send_action_event::<T>(event)` | Отправить action-событие (без сериализации) |
| `WorldBridge::send_event::<T>(event)` | Отправить сериализуемое событие (нужен register_event) |
| `WorldBridge::send_action(f)` | Отправить произвольное замыкание |
| `WorldBridge::register_event::<T>(world)` | Зарегистрировать тип для десериализации |
| `WorldBridge::apply_incoming(world)` | Применить входящие события в мир |
| `CloneableBridge::pair()` / `pair_with_config(config)` | Создать два клонируемых конца; каждый шлёт другому |
| `CloneableBridge::new(outgoing, incoming)` | Собрать конец из сырых каналов crossbeam (предпочтительнее `pair()`) |
| `CloneableBridge::send_action_event::<T>(event)` | Отправить action-событие |
| `CloneableBridge::send_event::<T>(event)` | Отправить сериализуемое событие |
| `CloneableBridge::register_event::<T>(world)` | Зарегистрировать тип для десериализации |
| `CloneableBridge::apply_incoming(world)` | Применить входящие события |
| `sync_bridge_cloneable(world)` | Эксклюзивная система: применяет пришедшее на ресурс `CloneableBridge` |

### Регистрация, условия и порядок систем (справочник)

**Конструкторы систем** (`use apex_scheduler::prelude::*`): `sys("name", struct)` (AutoSystem с явным
именем), `seq("name", fn)` (эксклюзивное замыкание `FnMut(&mut World)`), `par("name", closure)` /
`par_access("name", access, closure)` (*advanced*), `SystemConfig::exclusive(sys)` (эксклюзив как конфиг
для `.run_if*`). Все передаются в `add_systems(label, …)`.

**Run Conditions**

| Метод | Описание |
|---|---|
| `.run_if(closure)` | Opaque AND-комбинация — 90% случаев |
| `.run_if_cond(typed)` | Typed условие — планировщик видит `access()`, авто-порядок |
| `.run_if_cond((a, b))` | Tuple AND — оба typed, access мержится |
| `.or_else(closure)` | Opaque OR-комбинация — хотя бы одно true |
| `.or_else_cond(typed)` | Typed OR-условие |
| `s.run_condition(f)` | Scope condition внутри `scoped()` — применяется ко всем системам |
| `conditions::resource_exists::<T>()` | Ресурс T существует? (typed, `access: read<T>`) |
| `conditions::resource_equals(val)` | Ресурс равен значению? (typed, `access: read<T>`) |
| `conditions::any_with_component::<T>()` | Есть entity с компонентом? (typed, `access: read<T>`) |
| `conditions::run_until(n)` | Выполниться N раз |
| `conditions::every_n_frames(n)` | Раз в N кадров |
| `conditions::not(cond)` | Инвертировать условие |
| `cond.not()` | Инвертировать typed condition (наследует `access`) |

**Apply Deferred**

| Метод | Описание |
|---|---|
| `s.apply_deferred()` | Ручной sync-point: применить команды после последней системы |
| `chain() + HAS_DEFERRED` | Авто-apply: `system!` + `cmd: Cmd` → auto-split через compile |
| `run_sequential()` | Per-stage apply — Commands работают в тестах |
| `run()` | Per-thread + per-stage apply — production |

**Порядок и Pipeline**

| Метод | Описание |
|---|---|
| `s.chain(&["a", "b"])` | Явный порядок: a → b |
| `s.before("a", "b")` | a выполняется до b |
| `s.after("a", "b")` | a выполняется после b |
| `event_pipeline::<E>().produced_by("name")` | Producer в конвейере |
| `.consumed_by("name")` | Consumer в конвейере |
| `.build(&mut sched)` | Применить конвейер |

### WorldScriptingExt API (рекомендуемый способ регистрации)

| Метод | Описание |
|---|---|
| `world.register_scriptable::<T>(&mut engine)` | Зарегистрировать компонент в World и ScriptEngine (один вызов) |
| `world.register_scriptable_resource::<T>(&mut engine)` | Зарегистрировать ресурс в ScriptEngine |
| `world.register_scriptable_event::<T>(&mut engine)` | Зарегистрировать событие в World и ScriptEngine (один вызов) |

### ScriptEngine API

| Метод | Описание |
|---|---|
| `new()` | Создать ScriptEngine |
| `with_dir(path)` | Создать ScriptEngine с файловым watcher для `.lua` |
| `register_component::<T>(&world)` | Зарегистрировать компонент для доступа из Lua (низкоуровневый; рекомендуется `WorldScriptingExt`) |
| `register_resource::<T>()` | Зарегистрировать ресурс для доступа из Lua (низкоуровневый; рекомендуется `WorldScriptingExt`) |
| `register_event::<T>()` | Зарегистрировать событие для отправки из Lua (низкоуровневый; рекомендуется `WorldScriptingExt`) |
| `load_script_str(name, code)` | Загрузить скрипт из строки |
| `load_scripts()` | Загрузить все `.lua`-файлы из директории |
| `set_active(name)` | Установить активный скрипт |
| `run(dt, &mut world)` | Выполнить активный скрипт |
| `poll_hot_reload()` | Проверить изменения `.lua`-файлов на диске (`true` — что-то перезагружено); звать каждый кадр — отложенная в окне 50 мс правка подхватывается следующим вызовом после окна |
| `set_auto_commit(enabled)` | Коммитить строки `query`-итераторов без `commit(entity)` (см. §17.2) |

---

## 17. Lua Scripting

`apex-scripting` интегрирует скриптовый язык **Lua 5.4** (через крейт `mlua`) в ApexForge_ECS. Скрипты можно использовать для описания игровой логики, прототипирования и хот-релоада поведения без перекомпиляции Rust.

**Назначение — непроизводительные элементы.** Одна Lua-VM однопоточна внутренне
(`ScriptEngine` привязан к потоку создания, `!Send`). Он идеален для событийно-
ориентированной логики (диалоги, квесты, триггеры), тюнинга параметров и быстрого
прототипирования. Для CPU-bound обработки тысяч сущностей оставайтесь на чистых
Rust-системах (`AutoSystem`).

**Две модели запуска:**
- **Монолитный `run()`** (§17.1–17.8) — весь скрипт исполняется как одна
  эксклюзивная операция вне планировщика (`engine.run(dt, &mut world)`).
- **Lua-системы `system{}`** (§17.9) — отдельные скрипт-функции регистрируются как
  **первоклассные системы планировщика** (`engine.register_systems(&mut scheduler)`).
  Несмотря на однопоточность VM, они **исполняются конкурентно с непересекающимися
  Rust-системами** (main-thread NonSend-вид), с декларированным доступом,
  детерминированными спавнами и hot-reload. Это золотой путь для игровой логики.

### 17.1 Быстрый старт

```rust
use apex_scripting::{ScriptEngine, WorldScriptingExt};
use apex_macros::Scriptable;

// 1. Пометить компоненты, ресурсы и события
#[derive(Component, Clone, Scriptable)]
struct Position { x: f32, y: f32 }

#[derive(Component, Clone, Scriptable)]
struct Velocity { x: f32, y: f32 }

#[derive(Clone, Scriptable)]
struct Gravity(f32);  // ресурс (кортеж-структ)

#[derive(Clone, Scriptable)]
struct CollisionEvent { entity: Entity, damage: f32 }  // событие

#[derive(Component, Clone, Scriptable)]
struct Player;  // unit struct маркер — фильтр With<T>/Without<T>

#[derive(Component, Clone, Scriptable)]
struct Enemy;   // unit struct маркер

fn main() {
    let mut world = World::new();

    // 2. Настроить движок (WorldScriptingExt — один вызов для компонентов)
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable::<Velocity>(&mut engine);
    world.register_scriptable_resource::<Gravity>(&mut engine);
    world.register_scriptable_event::<CollisionEvent>(&mut engine);

    // 3. Загрузить скрипт
    engine.load_script_str("game", r#"
function run()
    local dt = delta_time()
    -- Движение всех entity с Velocity + Position
    for entity in query({"Read:Velocity", "Write:Position"}) do
        entity.position.x = entity.position.x + entity.velocity.x * dt
        entity.position.y = entity.position.y + entity.velocity.y * dt
        commit(entity)
    end
    -- Только игроки (с маркером Player)
    for entity in query({"Read:Health", "With:Player"}) do
        if entity.health.current < 50 then
            -- логика для раненых игроков
        end
    end
    -- Только не-Enemy
    for entity in query({"Read:Position", "Without:Enemy"}) do
        -- логика для дружественных entity
    end
end
    "#).unwrap();
    engine.set_active("game").unwrap();

    // 4. Game loop
    loop {
        engine.run(0.016, &mut world);
        world.tick();
    }
}
```

### 17.2 Глобальные функции Lua

| Функция | Сигнатура | Описание |
|---|---|---|
| `delta_time()` | `→ number` | Текущий dt, переданный в `run()` |
| `entity_count()` | `→ integer` | Количество entity в мире (снэпшот на начало `run()`) |
| `query(descs)` | `→ iterator` | Итерация по компонентам. Возвращает Lua-итератор для `for-in` |
| `commit(entity)` | — | Записать изменения Write-компонентов обратно в ECS |
| `spawn_entity(components)` | — | Создать entity с компонентами (отложенно, **не возвращает индекс**) |
| `despawn(entity_id)` | — | Уничтожить entity по id-строке `"index:generation"` (напр. `despawn(entity.entity)`) |
| `read_resource("TypeName")` | `→ table` | Прочитать ресурс (Lua таблица). Скрипт-система объявляет чтение всех ресурсов, привязанных к моменту `register_systems`, — планировщик разводит её с Rust-системой, которая такой ресурс пишет; ресурс, привязанный позже, из неё читается как `nil` с предупреждением (CTX-READS) — перерегистрируйте системы |
| `write_resource("TypeName", value)` | — | Записать ресурс (отложенно) |
| `emit_event("TypeName", value)` | — | Отправить событие (отложенно) |
| `print(...)`/`log(...)` | — | Логирование в `log::info!` в формате `print` из Lua: любое число значений любого типа, каждое через `tostring` (с `__tostring`), через табуляцию. `print({1, 2})` или `print(nil)` скрипт не прерывают |
| `log_debug(...)` | — | То же в `log::debug!` |
| `log_warn(...)` | — | То же в `log::warn!` |
| `log_error(...)` | — | То же в `log::error!` |
| `inspect(table)` | `→ string` | Рекурсивная сериализация таблицы в читаемую строку |

> **spawn_entity не возвращает индекс:** создание entity отложено до конца `run()`.
> Нельзя сделать `local e = spawn_entity({...})` и тут же `despawn(e)`.
> Для удаления используйте `despawn(entity.entity)` из query-итерации.
>
> **Авто-commit:** `engine.set_auto_commit(true)` (настройка движка — для всех его скриптов,
> по умолчанию выключена) коммитит каждую строку `query`-итератора без `commit(entity)`, ровно
> один раз: при переходе к следующей строке или при выходе из `for`-цикла, как бы он ни
> закончился — последней строкой, `break`, `return`, `goto` наружу (итератор отдаёт `for`
> четвёртым значением закрывающее значение Lua 5.4, его `__close` и коммитит). Строка, тело
> цикла которой бросило ошибку, не закончена и **не** коммитится — предупреждение в лог называет
> entity. Итератор, вызванный руками вне `for`, коммитит последнюю строку в конце прогона
> (`run()` или прогона скрипт-системы), если прогон не кончился ошибкой. Явный `commit(entity)`
> в таком цикле безвреден — авто-commit запишет те же значения ещё раз.
>
> **Read-компоненты защищены:** попытка изменить Read-компонент
> (`entity.position.x = 5` при `Read:Position`) выводит предупреждение в лог
> и не применяется.

### 17.3 Формат query-дескрипторов

```lua
-- query({"Mode:TypeName", ...})
-- Read    — иммутабельное чтение (значение доступно в entity таблице)
-- Write   — мутабельное чтение (требует commit(entity))
-- With    — фильтр: entity должен иметь компонент (значение НЕ возвращается)
-- Without — фильтр: entity НЕ должен иметь компонент
-- Changed — реактивный фильтр: компонент изменён с прошлого прогона (значение — через Read:)
-- Added   — реактивный фильтр: компонент добавлен с прошлого прогона (значение — через Read:)

-- Примеры:
query({"Read:Position"})                                -- только чтение
query({"Read:Velocity", "Write:Position"})               -- чтение + запись
query({"Read:Health", "Read:Position"})                  -- множественное чтение
query({"Read:Position", "With:Player"})                  -- только entity с Player
query({"Read:Position", "Without:Enemy"})                -- все кроме Enemy
query({"Read:Position", "Changed:Position"})             -- только изменённые Position
query({"Read:Pos", "Write:Vel", "With:Player", "Without:Dead"})  -- комбинированный
```

**Синтаксис:** Lua-таблица строк в формате `"Mode:TypeName"`. Без префикса — `Read` по умолчанию.
`Changed:`/`Added:` — реактивные фильтры (симметрично `With:`); чтобы получить значение
отфильтрованного компонента, добавьте `Read:` того же типа. Проходят через ту же ядерную
`DynQuery`-поверхность, что и типизированные запросы (§10.8).

### 17.4 Структура элемента query

Каждый элемент итератора `query()` — это Lua-таблица с полями компонентов, именованными **lowercase** имени типа:

```lua
-- Для компонентов:
--   struct Velocity { x: f32, y: f32 }
--   struct Position { x: f32, y: f32 }
-- Поля в Lua:
for entity in query({"Read:Velocity", "Write:Position"}) do
    entity.velocity.x, entity.velocity.y   -- чтение Velocity
    entity.position.x, entity.position.y   -- чтение/запись Position
    entity.entity                          -- id entity: строка "index:generation" (НЕ голое число)
    commit(entity)                         -- записать изменения Position
end

-- Для кортеж-структур (newtype):
--   struct Gravity(f32)
--   entity.gravity._value  -- доступ к значению

-- Для unit struct (маркеров):
--   struct Player;
--   struct Enemy;
--   Используются только как With<T>/Without<T> фильтры
--   В entity таблице НЕ возвращаются
```

### 17.5 Работа с ресурсами и событиями

```lua
-- Запись ресурса:
write_resource("Gravity", Gravity.new(1.62))

-- Чтение ресурса (возвращает Lua таблицу):
local g = read_resource("Gravity")
if g._value > 0 then
    -- используем g._value для newtype-структур
end

-- Отправка события:
emit_event("CollisionEvent", CollisionEvent.new(entity_id, 25.0))
```

> **Внутренняя архитектура:** `write_resource` и `emit_event` буферизуются во
> время выполнения скрипта (через `RegistryKey`) и применяются после завершения
> скрипта — это предотвращает двойной borrow при вызове внутри `query()`-итерации.

### 17.5.1 Кэширование запросов

Повторные вызовы `query()` с теми же дескрипторами автоматически кэшируются.
Кэш инвалидируется при каждом новом запуске скрипта (`set_world_ptr`).

```lua
-- Первый вызов — полное сканирование архетипов:
for entity in query({"Read:Velocity", "Write:Position"}) do ... end
-- Второй вызов с теми же дескрипторами — из кэша (быстрее):
for entity in query({"Read:Velocity", "Write:Position"}) do ... end
```

### 17.5.2 Change Detection после записи компонентов

При модификации компонентов через `commit(entity)` change ticks корректно обновляются.
Это значит, что `Changed<T>` в последующих Rust-системах видит изменения, сделанные скриптами.

> **Внутреннее устройство:** В `commit_entity_table()` при записи компонента
> вызывается `arch.set_change_tick(row, component_id, world.current_tick())`.

### 17.5.3 Обработка ошибок

`ScriptEngine::run()` логирует ошибки выполнения через `log::error!()`, но **не паникует** —
игра продолжает работать даже при падении скрипта:

```rust
engine.run(0.016, &mut world);
// При ошибке скрипта: ошибка в логе, мир не повреждён
```

Типы ошибок (`apex_scripting::ScriptError`):

| Вариант | Описание |
|---|---|
| `ScriptError::Compile` | Ошибка компиляции — синтаксис Lua, неверные типы |
| `ScriptError::Runtime` | Ошибка выполнения — неверный тип, паника в функции |
| `ScriptError::NotFound` | Скрипт с указанным именем не найден |
| `ScriptError::Io` | Ошибка чтения `.lua`-файла с диска |
| `ScriptError::Watcher` | Ошибка файлового наблюдателя (hot-reload) |
| `ScriptError::NoScriptDir` | Директория скриптов не задана |

`load_script_str()` и `load_scripts()` возвращают `Result<(), ScriptError>` — ошибки компиляции
должны обрабатываться явно:

```rust
match engine.load_script_str("game", code) {
    Ok(()) => log::info!("Скрипт скомпилирован"),
    Err(e) => log::error!("Ошибка компиляции: {}", e),
}
```

При хот-релоаде неудачная перекомпиляция **не заменяет** старый скрипт —
предыдущая рабочая версия продолжает использоваться.

### 17.6 Хот-релоад скриптов

`ScriptEngine` поддерживает горячую перезагрузку `.lua`-файлов из директории:

```rust
// Следить за директорией scripts/:
let mut engine = ScriptEngine::with_dir("scripts/");

// В game loop:
loop {
    engine.poll_hot_reload();  // проверить изменения файлов
    engine.run(dt, &mut world);
    world.tick();
}
```

При изменении `.lua`-файла движок автоматически перекомпилирует и применяет новый скрипт.
Если компиляция не удалась — старое поведение сохраняется, ошибка пишется в лог.

Редактор часто сохраняет файл в несколько записей. Изменение, пришедшее в течение 50 мс после
перезагрузки этого скрипта, не теряется: оно запоминается как отложенное, и первый
`poll_hot_reload()` после окна перечитывает файл таким, каким он стал, — поэтому загруженной
оказывается последняя запись. Отсюда требование звать `poll_hot_reload()` каждый кадр, а не
только когда «что-то пришло».

### 17.7 Поддерживаемые типы полей

| Rust тип | В Lua |
|---|---|
| `f32`, `f64` | `number` |
| `i32`, `i64`, `u32`, `u64`, `usize` | `integer` / `number` |
| `bool` | `boolean` |
| `String` | `string` |
| `Vec<T>` | `table` (последовательность) |
| `HashMap<String, V>` | `table` (ассоциативный массив) |
| Named struct | `table` с полями (через `#[derive(Scriptable)]`) |
| Tuple struct (1 поле) | `{ _value = ... }` (таблица-обёртка) |
| Unit struct (маркер) | `true` (boolean); фильтр через `With<T>`/`Without<T>` |
| C-like enum | `table`-неймспейс: `TileKind.Floor = 0`, `TileKind.Wall = 1` |

> **Конструкторы:** Для каждого типа, помеченного `#[derive(Scriptable)]`,
> в Lua регистрируется таблица-конструктор: `Position.new(x, y) → { x = ..., y = ... }`.
> Для unit struct (маркеров) — пустая таблица, используется только в `With<T>`/`Without<T>`.
>
> **C-like enum:** Константы доступны как поля таблицы: `TileKind.Floor` (без скобок).
> `#[derive(Scriptable)]` для enum генерирует таблицу `TileKind = { Floor = 0, Wall = 1, ... }`.
>
> **Sandbox изоляция:** Каждый скрипт выполняется в изолированном окружении `_ENV`.
> Доступны только: стандартные библиотеки Lua (`math`, `string`, `table`, ...),
> API-функции (`delta_time`, `query`, `commit`, ...) и конструкторы зарегистрированных типов.
> Глобальное окружение Lua недоступно из скриптов.

### 17.7.1 Ручная реализация `ScriptableRegistrar`

`#[derive(Scriptable)]` генерирует реализацию `ScriptableRegistrar` для структур
с поддерживаемыми типами полей (см. таблицу 17.7). Если ваш компонент содержит
нестандартные типы, требующие специальной логики конвертации, реализуйте трейт вручную:

```rust
use mlua::{Lua, Value};
use apex_scripting::ScriptableRegistrar;

struct Health { current: f32, max: f32 }

impl ScriptableRegistrar for Health {
    fn type_name_str() -> &'static str { "Health" }
    fn field_names() -> &'static [&'static str] { &["current", "max"] }

    fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        let t = lua.create_table()?;
        t.set("current", self.current)?;
        t.set("max", self.max)?;
        Ok(Value::Table(t))
    }

    fn from_lua(val: &Value) -> Option<Self> {
        let t = val.as_table()?;
        Some(Self {
            current: t.get("current").ok()?,
            max:     t.get("max").ok()?,
        })
    }

    fn register_lua_type(lua: &Lua) -> mlua::Result<()> {
        let t = lua.create_table()?;
        t.set("new", lua.create_function(|lua, (current, max): (f32, f32)| {
            let t = lua.create_table()?;
            t.set("current", current)?;
            t.set("max", max)?;
            Ok(t)
        })?)?;
        lua.globals().set("Health", t)
    }
}
```

**Когда нужна ручная реализация:**
- Enum с данными (варианты с полями) — макрос поддерживает только C-like enum
- Нестандартная логика конвертации
- Компонент из внешнего крейта, к которому нельзя добавить `#[derive(Scriptable)]`
- Нужна кастомная валидация при конвертации `Value → T`

### 17.8 Публичное API apex-core для скриптинга

Методы `World`, используемые `apex-scripting`:

| Метод | Описание |
|---|---|
| `world.registry().get_id::<T>()` | Получить ComponentId по типу |
| `world.archetypes()` | Список архетипов для итерации |
| `world.insert_resource(value)` | Вставить ресурс |
| `world.try_resource::<T>()` | Безопасное чтение ресурса |
| `world.send_event(event)` | Отправка события (авторегистрация типа) |
| `world.entity_allocator()` | Доступ к аллокатору entity (поиск по индексу) |

### 17.9 Lua-системы как первоклассные системы планировщика (`system{}`)

Вместо одного монолитного `run()` скрипт может объявить **несколько отдельных
систем**, которые планировщик запускает как обычные системы — с конфликт-детекцией,
детерминизмом и hot-reload. Это золотой путь для игровой логики на Lua.

```lua
-- gameplay.lua — объявления верхнего уровня (исполняются при register_systems)
system{
    name  = "integrate",
    query = {"Read:Velocity", "Write:Position"},
    fn = function()
        for e in query({"Read:Velocity", "Write:Position"}) do
            e.position.x = e.position.x + e.velocity.x * delta_time()
            commit(e)
        end
    end,
}

system{
    name  = "spawn_particles",
    query = {"Read:Position"},
    fn = function()
        spawn_entity({ position = Position.new(0.0, 0.0) })  -- детерминированный id
    end,
}
```

```rust
// Регистрация и запуск через планировщик
let mut scheduler = Scheduler::new();
engine.register_systems(&mut scheduler);   // транслирует system{} → системы планировщика

loop {
    engine.poll_hot_reload();               // при изменении .lua-файла
    engine.register_systems(&mut scheduler);// идемпотентно: заменяет прошлое поколение
    engine.set_delta_time(dt);              // dt для всех Lua-систем этого кадра
    scheduler.run(&mut world);              // Lua-системы бегут вместе с Rust-системами
    world.tick();
}
```

**Модель исполнения и параллелизм.** Каждая Lua-система — main-thread `NonSend`-система
(VM однопоточна). Все Lua-системы декларируют скрытую запись на маркер-токен `ScriptVm`,
поэтому планировщик **сериализует Lua↔Lua** (одна VM никогда не трогается двумя системами
разом) и при этом **параллелит Lua↔Rust** по реальным декларациям доступа: Lua-система с
`Write:Position` не пойдёт параллельно с Rust-системой, пишущей `Position`, но пойдёт
параллельно с независимой. Эксклюзивность выражена в access-модели, без `Mutex`.

**Декларированный доступ (обязателен).** `query` в `system{}` — это декларация доступа для
планировщика. Внутри `fn` вызовы `query()`/`commit()` резолвят **только** объявленные
компоненты; обращение к необъявленному — громкая аномалия (§0.2a) и пустой результат.
Система, ссылающаяся на **незарегистрированный** компонент, **не регистрируется вовсе**
(иначе недо-декларация = гонка). Регистрируйте компоненты до `register_systems`.

**Эффекты.** Полный набор доступен и применяется через per-system Commands-слот
планировщика после стадии: `commit` (запись компонентов), `spawn_entity`/`despawn`
(структурные — **детерминированные id** под `scheduler.set_deterministic_spawn(true)`),
`write_resource`/`emit_event` (ресурсы и события).

**Hot-reload.** `register_systems` идемпотентен: повторный вызов после reload сначала
**снимает** прошлое поколение скрипт-систем из планировщика, затем регистрирует текущее —
изменённый набор `system{}` заменяет старый без дублей.

**`system{}` vs монолитный `run()`:**

| | `run()` (§17.1) | `system{}` (§17.9) |
|---|---|---|
| Запуск | `engine.run(dt, &mut world)` вне планировщика | `scheduler.run(&mut world)` |
| Конкуренция | эксклюзивно, одна операция | параллельно с непересекающимися Rust-системами |
| Гранулярность | один скрипт = одна операция | много именованных систем на скрипт |
| Детерминизм спавнов | id аллокатора | детерминированные id (D8b) |
| Конфликт-детекция | нет (эксклюзив) | по декларациям + токен `ScriptVm` |

---

*ApexForge_ECS v0.1.0 • Rust Edition 2021 • MIT License*