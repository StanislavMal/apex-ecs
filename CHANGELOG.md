# Changelog

## [Unreleased]

### Added — the book is published (2026-12-14)

- CI publishes both books on GitHub Pages from `main`, once the tests and the book build are green:
  the English book at <https://stanislavmal.github.io/apex-ecs/>, the Russian one under `ru/`.
- Every page links to the same page and section in the other language (`book/lang-switch.js`).

### Fixed — the core's open debts closed before the first release (2026-12-14)

- **A filtered snapshot names the relations it leaves out.** A relation with one end captured and the
  other filtered out cannot be saved; it used to vanish without a word, and the captured end loaded
  unattached. `WorldSnapshot::dropped_relations` (`DroppedRelation`: subject, target, kind name)
  lists them, from `snapshot_with_filter`/`snapshot_opts` and `snapshot_entities` alike. It is a
  report about the capture, not part of the document. New `World::relations_from(subject)`.
- **A diff carries the order of children.** Swapped children, or a child inserted before the others,
  came out of `apply_diff_to_snapshot` in the old order. A sibling group whose order applying would
  get wrong is now carried whole (its old edges removed, its new ones added in order); the byte form
  of a diff is unchanged.
- **The JSON doors of the world read a type registered binary.** `World::component_json*`,
  `set_component_json*` and `apply_component_json*` take the type's JSON fns, whichever format it was
  registered with; only a type with context-dependent fns in one other format is refused.
- **Misuse reports go through the world's error mode wherever there is a world:** a `DynItem` read
  with the wrong type (an error), a template parameter for a component the prefab's root lacks, an
  event a bridge received with no handler or could not decode, and the sends a bridge end dropped
  (reported to that end's world on its next `apply_incoming`, once per reason).
- **A template parameter whose value does not serialize refuses the prefab** — `instantiate` returns
  `SerializeFailed` and leaves nothing spawned, rather than spawn with the prefab's value as though the
  parameter were not set. `TemplateParams::json_override_failures` lists such parameters.
- **`Commands` dropped with commands in them say so** for any command, not only for queued spawns;
  `clear()` discards on purpose and says nothing.
- **Breaking:** `BridgeStats` has private fields: make one with `Default`.

### Security — the core's dependency policy (2026-12-14)

- `serde_json` 1.0.157 (RUSTSEC-2026-0649, -0650, -0659) and `crossbeam-epoch` 0.9.21
  (RUSTSEC-2026-0204).
- **Breaking:** the `cgmath` feature of `apex-core` is removed: `cgmath` is unmaintained and has an
  unsound function, and the feature existed for one benchmark.
- `deny.toml` of the core and a `cargo deny` job in CI on every push: known vulnerabilities, yanked
  versions, licences from an explicit list, crates.io only. The comparison stand `apex-bench` is left
  out of the graph, with the reason in the file.

### Added — русская книга (2026-12-14)

- Книга переведена на русский через gettext (`book/po/ru.po`, правила и глоссарий — `book/po/README.md`):
  источник один, английский; код в главах не переводится — он подключается из тех же тестов. Сборка —
  `MDBOOK_BOOK__LANGUAGE=ru mdbook build book` с `mdbook-i18n-helpers` 0.4.0; CI собирает обе книги и
  проверяет `msgcmp`, что перевод покрывает текущий английский текст.
- У заголовков разделов в английском исходнике явные `{#id}` — те же, что mdBook строил сам: адреса
  разделов не изменились и совпадают в обеих книгах.
- Гейты книги: тест `translation` (каталог полон, у каждой строки те же код, ссылки и выделение, что
  в английской) и `no_wrapped_line_opens_a_list` — в главе «Events» перенос строки начинался с `- `, и
  середина предложения рисовалась пунктом списка; исправлено.

### Removed — чтение документов wire v0–v3 и зависимость `bincode` (LEGACY-BINCODE, 2026-12-14)

- **Ломающее для старых файлов:** снимок или дифф версии 3 и старше больше не читается — текстовый
  документ даёт `VersionMismatch { expected: 4, found }`, двоичный без магического слова `APXW`/`APXD` —
  `NotADocument`. Пересохранить такой документ — прочитать его сборкой до этого изменения и записать.
- Удалены `ComponentInfo::legacy_bincode`, `ResourceSerdeFns::legacy_bincode`,
  `World::restore_resource_serde_legacy_bincode`, `Resources::restore_serde_legacy_bincode`,
  `DataFormat::LegacyBincode`, варианты `SerializationError::LegacyBincode` и `LegacyPayload`.
  `bincode` 1.x (без сопровождения, RUSTSEC-2025-0141) больше не в графе зависимостей.

### Changed — публичный rustdoc `apex-core` без внутренних кодов (DOC-INTERNAL-REFS, 2026-12-14)

- Из описаний 146 публичных элементов убраны коды аудита, волн и кампаний, `§0.2a`, движковые `TD-` и
  даты; смысл сохранён словами. Исправлено 12 ложных описаний (в т.ч. `World::get_mut` и
  `try_resource_mut` — ленивые, помечают изменение только при записи; `SystemParam::State` и
  `get_param`; `#[require]` работает и на wasm). Из сообщений паники о самоконфликте параметров и о
  необъявленном чтении контекста убраны внутренние метки.

### Changed — публичный API сужен до первого выпуска (PUBLIC-SURFACE, 2026-12-14)

- **Ломающее:** удалены `Scheduler::event_pipeline`/`EventPipelineBuilder` (порядок «отправители до
  читателей» планировщик даёт сам; прочее — `.before()`/`.after()`), `World::as_parallel_world`/
  `ParallelWorld`, `World::template_registry` (→ `World::has_template`), `archetype_chunks`, варианты
  `ComponentSerdeError::FormatMismatch`, `SerializationError::DiffError`, `ScriptError::Watcher`.
- **Ломающее:** крейт `apex-graph` стал частным модулем `apex-scheduler` (у него стояло
  `publish = false`, а публикуемый планировщик от него зависел).
- **Ломающее:** `WorldQuery` запечатан — реализуют только формы ядра; его методы скрыты из
  документации. Поля `Archetype` частные — `id()`, `component_ids()`, `columns()`, `entities()`;
  конструкторы и пишущие методы архетипа, колонки и `EntityAllocator` — внутренние. Модули
  `apex-scripting` и `apex-hot-reload` частные, наружу — реэкспорты корня крейта.
- Полный перечень с причинами — запись PUBLIC-SURFACE в `plans/TECH_DEBT.md`.

### Changed — старые руководства удалены, книга закрывает их темы (2026-12-14)

- **Удалены** `Apex_ECS_Руководство_пользователя.md` и `crates/apex-scripting/Apex_Scripting_Руководство.md`
  (ADR-026): публичная документация — книга `book/` и rustdoc. Темы, которых в книге не было, перенесены
  туда тестами: глава **Entity templates** (шаблон, параметры, `Commands::spawn_template`, родитель,
  `impl_entity_template!`); в главе о скриптах — `Vec`/`HashMap` в Lua, `entity_count`/`read_resource`/
  `inspect`, песочница, таблица всех функций Lua. Продвинутые механизмы (`SystemParam` напрямую,
  `MainWorld`, `QueryBuilder`, ручной `ScriptableRegistrar`) — в rustdoc.
- **Скрипты: `get_component`/`set_component` работали только в `run()`.** В Lua-системе компонент надо
  объявить в `query`, а объявление отказывало любому типу без `Scriptable` — то есть ровно тем, ради
  которых эти функции есть. Новое `WorldScriptingExt::register_scriptable_json::<T>()` /
  `ScriptEngine::register_component_json::<T>()`: тип с serde-формой объявляется в `query` как
  `Read:T`/`Write:T` (`Changed`/`Added` для него — отказ с причиной: у `query` нет его Lua-формы).
- **`inspect` печатал поля в случайном порядке, терял ключи-не-строки и называл функцию `<userdata>`.**
  Теперь поля отсортированы, ключи любого типа (`[10]`, `[true]`), прочее — по типу Lua (`<function>`).
  Из списка песочницы убрано `unpack` (в Lua 5.4 его нет — только `table.unpack`).

### Changed — документация публичного API и что нашлось при её написании (2026-12-14)

- **Ломающее для ручных реализаций:** `Bundle` — `unsafe trait`, а `write_into`, `write_into_batch`,
  `write_data_into_batch` — `unsafe fn`. Безопасный код мог вызвать `write_into` с выдуманной строкой и
  писать за колонку, а ручная реализация с неверным `static_component_ids` или `needs_drop` писала не в
  ту колонку — без `unsafe` на стороне пишущего. `#[derive(Bundle)]`, кортежи и компоненты не задеты;
  гейты — trybuild-фикстуры `bundle_write_is_unsafe`, `bundle_impl_is_unsafe`.
- **`Scheduler` — `Send`.** Система с не-`Send` состоянием (`add_dynamic_nonsend_system`) привязана к
  потоку, который её зарегистрировал: в чужом потоке её запуск — паника с именем системы, а удаление —
  утечка вместо деструктора. `unsafe impl Send for IsolatedWorld` снят: `IsolatedWorld` теперь `Send`
  сам, и прежнее утверждение (ложное, если в его планировщике была такая система) больше не нужно.
- **Префабы читают и пишут компоненты через их JSON-пару.** Префаб брал первую зарегистрированную
  пару — у `register_component_serde` она бинарная: `entity_to_prefab` такого компонента падал, а
  загрузка `{"current":1,"max":2}` молча давала другие числа. Компонент без JSON-вида —
  `SerializationError::PayloadFormat` с именем.
- Префаб из более новой сборки — `PrefabError::NewerPrefabVersion` (раньше грузился как есть);
  `UnmigratablePrefabVersion` говорит правду (старая версия без шага миграции).
- `PrefabPlugin::reapply_asset` сначала создаёт все новые экземпляры, потом удаляет старые: правка
  префаба с ошибкой больше не оставляет сцену наполовину пересобранной и не теряет список экземпляров.
- `Events::clear` больше не забывает свободные слоты курсоров: читатель, добавленный после `clear` и
  удаления другого, получал номер за концом курсоров и не видел ни одного события.
- `enable_event_ordering` действует и после первой сборки плана (граф перестраивается); раньше
  оставались рёбра первой сборки.
- `every_n_frames(0)` — паника с причиной (раньше: один запуск и тишина). Кортежи из 9 и 10 условий —
  `Condition` (их не было).
- `ScriptEngine::load_scripts` грузит скрипты в порядке имён файлов: первый (активный) — одинаковый на
  всех платформах.
- Документация: у всех публичных элементов восьми крейтов есть rustdoc, `#![warn(missing_docs)]` в
  каждом (CI с `-D warnings`); README в корне (его пример — тест книги, гейт сверяет буква в букву);
  исправлены описания, которые лгали о поведении (в т.ч. «`Scheduler` никогда не `Send`»,
  «`register_component_serde` даёт ошибку префаба», дрейфнувшие на чужие элементы блоки
  `Scheduler::run`/`configure_stages`). `apex-core` больше не тянет неиспользуемый `apex-graph`.

### Fixed — разбитая по строкам система: ни одного общего `&mut`, и система с состоянием параметров не дробится (2026-12-14)

- Система, у параметра которой есть своё состояние (`SystemParam::State` ненулевого размера), считалась
  «без состояния» — признак проверял размер функции, а не состояния её параметров, — и планировщик
  дробил её по строкам: на стенде одна такая система прошла кадр 8 задачами, и все писали в одно
  состояние (гонка из безопасного кода; `ROWSPLIT-SELF-ALIAS`). Теперь без состояния — только система,
  у которой и функция, и состояние параметров нулевого размера; остальные идут одной задачей.
- Задачи разбитой системы больше не формируют `&mut` одной обёртки (`FnParSystem`, адаптеры
  `AutoSystem`) одновременно: они берут общую ссылку, а тело запускается через собственное заимствование
  нулевого размера на задачу (`ParSystem::splittable`/`run_split`, внутреннее). Дробление систем без
  состояния — plain fn, `system!`, замыкание `par`/`par_access` без захватов — сохранено.
- Гейт `asd_row_split_no_descriptor_aliasing` не дробил ничего: одна система на 256 сущностей ниже
  порога холодного старта, и стадия шла в одном потоке. Он и новый стенд `tests/row_split.rs`
  принуждают параллельный путь.

### Changed — условия запуска на золотом пути; `or_else` первым условием; своя стадия рядом со стандартной; имена в плане (2026-12-14)

- **Исправлено:** `or_else` как первое условие системы делал её безусловной (`Or([всегда, a])`).
  Теперь первое `or_else` — это всё условие: `s.or_else(a).or_else(b)` = `a || b`, как и обещала
  документация `ConditionTree`.
- `run_if_cond`, `or_else`, `or_else_cond`, `par_for_each_used` — прямо на функции-системе
  (`FnSystemExt`), без `.into_config()`. Готовые условия (`resource_exists`, `resource_equals`,
  `any_with_component`, `every_n_frames`, `run_until`, `not`) и трейт `Condition` — в
  `apex_scheduler::prelude`.
- Документация: условия проверяются по порядку до первого решающего; условие со счётчиком считает
  кадры, на которых его спросили (утверждение «условия без состояния» было неверным).
- `Scheduler::insert_stage_before(anchor, stage)` / `insert_stage_after`: свой этап рядом со
  стандартным, остальные на местах (`configure_stages` требовал перечислить весь порядок: неперечисленные
  стандартные этапы уходили в конец). Паника с именами, если `anchor` нет в порядке.
- Вывод плана называет группы **`Group N`** (было `Stage N` — путалось со стадиями `Update` и др.).
  **Миграция:** код, разбиравший текст `debug_plan` по `"Stage "`, — на `plan_groups()`.
  Новое: `Scheduler::plan_groups()` (имена систем по группам в порядке выполнения),
  `Scheduler::system_name(SystemId)`.
- `debug_plan_verbose` и причины конфликтов называют ресурсы и типы, появившиеся после первого
  запуска (было `<component>`; коммит `b09d8c1`). Тип без имени — `<unnamed type>`.

### Changed — примеры ядра переписаны: одна идея на файл, золотой путь, вывод доказывает (2026-12-14)

- `crates/apex-examples`: 22 примера вместо 14 (каталог — `crates/apex-examples/README.md`). Новые:
  `ecs_guide`, `system_macro`, `change_detection`, `component_hooks`, `single`, `error_handling`,
  `events`, `event_queues`, `optional_components`, `bundles`, `system_ordering`, `run_conditions`,
  `states`, `fixed_timestep`, `parallel_query`, `relations`, `transform_hierarchy`, `prefabs`,
  `isolated_world`, `serialization`, `hot_reload`; `scripting` переписан. Удалены: `basic`,
  `bundle_composition`, `event_pipeline`, `maybe_and_events`, `stages`, `transform_example`,
  `prefab_isolated`, `serialization_hot_reload`, `scheduling_features`, `system_param`,
  `hot_reload_test`, `run_tests_and_examples.txt`.
- Ошибки старых примеров не перенесены: двойное интегрирование позиции за кадр (`basic`), фиктивная
  пара `ChildOf` (`serialization_hot_reload`), мост, который «доставлял» ничего (`prefab_isolated`),
  неверные комментарии (`maybe_and_events`).
- Проверки, жившие в примерах, — в тестах: `apex-scheduler/tests/scheduling_scenarios.rs`,
  `system_param_markers.rs`, `apex-scripting/tests/lua_api.rs`, `apex-core/tests/transform_change_ticks.rs`.
- Замерные стенды `perf` и `parallel_diagnostics` — в `apex-bench` (`cargo run -p apex-bench --release
  --example perf`), с исправлениями: конфигурация чанков применяется, сборка планировщика и сброс мира
  вне отсчёта, прогрев, медианы; двойное деление в строке прогресса; окна по 200–2000 кадров вместо 20.

### Changed — события: незарегистрированный тип называется по имени и отказывается до запуска; `EventReader::iter()` — итератор (2026-12-14)

- **Незарегистрированный тип событий называется по имени.** Паника любого пути, не нашедшего очередь (`event_reader`/`event_writer`, параметры `EventReader`/`EventWriter`, `events()`), называет тип и готовый вызов: ``call `world.add_event::<my_game::Alarm>()` `` — раньше `event_writer_unchecked: event type not registered` без типа и системы, со ссылкой на внутреннюю функцию. Новое: `World::check_event_access(system, &access) -> Result<(), UnregisteredEvent>` и `assert_event_access`. **Планировщик проверяет декларации всех систем перед первым запуском** (и при пересборке плана) и отказывает с именами системы, типа и вызова. Правило (как у Bevy): типы событий для систем регистрируются явно `add_event` при сборке мира; сам регистрирует только `send_event`. **Миграция:** тип, который регистрировала Startup-система, регистрировать до первого `run`.
- **`EventReader::iter()` — настоящий итератор.** Возвращает `std::slice::Iter` вместо `&[T]`: `reader.iter().map(..)` в plain-fn и в `system!` (`hits: &[E]`) компилируется. Новые `as_slice()` и `for e in &reader`. **Миграция:** где результат `iter()` использовался как срез (`.iter().iter()`, `.to_vec()`, индекс, `&[T]`-аргумент), писать `as_slice()`.
- **Документация событий исправлена:** `Events<T>` — `Sync` при `T: Send + Sync` (было «не Sync»); `DelayedQueue` никто не флашит сам — владелец вызывает `flush_delayed` (было «автоматически из `World::tick()`»).

### Changed — изменения ресурсов в системах; хуки `on_insert`/`on_replace`, `on_remove` до удаления; `system!` без прелюдии (2026-12-14)

- **Изменение ресурса видно системе.** `Res<T>`/`ResMut<T>` отвечают `is_changed()`/`is_added()` в окне самой системы (с её прошлого запуска, как её `Changed<T>`-запросы); `Res::last_changed()`, `ResMut::set_changed()`. У ресурса появился тик добавления: `insert_resource` поверх имеющегося значения — замена (изменение), а не добавление. Новые параметры `Option<Res<T>>`/`Option<ResMut<T>>`. Мир: `is_resource_changed::<T>()`, `is_resource_added::<T>()`, `resource_added_tick::<T>()`. Условия `resource_changed::<T>()` (паника с именем, если ресурса нет), `resource_exists_and_changed::<T>()`, `resource_added::<T>()` объявляют чтение `T` и лежат в прелюдии планировщика. **Миграция:** ручное `resource_changed_tick(..).is_newer_than(world.last_run_tick())` → `res.is_changed()` / `world.is_resource_changed::<T>()` / условие; `Res` больше не кортежная структура (`res.0` теперь поле самого ресурса через `Deref`).
- **Хуки: `on_remove` видит удаляемое; добавлены `on_replace` и `on_insert`** (как в Bevy). `on_replace` (перед перезаписью значения insert'ом и перед удалением) и `on_remove` (перед удалением) вызываются ДО того, как значение уйдёт, на всех дорогах: `remove`, `despawn`, каскад despawn'а родителя, команды, `clear_entities`; значение читается `world.get`, при despawn entity жива. `on_insert` — после любой записи значения (после `on_add` для нового). Хук может менять мир структурно; та же операция над той же парой из собственного хука его не зовёт повторно. **Миграция:** хук `on_remove`, полагавшийся на «компонента уже нет / entity мертва», теперь видит их на месте; обход «remove + insert заново ради хуков» — пара `on_replace` + `on_insert`.
- **`system!` не зависит от прелюдии.** Макрос называл `ResRead`/`ResWrite`/`Listen`/`Emit` без пути — `system!` с ресурсом или событием не компилировался без `use apex_core::prelude::*`.
- **Прелюдия: `QueryParam`/`CommandsParam` убраны** (их применение — только небезопасный `SystemParam::fetch`). **Миграция:** `use apex_core::{CommandsParam, QueryParam};`. Мерило прелюдии: всё в ней применимо без `unsafe` (`docs/CONVENTIONS.md` §2).
- Документация `fn_system` больше не упоминает несуществующие `CachedQuery<Q>` и `Local<T>`.

### Fixed — скриптинг: авто-commit, print/log, хот-релоад (2026-12-14)

- **Авто-commit больше не теряет последнюю строку.** При `set_auto_commit(true)` строка `query`-итератора коммитилась только при запросе следующей, и `break`/`return` из `for` молча теряли запись последней строки. Теперь `query()` отдаёт `for` четвёртым значением закрывающее значение Lua 5.4: строка коммитится ровно один раз — при переходе к следующей или при выходе из цикла, как бы он ни закончился. Строка, тело цикла которой бросило ошибку, не коммитится (предупреждение называет entity). Итератор, вызванный руками вне `for`, коммитит последнюю строку в конце прогона (`run()` / прогон скрипт-системы), если прогон не кончился ошибкой. **Миграция:** не нужна; `local a, b, c, d = query(...)` теперь видит лишние значения.
- **`print`/`log`/`log_debug`/`log_warn`/`log_error` принимают любые значения**, как `print` в Lua: любое число аргументов любого типа, каждый через `tostring`, через табуляцию. Раньше аргумент-не-строка (`print({1,2})`, `print(nil)`) был ошибкой времени выполнения и обрывал скрипт.
- **Хот-релоад не теряет правку внутри окна 50 мс.** Изменение файла, пришедшее в течение 50 мс после перезагрузки скрипта, раньше пропускалось навсегда (редактор, сохраняющий в две записи, оставлял загруженной первую, неполную). Теперь оно откладывается, и первый `poll_hot_reload()` после окна перечитывает файл.

### Fixed — префабы, шаблоны, изолированные миры (2026-12-14)

- **Префабы: параметры шаблона применяются в `PrefabLoader::instantiate`.** Раньше `params` (5-й аргумент) только передавались вниз по рекурсии и игнорировались: `TemplateParam` с `component_type_name()` молча не менял префаб. Теперь параметр, называющий компонент корня префаба, заменяет его значение. Действует только на корень (дети сохраняют свои значения). Приоритет на корне: префаб → `params` → per-copy `overrides`. Параметр, назвавший компонент, которого у корня нет, пропускается с предупреждением. **Миграция:** спавн префаба-шаблона (`spawn_template_with`) с таким параметром раньше ДОБАВЛЯЛ компонент — теперь предупреждение и пропуск; добавлять компонент — через `overrides`.
- **`IsolatedWorld::tick` продвигает тик как `Scheduler::run`.** Раньше перед `run` стоял лишний `world.tick()`: +1 тик на кадр изолированного мира (на `Changed<T>` не влиял, но часы расходились с обычным планировщиком). **Миграция:** не требуется; код, сравнивающий абсолютные тики изолированного мира между кадрами, увидит на 1 меньше за кадр.
- **`CloneableBridge::pair()` / `pair_with_config(config)`.** Два клонируемых конца, каждый шлёт другому: конец кладётся ресурсом в мир, системы шлют через `Res<CloneableBridge>`, `sync_bridge_cloneable` в `First` применяет пришедшее. `CloneableBridge::new(outgoing, incoming)` из сырых каналов остаётся (направления легко перепутать — предпочтительнее `pair()`). Реестр типизированных событий — у каждого конца свой (`register_event` — на принимающем). Книга «Isolated worlds», раздел «Sending from systems».
- **Документация шаблонов:** примеры `template.rs` стали компилируемыми doctest'ами; ссылки на несуществующий `World::spawn_from_template` заменены на `World::spawn_template[_with]`; книга «Serialization» описывает overrides и параметры префабов; руководство §9, §10.4, §12 исправлено.

### Changed — чтения через контекст системы сверяются с её объявленным доступом; `Related<R>` (2026-12-14)

- Безопасные читатели `SystemContext` (`query`, `query_changed`, `query_relation`, `query_wildcard`,
  `resource`, `try_resource`) в теле, которое получает контекст само, — ручной `AutoSystem`, замыкание
  `par`/`par_access`, динамическая система (`add_dynamic_system`, `add_dynamic_nonsend_system`), —
  **сверяют читаемый тип с объявленным доступом** и паникуют с именами системы и типа (`CTX-READS`).
  Раньше необъявленное чтение шло рядом с параллельной системой, которая этот тип пишет: гонка из
  безопасного кода (подтверждено пробой). Фильтры `With`/`Without`, `entity_count` и чтение связей
  объявления не требуют. **Миграция:** объявить читаемое (`type Resources`/`type Query`,
  `access_desc!(read<T>)`) или весь мир (`NEEDS_WHOLE_WORLD`, `AccessDescriptor::whole_world()`).
- `ctx: Ctx` в `system!` объявляет весь мир **где бы ни стоял** (последним параметром он не объявлял
  ничего и шёл рядом с писателями) и **отказывается при регистрации рядом с пишущим параметром**
  (`ResMut<T>`, `(&mut T,)`): тело читало через `ctx` то, что параметр держал как `&mut` (как `&World`
  рядом с изменяемым параметром в Bevy). **Миграция:** брать читаемое параметрами — `Res<T>`, запросом,
  связи — `Related<R>`.
- Новое: `Related<R>` — параметр чтения связей (`targets_of`, `target_of`, `has_relation`) для `system!` и
  plain-fn систем, без объявления доступа (связи меняются только через `&mut World`); в прелюдии.
  `AutoSystem::CONTEXT_READS` (`#[doc(hidden)]`, ставит `system!`) и `ContextReads`;
  `access::ParamAccess::reads_world`/`read_world`, `ParamOverlap::World`; `world::DeclaredReads` и
  `SystemContext::with_declared_reads` (`#[doc(hidden)]`, шов планировщика).
- `SystemContext::world_ref` — `unsafe fn` (отдавал `&World` мимо проверки). Безопасные читатели
  запросов требуют `Q: WorldQuerySystemAccess` (её реализуют все формы запроса).
- Скриптинг: скрипт-система объявляет чтение всех ресурсов, привязанных к моменту `register_systems`
  (`read_resource` может назвать любой из них; раньше скрипт читал ресурс рядом с Rust-системой, которая
  его пишет). Ресурс, привязанный позже, читается из неё как `nil` с предупреждением.
  `ResourceBinding` получил поле `type_id`.

### Changed — параметры одной системы сверяются друг с другом; снята роль `Transformer` конвейера (2026-12-14)

- Система, два параметра которой берут одно значение и хоть один его пишет (два `ResMut<T>`, `Res<T>` +
  `ResMut<T>`, `Query<&mut A>` + `Query<&A>`, читатель и писатель одного типа событий или два читателя,
  `&mut Commands` дважды), **отказывается при регистрации** паникой с именами системы, обоих параметров
  и общего значения (`PARAM-SELF-CONFLICT`; как `error[B0001]` в Bevy). Раньше такая система
  запускалась с двумя живыми заимствованиями одного значения. Запросы, разведённые фильтрами
  (`With<M>` или терм `&M` у одного, `Without<M>` у другого), проходят. **Миграция:** добавить
  `Without<…>` во второй запрос или слить запросы; событие, превращаемое в другое, — другим типом.
- Новое: `access::ParamAccess`, `SystemParam::param_accesses`, `WorldQuerySystemAccess::param_access`,
  `ResourceAccessList::resource_param_accesses`, `EventAccessList::event_param_accesses` (у всех есть
  умолчание), `system_param::assert_system_params_disjoint`/`assert_auto_system_params_disjoint`.
- `SystemContext::commands` — `unsafe fn` (два вызова отдавали два `&mut` одного буфера). Второй
  `cmd: Cmd` в `system!` — ошибка компиляции.
- **Удалено:** `EventPipelineBuilder::transformed_by`, `PipelineRole::Transformer`,
  `PipelineValidationError::TransformerIncomplete` — роль требовала `Listen<E>` + `Emit<E>` одного типа,
  такая система теперь не регистрируется (и перечитывала бы собственные события). Звено между типами —
  потребитель одного конвейера и производитель следующего (`examples/event_pipeline.rs`).

### Changed — выходы без проверки доступа стали `unsafe`; `SystemParam` — `unsafe trait` (2026-12-14)

- `SystemContext::query_unchecked`, `resource_mut_unchecked`, `try_resource_mut_unchecked`,
  `event_reader_unchecked`, `event_reader_persistent_auto`, `event_writer_unchecked`, `fetch_unchecked`,
  `World::event_reader_unchecked`/`event_writer_unchecked`, `SystemParam::fetch`/`get_param`/`validate` —
  `unsafe fn`; `SystemParam` — `unsafe trait`. Безопасными они отдавали два живых `&mut` одного значения
  через общую ссылку (`UNCHECKED-ESCAPES`). **Миграция:** вызов из тела `AutoSystem::run` и `par_access` —
  в `unsafe {}` с обоснованием, что доступ объявлен системой; своя реализация `SystemParam` — `unsafe impl`.
  Обычные системы (функции с параметрами, `system!`) не меняются.

### Fixed — запрос по связи только читает (2026-12-14)

- `World::query_relation`/`query_wildcard` и `ctx.query_relation`/`ctx.query_wildcard` требуют
  `ReadOnlyWorldQuery`: через общую ссылку пишущая форма давала два живых `Mut<T>` на одну компоненту
  (`RELATION-QUERY-ALIAS`). Писать субъекты — по идентификаторам через `get_mut`/`query_mut`.

### Fixed — у всего, что запускает планировщик, своё окно `Changed`; запрос через мир — окно мира (2026-12-14)

- `World::query`, `query_mut`, `Query::new`, `new_mut`, `new_unchecked`, `query_relation`,
  `query_wildcard` сравнивают `Changed<T>`/`Added<T>` с окном мира (`World::last_run_tick`), а не с
  нулём: вне планировщика — с концом прошлого кадра, до первого кадра — «всё новое». Раньше такой запрос
  видел все строки изменёнными всегда (`EXCL-CHANGED`).
- Эксклюзивная система видит в `world.query` то, что изменилось с ЕЁ прошлого запуска, — в том числе
  проспав под `run_if` и после пересборки плана. Условие `run_if` видит изменения с прошлой своей
  проверки, включая сделанные поздней стадией прошлого кадра.
- `ctx.query_relation`/`ctx.query_wildcard` в системе и фильтры Lua `Changed:`/`Added:` — окно своей
  системы. `SystemContext::last_run()` — публичный.
- Окно системы, ещё не запускавшейся, — `Tick::first_window` (новое); `Tick::ZERO` после 2³¹ тиков
  переставал значить «раньше всего». Окна планировщика зажимаются раз в 2²⁶ тиков, как строки мира;
  `Scheduler::check_change_ticks` — для своего цикла.

### Fixed — явный порядок через цепочку систем больше не даёт ложного цикла; `run_if` на функции — из прелюдии (2026-12-14)

- Конфликт записи (два `ResMut` одного ресурса и т.п.) упорядочивается по регистрации, только если
  явные порядки ещё не упорядочили пару — в том числе через цепочку (`first -> update -> a`): порядок
  регистрации систем больше не может сделать полный и непротиворечивый явный порядок циклом
  (`SCHED-TRANSITIVE-CYCLE`).
- `apex_scheduler::prelude` экспортирует `FnSystemExt` (`.run_if` на обычной функции) (`PRELUDE-FNSYSTEMEXT`).

### Fixed — перезагрузка скриптов не сбрасывает `Changed`; пересборка плана не сбрасывает его никому (2026-12-14)

- `ScriptEngine::register_systems` ничего не делает, пока ни один скрипт не менялся с прошлой
  регистрации в этот же планировщик: звать его каждый кадр — бесплатно, `Changed:`/`Added:` в Lua
  больше не видят всё на каждом кадре. В другой планировщик он регистрирует, ничего там не снимая.
  `poll_hot_reload()` возвращает, был ли перезагружен скрипт. `Scheduler::id()` — новое.
- Пересборка плана (добавление или удаление любой системы) больше не обнуляет `last_run` систем:
  раньше на следующем кадре все системы видели все сущности изменёнными (`SCRIPT-RELOAD-LOOP`).

### Fixed — `#[derive(Scriptable)]` не требует своей зависимости `mlua` (2026-12-14)

- `apex_scripting` реэкспортирует `mlua`, деривация называет его `::apex_scripting::mlua`: крейту,
  который пользуется деривацией, `mlua` в зависимостях больше не нужен — и другой версии VM он не
  подтянет (`SCRIPTABLE-MLUA-PATH`).

### Fixed — иерархия переживает восстановление в свежий мир; пропуск связей неизвестного вида больше не молчит (2026-12-14)

- Встроенные виды связей (`ChildOf`, `Owns`, `Likes`) регистрирует `World::new`: снимок с иерархией,
  восстановленный в `World::new()`, больше не приходит плоским. Свой вид — `World::register_relation_kind::<R>()`
  (новое) или `WorldRegistrar::register_relation_kind`.
- Связи вида, которого мир не знает, по-прежнему пропускаются (документ со снятым видом читается), но
  пропуск уходит в `ErrorHandler` мира — один отчёт на вид с числом связей — вместо строки в логе
  (`SERDE-RELKIND`).

### Fixed — события доходят до читателей, кто бы их ни прислал и когда бы читатель ни запустился впервые (2026-12-14)

- Событие, присланное не системой-писателем, — `world.send_event` между кадрами, мост
  `apply_incoming`, `Removed<T>` при применении команд, `emit_event` из Lua — больше не лежит
  непрочитанным вечно: планировщик делает его читаемым в начале кадра и после каждой стадии
  (`World::flush_pending_events`; 2,2 нс на очередь за сброс). Обход `flush_all_events` не нужен.
- Курсор объявленного читателя заводится при сборке плана, а не при первом запуске: читатель,
  выключенный `run_if` с первого кадра, получает всё накопленное (ADR-010). Удалённая система
  возвращает свои курсоры; объявленный, но не построенный телом читатель очередь не держит;
  динамическая система, объявившая чтение, читает каждое событие один раз
  (`EVENTS-FIRST-RUN`, `EVENTS-OUTSIDE-SEND`).

### Added — книга ApexForge_ECS: каркас и «Quick start» (2026-12-13)

- Публичная документация переезжает в книгу `book/` (mdBook, английский). Код в главах подключается из
  тестов `book/code`, которые `cargo test` компилирует и запускает; гейт `book_includes` не пускает в
  главу код, написанный руками (ADR-026, `plans/active/DOCS_BOOK.md`). Старое руководство заморожено.
- Книга собирается в CI (джоб `book`, mdBook 0.5.4). Песочница mdBook выключена: она оборачивала куски
  кода в скрытый `fn main`, которого тесты не компилировали; гейт `book_includes` держит это (2026-12-14).
- Главы «Core concepts»: Entities and components, The world, Archetypes and storage (2026-12-14).
- Главы «Queries»: Queries, Filters, Change detection (2026-12-14).
- Главы «Systems», Resources, Events, Commands (2026-12-14). Найдено по пути: `EVENTS-FIRST-RUN` в реестре долга.
- Главы The scheduler, Parallelism (2026-12-14). Найдено по пути: `SCHED-TRANSITIVE-CYCLE`, `PRELUDE-FNSYSTEMEXT`.
- Главы Relations and hierarchies, Serialization, Isolated worlds (2026-12-14). Найдено по пути:
  `EVENTS-OUTSIDE-SEND` (событие извне систем и `Removed<T>` не доходят до читателей без
  `flush_all_events`), `SERDE-RELKIND` (`restore` в мир, не знающий вида связи, теряет связи с `Ok`).
  Глава Events уточнена: какие события планировщик делает читаемыми сам.
- Главы Hot reload, Scripting with Lua (2026-12-14) — «Beyond the basics» закончен. Найдено по пути:
  `SCRIPT-RELOAD-LOOP` (перезагрузка скриптов каждый кадр сбрасывает `Changed:`/`Added:` Lua-систем),
  `SCRIPTABLE-MLUA-PATH` (`#[derive(Scriptable)]` требует своей зависимости `mlua`); `emit_event` из Lua —
  тот же класс, что `EVENTS-OUTSIDE-SEND`.

### Changed — запрос из `QueryState` одалживает номера компонентов; плотный проход без проверки границ (2026-12-13)

- `QueryState::query[_mut]` больше не копирует номера компонентов в запрос: копия стоила
  маленькому запросу больше, чем вся его работа. Построение запроса 7,8 → 3,2 нс, чтение одной строки
  16,8 → 4,2 нс, `changed_iter_static` 15,6 → 6,1 нс.
- Плотный проход `for_each` берёт сущность из среза, а не индексом: без проверки границ в цикле
  охраннику закрытия тиков не нужно держать состояние в памяти. `fragmented_iter` 214 → 190 нс,
  `changed_iter_frag` −19 % (`plans/active/CORE_AUDIT.md`, часть 2).

### Changed — колонка компонента находится прямым индексом (2026-12-13)

- Архетип держит массив «номер компонента → колонка» вместо линейного поиска по списку
  компонентов (и хэш-таблицы у широких архетипов): `changed_iter` −24 %, `get_component` −10 %,
  вставка/удаление/спавн −2 %. Цена — два байта памяти на каждый номер компонента до наибольшего в
  архетипе (`plans/active/CORE_AUDIT.md`, часть 2).

### Fixed — добавление связи и статический кадр `propagate_transforms` вернули цену до плоской иерархии (2026-12-13)

- Эпоха вида связи больше не берётся из глобального атомарного счётчика на каждое добавление пары:
  правка помечает её устаревшей, новый номер берёт первое чтение. `relations` (10k детей) 650 → 611 мкс.
- Плоская иерархия лежит в `TransformScratch` за указателем: кадр без изменений больше не копирует
  её дважды. `propagate_static` 113 → 102,5 нс (`plans/active/CORE_AUDIT.md`, часть 2, сверка criterion).

### Fixed — немногие тяжёлые строки `par_for_each` больше не идут последовательно (2026-12-13)

- Запрос, чьё число строк укладывается в один кусок (меньше 16 строк на поток или 64 строк), раньше
  всегда шёл последовательно — и 100 строк по 30 мкс на 12 потоках занимали 4,4 мс. Теперь первые
  строки замеряются, и тяжёлая работа уходит в пул: ×5,3–6,4 (100 × 30 мкс), ×1,9–2,8 (60 × 3 мкс).
  Лёгкий запрос этого размера платит +0,1–0,2 мкс за замер. `ChunkConfig::par_wake_ns_per_worker`
  (`APEX_PAR_WAKE_NS`, `0` — без замера) (`plans/active/CORE_AUDIT.md`, часть 2, патч 1).

### Changed — `Added<T>` пропускает блоки по 256 строк без новых строк (2026-12-13)

- Колонка держит границу added-тиков на каждые 256 строк рядом с границей изменений; `Added<T>`
  читает только блоки, куда что-то дописано: одна новая сущность среди 100k находится за 0,8 мкс
  вместо 24,5 (×30). Запись ничего не платит, досчёт обоих массивов — один общий проход
  (`plans/active/CORE_AUDIT.md`, часть 2, патч 2).

### Changed — despawn сущности без связей идёт прямой дорогой (2026-12-13)

- Сущность, которой не касается ни одна связь и чьи компоненты никто не слушает на удаление,
  снимается без каскада; колонка без деструктора закрывает дыру простой копией. despawn ×1,58–1,66
  (по порядку, вразброс, с `String`); сущности со связями — прежним каскадом
  (`plans/active/CORE_AUDIT.md`, часть 2, патч 4).

### Changed — перемещение сущности между архетипами одним проходом слияния (2026-12-13)

- `insert`/`remove` компонента сопоставляют колонки двух архетипов одним проходом по отсортированным
  спискам и копируют мелкие компоненты без вызова `memcpy`: ×1,05 на сущностях из одного компонента,
  ×1,18 на широких (`plans/active/CORE_AUDIT.md`, часть 2 внешних предложений, патч 3).

### Changed — `par_for_each` режет строки убывающими кусками (guided self-scheduling) (2026-12-13)

- На трёх потоках и больше листья `par_for_each` — куски `осталось / потоков`, убывающие к концу, их
  разбирают потоки с общего счётчика; на одном-двух потоках — прежнее деление пополам. Простой,
  найденный прибором, уходит: `heavy_compute` на 12 потоках ×1,37 (эффективность 0,62 → 0,90),
  перекос архетипов ×1,04–1,12, тяжёлый хвост строк ×1,5–2,7, лёгкая работа не медленнее
  (`plans/active/CORE_AUDIT.md`, шаг 6; стенд `par_leaves_ab`).
- `APEX_PAR_LEAVES=split` возвращает прежнюю нарезку (контроль для A/B).

### Added — прибор простоя параллельной работы `APEX_IDLE_PROBE=1` (2026-12-13)

- `apex_core::idle_probe`: стадии исполнителя и `par_for_each` пишут интервалы задач; регион
  сворачивается в эффективность и хвост простоя потоков (`take_idle_samples`, сводка в лог раз в
  ~2 с). Выключенный — одно чтение флага на регион. Стенд `sched_idle`.
- Замер (`plans/active/CORE_AUDIT.md`): упорядочивание задач стадии (LPT) отклонено — выигрывать
  нечего; простой ~15 % есть в `par_for_each` из-за зернистости кусков.

### Changed — `propagate_transforms` проходит иерархию `ChildOf` плоскими массивами (2026-12-13)

Четвёртый шаг внешних предложений по производительности (`plans/active/CORE_AUDIT.md`).

- Пока иерархия не меняется, она держится массивами «родитель раньше потомка», и кадр пересчитывает
  трансформы одним линейным проходом (только поддеревья изменившихся узлов, крупная работа —
  параллельно по поддеревьям). Стенды: риг ~280k узлов с 1000 движущихся костей ×2,6, лес при 10 %
  движущихся ×1,9, цепочки с движущимися корнями ×1,5, масса с иерархией ×1,2. Результат побитово
  равен прежнему.
- Массивы пересобираются после нескольких кадров без правок иерархии; иерархия, которую правят
  постоянно, остаётся на прежней дороге без доплаты. `APEX_PROP_FLAT=0` выключает плоскую дорогу.

### Changed — `Changed<T>` пропускает блоки по 256 строк, где ничего не менялось (2026-12-13)

Третий шаг внешних предложений по производительности (`plans/active/CORE_AUDIT.md`).

- Колонка держит границу тиков на каждые 256 строк; `for_each`/`par_for_each` с `Changed<T>` и
  сканер `propagate_transforms` читают только блоки, где что-то менялось. Стенд
  `changed_blocks_ab` (100 000 сущностей): 0,1 % изменений ×2,7, кучные изменения ×20,
  `propagate` при 0,1 % движущихся ×2,2, запись без изменений ×1,6.
- Цена на записи: `for_each_mut`, записавший лишь первые строки, −10 %; `get_mut` +1 нс;
  параллельная запись всех строк −6…14 %; `propagate` при 100 % движущихся −3 %.
- Исправлена гонка данных: лист параллельного `for_each_mut` сводил агрегат тиков по всей колонке,
  пока соседние листья её писали.

### Fixed — изменение потомка под узлом без `LocalTransform` больше не теряется (2026-12-13)

Если в одном кадре менялись предок и потомок, а между ними стоял узел без `LocalTransform`,
`propagate_transforms` не пересчитывал `GlobalTransform` потомка: тот считался покрытым каскадом
предка, а каскад обрывается на узле без трансформа. Теперь такой потомок пересчитывается от
сохранённой мировой матрицы своего родителя — так же, как если бы предок в этом кадре не менялся.
Каскад через узел без трансформа по-прежнему не идёт.

### Changed — спавн пишет компонент размером типа, колонка без drop glue не обходит строки, пакет `Commands` без промежуточного вектора (2026-12-13)

Первый шаг внешних предложений по производительности (`plans/active/CORE_AUDIT.md`, «Внеплановая
работа 2026-12-13»).

- Типизированная запись компонента копирует `size_of::<T>()` (известно при компиляции) вместо
  размера колонки времени выполнения — так же для требуемых компонентов (`#[require]`).
- **`ComponentInfo::needs_drop`** — новое публичное поле (`std::mem::needs_drop::<T>()`): колонка
  типа без drop glue при уничтожении не вызывает пустой деструктор на каждую строку. **⚠ Литерал
  `ComponentInfo { .. }` вне ядра** теперь обязан указать поле; для неизвестного типа безопасное
  значение — `true`.
- Пакетный `apply` спавн-команд одного типа переносит бандл из арены прямо в колонки; паника посреди
  пакета дропает каждый ещё не взятый бандл ровно один раз, как прежде.
- Стенд `spawn_drop_ab` (поочерёдный A/B): `Commands::spawn` + `apply` ×1,29, уничтожение мира
  ×1,38, `simple_insert` ×1,14; `despawn` и типы с drop glue — без изменений.

### Added — бинарное сохранение: третий формат нагрузки, MessagePack с именами полей (2026-11-12, ADR-025)

Вопрос потребителя (null-ark) после ADR-024: так ли велик «самоописываемый бинарный формат».
Замер на его сейве показал, что таблица имён в заголовке на диске ничего не даёт (сжатие само
убирает повторы), а готовый MessagePack с именами полей даёт то, что нужно сохранению.

- **`apex_core::named`** — MessagePack, структура пишется словарём имён полей (`rmp-serde` 1.x).
  Старую нагрузку читает новый тип: поле добавлено (`#[serde(default)]`), убрано, переставлено,
  вариант перечисления добавлен или переставлен. Работают `skip_serializing_if`, `flatten`,
  перечисления без метки; `inf` и `NaN` — числами как есть. Одна дорога: `named::to_vec`,
  `named::from_slice` (остаток байтов после значения — ошибка). Байты закреплены тестом.
- **`Payloads::Named`** — все нагрузки снимка в этом формате; с `WorldSnapshot::to_binary` это
  **формат бинарного сохранения**. `DataFormat::Named`, `ComponentSnapshot::new_named`.
- Обычная регистрация даёт типу все три пары функций: `PayloadKind { Text, Binary, Named }`,
  `make_serde_fns_named`, `SERDE_FORMAT_MSGPACK`.
- **⚠ `ComponentInfo::serde_as(bool)` → `serde_as(PayloadKind)`**, `serde_alt` — теперь массив из
  двух пар, `ResourceSerdeFns::other` → `others` (всё — API ADR-024 дневной давности). Новый
  вариант `DataFormat::Named` ломает разбор `DataFormat` без ветки по умолчанию.
- Контейнеры: в бинарном — третья метка формата (последней, прежние документы читаются как
  читались), в текстовом — `msgpack_components` / `msgpack_resources`. Версия формата не
  менялась: документ без таких нагрузок — тот же байт в байт.
- Стенд `serialization_load`, 20 000 сущностей, сохранение целиком (снимок и запись / чтение и
  restore): текст 7,8 МБ — 46,9 / 61,1 мс; с именами 2,7 МБ — 16,6 / 25,1 мс; `postcard` 1,7 МБ —
  11,8 / 21,3 мс. Прежние строки стенда не изменились.
- Новая зависимость: `rmp-serde` 1.3.

### Changed — формат нагрузки выбирает запись, канонический снимок, не-конечное число — ошибка записи (2026-11-12, ADR-024)

Полевой отчёт игрового проекта (null-ark, сейв мира): три места, где игра обходила ядро своим кодом.

- **Формат нагрузки выбирает запись, а не регистрация.** Обычная регистрация
  (`register_component_serde`, `register_component_serde_json`, то же у ресурсов) даёт типу обе пары
  функций. `WorldSerializer::snapshot_opts` с `SnapshotOptions { payloads: Payloads::Text | Binary, .. }`
  пишет все нагрузки в названном формате; `restore` читает нагрузку функциями её формата.
  **⚠ `restore` больше не отвергает нагрузку «не того» формата** у типа с обычной регистрацией.
  Тип с контекст-зависимыми функциями существует в одном формате: в другом не пишется
  (`SerializationError::PayloadFormat`) и не читается (прежняя ошибка).
  `Payloads::Binary` — `postcard` без имён полей: формат снимка внутри одного запуска, не файла
  сохранения.
- **Канонический снимок:** `SnapshotOptions { canonical: Some(&key), .. }` — равные миры дают равные
  байты, какой бы ни была их история. Сущности — в порядке ключа потребителя и с номерами 0, 1, 2…,
  ссылки `Entity` в компонентах с `MapEntities` и концы связей — этими номерами, компоненты — по
  имени типа, связи — по имени вида и цели, такт — 0. Ключ на две сущности — `CanonicalKeyTwice`,
  ссылка на сущность вне снимка — `CanonicalOutsideRef`.
- **⚠ Не-конечное число (`inf`, `-inf`, `NaN`) в JSON-нагрузке — ошибка записи.** Раньше
  `serde_json` писал `null`: документ записывался и не открывался. Новый модуль `apex_core::text` —
  одна дорога текстовой записи (`to_vec`), как `apex_core::binary` для бинарной. Полю, где такое
  значение законно, — `#[serde(with = "apex_core::text::non_finite")]`: в тексте `"Infinity"`,
  `"-Infinity"`, `"NaN"`, в бинарной форме — само число. Потребителю со своими JSON-функциями
  (`register_component_serde_with`) стоит писать через `apex_core::text::to_vec`.
- **⚠ Ресурс, чья нагрузка не читается, — ошибка `restore`** (`DeserializeFailed` с именем типа),
  как у компонента. Раньше — строка в логе, и мир загружался с прежним значением ресурса. Ресурс
  незарегистрированного типа по-прежнему пропускается с предупреждением.
- **Новое в API:** `apex_core::text`, `ComponentInfo::{serde_alt, serde_as}`,
  `ResourceSerdeFns::other`, `ResourceCodec`, `World::snapshot_resources_serde_as`,
  `apex_serialization::{Payloads, SnapshotOptions}`, `WorldSerializer::snapshot_opts`. Поля
  `serde_alt` и `other` ломают того, кто строит `ComponentInfo` или `ResourceSerdeFns` литералом.

### Fixed — события эксклюзивной системы доходят до следующей стадии (2026-10-25, ADR-023)

- **События из `seq(..)` и `system!` с `world: &mut World` никогда не становились читаемыми.**
  Флаш стадии переключал буферы только объявленных `writes_event`, а у эксклюзивной системы
  объявлений нет. Найдено при интеграции ядра в игровой проект (Voxelia). Теперь стадия с
  эксклюзивной системой после выполнения флашит все очереди событий — контракт §5.2
  руководства («события Stage N видны на Stage N+1») выполняется и для неё.

### Fixed — порядок стадий упорядочивает системы (2026-10-16, ADR-021)

- **Ложный `CircularDependency` между стадиями.** Две системы с перекрёстным чтением-записью в
  стадиях, которые порядок ранжирует (`configure_stages` или разный приоритет встроенных стадий),
  компилировались в цикл, хотя исполнитель стадии не перекрывает. Найдено при интеграции ядра в
  игровой проект. Теперь между ранжированными стадиями нет ни рёбер конфликтов, ни явных рёбер, ни
  общего барьера эксклюзивных систем: граф строится по стадиям.
- **Явный порядок против порядка стадий молча не выполнялся.** Теперь это
  `SchedulerError::OrderingAgainstStages` с именами систем и стадий (новый вариант ошибки).
- **Стадия больше не дробится** конфликтом или порядком с системой более ранней стадии: раньше её
  системы, не делящие данных, шли в последовательных подстадиях.
- `configure_stages` с новым порядком пересобирает граф. Стадии `Custom` без `configure_stages`
  по-прежнему упорядочивает граф, и строгость там прежняя.

### Changed — `system!`: видимость, атрибуты, форма без состояния — функция (2026-10-16, ADR-022)

- **Видимость и атрибуты во всех формах:** `system! { /// doc  pub fn name(…) { … } }`,
  `pub struct …`, `#[cfg]`. Системы можно объявлять в одном модуле, а регистрировать в другом.
- **⚠ Форма без состояния объявляет `fn name() -> impl AutoSystem`** (эксклюзивная —
  `impl ExclusiveSystem`) вместо unit-структуры `name`. Имя системы больше не перехватывает привязки
  `|_, (name,)|` и `let name` в модуле. Регистрация, `sys(…)`, `.before/.after` и строковые имена не
  меняются. Код, который звал систему как значение (`name.run(ctx)`), вызывает функцию: `name()`.
- **Новое в API:** `apex_core::{IntoAutoSystem, IntoExclusiveSystem}` (принимают систему или её
  функцию); эксклюзивная система может быть типизированной целью `.before`/`.after`.
- Ветка `cmd: Cmd` пишет `$crate::Commands` вместо `apex_core::Commands`.

### Fixed — планировщик падал в браузере на первом `run` (2026-10-12, ADR-020)

- **`std::time::Instant::now()` паникует на `wasm32-unknown-unknown`**, а планировщик вызывал его в каждой стадии
  (замер модели стоимости ADR-003), так что первый `Scheduler::run` в браузере падал в `unreachable`. CI проверял
  wasm-срез только `cargo check`, и эта проверка была зелёной.
- **`apex_core::clock::Instant`** — часы ядра: на всех платформах это `std::time::Instant`, а на
  `wasm32-unknown-unknown` — часы, которые всегда показывают ноль. Через них время читают планировщик
  (модель стоимости и `APEX_MAIN_PROF`) и `propagate_transforms` (`APEX_PROP_TRACE`, `APEX_PROP_LADDER`). Без часов
  модель стоимости не прогревается, и путь стадии выбирает эвристика по числу сущностей.
- **Новый крейт `apex-wasm-smoke` и шаг CI:** wasm-сборка запускается под Node, и её хеш состояния должен совпасть с
  нативным (`24eae632e87c2995`): 4000 сущностей, повторное использование id, иерархия трансформов.

### Changed — обязательный компонент приходит вместе со спавном и вставкой (2026-10-07, ADR-019)

- **Требования сворачиваются в архетип спавна:** бандл без требуемого `R` сразу ложится в архетип с `R`, значение
  по умолчанию пишется в ту же строку (`spawn`, `spawn_reserved`, `spawn_many`, пакетный спавн команд). Раньше `R`
  вставлялся после спавна отдельным переездом архетипа — одно требование удваивало спавн (движковый прибор:
  100 000 сущностей, 10,3 → 20,9 мс).
- **Вставка** (`insert`, пакетная вставка команд) переносит строку сразу в архетип с компонентом и его недостающими
  требованиями — один переезд; `on_add` требований срабатывает.
- **`require_component` идемпотентен** на деле (повтор добавлял второе замыкание, исполнявшееся на каждом появлении).

### Changed — сцену можно прочитать; бинарный формат — postcard (2026-09-17, ADR-018)

- **Wire-версия 4.** Текстовый документ (`to_json`) хранит компонент и ресурс ЗНАЧЕНИЕМ по полному
  имени типа (`"game::Health": {"hp":50.0}`), байт в байт как их выдал serde; до v4 полезная нагрузка
  лежала массивом чисел по байту (сцена движка — 640 КБ нечитаемого). Неизвестное поле и дважды
  названный тип — ошибка.
- **`bincode` → `postcard`** (RUSTSEC-2025-0141: `bincode` без сопровождения, вся линейка): бинарный
  снимок и дифф (магия `APXW`/`APXD`, версия первым полем), `register_component_serde`,
  `register_resource_serde`, события `WorldBridge`/`CloneableBridge`.
- **API:** `to_bincode`/`from_bincode` → `to_binary`/`from_binary`; `SaveFormat::Bincode` → `Binary`;
  методы формата возвращают `SerializationError`; новые `register_resource_serde_json`,
  `ResourceSnapshot { format }` и `ResourceSnapshot::decode::<R>()`, `SERDE_FORMAT_JSON` /
  `SERDE_FORMAT_POSTCARD`; `snapshot_resources_serde` → `Result<Vec<SerializedResource>, String>`
  (отсортировано по имени), `restore_resource_serde(name, format, bytes)`. In-memory типы снимка
  больше не `Serialize`/`Deserialize` — байтовые формы только в `wire`/`legacy`.
- **Дифф несёт ресурсы** (`changed_resources`, `removed_resources`): раньше инкрементальное
  сохранение молча оставляло старое значение изменённого ресурса.
- **Старые документы (v0–v3) читаются** до 2026-12-17: `bincode`-байты ресурсов и бинарных
  компонентов помечаются `DataFormat::LegacyBincode` и декодируются читателем типа при restore.
- **`apex_core::binary::to_vec`** — единственная дорога бинарной записи (размер заранее; `to_allocvec` был
  вдвое медленнее на мелких значениях).
- **Fixed — float из текстового документа читается до последнего бита:** `serde_json` с `float_roundtrip`.
  Без него загрузка+сохранение сдвигали f64 на ulp (гейт `a_float_survives_the_text_document_to_the_last_bit`).

### Fixed — запись сразу после прямого прохода трансформов терялась навсегда (2026-09-14, ADR-016)

- **`World::increment_change_tick() -> Tick`** (Bevy 1:1) — текущий тик с закрытым за ним окном.
  Читатель, отмечающий базу `last_run`, берёт её этим вызовом, и всякая запись после отметки строго
  новее неё. `propagate_transforms` отмечала базу `current_tick()` и часы не двигала: сущность,
  заспавненная или сдвинутая на том же тике после прямого вызова (проход обслуживания редактора,
  правка между кадрами), не получала `GlobalTransform` ни на следующем проходе, ни на каком
  (apex-engine TD-565: три кадра без мирового трансформа, picking бросал луч из начала координат).
  Внутри расписания дыры не было — окна стадий двигают часы между системами. Гейт
  `a_transform_written_right_after_a_pass_is_propagated_by_the_next`; инъекция возврата
  `current_tick()` даёт `None` вместо `(0, 2, 0)`.

### Added — `apex-test-dir`: каталог теста удаляет его значение (2026-09-14, ADR-017)

- **`TestDir::new(label)`** — свежий каталог под `<temp>/apex_test_dirs/`, удаляемый `Drop`, в том
  числе при панике; неудавшееся удаление валит тест с путём (эталон `tempfile` молчит).
  `APEX_KEEP_TEST_DIRS=1` оставляет каталоги. **`audit::offenders`** — правило исходника на оба
  репозитория: сырой `std::env::temp_dir()` вне списка разрешений и `TestDir`, умирающий в своём
  операторе, отвергаются (гейт ядра `workspace_hygiene`, движковый `source_hygiene`). Тесты
  `apex-hot-reload` и `apex-serialization` переведены; `watch_fs` копил каталоги с pid (apex-engine
  TD-564 нашёл 25,5 ГБ таких в `%TEMP%` у движка).

### Added — ЗАЁМ РЕСУРСА перестал читаться как его изменение (2026-09-11)

- **`World::insert_resource_with_tick(value, tick)`** — вернуть ресурс в мир с ТЕМ тиком, с
  которым его забрали, вместо текущего. У обычного `insert_resource` семантика «значение
  пришло»: новое значение — это изменение, и всякий читатель, гейтнутый на тик, обязан
  перечитать. У ЗАЙМА её не было вовсе. Скобка, которая забирает ресурс из мира на время
  вызова (чтобы `&mut World` внутри не алиасил его) и кладёт ТО ЖЕ значение обратно, не
  изменила ничего — а insert говорил, что изменила, и читатель, вся работа которого состоит
  в том, чтобы пропускать кадры, пока значение стоит, перестраивался оттого, что на мир
  кто-то ПОСМОТРЕЛ. Цена этого в движке измерена: у редактора asset-скобка стоит на дороге
  каждого inspect, и перетаскивание гизмо роняло кадр вьюпорта с 9,5 до 30 мс (apex-engine
  TD-530). Решение о том, был ли заём записью, остаётся у вызывающего: писал — клади обычным
  insert. Гейт `a_resource_put_back_as_a_loan_does_not_look_changed` держит обе половины
  (заём тик не двигает, запись двигает), инъекция «заём штампует текущий тик» даёт Tick(3)
  против Tick(1).

### Fixed — приложение становилось МЕДЛЕННЕЕ после массового удаления (2026-08-06)

- **`EntityAllocator::flush` пересобирал аренду на каждом холостом вызове.** Быстрый путь
  проверял `free_list.is_empty() && lease.free.is_empty()` — и переставал срабатывать
  навсегда, как только хоть одна сущность была удалена: освобождённые индексы с этого
  момента живут в аренде, поэтому каждый следующий flush проходил весь пул и выделял новый
  `Vec` + `Arc`. `Commands::apply` зовёт `World::flush_reserved` для КАЖДОГО командного
  буфера КАЖДОЙ стадии КАЖДОГО кадра ⇒ установившаяся покадровая цена была пропорциональна
  числу УДАЛЁННЫХ сущностей: приложение тормозило тем сильнее, чем больше объектов удалили
  (найдено пользователем в редакторе после удаления нескольких сотен моделей). Условие
  дополнено «аренда не тронута» (`unconsumed == lease.free.len()`) — тогда возврат+переиздача
  дали бы байт-идентичную аренду, и их можно пропустить. **20k освобождённых: 87.4 мкс →
  0.026 мкс на холостой flush (×3400).** Регресс-тест `idle_flush_does_not_rebuild_the_lease`
  (структурный: `Arc::ptr_eq` — холостой flush не переиздаёт аренду).
- **Планировщик применял командные слоты сверх текущей стадии** (следствие PE-C4-пула):
  пул хранит слоты самой широкой стадии, а цикл применения шёл по всему вектору — лишние
  `flush_reserved` для буферов, в которые ни одна система записать не могла. Теперь строго
  живой префикс `[..stage_ids.len()]`.

### Changed — CORE_ECONOMY: покадровая цена следует изменённому (2026-08-06, ADR-011/012)

- **Поколонные агрегаты тиков (PE-C2, ADR-011):** `Column::max_change_tick`/`max_added_tick`
  (верхняя граница построчных тиков, только подъём) + `WorldQuery::skip_archetype` —
  `Changed<T>`/`Added<T>` пропускают нетронутые архетипы за O(1) во всех петлях итерации
  и в динамических запросах. Статичный кейс: 2.84 µs → 15.6 нс (×182) на 10k строк.
  Скип прозрачен семантически; archetype-move поднимает агрегат приёмника (регресс-тест).
- **`propagate_transforms` (PE-C1):** changed-фаза скипает архетипы по агрегату —
  статичная иерархия 10k узлов: 2.96 µs → 112.5 нс (×26).
- **BREAKING: `World::resource_mut`/`try_resource_mut` → ленивый `ResMut<T>` (PE-C6,
  ADR-012, Bevy-паритет):** взятие ≠ изменение, штамп на `deref_mut`. Новые
  `ResMut::set_if_neq` (равное значение — тихо) и `ResMut::into_inner` (сознательный
  выход в `&mut T` = штамп). Миграция вызовов: `let mut` у биндинга; сайтам, отдающим
  `&mut T` наружу — `.into_inner()`. `FixedTime`/`NextState`/`StateTransitions` больше
  не «изменены» каждый холостой кадр.
- **Мелочь:** `any_with_component` — ранний выход (`is_empty`, не `count`); слоты команд
  планировщика переиспользуют арены (`Commands::reset_for_reuse`); identity-вектора
  архетипов заменены кэшем; rustdoc интервала клампа тиков переписан формулой (тик
  двигается по стадиям: ~39 ч @60 FPS/7 стадий, wrap-горизонт ≈ 52 дня).

### Added — реактивная обвязка для динамических потребителей (2026-07-14, ADR-009)

- **Change-ticks у ресурсов (RT-1):** слот ресурса несёт тик; стемп на `insert_resource`,
  на `&mut`-acquisition через эксклюзивный мир и на restore; `ResMut<T>` стемпит ЛЕНИВО на
  `deref_mut` (аналог A13 у `Mut<T>`) — система, не писавшая в кадре, изменения не
  создаёт. Чтение: `World::resource_changed_tick::<T>()`; клампинг wrap — в общем
  `check_change_ticks`. Внутренние сигнатуры `Resources::insert/get_mut/try_get_mut` и
  `ResourceSerdeFns::deserialize` получили `Tick` (внешний `World`-API не менялся).
- **Ручной тик компонента:** `World::component_tick(entity, id)` /
  `component_tick_of::<T>(entity)` — для потребителей вне запросов (биндинги, тулинг);
  внутри систем канон прежний (`Changed<T>`).
- **JSON-рефлексия ресурсов (RT-2, read-only):** `World::register_resource_reflect::<R>()`,
  `resource_json_by_name`, `resource_changed_tick_by_name` (полное имя или однозначный
  последний сегмент; неоднозначность — отказ).
- **Lua: serde-путь к компонентам:** глобалы `get_component`/`set_component` (partial
  deep-merge, семантика `edit_setComponent` редактора) через `ComponentSerdeFns`+`insert_dyn`
  — достаточно `register_component_serde_json`, без per-type `Scriptable`; чтение немедленное,
  запись отложенная через `Commands`; declared-access phase-B уважается. Канонический
  `apex_core::json_merge` — один deep-merge на редактор/скрипты/движок. Sandbox дополнен
  `assert`/`error`/`pcall`. Потребитель-первопроходец — рефлексивный `UiBind` движка (UI.5).

### Fixed — scheduler: ложный CircularDependency на chain «exclusive до params» (2026-07-13)

- **Первый `compile()` игнорировал явные рёбра пользователя при построении
  sequential-барьера.** `has_existing_edges` снимался ДО добавления
  `.before/.after/.chain`-рёбер, поэтому барьерные рёбра `par → barrier → seq`
  добавлялись слепо (без `has_path`-гардов) и цепочка, легально ставящая
  эксклюзивную систему ПЕРЕД params-системой (`seq → par → seq`), падала со
  сфабрикованным `CircularDependency` на старте приложения. Снимок перенесён
  ПОСЛЕ секции явных зависимостей: гарды видят пользовательский порядок и
  пропускают противоречащие барьерные рёбра. Схемы, компилировавшиеся раньше,
  получают тот же граф (пропуск срабатывает только там, где раньше был цикл).
  Найдено UI-цепочкой движка (`ui_sync_viewport(seq) → ui_watch_*(par) →
  ui_layout/stack(seq)`); регрессионный тест
  `chained_sequential_before_parallel_compiles_on_first_compile`.

### Added — упорядоченные relations: sibling order = публичная гарантия (2026-07-13, ADR-008)

- **Порядок subjects каждой пары `(kind, target)` — гарантия для ВСЕХ видов связей:**
  `add_relation` добавляет в конец, удаление сохраняет порядок остальных (был `swap_remove` —
  последний ребёнок телепортировался в дырку), `targets_of` выдаёт детей ровно в этом порядке,
  эксклюзивный re-parent добавляет в конец списка нового родителя.
- **Новые API:** `World::insert_relation_at` (ensure-at-позиции), `World::set_relation_index`
  (чистая перестановка, без хуков), `World::relation_index` (позиция). Руководство §8.1a.
- **Snapshot: relations эмитятся target-major детерминированно** (kinds ↑, targets ↑, subjects
  в sibling-порядке; `World::iter_relations_target_major`) — restore воспроизводит порядок детей
  точно. Wire-формат не менялся; байтовый порядок relations-секции при пересохранении изменится.
  Дифф снапшотов к чистой перестановке слеп (edge-set) — долг DIFF-REORDER в `plans/TECH_DEBT.md`.
- Осознанное исключение: `query_relation`/`query_wildcard` порядок НЕ сохраняют
  (перегруппировка по архетипам ради скорости) — задокументировано.
- **Relation-хуки: фан-аут + reorder-событие** (потребитель — retained-UI движка): 
  `on_relation_add/remove` принимают НЕСКОЛЬКО хуков на kind (порядок регистрации; раньше —
  паника на втором); новый `World::on_relation_reorder` — вызывается при чистой перестановке
  (`set_relation_index` / `insert_relation_at` существующей пары); add/remove-хуки при
  перестановке по-прежнему НЕ вызываются (набор рёбер не меняется). Компонент-хуки
  (`on_add::<T>`) остаются один-на-тип (fan-out там — через события) — осознанная асимметрия:
  у relation-хуков несколько независимых подписчиков (UI + редактор) — доказанный кейс.

### Changed — волна P ADR-004: `Read<T>`/`Write<T>` УДАЛЕНЫ (2026-07-10, пред-релизно — без deprecation)

- **Единственный словарь запросов — канон ADR-004 Р-5: `&T` / `&mut T`.** Маркер-типы
  `query::Read<T>`/`query::Write<T>` удалены целиком (root- и prelude-экспорты сняты);
  их `WorldQuery`-реализации перенесены в `&'a T`/`&'a mut T` (инверсия делегации —
  семантика бит-в-бит та же: `&mut T` даёт `Mut<T>` со change-tick-штампом на `DerefMut`,
  «нетрекаемого» мутабельного спецификатора не существует).
- **Associated-type/`QueryState`-позиции** пишутся с `'static`: `&'static T` —
  каноничное написание, заём перепривязывается к лайфтайму мира в `WorldQuery::Item<'_>`.
- **`system!`: одиночный запрос — ВСЕГДА 1-кортеж** `q: (&mut T,)`; кортежи запросов
  принимают `&T`/`&mut T` (макрос дописывает `'static` через `__q_static!`). Bare
  `q: &T`/`q: &mut T` остаётся громкой compile-ошибкой (ловушка «ресурс», P2) — иначе
  «ресурсное» намерение тихо становилось бы пустым запросом.
- **Типизированный system-ordering:** `.before(target)`/`.after(target)` на конфиге
  принимают САМУ систему (fn-item или `AutoSystem`-значение) через новый трейт
  `OrderTarget<Marker>` — имя ребра выводится из типа и не может разойтись с
  зарегистрированным. Строковые цели принимаются тем же методом; динамический
  строковый API `Scheduler::before/after/chain` не тронут (Р-3).
- `Ref<T>` НЕ введён — имя остаётся зарезервированным под будущий read-change-detection
  тип; его добавление аддитивно и переделок не потребует.

### Changed — ревизия публичного API (2026-06-12, движок не публиковался — без deprecation)

- **`Scheduler::add_systems(label, …)` — единственный вход регистрации систем.**
  Удалён публичный зоопарк из 15 методов (`add_auto_system[_to_stage]`,
  `add_system[_to_stage]`, `add_par[_to_stage]`, `add_par_access[_to_stage]`,
  `add_startup_*`, `add_exclusive_system[_to_stage|_startup]`, `set_default_stage`,
  `par_for_each_used(id)`, `add_dependency(id,id)`, `system_access(id)`,
  `set_run_if[_cond]`) — всё выражается `add_systems` + конструкторами
  `sys`/`seq`/`par`/`par_access`/`SystemConfig::exclusive` + bare-идентификаторами;
  порядок — `.chain()`/`.before()`/`.after()` на конфигах (по именам — для
  динамики); `par_for_each` — декларативно через `SystemConfig::par_for_each_used()`.
- **`staged(label, f)` → `scoped(f)`**: скоуп-условия отделены от стадий (стадия
  теперь всегда явная в `add_systems`). Попутно закрыты ДВА латентных бага:
  (1) путь `add_systems` молча терял scope-условия (документированный паттерн
  §6.0b не работал); (2) scope-условие никогда не сбрасывалось и «прилипало»
  ко всем последующим регистрациям. Регрессионный тест
  `scoped_condition_applies_to_add_systems_and_does_not_leak`.
- **`App` (apex-app)**: удалены `add_system`/`add_system_with`/`AppSystemBuilder`/
  `add_startup_system`/`add_sequential_system`/`add_exclusive_system` —
  остался единый `add_systems` (формы те же, что у Scheduler).
- **`World::query_typed::<Q>()` → `World::query::<Q>()`** (Bevy 1:1);
  динамический билдер `World::query()` → `World::query_builder()`.
- **Удалён `World::try_send_event`** — дубль `send_event` (всегда возвращал true).
- `add_systems(Startup, …)` после завершения Startup-этапа теперь предупреждает
  в лог (раньше предупреждали только удалённые `add_startup_*`).

### Changed — API golden path (2026-07-05, ядро не публиковалось — без deprecation-цикла)

- **Ренеймы под naming-канон** (`docs/CONVENTIONS.md`): `World::insert_raw_pub` →
  `insert_dyn`; `children_of` → `targets_of`, `get_relation_target` → `target_of`
  (World, SystemContext, RelationRegistry); `World/Commands::spawn_from_template` →
  `spawn_template_with` (пара к `spawn_template`); императивный
  `Scheduler::par_for_each_used_by_name` → декларативный
  `SystemConfig::par_for_each_used()`. `Ref<T>`-алиас удалён (был semantic-trap
  синоним `Read<T>`; имя зарезервировано под будущий change-detection-тип).
  Переходные `#[deprecated]`-алиасы удалены пред-релизно (все внутренние вызовы
  мигрированы; ядро не публиковалось — снос без major-bump).
- **`Query`-зоопарк схлопнут в единый `Query<'w, 's, D, F>`** (`CachedQuery` и
  view-часть `QueryState` убраны); read/write разделены по типам (`&self`-read
  требует `ReadOnlyWorldQuery`, `*_mut`-write эксклюзивны).
- **Событийная поверхность сужена**: `EventRegistry` → `pub(crate)`;
  `Events::{send_sync,send_batch_sync,flush_sync}` → `#[doc(hidden)]` (golden-path —
  `EventWriter<T>`-параметр).
- **`ErrorHandler` (§0.2a)**: per-World политика осознанных дропов
  (`Warn`/`Panic`/`Silent`/`Custom` + счётчики аномалий), `world.set_error_mode(..)`,
  `APEX_ERROR_MODE`.

### Added

- **Самодостаточные иерархические префабы (2026-06-22).** `PrefabChild` стал
  `#[serde(untagged)] enum { Ref { prefab, overrides } | Inline(PrefabManifest) }`:
  ребёнок — либо ссылка на именованный под-префаб (как раньше), либо **встроенное**
  поддерево. `WorldSerializer::hierarchy_to_prefab[_with]` теперь встраивает детей
  inline (раньше клалось только ИМЯ ребёнка, а суб-манифест терялся ⇒ `instantiate`
  падал с `SubPrefabNotFound`). Итог: иерархический префаб — один self-contained
  файл, инстанцируется через `PrefabLoader` без предзагрузки под-префабов. Формат
  обратно совместим со старыми файлами-ссылками. Тест
  `hierarchy_to_prefab_is_self_contained`; пример `prefab_isolated` теперь
  инстанцирует экспортированную иерархию (round-trip).
- **`for e in reader.read()` — прямая итерация по событиям (1:1 Bevy, TD-24
  движка, 2026-06-12).** `EventReadGuard` получил `IntoIterator` (владеющий
  `EventIterator<'q, T>`: отдаёт `&T`, advance курсора до конца буфера на drop —
  семантика guard'а сохранена, `break` пропускает остаток) и `IntoIterator`
  по ссылке (`for e in &guard` без потребления). `len()`/`is_empty()` доступны
  на guard'е через `Deref<[T]>`. `EventIterator`/`EventReadGuard` экспортированы
  из корня и prelude.

## [0.1.0] — 2026-05-18

### Core Stabilization — Phase 0

Выпуск v0.1 замораживает публичный API apex-core. Breaking changes после этого
релиза — только с major-версией.

### Added

- **`ComponentMask` расширен до 512 бит (8 × u64)**. `access.rs` — потолок в 256
  компонентов был реалистичным ограничением для полноценного игрового движка.
  Размер маски 64 байта = одна кэш-линия, zero-cost.
- **`FixedUpdate` добавлен в `StageLabel`**. `stage.rs` — для физики и
  детерминированных систем с фиксированным шагом. Стандартный порядок:
  `Startup → First → PreUpdate → FixedUpdate → Update → PostUpdate → Last`.
- **`PrefabManifest::spawn` с `TemplateParams` — конвертация в overrides**.
  `template.rs` + `prefab.rs` — `TemplateParam` теперь опционально объявляет
  `component_type_name()`, и параметры автоматически сериализуются в JSON
  для переопределения компонентов в префабах.
- **Тесты для `archetype.rs`** — 17 тестов колонок, архетипов и чанков.
- **Тесты для `commands.rs`** — 14 тестов команд, арены и edge-кейсов.
- **`TemplateParams::json_overrides_iter()`** — итератор по предсериализованным
  JSON-переопределениям.

### Changed

- `TemplateParam::Value` теперь требует `Serialize`.
- `TemplateParam` — добавлен метод `component_type_name()` с default `""`.
- `TemplateParams` хранит дополнительно `type_names` и `json_overrides`.
- `ComponentMask::set/get/word_idx/bit_idx` принимают `u16` вместо `u8`.
- `AccessDescriptor::assign_masks` — параметр `HashMap<TypeId, u16>`.
- Приоритеты `StageLabel` сдвинуты: `Update=4`, `PostUpdate=5`, `Last=6`, `Custom=7`.

### Fixed

- `PrefabManifest::spawn` теперь использует `TemplateParams` для генерации
  overrides компонентов вместо игнорирования параметров.

### API Stability

- `apex-core` v0.1 — публичный API заморожен.
- `apex-scheduler` v0.1 — `StageLabel` расширен без удаления вариантов.
- Семвер: breaking changes только с major ≥ 1.0.
