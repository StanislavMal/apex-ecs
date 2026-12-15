# CORE_AUDIT — глубокий аудит ядра apex-ecs (июль 2026): находки + план работ

> **Назначение.** Полный аудит ядра ECS на соответствие «золотому пути» проекта
> (apex-engine: CLAUDE.md, docs/CONVENTIONS.md §0.2a/§0.2b/§0.9): корректность/soundness,
> сырые места, производительность, профессионализм. Итог — план работ волнами.
> **Дата аудита:** 2026-07-03. **Верификация:** 2026-07-04. **Статус: волны 0–6б ✅ ЗАКРЫТЫ.**
> Все 10 развилок §10 РЕШЕНЫ. Волны 0–4 смержены и ЗАПУШЕНЫ; волны 5/6/6б смержены в main обоих
> репо (НЕ запушено — пуш за пользователем). Кратко по волнам:
> - **0–4** ✅ инфра/soundness(13🔴)/корректность(20)/panic-safety+формальный UB/громкость+мёртвый код.
> - **5 ✅** перф + ложные Changed: A13 (get_mut→Mut), split par_for_each (§7), O(R²)→O(R) diff.
> - **6 ✅** архитектура: make_bundle/D8a/E6/E7/F7 + QueryBuilder dynamic query (read+write) +
>   **B1(в) borrow-модель** (UnsafeWorldCell + ReadOnlyWorldQuery + `&mut World`/`new_mut` write-
>   конструкторы — soundness в типах на КОНСТРУКТОРАХ).
> - **6б ✅** F3 (ctx-ужатие, ADR-002) + D8b (детерминизм спавна, ADR-001); В3 → долг C6.
> - **Кампания PARALLELISM ✅ ЗАКРЫТА и АРХИВИРОВАНА** (2026-07-04, `plans/archive/PARALLELISM_PERF_PARITY.md`;
>   cost-model диспетчера → `decisions/ADR-003`): schedule 0.83×→**1.45×** vs Bevy.
>
> **Дочерняя кампания ✅ ЗАКРЫТА (2026-07-06):** `plans/archive/API_GOLDEN_PATH.md` (унификация
> публичного API + переписывание руководства; канон-развилки Р-1..Р-5 → `decisions/ADR-004`).
> Координация порядка выполнена (волна 7 §9 ниже и API §8, правила A/B: EN-миграция + декомпозиция
> scheduler ПОСЛЕ API-волн; руководство — в API-волне 5).
>
> **Остаток (не в этом плане — вынесен в реестр):** **волна 7** (EN-миграция ~95 файлов + тест-кампании
> + декомпозиция scheduler) + весь ОТКРЫТЫЙ долг ядра → **`plans/TECH_DEBT.md`** (заведён 2026-07-04):
> soundness-хвосты B1(в) (S1 write-аксессоры `&self`, S2 `ctx.fetch`-обход F3 — верификация 2026-07-04),
> бездомные F4/D6-full/B5/B6/В4/§10.8, C6 query-zoo, Ş5/Ş6/В2, ParallelPolicy, F3-guide-примеры.
>
> **⚠ Счётчик goldens.** Записи ниже фиксируют «656/656» — это движковый golden-count НА МОМЕНТ волн
> ядра. Он дрейфует с состоянием ДВИЖКА (кампания B9-материалов добавила/переигнорила тесты): на
> 2026-07-04 фактически **649 passed / 0 failed / 9 ignored** байт-идентично. Дрейф — от движка, НЕ
> регресс ядра; «656» в исторических записях не переписывается (снимок своего времени).

## Замер и сверка с эталонами 2026-08-30 (по запросу пользователя)

Пользователь спросил прямо: делался ли ПОЛНЫЙ сравнительный прогон после последних правок, и
актуальны ли числа в руководстве. Ответ был «нет» на оба, и вот что сделано.

**1. Полный прогон.** `bench_baseline.ps1 -Run "."` на чистом дереве. Регрессий нет среди судимых
групп; `heavy_compute` в наборе не судился — у него уехал СОБСТВЕННЫЙ эталон (bevy 465→554 нс).
Проверено отдельно тремя прогонами подряд: apex 539,8/538,5/543,8 мкс (разброс 1,0 %), bevy
467,4/473,8/470,9 (1,4 %), legion 408,7/402,6/402,2 (1,6 %). То есть бенчмарк стабилен, а 554 нс
поймал ДЛИННЫЙ набор — машина к концу прогона другая. Группа судима, `heavy_compute/apex` ровно.

**2. Дефект стенда, вскрытый этим вопросом (коммит `274b09b`).** Стенд читал КАТАЛОГ criterion, а
не прогон: удалённые бенчмарки (`or_iter`, `query_relation`) отвечали годами, а любой
отфильтрованный прогон печатал полную таблицу, где незапущенное читалось «0,0 % — без изменений».
Заголовок «no regression among the 24 judged» опирался на 21 измерение и три призрака. Теперь
несвежее чтение = отсутствующее (стенд называет исключённые поимённо), а `-Record` отказывает на
грязном дереве — прежний байзлайн был помечен `97a58f9`, хотя мерил код `11c3375`.

**3. Байзлайн переснят** на `274b09b`: 23 группы, 11 призраков не переехали.

**4. Руководство актуализировано** — §14.0 «Где мы стоим относительно эталонов»: полная таблица
apex/bevy/legion с тремя оговорками (240× у `changed_iter_static` — разные механики, а не наш
цикл; длинный набор греет машину; одно число не вердикт).

**5. Движок после правок ядра** (`perf_gate.ps1 -Legs all`): регрессий нет. moving 167,52→161,39
fps (−3,7 %), static 659,44→652,51 (−1,1 %), редактор −1,9…−8,4 % по тикам. Всё чуть ниже
байзлайна и в ядре, и в движке одинаково — это машина сегодня, а не правки. И предсказано заранее:
правки ядра трогают CPU-сторону, а `moving` упирается в рендер-тик (TD-337), где спавн и очередь
команд не бегут вовсе.

## Журнал волн (ход исполнения)

**Волна 0 ✅** (`138f0c1`): удалён мусор из корня репо (results.txt UTF-16 / perf.txt /
apex-benc.txt) + .gitignore; план заведён в репо ядра; Miri-компонент установлен.

**Волна 1 ✅ — SOUNDNESS (достижимый UB из safe-кода), 11 фиксов + регресс-тесты:**
- `19df31f` B1 (CommandArena выравнивание align>8 — glam-типы) + B3 (mem::zeroed для
  не-ZST RelationKind → compile-ассерт ZST / захват kind).
- `0e1d2c1` A1 (дубликат компонента в bundle → panic+dedup в choke point) + B8 (insert_raw
  валидация размера) + A9-leak (drop T на мёртвой entity) + B4 (template Arc, UAF при
  само-перерегистрации).
- `87ec817` C1 (SubWorld лайфтаймы: безопасный new/with_ranges + unsafe from_raw для
  планировщика) + D10 (SystemBuilder держит &'a mut Scheduler, не *mut).
- `6b9b4ad` C7 (WorldQuery → unsafe trait с контрактом).
- `de474c5` E2 (IsolatedWorld мост: clone-then-drain, UAF при само-удалении ресурса; unsafe
  убран целиком).
- `4787d6e` E1 (скриптинг: валидация `_meta` из Lua — bounds+identity+ре-резолв col; закрыта
  UB-дыра песочницы; первый тест крейта).
- `2dff9b7` B2 (единая разделяемая ячейка аренды `Arc<RwLock<Arc<ReserveLease>>>` — устаревший
  снимок аренды невозможен; двойная выдача Entity закрыта).
- **C2 перенесена в волну 3** (co-located с В1(б) runtime borrow-чекером — полная детекция
  write-write+write-read, см. §4).
- **Гейт волны 1:** весь воркспейс зелёный (тесты + примеры), clippy net-neutral (только 3
  pre-existing warning в apex-bench), frag_world 5 архетипов, criterion без регресса
  (commands_spawn 395µs, despawn 246µs). **Miri подтвердил B1 (арена) и B2 (lease) —
  UB-чисто.** ⚠ **Блокер Miri-гейта для волны 3:** `linkme-0.3.36` (авто-регистрация
  компонентов) даёт `subtract with overflow` в distributed_slice под Miri на ЛЮБОМ тесте,
  строящем `World` → полный Miri-сьют не зелёный. Волна 3 обязана добавить `cfg(miri)`-путь,
  форсирующий ленивую регистрацию (как wasm-путь TD-25), прежде чем делать Miri обязательным
  гейтом.
- **✅ Goldens движка ПРОЙДЕНЫ** (2026-07-03): `cargo test -p apex-render --lib
  --features visual_tests` = **656 passed / 0 failed, байт-идентично** против всей ветки
  (волна 1 + волна 2). Изменения ядра поведение рендера не изменили. Движок собирается
  против ветки (apex-render build ок). Ветка готова к мержу/пушу (`core-audit-fixes`).

**Волна 2 ✅ — КОРРЕКТНОСТЬ поведения (ВЫПОЛНЕНА 2026-07-03; 20 фиксов + регресс-тесты; 3
агента параллелили независимые крейты). Гейт: воркспейс+примеры зелёные, clippy net-neutral,
движок собирается, goldens 656/656 байт-идентично.**
Дополнительно к 6 флагманам (ниже): D5 (ложный CircularDependency при обратном before) ·
D7 (states: on_enter(initial) в Update + отказ двойного init_state) · D2 (empty-access система
исполняется раз, не по чанкам) · D6 (change-окно не двигается на полностью run_if-пропущенной
стадии) · E3 (Lua Box::leak → String-ключи) · E10 (Lua entity id «index:generation» с
generation) · E4 (reapply префаба сохраняет N инстансов с parent/overrides) · E9 (watch_config
регистрирует loader до первичной загрузки + настоящий дебаунс) · F7 (derive Scriptable
tuple/enum компилируется+roundtrip) · F3 (Ctx-система = whole-world; whole-world конфликтует со
всеми в конфликт-детекте) · F6 (второй query-параметр в system! = compile_error) · F2 (гонка
Listen‖Listen: конкурентные читатели одного события сериализуются — SharedEventReaders) ·
D4 (Filtered-индексы обновляются между стадиями в кадре) · C5 (задокументирован reparent-
контракт; редактор уже компенсирует).
**Отложено (не correctness): D9** (дедуп 3 копий исполнителя стадии — код-качество) ·
**F4** (персистентные per-system курсоры событий — архитектурно, в волну 6 с borrow-моделью В1;
F2 закрыл лишь гонку, семантика катчапа FixedUpdate/Removed<T> остаётся). **C2** — в волне 3.

Флагманские 🔴 (6 фиксов + регресс-тесты):
- `8c878f0` F1 (Events: при отстающем читателе новые события терялись для всех — layout
  `[old,new]` без сдвига курсоров).
- `707fcb8` D1 (FixedUpdate: 2-я+ exec-стадия старвалась — обе исполнителя (run_hybrid_parallel
  + run_sequential) дренируют группу FixedUpdate раз и гоняют `(A;B)×N`).
- `f47d481` B9+C4 (ChildOf эксклюзивен → фикс torn-write мульти-родителя; self/cycle-рёбра
  отвергаются в add_relation_by_kind_idx + depth-guard в propagate против зависания).
- `0e20a70` A7 (паника в хуке больше не заклинивает диспетчер хуков навсегда — RAII-guard).
- `c1a4880` E5 (циклы Ref-префабов → CycleDetected вместо stack overflow; + depth-лимит).
- **Гейт волны 2 (ФИНАЛЬНЫЙ, пройден):** весь воркспейс + примеры зелёные, clippy net-neutral,
  движок собирается против ветки, **goldens движка 656/656 байт-идентично** (рендер не изменён).
  Все correctness/soundness-пункты волны 2 закрыты; отложены только D9 (косметика) и F4
  (архитектурно, волна 6). **Волны 0-2 СМЕРЖЕНЫ в main** (`b3fb9ed`, локально, не запушено —
  пуш делает пользователь).

**Волна 3 ✅ — PANIC-SAFETY + формальный UB (ВЫПОЛНЕНА 2026-07-03; ветка `core-audit-wave3` от
main; гейт пройден, готова к мержу `--no-ff` в main):**
- `a614c04` — снят блокер Miri↔linkme: `cfg(miri)` → ленивая регистрация компонентов (как wasm),
  distributed_slice под Miri не итерируется; тесты со `World` проходят Miri. **Вторая Miri-нота
  (не наш баг):** `crossbeam-epoch`/rayon даёт ложное Stacked-Borrows-срабатывание на
  `par`-тестах → гейт идёт через `-Zmiri-tree-borrows` (crossbeam проходит; реальный UB ловит).
- `06e7145` A3 — Resources в `UnsafeCell` (провенанс `*mut` от cell, не отмытый из `&T`; N19
  двойной Box убран). **Подтверждено: Miri Tree Borrows находил A3 как реальный UB, после фикса
  тест зелёный.**
- **ОСТАТОК волны 3 — ВЫПОЛНЕН (фокус-сессия 2026-07-03, 6 коммитов + регресс-тесты):**
  - `5d03d93` **A2** ✅ — `change_ticks/added_ticks: Vec<TickCell>` (TickCell=`UnsafeCell<Tick>`,
    `#[repr(transparent)]`+unsafe Sync); ticks_ptr/stamp_range/set_change_tick пишут с
    cell-провенансом. Регресс `a2_write_stamps_change_tick_soundly` (Write hot-path + dense
    stamp_range) — **Miri Tree Borrows зелёный** (до фикса — тот же UB-класс, что A3).
  - `47b6471` **A8** ✅ — swap_remove_and_drop: swap→shrink len/тики→ТОЛЬКО потом drop (значение
    вне живого диапазона). Паника в Drop больше не даёт double-drop. Регресс с catch_unwind,
    Miri-зелёный.
  - `1376391` **A6** ✅ — `BulkSpawnRollback` drop-guard в spawn_many_inner/spawn_bundles_bulk:
    unwind обрезает `arch.entities` до `start_row` (== `col.len`), нет ghost-строк над
    неинициализированной памятью. Регресс `spawn_many_panic_rolls_back_batch`, Miri-зелёный.
    (B-Н17 «арена apply panic-guard» — CommandArena::apply не запускает Drop чужих команд при
    панике одной; фактического double-drop нет, отдельного фикса не потребовалось.)
  - `2fe0134` **D3** ✅ — `AsdTask.ptr: SendPtr<dyn ParSystem>` (не `SystemDescriptor`): целим в
    сам trait-object (ZST у split-систем) — конкурентные `&mut *ptr` не алиасят реальных байт.
    `SendPtr<T: ?Sized>`. Регресс `asd_row_split_no_descriptor_aliasing` (детерминир. 4-thread
    pool + chunk-config) — **Miri Tree Borrows зелёный** (`-Zmiri-ignore-leaks` — только для
    rayon-teardown-утечек, не наш UB).
  - `7874453` **C2** ✅ — самоконфликт формы закрыт ВСЕГДА-включённой проверкой при
    конструировании Query (как Bevy): новый `WorldQuery::fill_data_access` (роли данных;
    фильтры/Entity/`()` — no-op) + `assert_no_self_alias` в `new_with_tick`/
    `new_within_archetypes`. Паникует на `Query<(&mut T,&mut T)>`/`(Read<T>,Write<T>)`; легальные
    формы (distinct/shared+shared/With/Changed/Maybe) не трогает. Регресс
    `c2_rejects_self_aliasing_query_shapes`.
  - `b3a6ca4` **F5** — вердикт Miri: **НЕ UB**. `advance_reader_mut` мутирует только курсор
    (`cursors`/`lagging_count`), не буфер `events` → location-precise Tree Borrows не конфликтует
    с живыми `&T`. Все 21 events-теста (вкл. `event_iterator_collect_holds_references`, держащий
    `&i32` после дропа итератора) зелены под TB. Инвариант сделан «громким» (§0.2a) в SAFETY-
    комментах Drop/advance_reader_mut.
  - **В1(б) (cross-query runtime borrow-registry) — ОТЛОЖЕН в В1(в)** (⚠ дизайн-решение
    2026-07-03): per-ComponentId registry на уровне view-заёма ДАЁТ ЛОЖНЫЕ СРАБАТЫВАНИЯ на
    ASD row-split планировщика (несколько конкурентных `Query<Write<T>>` над НЕПЕРЕСЕКАЮЩИМИСЯ
    строками одного компонента → все берут T-exclusive → паника на легальном параллелизме).
    Granularity per-ComponentId не выражает per-row дизъюнктность; корректная модель — per-row/
    UnsafeWorldCell (В1(в), migration-волна). Concrete-🔴 C2 (ради которого В1(б) был co-located)
    закрыт лучше — always-on construction-check (см. выше). `q.get(e)` дважды (A4) требует
    guard-типа на возврате get_mut → тоже В1(в). Итог: В1(б) как отдельный дев-инструмент не
    делаем (был бы §0.2b-полумерой с планировщик-футганом); детекция write-write/write-read
    закрывается типами в В1(в).
  - **Pre-existing UB, найденные ПЕРВЫМ полным Miri-прогоном apex-core --lib (чиним по одному):**
    - `ae6f44b` **insert_raw alignment** — dead-path дропал `T` через `drop_in_place` по
      `Vec<u8>`-указателю (align 1); для `align>1` компонента (Arc/Box/glam) — unaligned reference
      UB. Фикс: дроп через выровненную scratch-аллокацию `(size, align)`. Miri: "unaligned
      reference (required 8, found 2)" в `insert_raw_on_dead_entity_drops_value_not_leaks`.
    - `5a3d053` **events get_raw_ptr** — `EventRegistry::get_raw_ptr` отмывал `*mut Events<T>` из
      shared `downcast_ref`, запись через него (EventWriter push / add_reader `next_cursor_id+=1`)
      = write-through-frozen UB (класс A3). Фикс: очереди в `EventQueueCell(UnsafeCell<Box<dyn
      AnyEventQueue>>)`, провенанс из cell. Miri: "write ... forbidden ... Frozen" в
      `removed_events_emitted_for_remove_and_despawn`.
    - `97e4e4c` **transform test-compat** (не UB) — `transform_components_auto_registered` требует
      linkme-авторегистрацию, отключённую под Miri/wasm (ленивая регистрация, TD-25) → падал по
      linkme, не по багу. Помечен `#[cfg_attr(any(miri, target_arch="wasm32"), ignore)]`.
  - **Гейт волны 3 (ПРОЙДЕН):** воркспейс `cargo test --workspace` зелёный (29 групп, 0 падений);
    clippy net-neutral (только 3 pre-existing в apex-bench); **Miri Tree Borrows на apex-core
    --lib: 211 passed, 0 failed, 0 UB, 1 ignored** (`-Zmiri-disable-isolation -Zmiri-tree-borrows`).
    ⚠ На выходе процесса Miri ругается "main thread terminated without waiting for all remaining
    threads" из-за rayon-теста `dense_par_chunk` (глобальный threadpool паркует рабочие потоки и
    не джойнит их) — это НЕ наш UB (как и crossbeam-false-positive из SB), снимается
    `-Zmiri-ignore-leaks`. Гейт зачтён по отсутствию UB (все 211 тестов зелены). Движок собирается
    + goldens 656/656 байт-идентично.

**Волна 4 🔄 — §0.2a ГРОМКОСТЬ + гигиена + мёртвый код (В РАБОТЕ; ветка `core-audit-wave4` от
main):**
- `6f562c3` **A11** ✅ — checked column alloc size на realloc-пути.
- `003e45b` **A12** ✅ — `len`/`is_empty` честны к row-ranges и построчным фильтрам.
- **Warn-волна §0.2a (ВЫПОЛНЕНА; единый `warn_once!` — лог один раз на call-site, AtomicBool-
  латч, стиль Bevy; re-export из apex-core для всех крейтов):**
  - `4e376b8` **A9/A10/B7/B10** ✅ — apex-core: `warn_once!` + громкие misuse-пути. A9 —
    insert/insert_raw/insert_parts/remove_raw/remove на мёртвой entity (no-op → warn, значение
    дропается не течёт). A10 — `spawn_at` на УЖЕ живую entity (осиротил бы строку): debug =
    panic, release = громкий refuse+drop bundle; reserved-but-unflushed id (location-less)
    проходят. B7 — `Commands::despawn` на уже-мёртвую (двойной/каскад) громко. B10 —
    `Commands::spawn_template` с незарег. именем + `TemplateParams::set` с ошибкой сериализации.
    Регресс `loudness_wave4`: throttle single-emission, A10 refusal, B7 clean double-despawn,
    B10 no-op.
  - `25cea06` **E8 (serde)** ✅ — restore дропает компонент, зарег. БЕЗ serde-fns (version skew) —
    теперь warn. Регресс `restore_drops_component_registered_without_serde`.
  - `86c6c82` **E12 (isolated)** ✅ — WorldBridge/CloneableBridge громко о дропе события на
    ошибке bincode-serialize и о закрытом канале (был `let _ = send`). Регресс: closed-channel +
    serialize-failure дропают без паники.
  - `f6883a3` **E8 (scripting)** ✅ — Lua-query по незарег. data/With → пустой результат громко;
    незарег. Without (over-match) громко; исчезнувший binding mid-iter громко. Тестов нет
    (харнесс скриптинга — волна 7).
- **Гигиена (ВЫПОЛНЕНА):**
  - `bf441c3` — лишний unsafe ×4 (`&*archetypes.as_ptr().add(i)` → safe indexing в par-циклах);
    QueryCache poison-толерантность (`unwrap_or_else(into_inner)` — append-only кэш не бьётся
    паникой); `Pipeline::build` с незарег. системой — громкий `log::error`+skip вместо opaque
    unwrap-паники (регресс-тест).
  - `fb7630a` — атомарная запись сейвов (`WorldSerializer::atomic_write` temp+fsync+rename);
    `PrefabManifest::spawn` — громкая паника с именем префаба+причиной (trait возвращает Entity;
    try-путь = волна 6), `instantiate` get_info→Result. 2 регресс-теста.
  - `96a1d01` **E7** — `migrate()` на load-пути (`read_from_file`: read→migrate→restore); старый
    снапшот апгрейдится на загрузке или падает громко. Регресс-тест.
  - `4ca4865` — крейт-wide `allow(clippy::missing_safety_doc)` СНЯТ; 24 точечных `# Safety`-дока
    на каждую экспортируемую `unsafe fn` (Column/Archetype примитивы, WorldQuery/DenseQuery,
    from_ptr, ParallelWorld::get). Docs-only.
- **Мёртвый код (ВЫПОЛНЕН; каждое удаление под полный сьют, ~760 строк):**
  - `d2230ed` — SparseSet (весь storage-модуль, 0 консумеров, §10.3); ComponentMask+read/write_mask+
    assign_masks+conflicts_with_fast (C8 — assign_masks НИКОГДА не звался ⇒ маски всегда EMPTY ⇒
    conflicts_with всегда линейный fallback; поведение сохранено); Scheduler::
    archetype_indices_for_conflict_detection (C8, 0 консумеров, лживый rustdoc).
  - `cf822fd` **§10.5** — row-split 5.7 (prepare_sub_worlds/make_sub_world/*_storage/sub_worlds_dirty):
    ДОКАЗАНО мёртвым — storage читался ТОЛЬКО из make_sub_world, у которого НЕТ вызовов; prepare_sub_worlds
    молол вхолостую каждый рост мира. ЖИВОЙ row-split (ASD/run_stage_parallel через
    `SubWorld::from_raw_with_ranges`) НЕ тронут.
  - `51883b4` — allow(dead_code) sweep: SendPtr::as_mut/as_ref (deref прямой `&mut *task.ptr.0`),
    stale-allow min_entities_for_parallelism (жив), мёртвое поле parallel_threshold. Оставлены
    (не мёртвые): ParSystem static access()/name() (trait-API), AsdTask, add_par_system* (test-only).
  - QueryBuilder НЕ тронут (волна 6, §10.4).
- **ГЕЙТ волны 4 (ПРОЙДЕН ЦЕЛИКОМ 2026-07-03):** `cargo test --workspace` зелёный (0 падений);
  `cargo clippy --workspace` net-neutral (только 3 pre-existing apex-bench: unused_mut ×2 +
  type_complexity ×1; библиотеки чисты, снятый `allow(missing_safety_doc)` варнингов не дал);
  движок собирается (`cargo build --workspace` apex-engine ок); **Miri Tree Borrows apex-core
  --lib = 214 passed, 0 failed, 0 UB, 1 ignored** (`-Zmiri-disable-isolation -Zmiri-tree-borrows
  -Zmiri-ignore-leaks`); **goldens движка 656/656 байт-идентично** (рендер не изменён). Волны 0-4
  СМЕРЖЕНЫ и ЗАПУШЕНЫ (пользователь, 2026-07-03).

**Волна 5 🔄 — ПЕРФ + ложные Changed (ветка `core-audit-wave5` от main; правило кампании: каждый
пункт — A/B в одном прогоне, НЕ лендить неподтверждённую сложность):**
- `43a8fde` (apex-ecs) + `0abe27b` (apex-engine) **A13 ✅** — `World::get_mut`/`get_mut_by_id`/
  `EntityMut::get_mut` теперь возвращают `Mut<T>` с ЛЕНИВОЙ change-detection: тик стампится только
  при реальной мутации (DerefMut/set_changed), не на доступ. Раньше стамп был ЖАДНЫЙ → ложные
  `Changed<T>` для read-only get_mut (лишняя работа extract/propagate/picking каждый кадр).
  `Mut<T>` дерефается в `&mut T`: мутирующие сайты получили `mut`-биндинг (compiler-driven правка
  rustc-подсказками), read-only сайты не тронуты и теперь корректно НЕ метят Changed. Регресс-тест
  `a13_get_mut_is_lazy_about_change_detection`. Конструирование Mut — cell-провенанс как A2.
  **Гейт A13:** workspace зелёный; **goldens 656/656 байт-идентично** (A13 не изменил рендер —
  жадный стамп был чистым ложным срабатыванием); **Miri ЦЕЛЕВОЙ = 9 passed, 0 UB, 12.78с** (см.
  ниже про политику).
- **Miri-политика (решение пользователя 2026-07-03):** точечная правка (тип-обёртка, не трогает
  Column/Archetype/storage/планировщик) → Miri ТОЛЬКО на затронутых тестах (`-- <фильтры имён>`,
  ~секунды), а не полный `--lib` (~25 мин из-за rayon `dense_par_chunk`). Полный прогон — лишь при
  правке unsafe-ФУНДАМЕНТА (storage/Column/archetype/ASD/events/Resources). Детали в памяти
  `apex-miri-targeted-run`.
- **split-par_for_each (§7 headline) ✅ ВОССТАНОВЛЕН — эмпирика ОПРОВЕРГЛА предв. анализ:** предв.
  анализ ожидал нейтральности (равномерные бенчи), НО прямой A/B показал ВЫИГРЫШ. Реализован
  `par_utils::par_split_run_ranges` — рекурсивный divide-and-conquer поперёк архетипов через
  `rayon::join` (делит объединённое пространство строк пополам до листа=`adaptive_chunk_size`,
  process-замыкание инкапсулирует fetch → один runner для Query И CachedQuery). A/B в одном
  прогоне (дрейф-иммунно, `par_skew`-харнесс, ×3 воспроизв.): **uniform 7000 = +6.6…7.7%**
  (интервалы РАЗДЕЛЕНЫ), **skew ~7000 = +2…3%**, **heavy_compute 1000 = нейтрально** (±2% шум).
  КОРЕНЬ выигрыша — НЕ гранулярность (она та же), а бинарное `join`-дерево work-steal'ит
  эффективнее `par_iter`-над-коллекцией. Никогда не хуже: для `N<serial_threshold(192)` split =
  один лист = последовательный проход (0 overhead). Движок `par_for_each` НЕ использует → goldens
  вне риска. Корректность: `par_split_write_matches_sequential` + `visits_every_entity_once` на
  скошенном мире; целевой Miri TB на split-путь = 0 UB. compute_par_chunks остаётся (chunk/
  SubWorld-пути). Метод `par_for_each` теперь split; отдельного `par_for_each_split` НЕТ (слит).
- **Остаток волны 5 — вердикты (честно домерено/оценено):**
  - `36324ea` **O(R²)→O(R) relations diff** ✅ — `diff_snapshots` сравнивал relations `Vec::contains`
    в циклах (O(R²)); теперь HashSet-членство → O(R). Порядок вывода тот же (циклы по исходным Vec).
    Регресс-тест `diff_detects_added_and_removed_relations`. Вне criterion (сериализация — редкий путь).
  - **Пулинг per-frame буферов планировщика — ОТКЛОНЁН** (реализован, замерен, откачен): `Commands::new()`
    НЕ аллоцирует (арена `null_mut`/`capacity:0`, ленивая до первого `alloc`), поэтому per-frame цена
    `thread_commands` = 1 `Vec` + N дешёвых пустых структур; в schedule-бенче Commands не наполняются →
    арены null → пулинг даёт ~0. При этом пулинг через поле `Scheduler` ломает `Scheduler: Send`
    (Commands держит `*mut u8` арены → нужен `unsafe impl Send for CommandArena`, а `pool.install(||
    sched.run())` требует Send). Сложность без замеренного выигрыша → §0.2b не лендить.
  - **Ленивая entity в par — НЕ делаю:** seq-путь `for_each` ТОЖЕ читает `entities[offset]` безусловно
    (не ленив), т.е. расхождения par vs seq для устранения НЕТ; entity — Copy u64, эффект ничтожен.
  - **bulk без двойного копирования — НЕ переоткрываю:** отвергнут замером ранее (память §7,
    commands_insert = archetype-move bound); без нового симптома не трогаем.
  - **string-table снапшота — ОТЛОЖЕНА:** формат v2 + migration + свип сериализатора; выигрыш только
    в РАЗМЕРЕ сейва (не игровой цикл, редкий путь) → отдельный focused-заход, вне перф-волны.
- **Финальный 3-way стендинг волны 5 (baseline `wave5split`, apex/bevy/legion; split УЖЕ в нём):**
  simple_insert 358/348/230 (🟡−3%) · simple_iter 9.34 dense **6.66**/9.40/6.15 (паритет bevy) ·
  fragmented_iter 172/**139**/197ns (🔴−24% vs bevy, structural=packed/SoA В2; бьём legion) ·
  schedule 40.77/40.29/29.4 (≈паритет bevy) · **heavy_compute 578/586/467 (apex БЫСТРЕЕ bevy —
  split!)** · add_remove **574**/867/2851 (🟢) · commands_spawn **398**/486 (🟢) · despawn **288**/309/517
  (🟢) · get_component **37**/39/56 (🟢) · changed_iter **7.33**/7.93 (🟢) · events **13.3**/28.5 (🟢×2) ·
  relations 914/**684** (🔴−34%, наш дифференциатор архитектурно, не 1:1) · despawn_recursive **24.6**/56.6
  (🟢×2.3) · wide_iter 3.81/3.74/2.23 (паритет bevy) · commands_insert 514/**501** (🟡−3%). Волна 5
  НОВЫХ регрессий не внесла; split улучшил heavy_compute. Отставания — structural (fragmented/
  relations) либо −3% шум (simple_insert/commands_insert).

**Волна 6 🔄 — АРХИТЕКТУРА/API (ветка `core-audit-wave6` от main; порядок: самостоятельные
менее-рискованные пункты СНАЧАЛА, В1(в)+В3 borrow-migration — осторожнее всего, ломает API движка):**
- **make_bundle → `Bundle::static_component_ids` (§10.10) ✅** — состав бандла берётся СТАТИЧЕСКИ
  (по типу, associated fn), а не через `make_bundle(0)`-probe. `spawn_many` зовёт замыкание РОВНО
  `count` раз (footgun «замыкание должно быть чистым» убран). Trait: `static_component_ids`
  (required, decl order) + `component_ids` (default, sorted — ключ архетипа) + `push_component_ids`
  (default, decl order). Мигрированы single/tuple/()/derive/ручные impl. Регресс-тест
  `spawn_many_calls_make_bundle_exactly_count_times`. Гейт: workspace зелёный (219 apex-core),
  clippy чист, движок собирается, goldens 656/656 байт-идентично.
- **D8a детерминизм порядка Custom-стадий ✅** — несколько `Custom(_)` делят priority 7, порядок шёл
  от FxHashMap-итерации (нестабилен, иной на wasm32). Сортировка label'ов (StageLabel: Ord, Custom
  по имени) в двух местах compile → воспроизводимый порядок стадий. Регресс-тест
  `custom_stages_ordered_by_name_deterministically`. **D8b** (детерминизм Entity id через per-system
  command-буферы) ОТЛОЖЕН в В1(в)/F4 (та же thread_commands→per-system переработка + Commands сейчас
  !Send).
- **E6 MapEntities ✅** (§0.9 дифференциатор) — snapshot компонента с `Entity`-ссылкой (напр.
  `Target(Entity)`) на restore ремапит её на НОВЫЙ id (иначе ссылка в пустоту). Механизм: трейт
  `MapEntities` + `MapEntitiesFn` в `ComponentInfo` (регистрируется `register_map_entities::<T>()`);
  `World::map_entity_refs` (raw-путь) + ВТОРОЙ проход restore после полной карты old→new (forward-
  ссылки тоже). `Entity` теперь `Serialize`/`Deserialize`. Регресс-тесты: e6 в serialization
  (end-to-end restore-ремап) + apex-core (raw map_entity_refs), целевой Miri TB 0 UB. Гейт: workspace
  зелёный, clippy чист, движок собирается, goldens 656/656 байт-идентично.
  - **Правка 2026-08-02 (найдена ПОТРЕБИТЕЛЕМ, редактором):** `map_entity_refs` МУТИРУЕТ компонент
    через сырой указатель, минуя ленивый штамп `Mut<T>` — и не ставил change-тик. Значит правка была
    невидима: `Changed<T>` не срабатывал, а потребитель, кеширующий по пер-компонентным тикам
    (дерево инспектора), продолжал отдавать ДО-ремаповое значение — ссылка починена в мире и
    протухшая везде, где на неё смотрят. Теперь штампуется `current_tick` на каждом реально
    отображённом компоненте; гейт `e6_map_entity_refs_marks_the_component_changed`.
  - **`ComponentRegistry::any_map_entities()`** — дешёвый гейт «есть ли в мире вообще ремапимые
    ссылки» (один bool, поднимается при регистрации, форма `any_flags`). Нужен потребителю, у
    которого альтернатива — обход ВСЕХ сущностей мира ради починки ссылок (структурный undo
    редактора: удалённый объект возвращается под тем же стабильным id, но с НОВЫМ хэндлом). Мир,
    чья схема не объявляет ни одного `MapEntities`, теперь пропускает обход целиком вместо того,
    чтобы обойти всё и выяснить, что делать было нечего. Гейт
    `any_map_entities_is_false_until_something_registers`.
- **E7 ресурсы в snapshot ✅** (opt-in, формат v2) — snapshot теперь включает глобальные ресурсы
  (§0.9 дифференциатор). `Resources` хранит serde-реестр; `World::register_resource_serde::<R>()`
  включает тип (bincode; мир может держать не-сериализуемые ресурсы — GPU-хэндлы). `snapshot_serde`/
  `restore_serde` (громкий warn на unknown/fail). `WorldSnapshot.resources` (`serde(default)` — JSON
  v1 читается пустым); CURRENT_VERSION 1→2 + v1→v2 no-op migration; `SnapshotVersion::CURRENT`=2.
  Регресс `e7_resource_survives_snapshot_restore`. Гейт: workspace зелёный (41 serde), clippy чист,
  движок собирается, goldens 656/656.
- **F7 generics в derive ✅** — `#[derive(Component)]`/`#[derive(Bundle)]` через `split_for_impl`
  работают на обобщённых типах (`Wrapper<T>`, `GenBundle<T>`); linkme-registrar только для non-generic
  (обобщённые регистрируются лениво). Scriptable-generics опущен (Lua-типы конкретные — нет спроса;
  tuple/enum закрыты волной 2). Регресс `f7_generic_derive_component_and_bundle`. Гейт: workspace,
  clippy, движок, goldens 656/656.
- **QueryBuilder → dynamic query (§10.4) ✅** — READ-путь целиком, safe поверх shared `&World`
  (консумеры: инспектор редактора, скриптинг, agent-IPC). Билдер: `read/with/exclude` типом,
  `*_id` по ComponentId, `*_name` по полному имени типа; `build()` → `DynQuery` с итерацией
  `DynItem{entity, archetype, row}` (`get_ptr(id)` untyped + `get::<T>(id)` typed с runtime-сверкой
  TypeId по реестру) и точечным `get(entity)` (liveness + фильтр архетипа). Громкость §0.2a:
  неизвестное имя = `DynQueryError::UnknownComponent` на build; write-термы =
  `WriteNotSupported` (динамический WRITE — только с эксклюзивностью В1(в)); mismatch T↔id =
  throttled warn + None. Багфикс: незарегистрированный типовой терм раньше МОЛЧА выпадал из
  фильтра (запрос матчил больше запрошенного) — теперь `ComponentId::INVALID`-сентинел (конвенция
  typed-пути): read/with матчат ничего, exclude вакуумно истинен. Экспорт DynQuery/DynItem/DynIter/
  DynQueryError (+prelude); руководство §4.4 переписано. Регресс: 9 тестов `dyn_query_tests`
  (имя/id/тип, unknown-имя громко, unregistered-регрессия, фильтры, point-get, write-отказ,
  type-mismatch, ZST, мульти-архетип). Гейт: workspace зелёный, clippy net-neutral, движок
  собирается, целевой Miri TB dyn_query 9/9 0 UB, goldens 656/656 байт-идентично.
- **В1(в) borrow-модель ✅** (soundness — целевая Bevy-модель, §10.1) — безопасность выражена в
  типах, не в дисциплине планировщика. `UnsafeWorldCell<'w>` = единственный явный эскейп
  (Copy-токен над `*mut World`; readonly-ячейка в debug отказывается выдавать `&mut World`);
  `World::as_unsafe_world_cell`/`_readonly`. Новый `unsafe trait ReadOnlyWorldQuery` (маркер форм
  без мутабельного доступа: Read/&T/Entity/With/Without/Maybe/Changed/Added/()/кортежи/Or из
  read-only; Write/&mut/MaybeWrite его НЕ реализуют). `Query::new`/`new_with_tick` теперь требуют
  `ReadOnlyWorldQuery` для data+filter; write-формы — `Query::new_mut(&mut World)` (эксклюзив
  доказывает отсутствие алиаса) либо `unsafe new_unchecked(UnsafeWorldCell)` (эскейп планировщика).
  `Query::from_sub_world` теперь unsafe. То же для остальных путей: `World::query`/`query_changed`
  (read-only) + `query_mut`/`query_mut_changed`; `CachedQuery::new` (read-only) + `new_mut`/
  `unsafe new_unchecked`/`unsafe from_sub_world`; `QueryState::query`/`query_with_tick` (read-only)
  + `query_mut`/`query_mut_with_tick`/`unsafe query_unchecked_with_tick`. `SubWorld::new`/`with_ranges`
  и `SystemContext::with_commands` теперь unsafe (контракт эксклюзивности там, где он живёт). C2
  (само-алиас `(&mut T,&mut T)`) вынесен в общий `assert_no_self_alias` и теперь гейтит И CachedQuery/
  SubWorld-путь (раньше только `Query`; `ctx.query` его обходил). `Extract<QueryParam<Q>>` требует
  read-only (extract не пишет в main-мир — контракт в типах). Мигрированы все call-sites (ядро+движок).
  Гейт: workspace зелёный, clippy net-neutral, движок собирается, целевой Miri TB (cell+write+alias+
  dense) 0 UB, goldens 656/656 байт-идентично.
- **QueryBuilder-write (динамический §10.4) ✅** — разблокирован B1(в). `World::query_builder_mut`
  (`&mut World`) → `QueryBuilderMut` (термы `read/write/with/exclude` типом/`_id`/`_name`) →
  `DynQueryMut` с `for_each_mut(|item|)` (lending — по одному item, `&mut T` не алиасят) и точечным
  `get_mut(entity)`. `DynItemMut`: read (`get`/`get_ptr`) + write (`get_mut::<T>(id)`/`get_mut_ptr`,
  берут `&mut self` ⇒ один `&mut` за раз; запись помечает `Changed`). Громкость: unknown-имя =
  `UnknownComponent`, повтор write-id = `AliasedWrite` (аналог C2); read-`build()` по-прежнему
  отвергает write-термы (`WriteNotSupported` → указывает на `query_builder_mut`). Общий `DynTerms`
  для read/write билдеров (без дублирования). Экспорт DynQueryMut/DynItemMut/QueryBuilderMut
  (+prelude); руководство §4.4 дополнено. Регресс: +7 тестов (typed/untyped for_each_mut, Changed-
  стамп, aliased/unknown громко, read-build-отказ, point-get+фильтр, mixed read+write). Гейт:
  workspace, clippy net-neutral, движок собирается, Miri TB dyn_query 16/16 0 UB, goldens 656/656.
- **⚠ ПЕРЕОЦЕНКА (§0.2b): В3+F3+D8b выделены в «Волну 6б — scheduler/SystemParam overhaul»**
  (2026-07-03). **ПЛАН КАМПАНИИ: `plans/active/WAVE6B_SOUNDNESS_DETERMINISM.md`** (источник истины 6б:
  workstream'ы, дизайн-нота детерминированных id §4.1, граница гарантии §4.2, порядок, гейты, ротация).
  Обоснование: флагманский soundness-🔴 (мутабельный алиас из safe-кода) ЗАКРЫТ
  B1(в) — безопасность выражена в типах. Оставшиеся три — качественно иная работа (переработка
  ядра планировщика + трейта `SystemParam`), НЕ хвост borrow-migration, и полу-приземлять её
  нельзя (§0.2b):
  - **В3** (единый `Query<'w,'s>` поверх per-system QueryState) — требует `State`/`init_state`/
    `get_param` на ВСЕХ 19 impl'ах `SystemParam` + threading состояния кортежей (макро) +
    per-system хранилище (в замыкании `fn_sys` либо в слоте планировщика). ⚠ ROI СОМНИТЕЛЕН:
    arch-индексы УЖЕ предвычислены планировщиком per-system и заимствуются zero-alloc через
    SubWorld — «пересборка state каждый вызов» на деле = только `fill_ids` (~8 lookup'ов) +
    `assert_no_self_alias` (~8). Это класс arch_cols (реализовано→замерено→отклонено,
    [[apex-ecs-benchmark-standing]]): делать ТОЛЬКО с A/B-замером, доказывающим выигрыш, иначе
    не трогать. Оценить по факту, не по «главный горячий выигрыш» на веру.
  - **F3-target** (убрать resource_mut/event_writer/произвольный-Q query из публичного
    SystemContext) — 23 движковых `ctx.*`-сайта + внутренние; «правильная» форма = миграция
    AutoSystem'ов на декларированные SystemParam ИЛИ debug-валидация запрошенного access против
    декларированного (более слабая, но громкая — §0.2a). F3-минимум (Ctx⇒NEEDS_WHOLE_WORLD)
    уже сделан (волна 2).
  - **D8b** (per-system command-буферы, детерминизм Entity id) — замена 16 связок
    `thread_commands`/`current_thread_index` на per-system буферы + apply в порядке систем;
    Commands сейчас per-thread, apply per-stage.
  **Волна 6 (borrow-модель + dynamic query) готова к мержу; 6б — отдельным заходом (свой промпт
  в памяти).** При закрытии 6б — правило ротации + мерж --no-ff в main обоих репо.
> **Охват:** все крейты воркспейса apex-ecs на HEAD `4ff7a0a` (apex-core 18.2k строк,
> apex-scheduler 7.2k, apex-serialization 2.2k, apex-scripting 1.9k, apex-graph, apex-isolated,
> apex-hot-reload, apex-macros, apex-bench, apex-examples; ~36k строк).
> **Метод:** 6 параллельных агентов глубокого чтения (каждый файл зоны целиком, все unsafe-блоки
> реестром, сверка с bevy_ecs-эталоном), верификация каждого утверждения памяти по коду
> (file:line), прогон полного тест-сьюта / clippy / criterion 3-way (apex+bevy 0.18+legion 0.4
> в одном процессе) / frag_world-стража / примеров. Код НЕ менялся (сессия анализа).

**Волна 6б ✅ — SOUNDNESS + ДЕТЕРМИНИЗМ (закрыта 2026-07-04; ветка `core-audit-wave6b` от
`parallelism-perf`, смержена --no-ff в main обоих репо, НЕ запушено). План-источник (архив):
`plans/archive/WAVE6B_SOUNDNESS_DETERMINISM.md`. Автономные решения → `decisions/ADR-001` (D8b),
`decisions/ADR-002` (F3).** Флагманский soundness-🔴 закрыла волна 6 (B1(в), `Query::new`); 6б
закрыла ВТОРУю половину дыры (F3) + детерминизм спавна (D8b, §0.9). Сделано:
- **F3 (soundness) ✅** — недекларированный мутабельный доступ через `SystemContext` = гонка из
  safe-кода (тот же класс, что B1(в)). `F3.1`: `ReadOnlyWorldQuery`-бинд на `ctx.query`/`query_changed`;
  `F3.2`: `#[doc(hidden)]`+`_unchecked`-скрытие `ctx.resource_mut`/`try_resource_mut`/`event_writer`.
  Декларированный путь — только SystemParam/`system!`. `commands()` осознанно не тронут (deferred, не
  live-write). **Ноль нового unsafe, поведенчески идентично** (bind + rename). Дизайн — ADR-002.
- **D8b (детерминизм, §0.9) ✅** — детерминированное присвоение entity-id при параллельном спавне.
  Спайк (block 20.5× vs shared-atomic, детерминизм 40/40); increment A (block-reserver в entity.rs);
  increment B layer 1 (per-system command-буферы + rank-ordered apply) + layer 2 (opt-in
  `set_deterministic_spawn`, адаптивные блоки, капстон 40 fresh-прогонов); reuse-aware блоки
  (детерминированный free-list reuse + ограниченное id-пространство под despawn+respawn churn).
  Дефолт OFF → goldens 656/0. Граница гарантии (single-binary, вкл. churn; FP/кросс-платформа вне
  scope) — руководство §6.6a. Дизайн — ADR-001. **Гейты пройдены** (workspace, clippy net-neutral,
  Miri TB 0 UB, goldens byte-identical, bench компилится, перф A/B: `schedule` 1.34× / `commands_spawn`
  1.14× vs Bevy — регресса нет).
- **⚠ ПЕРЕОЦЕНКА В3 (§0.2b, 2026-07-04): ОТЛОЖЕН как долг C6.** Phase A (per-system state-инфра:
  `SystemParam::State`/`get_param`, дефолт = fetch) СДЕЛАНА (нейтрально, дом для F3/D8b). Phase B/C
  (реальный кэш-State + консолидация 3 query-типов `Query`/`CachedQuery`/`QueryState` → один
  `Query<'w,'s>`) — **не делаем сейчас**: атомарный кросс-репо рефактор ВСЕГО query-usage (движок не
  собирается до конца миграции), риск лайфтаймов 'w/'s, перф маргинален/плоский (arch-индексы уже
  zero-copy из SubWorld — план §2), ценность = только API-качество, а ядро уже top-tier. ROI не
  оправдывает цену/риск. **Отслеживается как C6 query-zoo consolidation** (spike-first, если возьмём:
  сперва изолированный lifetime-спайк `Query<'w,'s>`, потом атомарная миграция). Overflow-детерминизм
  D8b — узкий фронтир по спросу (после прогрева не наступает).
> **Итог 6б:** soundness ядра выражен В ТИПАХ (B1(в)-конструкторы + F3); детерминизм спавна — §0.9
> превосходство над Bevy. Остаток (В3/C6, D8b-overflow) — API-качество/фронтир.

**Кампания PARALLELISM ✅ ЗАКРЫТА (2026-07-04; ветка `parallelism-perf`, merge `66ecba0`; ротирована в
`plans/archive/PARALLELISM_PERF_PARITY.md`).** Проблема «параллелизм не AAA» решена: Ş1 (ноль per-frame
аллокаций) + Ş2 (cost-model per-stage EMA — замеренная работа суперсидит entity-count) + Ş3 (relations
cycle-skip); `schedule` из 0.83× (отставал от обоих) → **1.45× vs Bevy / 1.12× vs Legion**. Дизайн-
развилки Р-1..Р-4 → `decisions/ADR-003`. Ş5/Ş6/В2/ParallelPolicy отложены → `plans/TECH_DEBT.md`.

**Верификация волн (2026-07-04, объективный аудит кода + гейты).** Гейты чисты: workspace-тесты
зелёные, clippy net-neutral, движок собирается, goldens 649/0 (+9 ignored) байт-идентично. Все 13🔴
и системные §1.2 подтверждены закрытыми в типах/коде. **НО:** (1) B1(в) закрыла soundness на
КОНСТРУКТОРАХ, аксессоры остались лазейкой (S1: `Query/CachedQuery::get/get_mut/iter` берут `&self` →
алиасящий `&mut` из safe-кода, PoC); (2) F3 обходится `ctx.fetch` (S2); (3) ряд пунктов реестра
(F4/D6-full/B5/B6/В4/§10.8/D9/§1.4-хвосты) числились, но не сделаны и не имели «дома». **Всё вынесено
в `plans/TECH_DEBT.md`** (заведён тем же заходом; S1/S2 — приоритет «первым заходом»).

**Пост-аудит: находка ИЗ ДВИЖКА (2026-08-07) — кэш архетипов шедулера был привязан к счётчику, а не
к МИРУ.** `Scheduler::compute_archetype_indices` инкрементален по «архетипы только добавляются» —
верно ВНУТРИ мира и неверно между двумя. Хост редактора гоняет ОДИН шедулер над документом и над
отдельным play-миром (любой `IsolatedWorld`-хост вправе делать так же), и кэш ехал следом: при
равном числе архетипов — молча ЧУЖОЙ набор, при меньшем — индекс за концом, что и рвануло на
первом кадре Play (`index out of bounds: the len is 20 but the index is 20` в параллельном запросе;
нашёл пользователь на приёмке движковой кампании UI_BUILDER). Заметим: ASD-путь исполнителя
случайно проверял границу (`executor.rs`), а per-system-путь копировал срез как есть — поэтому
симптом выглядел «плавающим». Фикс: `cached_world_id` — другой `World::id()` сбрасывает кэш целиком.
Гейт `one_scheduler_over_two_worlds_does_not_reuse_the_others_archetypes` (богатый мир → бедный →
обратно; фальсификация проверена — без фикса падает той же паникой). **Урок:** любой кэш,
построенный ПО МИРУ, обязан помнить, по какому именно.

## 0. TL;DR

- **Тесты/clippy/бенчи/примеры здоровы:** весь воркспейс зелёный (0 падений), clippy
  библиотечных крейтов чист, примеры ядра 13/13 выполняются до конца (perf-демо вне прогона),
  criterion-standing совпадает с PERF_CAMPAIGN_2026-06 (6 побед / 6 паритетов / 4 отставания
  vs Bevy 0.18), frag_world в норме (5 архетипов, extract-цикл 211µs).
- **Но найдено 13 подтверждённых 🔴-дефектов уровня UB/потери данных**, большинство достижимы
  из safe-кода: дубликат компонента в bundle → drop по null; выравнивание CommandArena (align>8
  = все glam-типы); stale-lease → двойная выдача Entity; `mem::zeroed` для не-ZST RelationKind;
  UAF шаблона и моста IsolatedWorld; UB из Lua через подделку `_meta`; зависание
  propagate_transforms на циклах ChildOf; потеря событий при отстающем читателе; гонка курсоров
  Listen‖Listen; старвация FixedUpdate-систем; возврат TD-37-футгана через пустой access;
  дыра access у `Ctx` в `system!`.
- **Системная тема:** мутабельность через `&self`/`&World` без `UnsafeCell`/borrow-модели —
  формальный UB по правилам Rust (Miri уронит) и реальные дыры API (`q.get(e)` дважды = два
  `&mut` на один компонент; `Query<(&mut T, &mut T)>` компилируется). Ядро — «крепкий
  internal-core, не-sound как публичная библиотека». Нужна стратегическая развилка (см. §8.В1).
- **«Потерянная перф-работа» закрыта расследованием** (§7): потеря задокументирована ещё
  2026-06-17; col-кэш переимплементирован и эмпирически отвергнут; **реально потерян и стоит
  восстановления только adaptive rayon-split `par_for_each`**; закоммиченный код не
  регрессировал (свежие числа = стендинг кампании).
- **Гигиена:** ноль TODO/println в либах — чисто; но ~90/126 файлов с кириллицей (≈6.3k строк;
  движок мигрирован, ядро нет), пласт мёртвого кода (SparseSet, row-split 5.7, assign_masks,
  QueryBuilder), 3 файла-мусора в корне репо.
- План — 7 волн (§9): soundness → корректность → panic-safety/формальный UB → громкость §0.2a
  → перф → API/архитектура → EN/тесты/доки.

---

## 1. Сводка находок

Идентификаторы: буква = зона аудита (A world/storage, B entity/commands/relations/template,
C query/parallel/transform, D scheduler/graph, E isolated/serialization/hot-reload/scripting,
F macros/events). Уверенность: ✓ = подтверждено доказательным рассуждением/сценарием по коду,
? = подозрение (что подтвердить — в разделе подсистемы).

### 1.1 🔴 Критичные (UB / потеря данных / зависание)

| ID | Проблема | Место | Категория | Impact | Ув. |
|----|----------|-------|-----------|--------|-----|
| A1 | Дубликат компонента в bundle (компонент в кортеже И во вложенном Bundle) → колонка-фантом `len=0,data=null` → drop по null при despawn (release), порча данных | world.rs:2865-2872 (нет dedup), 1634-1654; archetype.rs:407-427 | soundness | UB из safe-кода; существующий тест создаёт порченый архетип, но не деспавнит | ✓ |
| B1 | CommandArena выравнивание: база align 8, а T с align 16 (glam Quat/Vec4/Mat4 — любой `cmd.spawn((Transform,…))` движка) → misaligned write/read | commands.rs:52-54, 70-73 | soundness | латентный UB на всём Commands-пути движка | ✓ |
| B2 | Stale ReserveLease: Commands держит Arc старой аренды через flush → повторная выдача одного Entity (две живые entity с одним id). Планировщик спасается только НЕдокументированным `*cmds = Commands::new()` | entity.rs:119-131, 209-236; scheduler lib.rs:2441, 2829 | soundness/баг | коррупция мира при переиспользовании Commands (легальный паттерн руководства) | ✓ |
| B3 | `mem::zeroed::<R>()` в relation-командах при неэнфорснутом ZST: `RelationKind` не требует ZST → kind с `&'static str` = нулевая ссылка = UB | commands.rs:449-491 | soundness | UB из safe-кода | ✓ |
| B4 | `spawn_from_template`: raw ptr на Box в HashMap + `template.spawn(&mut World)` → UAF при перерегистрации шаблона из своего же spawn | world.rs:3111-3123 | soundness | UAF (низкая вероятность, тривиальный фикс) | ✓ |
| C1 | SubWorld::new/with_ranges не привязывают входные лайфтаймы к `'w` → `SubWorld<'static>` из временных ссылок, dangling из safe-кода | sub_world.rs:42-71 | soundness | UB из safe-кода | ✓ |
| C2 | Нет проверки самоконфликта формы: `Query<(&mut T, &mut T)>`, `(Read<T>, Write<T>)` компилируются → алиасные `&mut` в одном item | query.rs:1204+ (Query::new без валидации) | soundness | UB из safe-кода (Bevy паникует) | ✓ |
| C4 | propagate_transforms: циклы ChildOf = вечный подъём/DFS без visited (зависание); мульти-родитель (модель разрешает!) = два потока пишут одну строку GlobalTransform (torn write 64Б) | transform.rs:520-528, 634-681; relations.rs:92-109, 602-620 | soundness/баг | зависание кадра; data race из safe-кода | ✓ |
| E1 | Lua-скрипт вызывает UB через подделку `_meta` (arch/row/col из Lua-таблицы → unsafe запись без валидации): OOB, type confusion, запись в чужую entity | apex-scripting/iterators.rs:253-305 | soundness | дыра в песочнице скриптинга | ✓ |
| E2 | UAF моста: `*const CloneableBridge` внутрь resources + Action с `&mut World` может удалить/заменить ресурс под собой | apex-isolated/lib.rs:373-385 | soundness | UAF | ✓ |
| F1 | `Events::update()`: при любом отстающем читателе НОВЫЕ события теряются для ВСЕХ (layout `[new,old]` + сдвиг курсоров на +new → новые позади всех курсоров) | events.rs:237-290 | баг | потеря данных; lag-ветка не покрыта ни одним тестом | ✓ |
| F2 | Гонка курсоров: `EventReader::new`→`add_reader` мутирует `Events::cursors` через raw ptr; Listen+Listen НЕ конфликт → две системы-читателя в одном пар-уровне пушат в один Vec | system_param.rs:150-195; world.rs:2038-2046; scheduler:3401-3434 | soundness | data race | ✓ |
| D1 | FixedUpdate: каждая exec-стадия дренирует аккумулятор → системы 2-й+ exec-стадии (любой конфликт physics→collision) НЕ исполняются никогда; семантика A×N,B×N вместо (A;B)×N | scheduler lib.rs:2790-2798, 2941-2949; fixed.rs:76-88 | баг | тихо «мёртвые» системы у пользователя | ✓ |
| D2 | Возврат TD-37-футгана: система с пустым access (`par()`, ZST-замыкание) → `SystemArchetypes::All` → entity_count = весь мир → ASD дробит → тело×чанки (пример из СОБСТВЕННОГО rustdoc config.rs:11 умножается) | scheduler lib.rs:2524-2528, 2619-2687 | баг | умножение сайд-эффектов | ✓ |
| F3 | `system!`: параметр `Ctx` не вносит НИЧЕГО в access, а SystemContext даёт resource_mut/event_writer/query произвольного Q → планировщик параллелит с чем угодно → молчаливые гонки | system_macro.rs:289-300; world.rs:1993-2011 | soundness | data race через макро-API | ✓ |

### 1.2 🔴/🟡 Системные (формальный UB, стратегические)

| ID | Проблема | Место | Impact | Ув. |
|----|----------|-------|--------|-----|
| A2 | Мутация change/added-тиков через ptr из `&self` БЕЗ UnsafeCell (set_change_tick/stamp_range) — формальный UB (Stacked/Tree Borrows), Miri уронит | archetype.rs:93-97, 108-114, 484-488 + потребители | латентный мискомпил-риск, блокер Miri-гейта | ✓ |
| A3 | `Resources::get_raw_ptr`: `&T→*mut T`+запись — тот же класс (коммент про «паттерн UnsafeCell» неверен — UnsafeCell там нет) | resources.rs:84-91 | то же | ✓ |
| A4 | Safe API раздаёт алиасящиеся `&mut`: `world.query::<Write<T>>(&self)` дважды; `q.get(e)` дважды; `event_reader/writer(&self)`→`&mut Events`; sub_world resource_mut | world.rs:1563, 797-816; query.rs:1382-1392; sub_world.rs:137-170 | эксклюзивность держится на дисциплине планировщика, не выражена в типах | ✓ |
| A5 | `pub` поля `World::archetypes`, `Archetype::{columns,entities,…}` — safe-код снаружи ломает все инварианты хранилища | world.rs:191; archetype.rs:397-403 | UB одним `entities.pop()` | ✓ |
| D3 | ASD row-split материализует алиасящиеся `&mut SystemDescriptor` в конкурентных тасках («не читаем байты» не снимает UB по правилам языка); U4 SendPtr+IndexMut — Stacked Borrows | scheduler lib.rs:2558-2569, 2708-2731 | блокер Miri; переработать на UnsafeCell/raw | ✓ |
| C7 | `WorldQuery` — публичный unsealed трейт: safe `has_row_filter()` с ложью снаружи → `unwrap_unchecked` на None → UB. Фикс: `unsafe trait` | query.rs:30-123 | UB-контракт наружу | ✓ |

### 1.3 🟡 Важные (баги поведения, §0.2a, panic-safety)

| ID | Проблема | Место | Ув. |
|----|----------|-------|-----|
| A6 | Panic-safety spawn_many/spawn_bundles_bulk: паника `make_bundle(i)` → `entities.len>col.len` → чтение неинициализированной памяти дальнейшими запросами (при catch_unwind) | world.rs:944-961, 1069-1081 | ✓ |
| A7 | Паника в пользовательском хуке навсегда отключает ВСЕ хуки (`hook_dispatch_active` не снимается) + очередь растёт молча | world.rs:551-608 | ✓ |
| A8 | `swap_remove_and_drop`: паника в Drop компонента → double-drop | archetype.rs:224-241 | ✓ |
| A9 | `insert_raw` на мёртвой entity ТЕЧЁТ T (байты дропаются без drop_fn); insert/remove на мёртвой — молчаливый no-op | world.rs:1137-1140, 1196-1199, 1335-1338 | ✓ |
| A10 | `spawn_at`/`spawn_reserved` повторно на живую entity → осиротевшая строка-дубль в итерации (нет ни assert, ни ветки) + B: generation-mismatch/чужой мир → ghost-строка (set_location молча no-op) | world.rs:851-892; entity.rs:388-399 | ✓ |
| A11 | `Column::grow/reserve`: realloc без checked_mul (первая ветка проверена, соседняя нет — §0.2b) | archetype.rs:288, 326 | ✓ |
| A12 | `CachedQuery::len/is_empty` игнорируют match-фильтр/row_ranges/построчные фильтры — врут для SubWorld-суперсетов, Without и Changed | world.rs:2384-2397; query.rs:1545-1551 | ✓ |
| A13 | `World::get_mut` стампит тик безусловно (vs ленивый `Mut` на DerefMut) → ложные Changed | world.rs:1533-1535 | ✓ |
| B5 | Осиротевшие резервации текут навсегда (drop/clear Commands без apply не возвращает слоты) | entity.rs:218-239 | ✓ |
| B6 | Standalone Commands (PLACEHOLDER): `.insert()` молча дропает компонент, `with_children` молча распадается | commands.rs:313-330, 765-768, 868-877 | ✓ |
| B7 | Молчаливые no-op команд на мёртвых entity (Despawn игнорирует false; §0.2a) | commands.rs:679-681; world.rs:1135-1140 | ✓ |
| B8 | `insert_raw`: нет валидации `data.len()` vs item_size → OOB-read из safe API; ZST-tick не стампится | world.rs:689-697, 1189-1238 | ✓ |
| B9 | ChildOf не эксклюзивен: `set_parent` ДОБАВЛЯЕТ второго родителя; self-relation разрешён (связано с C4) | commands.rs:786-791; relations.rs:590-620 | ✓ |
| B10 | Template-слой: `spawn_template("опечатка")` молча None; ошибка serde параметра молча теряет override | commands.rs:682-684; template.rs:146-148 | ✓ |
| C5 | Reparent не диртит трансформы: `add_relation(child, ChildOf, p2)` без мутации LocalTransform → GlobalTransform stale навсегда | transform.rs:472-498 | ? (проверить, компенсирует ли редактор движка) |
| C6 | Зоопарк query-API: Query/CachedQuery/QueryState/DenseQuery/QueryBuilder(мёртв); plain-fn системы НЕ используют QueryState — пересборка state на КАЖДЫЙ вызов системы | query.rs:1220-1264, 1779-1833 | ✓ |
| D4 | Протухание Filtered-индексов внутри кадра после sequential-стадий (recompute только в ASD-ветке) + run_sequential: один SubWorld на весь прогон; thread_commands OOB из rayon-воркера | scheduler lib.rs:2827-2910, 2393-2394; world.rs:1968-1970 | ✓ |
| D5 | WriteWrite + явный обратный `before()` = ложный CircularDependency (подавление explicit-порядком только для Bidirectional-ветки) | scheduler lib.rs:2246-2276 | ✓ |
| D6 | Change-окно стадии двигается при полностью пропущенной run_if-стадии → потеря Changed за период паузы | scheduler lib.rs:2416, 2798 | ✓ |
| D7 | `on_enter(initial)` не срабатывает для Update+ систем (вопреки rustdoc); двойной `init_state` молча ломает переходы | states.rs:66-91 | ✓ |
| D8 | Недетерминизм: порядок Custom-стадий = итерация FxHashMap (wasm32 иной); Commands per-thread → порядок apply/Entity ID варьирует между запусками (противоречит позиционированию independent()=replay) | scheduler lib.rs:1758, 1799, 2917-2919 | ✓ |
| D9 | Тройной копипаст исполнителя стадии (~120 строк; поведение УЖЕ разъехалось = D4) | scheduler lib.rs:2407-2451, 2799-2840, 2870-2911 | ✓ |
| F4 | EventReader = свежий курсор с позиции 0 на каждый запуск: FixedUpdate-катчап читает дубли; rustdoc `Removed<T>` «без дублей и пропусков» неверен для системного пути | system_param.rs:150 | ✓ |
| F5 | `EventIterator::Drop` создаёт `&mut Events` при живых `&T` наружу — кандидат UB (нужен Miri) | events.rs:556-583, 635-643 | ? |
| F6 | Два query-параметра `system!` молча биндятся к ОДНОМУ объединённому join-запросу | system_macro.rs:325, 469, 513, 653 | ✓ |
| F7 | derive без generics (все 3); Scriptable multi-field tuple = НЕкомпилирующийся код (мёртвая ветка с рождения); C-enum с явными дискриминантами ломает roundtrip | macros lib.rs:117, 182, 457-494, 581-600 | ✓ |
| E3 | `Box::leak` на КАЖДЫЙ write_resource/emit_event из Lua — линейная утечка | lua_api.rs:178, 190 | ✓ |
| E4 | `reapply_asset` схлопывает N инстансов префаба в 1, теряет parent/overrides | prefab_plugin.rs:249-298 | ✓ |
| E5 | Цикл префабов Ref→Ref = stack overflow | prefab.rs:166-214 | ✓ |
| E6 | Snapshot: НЕТ ремапа Entity-ссылок внутри компонентов (нет MapEntities-аналога) — ключ к статусу «snapshot=дифференциатор» | serializer.rs (системно) | ✓ |
| E7 | Снапшот не включает ресурсы/события (rustdoc обещает «всё»); migrate() НЕ вызывается на restore-пути (версионирование распылено) | snapshot.rs:59-63, 20-44; serializer.rs:530-558 | ✓ |
| E8 | restore: тип зарегистрирован, но без serde-fns → тихий continue (дроп данных снапшота); Lua-query незарег. типа → молча 0; незарег. Without молча отброшен | serializer.rs:259-262; scripting/iterators.rs:125-142 | ✓ |
| E9 | Debounce FileWatcher — фикция (poll_interval не действует на RecommendedWatcher/Windows); ошибка первичной загрузки молча отключает reload навсегда; неатомарная запись сейва | watcher.rs:32-53; plugin.rs:157-181; serializer.rs:512-523 | ✓ |
| E10 | despawn из Lua по голому index без generation → чужая entity; auto_commit теряет последнюю entity при break; Lua chunk перевыполняется каждый кадр | lua_api.rs:128-143; iterators.rs:320-331; script_engine.rs:404-407 | ✓ |
| E11 | apply_diff_to_snapshot: переиндексация added_entities рвёт added_relations/components | serializer.rs:469-489 | ✓ |
| E12 | `unsafe impl Sync for IsolatedWorld` с ложным обоснованием; unbounded-каналы моста без backpressure/warn; молчаливый дроп события при ошибке bincode | isolated/lib.rs:186-190, 61-62, 117-120 | ✓ |
| D10 | SystemBuilder — сырой `*mut Scheduler` без лайфтайма (pub-тип) | scheduler lib.rs:541-544 | ✓ |
| C8 | assign_masks/ComponentMask/conflicts_with_fast — мёртвый pub-API с лживым rustdoc (не вызывается нигде); + archetype_indices_for_conflict_detection мертва | access.rs:11-74, 247-280; scheduler lib.rs:1965-2000 | ✓ |

### 1.4 🟢 Мелочи (сводно; детали в разделах подсистем)

Storage/world: молчаливый tick-skip при row вне диапазона; SparseSet — мёртвый код с багом
iter_mut (крадёт dense) и O(n) remove; Resources двойная Box-индирекция; ComponentSerdeError
без `impl Error`; by_id HashMap→Vec; spawn_batch двойная буферизация + устаревший rustdoc;
QueryCache RwLock `.unwrap()` (poison); крейт-wide `allow(missing_safety_doc)`;
`make_bundle(0)` вызывается дважды (probe); filter_map-hardening col_indices;
`MainWorld: unsafe impl Send+Sync` — проверить необходимость.
Commands/entity: high-water u32 без стража; panic-safety apply (утечка арены); группировка
по адресу fn-указателя (ICF-хрупкость → TypeId); двойное копирование бандлов bulk-пути;
`*cmds = Commands::new()` в планировщике теряет арену/capacity; TargetIndex::remove O(N)
(осознанный компромисс — зафиксировать); TemplateParams тяжёлые.
Query: лишний unsafe `&*archetypes.as_ptr().add(i)` ×4; линейный row_range-скан; вечный
re-fill_ids при незарег. Maybe; Single validate→fetch двойное исполнение; static_assert на
Component: Send+Sync.
Scheduler: pipeline.rs:133 голый unwrap; `compile().expect` в run(); мёртвый row-split 5.7
(prepare_sub_worlds работает ВПУСТУЮ каждый рост мира); 13 `allow(dead_code)`; RunUntil/
EveryNFrames считают оценки, не кадры; populate_type_names ранний выход; диагностика
"system_N"; паника системы в пар-уровне не документирована (Startup повторится).
Events: EventCursor(pub u32); двойной remove_reader → дубль free_list; clear() слоты-сироты;
flush_all дубль; doc-ложь «не Sync»; DelayedQueue wrapping_add.
Serde/прочее: type_name String на инстанс (string-table v2); O(R²) diff; kind_name "<unknown>"
молча; UnknownFormat-вариант; кеш префабов сироты при переименовании; prefab spawn O(k²)
moves + HashMap-недетерминизм; EntityTemplate::spawn паникует expect.
Гигиена репо: results.txt (UTF-16 дамп) / perf.txt / apex-benc.txt закоммичены в корень;
кириллица ~90/126 файлов ≈6.3k строк; TODO/println в либах — НОЛЬ (чисто).

---

## 2. Хранилище: World / Archetype / Column / Resources

**Что есть.** Классический archetype-SoA: append-only `Vec<Archetype>`, Column = raw-буфер +
параллельные Vec тиков (change+added), идентичность архетипа — сортированный `ArchetypeKey` с
zero-copy lookup, переходы по add/remove-edges, swap_remove с релокацией вытесненной entity.
Change-detection двухтиковая с wrapping-сравнением и клампом MAX_CHANGE_AGE. Хуки — отложенная
очередь с re-entrancy-гвардом; required components поверх неё. Многие классические грабли уже
закрыты с регресс-тестами (отравление QueryCache, тики при swap_remove, col_indices
decl-order, ABA generation, tick-wrap).

**Что не так.** (1) A1 — единственный найденный в хранилище сценарий UB, достижимый из
обычного пользовательского кода. (2) Системно: тики и ресурсы мутируются через указатели,
выведенные из `&` (A2/A3) — работает, но формальный UB и блокер Miri. (3) Panic-safety
структурных путей слабая (A6/A7/A8). (4) Молчаливые no-op/утечки на мёртвых entity (A9/A10).

**Решения.**
- **A1 (S):** после сортировки ids в `spawn_at`/`spawn_many_inner`/`spawn_bundles_bulk` —
  `ids.dedup()`; при обнаружении дубликата `panic!("Bundle contains duplicate component <name>")`
  (семантика Bevy; «громко» по §0.2a, «кто выигрывает» не определяем). Плюс
  `debug_assert!(component_ids.windows(2).all(|w| w[0]!=w[1]))` в `Archetype::new`.
  Регресс-тест: spawn с дублем → паника с диагностикой; НЕ-дубли (тест
  `bundle_mixed_tuple_of_components_and_bundles`) — работают как раньше.
- **A2 (M):** `change_ticks/added_ticks: Vec<TickCell>` где
  `#[repr(transparent)] struct TickCell(UnsafeCell<Tick>)` + `unsafe impl Sync`. Сигнатуры
  `set_change_tick(&self)`/`stamp_range(&self)` не меняются — меняется законность записи.
  Альтернатива: тики в той же raw-аллокации, что данные (больше работы, выигрыш локальности —
  отложить до packed/SoA-кампании §8.В2).
- **A3 (S/M):** `FxHashMap<TypeId, UnsafeCell<Box<dyn Any + Send + Sync>>>` (и убрать двойную
  Box-индирекцию через трейт — она бесполезна).
- **A4/A5 — стратегическая развилка §8.В1** (borrow-модель). До неё — минимум (S): rustdoc-
  контракт на `World::query`/`event_reader`/`resource_mut` («write-формы из `&World` требуют
  внешней гарантии эксклюзивности») + `pub(crate)` на поля `World::archetypes` и
  `Archetype::*` (потребители движка — через существующие accessors; объём M).
- **A6 (M):** drop-guard в spawn_many/bulk (struct с Drop, обрезающий `arch.entities` до
  фактически записанных строк при unwind) — паттерн BundleSpawner Bevy.
- **A7 (S):** RAII-guard на `hook_dispatch_active` + `log::error` о недоставленных хуках.
- **A8 (S):** паттерн Vec::swap_remove — `ptr::read` в локал → копировать last → уменьшить
  len/тики → дропнуть локал последним.
- **A9 (S):** `insert_raw` на мёртвой — прогнать `drop_fn` + warn; `insert/remove` — warn
  (throttled) или возврат bool (унифицировать с remove).
- **A10 (S):** checked-`set_location` (bool) + в `spawn_at` debug_assert «нет локации» +
  громкая ветка в release; `EntityReserver` хранит world_id + debug_assert в apply.
- **A11 (S):** `checked_mul` + общий приватный `realloc_to(new_cap)` вместо двух копий.
- **A12 (S):** len/is_empty honor row_ranges + match_verified; для построчных фильтров —
  переименовать в честную семантику (`len_upper_bound`) или считать iter().count().
- **A13 (M):** `get_mut` возвращает `Mut<T>` (1:1 Bevy, ленивый стамп) — сайты движка
  переживут через Deref; свип call-sites обязателен.
- **SparseSet (S):** удалить целиком (мёртвый код с багом iter_mut) — держать полу-контейнер
  в pub API запрещает §0.2b. РЕШЕНО (§10.3): удалить; sparse-storage, если понадобится, —
  осознанным дизайном с тестами, не реанимацией.

**Гейт:** Drop-счётчик-тесты («ровно N дропов» на insert-поверх/despawn/move/spawn_many),
catch_unwind-тесты паник (hook/make_bundle/Drop), Miri-smoke зелёный на spawn/insert/query/
despawn, полный сьют + goldens движка байт-в-байт.

## 3. Entity-аллокатор / Commands / Relations / Template

**Что есть.** Аллокатор — generational-index + lock-free lease-резервация (дизайн продуманнее
Bevy: переиспользование слотов в reserve); W3-3 ретирование на gen==MAX (ABA исключён); live-
счётчик O(1). Commands — typed-enum ≤48Б (compile-страж) + bump-арена payload'ов, группировка
insert-бёрстов и spawn-бёрстов (bulk), EntityCommands/with_children 1:1 Bevy, строгий FIFO.
Relations — пара вне идентичности архетипа, SubjectIndex+TargetIndex, add_relation без
archetype move, каскад итеративным стеком (циклы/self-relation в каскаде НЕ зацикливаются —
проверено), generation-честность с тестами.

**Что не так.** Три 🔴 (B1 арена-align, B2 stale-lease, B3 zeroed-ZST) + UAF шаблона (B4);
PLACEHOLDER-семантика standalone Commands теряет данные молча (B6); ChildOf неэксклюзивен —
источник и UX-бага (два родителя), и 🔴 C4 в propagate.

**Решения.**
- **B1 (S-M):** арена трекает `max_align`; `alloc<T>` при `align_of::<T>() > max_align` —
  реаллокация с новым Layout (offsets валидны: каждый кратен своему align). Минимум на первый
  коммит: стартовый align 16 + `const`-ассерт `align_of::<T>() <= 16` с внятной ошибкой.
  Тест: spawn glam-типов (align 16) через Commands под Miri.
- **B2 (M):** единая ячейка аренды `Arc<ArcSwap<ReserveLease>>` (или RwLock), общая для
  аллокатора и всех EntityReserver — flush публикует новую аренду атомарно, stale невозможен
  по построению. ВМЕСТЕ с этим: планировщик переходит с `*cmds = Commands::new()` на
  `cmds.clear()` с сохранением арены/capacity (перф-бонус) — сейчас именно пересоздание
  случайно маскирует B2. Тест: переиспользуемый Commands + несколько apply при despawn-чёрне,
  ассерт уникальности id.
- **B3 (S):** `const { assert!(size_of::<R>() == 0) }` в трёх relation-командах (значение
  kind не читается) либо баунд `R: Default` + `R::default()`.
- **B4 (S):** `templates: HashMap<String, Arc<dyn EntityTemplate>>`; `get_arc().clone()` —
  заём отпущен до spawn.
- **B5 (S→M):** warn при drop/clear Commands с непотреблёнными резервациями; честный возврат
  (bitmap потребления в lease) — вторым шагом при появлении кейса.
- **B6 (S):** паника в EntityCommands-методах при PLACEHOLDER («standalone Commands не
  поддерживает chaining — привяжите reserver») — дешевле и честнее remap'а.
- **B7/B10 (S):** warn-волна §0.2a (см. волну 4).
- **B8 (S):** `assert_eq!(data.len(), info.size)` в insert_raw + стамп тика для ZST.
- **B9 + C4 (M, один заход):** `RelationKind::EXCLUSIVE: bool` (ChildOf=true) — add_relation
  заменяет существующую пару вида (O(1) через kind_mask); reject self-relation с warn;
  анти-цикл guard для каскадных/эксклюзивных видов (подъём с лимитом; цикл → warn + отказ)
  И страховочный visited-IndexStamp в propagate (переиспользовать scratch) + warn при
  повторном визите; предохранитель глубины в seed-подъёме. Тесты: цикл A→B→A (не виснет,
  warn), второй set_parent заменяет первого, despawn самопетли.
- **C5 — РЕШЕНО анализом 2026-07-03: документировать контракт, БЕЗ скрытого хука.** Проверка
  движка: команда редактора `Reparent` (apex-editor/src/commands/reparent.rs) УЖЕ корректно
  компенсирует — пересчитывает LocalTransform для сохранения мировой позиции (это диртит его →
  propagate отрабатывает). Слепой core on_add-хук был бы ХУЖЕ: он не знает трансформ нового
  родителя, поэтому мог бы лишь «тупо диртить», навязывая семантику ДРЕЙФА
  (`new_parent · old_local`) ВСЕМ вызывающим вместо их выбора preserve-world vs keep-local; к
  тому же диртил бы каждый ChildOf-add на спавне иерархий (лишний оверхед). Правильный
  golden-path: rustdoc `add_relation` явно проговаривает, что reparent сущности с трансформом
  НЕ пересчитывает LocalTransform автоматически — вызывающий решает (мутировать local для
  preserve-world, либо оставить как есть). §0.2a-громкость через документацию.

**Гейт:** зеркальный decl≠id регресс-тест для `spawn_bundles_bulk` (сейчас есть только для
spawn_many — логика продублирована, тест обязан быть продублирован); Miri на арену; тесты B2;
frag_world/criterion без регресса (арена и lease на горячем пути).

## 4. Query-подсистема / параллелизм / transform

**Что есть.** `WorldQuery` (state = raw-указатели per-archetype) + 4 фасада (Query, CachedQuery
с инкрементальным глобальным кэшем, per-system QueryState, DenseQuery) + рудиментарный
QueryBuilder. Горячие пути продуманы: ленивая entity, archetype-level fast-path
`has_row_filter` (контракт согласован по всем in-crate формам — проверено), инкрементальные
кэши без инвалидаций (append-only модель), match_verified. Параллелизм — предвычисленные
чанки + rayon; дизъюнктность соблюдена, state re-fetch на воркере. propagate_transforms —
dirty-корни + widen-then-descend + параллельная прямая запись (алгоритм соответствует памяти).

**Что не так.** C1/C2 — прямые safe-UB дыры; C4 — циклы/мульти-родитель (см. §3); C6 —
главный структурный перф/DX-долг: plain-fn системы пересобирают state запроса на каждый вызов,
а «правильный» QueryState живёт отдельным типом; adaptive rayon-split par_for_each потерян
(§7).

**Решения.**
- **C1 (S):** `pub fn new(world: &'w World, indices: &'w [usize]) -> Self` — привязать
  лайфтаймы (raw-указатели внутри остаются для Send/Sync); with_ranges — аналогично либо
  `unsafe fn`.
- **C2 → перенесена в волну 3, co-located с В1(б)** (решение при реализации 2026-07-03):
  полная детекция требует различать роли по позициям формы, но `AccessDescriptor::merge`
  дедуплицирует writes ⇒ write-write (`Query<(&mut T, &mut T)>`) в слитом дескрипторе невидим.
  Компайл-тайм-проверка только write-read — полумера (§0.2b) и потребовала бы проброса
  `Q: WorldQuerySystemAccess` через все конструкторы Query (широкий риск). Runtime
  borrow-флаги per-ComponentId (В1(б), волна 3) ловят И write-read, И write-write из ЛЮБОГО
  safe-пути (queries/get_mut) единообразно — это и есть полное решение.
- **C7 (S):** `pub unsafe trait WorldQuery` — согласованность has_row_filter/fetch_item
  становится частью unsafe-контракта. + макро-тест-переборщик «для каждой in-crate формы:
  has_row_filter()==false ⇒ fetch_item везде Some».
- **A12/A13, наход. 11 (лишний unsafe ×4), Single, row_range-скан, re-fill_ids** — россыпь
  S-фиксов в волне 4.
- **C6 (L, поэтапно — §8.В3):** единый пользовательский `Query<'w,'s>` поверх per-system
  QueryState, кэшируемого планировщиком в слоте системы (Bevy-модель); CachedQuery — во
  внутренности; DenseQuery — методами (`iter_chunks`); QueryBuilder — развилка §10.4
  (дорастить до dynamic query для редактора/скриптинга ИЛИ удалить). Это одновременно главный
  перф-выигрыш горячего пути систем (устраняет пересборку state на вызов) и главная DX-чистка.

**Гейт:** par_for_each получает ПРЯМЫЕ тесты (par≡seq на Write, par+Changed, par+row_ranges) —
сейчас их НОЛЬ в apex-core; Miri на query/dense/transform-тесты; criterion parity-гард.

## 5. Scheduler / graph

**Что есть.** Инкрементальный граф конфликтов → уровни Кана → exec-стадии по label +
apply_deferred → hybrid-исполнение с ASD row-чанкованием чистых систем (TD-37 гейты) +
per-stage change-окна (TD-52, ключ по exec-index — подтверждено) + independent() с
детерминированной сериализацией (подтверждено). Графовые алгоритмы корректны и
детерминированы.

**Что не так.** D1 (FixedUpdate-старвация — «тихо ломает прод»), D2 (возврат TD-37 через
пустой access), D4-D7 (корректность окон/состояний/индексов), D3 (формальный UB ASD-указателей),
D8 (недетерминизм против собственного позиционирования), D9 (тройной копипаст, уже давший
расхождения D4), мёртвая машинерия (row-split 5.7 работает впустую), per-frame аллокации
(D-Н15; ровно то, что PERF_CAMPAIGN §3.1B предлагала пулить).

**Решения.**
- **D1 (M):** дренаж аккумулятора ОДИН раз на кадр перед первой FixedUpdate-стадией; внешний
  шаговый цикл `for step in 0..steps { for stage in fixed_stages {…} }` — семантика (A;B)×N
  как Bevy. Тест: две конфликтующие FixedUpdate-системы (сегодня упадёт).
- **D2 (S+M):** системы с пустым компонентным access / `SystemArchetypes::All` → безусловно
  single-task (им нечего дробить по строкам); плюс громкий контракт: debug_assert/warn при
  `ctx.commands()`/`ctx.query` из системы, чей access этого не декларирует (связка с F3).
- **F3 (S, минимум):** `Ctx` в system! ⇒ `NEEDS_WHOLE_WORLD` + консервативный full-access.
  Целево (волна 6): убрать resource_mut/event_writer/произвольный query из публичного
  SystemContext (доступ только через декларированные SystemParam).
- **D9+D4 (M, одна связка):** единый `run_stage_sequentially()` вместо трёх копий + recompute
  архетип-индексов в конце КАЖДОЙ ветки стадии; SubWorld per-stage в run_sequential;
  `commands()` — кламп/инвариант thread_idx.
- **D5 (S):** для симметричных конфликтов сперва смотреть explicit_orderings (в любом
  направлении), ориентировать ребро по нему.
- **D6 (M):** не двигать `stage_last_run[idx]`, если ни одна система стадии не исполнилась.
  Полное решение — per-system last_run (Bevy-паритет) — оценить в волне 6.
- **D7 (S):** skip-флаг первого прогона в apply_state_transition; guard двойного init_state
  (warn + return).
- **D3 (M):** ASD-таски — без материализации `&mut SystemDescriptor`: UnsafeCell-обёртка/raw-
  вызов; SendPtr-цикл — split_at_mut или указатели без повторного IndexMut. Гейт — Miri.
- **D8 (M, если replay всерьёз — §10.7):** сортировка Custom-стадий по имени; команды
  per-SYSTEM (не per-thread), применение в порядке систем стадии.
- **D10 (S):** `SystemBuilder<'a> { scheduler: &'a mut Scheduler }`.
- **Мёртвое (S):** удалить prepare_sub_worlds/make_sub_world/storage/sub_worlds_dirty
  (row-split 5.7 не работает и жрёт время на каждом росте мира) — либо решение §10.5 довести;
  удалить/подключить archetype_indices_for_conflict_detection и assign_masks (C8); зачистить
  13 `allow(dead_code)`; pipeline.rs unwrap → ошибки.
- **Перф (M):** кэш стадийных метаданных в плане (не глубокая копия каждый run), пул
  sys_infos/tasks/skipped, `Commands::clear()` (см. B2), разделяемый all_indices. Ожидание:
  закрыть часть разрыва schedule 42.1 vs 40.8 (сегодняшний прогон — уже почти паритет).
- **Декомпозиция (M, волна 7):** lib.rs 5897 строк → registration.rs / compile.rs /
  executor.rs / debug.rs + вынос inline-тестов (~2400 строк) в tests/.

**Гейт:** новые тесты D1/D2/D5/D6/D7 + Miri scheduler (после D3) + criterion schedule не хуже.

## 6. Events / macros / serialization / isolated / hot-reload / scripting

**Events.** Архитектура зрелая (double-buffer, курсоры O(1) lagging, RAII-гварды, DelayedQueue),
НО центральный механизм «отстающий читатель» сломан (F1) и не покрыт ни одним тестом, а
реестр курсоров гоняется через raw ptr без синхронизации (F2).
**Решение (M, одна переработка):** (1) F1 — layout `[old_remainder…, new…]` без сдвига
курсоров (или сквозной счётчик как Bevy); (2) F2+F4 — курсор-per-system: персистентный
EventCursor в слоте системы у планировщика, `Events` на пути чтения только читается (Bevy-
модель state-in-system). Это чинит гонку, дубли FixedUpdate-катчапа и делает rustdoc-обещание
`Removed<T>` истинным. Мелочи E5-пакетом (приватный EventCursor, guard двойного remove_reader,
doc-фиксы). Гейт: тесты lag-ветки (old+new, порядок, caught-up при чужом lag), Miri events
(F5), стресс send_sync из потоков.

**Macros.** derive-трио аккуратное, но без generics (F7); Scriptable содержит мёртвую
некомпилирующуюся ветку и enum-рассинхрон; system! — гигиеничен кроме `apex_core::Commands`
(→`$crate`), M2-футгана двух query и F3 (Ctx). **Решения (S каждый):** compile_error guard на
второй query-параметр; `$crate::`; `format_ident!("f{}",i)` для tuple-Scriptable + тест;
`#ident::#variant as i64` для enum; generics — `split_for_impl` + lazy-регистрация (M);
trybuild ui-тесты на compile_error-тексты.

**Serialization** — лучшая подсистема зоны, свежие коммиты качественные. Дотянуть до
«образцового дифференциатора»: E6 MapEntities-аналог (`map_entities_fn` в ComponentSerdeFns +
автопрогон после шага 1 restore — карта уже есть; M/L), E7 ресурсы в снапшоте (opt-in
`register_resource_serde`, формат v2 со string-table type_name; M) + свести версионирование к
одному механизму read→migrate→restore (сейчас migrate() мёртв на пути загрузки), E8/E11 —
громкость и remap диффа, атомарная запись tmp+rename (S).

**IsolatedWorld** — прототип, не дифференциатор: E2 UAF (фикс: Clone-bridge через Arc-каналы,
unsafe исчезает — S), ложный Sync (S), нет Entity-ремаппинга между мирами, нет НИ ОДНОГО
кросс-поточного теста (единственный смысл крейта), мёртвые ассерты в существующих тестах.
Дотягивание до дифференциатора — отдельный заход волны 6: ремаппинг/протокол обмена + тесты
std::thread. Развилка приоритета — §10.6.

**Hot-reload:** E4 (per-instance контекст reapply — M), E9-пакет (честный debounce в poll(),
регистрация loader'а независимо от первичной ошибки, tmp+rename — S/M), тесты watcher/plugin
с нуля.

**Scripting — самое слабое звено ядра** (ноль тестов, максимум unsafe): E1 (валидация _meta:
ре-резолв col_idx + bounds + entity/generation-check, либо непрозрачный userdata-токен — M),
E3 leak (интерн — S), E10-пакет (64-битный id с generation в Lua; flush pending на break;
chunk исполнять один раз при load — S/M), E8-громкость. Плюс тест-кампания с нуля (round-trip
query→commit, forged _meta отклоняется, deferred spawn/despawn, ошибка Lua, hot-reload,
sandbox-изоляция). Развилка «вкладываться vs заморозить» — §10.8.

---

## 7. Перф-расследование: «потерянная работа» и текущий стендинг

**Хронология потери (по git + PERF_CAMPAIGN_2026-06.md §3.1A, подтверждено этим аудитом):**
сессия 2026-06-17 (IS_ARCHETYPAL, arch_cols/fetch_state_cached, par_for_each→rayon-split,
heavy_compute-редизайн, «закрытия» fragmented/or_iter) велась в незакоммиченном дереве и
потеряна безвозвратно (ни коммита, ни stash, ни dangling — проверено тогда же). Закоммиченный
пласт ЖИВ: `87b6e2a` has_row_filter/fetch_item_unchecked fast-path, `de322f4` enum-shrink ≤48Б,
match_verified, lazy-entity, despawn_recursive O(n)-фикс, col_indices UB-фикс.

**Статус каждой потерянной единицы:**
- `IS_ARCHETYPAL` — **не восстанавливать**: роль закрыта живым has_row_filter fast-path
  (это и есть archetype-level filter).
- `arch_cols` (кэш индексов колонок) — **не восстанавливать**: был честно переимплементирован
  2026-06-17 и эмпирически отвергнут (wash: индексация кэша ≈ стоимость 2-элементного скана;
  замеры дрейф-доминированы). Урок зафиксирован в PERF_CAMPAIGN §3.1A: «не делать наивный кэш
  повторно». Структурный путь — packed/SoA (§8.В2).
- **`par_for_each` → adaptive rayon-split — ЕДИНСТВЕННОЕ, что реально стоит восстановить.**
  Подтверждено: в коде живёт фикс-чанкинг `compute_par_chunks` (par_utils.rs:13,
  query.rs:1504/1517, world.rs:2339/2357) — гранулярность заморожена до rayon. Потерянный
  вариант (legion-стиль `rayon::iter::split` c work-stealing) по записям давал 660µs vs bevy
  707 на heavy_compute и был архитектурно правильным фундаментом. Восстанавливать
  ЭМПИРИЧЕСКИ (не по памяти): реализовать split-producer заново → A/B на heavy_compute/
  wide_iter в одном прогоне → лендить только при воспроизводимом ≥нейтральном результате.
- heavy_compute-редизайн бенч-тел — уже не нужен (текущее тело стабильно, см. числа ниже).
- **Бимодальность par_for_each** (good ~660µs / bad ~3ms) — расследование 2026-06-17
  исключило 8 гипотез, корень сужен до per-element data-path ECS-query, НЕ найден (нужен
  сэмплирующий/HW-профайлер, на Windows-CLI недоступен). В сегодняшнем прогоне heavy_compute
  стабилен (567µs, без выбросов ×4) — возможно, бимодальность была связана с исправленным
  col_indices-UB. Держать под наблюдением; отдельно не атаковать без появления симптома.

**Свежий 3-way стендинг (этот аудит, 2026-07-03, один процесс — ratio дрейф-иммунны):**

| Бенч | apex | bevy 0.18 | legion 0.4 | Вердикт |
|------|:----:|:---------:|:----------:|---------|
| simple_insert | 324 µs | **307** | 192 | 🟡 −5% |
| simple_iter | 8.81 / dense **6.41** | 8.82 | 5.89 | паритет |
| fragmented_iter | 182 ns | **142** | 176 | 🔴 ×1.28 (бьём legion) |
| schedule | 42.1 µs | 40.8 | **30.1** | ≈паритет (был −8%) |
| heavy_compute | 567 µs | 551 | **436** | паритет |
| add_remove | **530 µs** | 897 | 2914 | 🟢 ×1.7 |
| commands_spawn | **447 µs** | 492 | — | 🟢 |
| commands_insert | 539 µs | **486** | — | 🟡 −10% |
| despawn | **244 µs** | 291 | 504 | 🟢 |
| despawn_recursive | **23.5 µs** | 53.0 | — | 🟢 ×2.25 |
| get_component | 37.3 µs | 36.3 | 51.5 | паритет |
| changed_iter | **7.26 µs** | 7.31 | — | паритет+ |
| events | **13.9 µs** | 22.4 | — | 🟢 ×1.6 |
| relations | 638 µs | 632 | — | паритет |
| wide_iter | 3.63 µs | 3.55 | 2.22 | паритет |
| propagate | 322 µs | — | — | apex-страж, норма |

Совпадает со стендингом кампании — **регресса от потери нет**; отставания те же и прежней
природы (fragmented — диффузный prologue, structural путь = packed/SoA; commands_insert —
archetype-move bound, bulk-перенос уже отвергнут замером; simple_insert — цена change-ticks).
frag_world-страж: 5 архетипов, extract-цикл 211µs — норма.

**План возврата (волна 5):** (1) восстановить split-par_for_each по процедуре выше;
(2) пулинг per-frame буферов планировщика (D-Н15 — ровно PERF_CAMPAIGN §3.1B); (3) ленивая
entity в par-путях (сейчас только в seq); (4) B-Н16 bulk-спавн без двойного копирования.
Каждый пункт — отдельный A/B-замер в одном прогоне; правило кампании: не лендить
неподтверждённую сложность.

---

## 8. Стратегические развилки (волна 6, каждая — отдельное решение)

**В1. Borrow-модель публичного API (A4/A5, C-1).** Сейчас эксклюзивность write-доступа — чистая
дисциплина планировщика; safe-код может получить два `&mut` на компонент. Три уровня:
(а) **S** — честные rustdoc-контракты + `pub(crate)` поля (делаем безусловно, волна 1/4);
(б) **M** — runtime borrow-флаги per-ComponentId (атомарные счётчики, debug-режим,
shipyard-стиль) — ловит нарушение в тестах/дев-сборках, не ломает API;
(в) **L** — Bevy-модель: `UnsafeWorldCell`, конструкторы write-запросов из `&mut World`,
unsafe-эскейп для планировщика, `get_mut/iter_mut` через `&mut self`. Ломает API движка —
объём сравним с adoption-проходом. Рекомендация: (а)+(б) сейчас; (в) — совместить с В3, ибо
оба ломают одни и те же сигнатуры (один migration-проход движка, не два).

**В2. Packed/SoA storage (legion-стиль, один блок на архетип).** Единственный структурный
ответ на fragmented_iter (×1.28) и кандидат-фикс исторической бимодальности. Большой рефактор
Column/Archetype; A2 (тики в той же аллокации) — естественная часть. Делать ТОЛЬКО при
подтверждённом ROI на тихой машине (урок arch_cols); сейчас — не блокер (микро-шейп 26×20
нерепрезентативен, реальные нагрузки в паритете).

**В3. Консолидация query-зоопарка (C6).** Единый `Query<'w,'s>` поверх per-system QueryState
в слоте системы; главный горячий выигрыш plain-fn пути. Связана с В1(в) — решать вместе.

**В4. Snapshot/IsolatedWorld до статуса дифференциаторов.** MapEntities (E6) + ресурсы (E7) +
version-путь; IsolatedWorld: Entity-ремаппинг, bounded-каналы, кросс-поточные тесты. Это
прямое требование анти-mimicry §0.9: наши козыри обязаны быть образцовыми, а не прототипами.

---

## 9. План работ волнами

Нумерация НЕ означает «строго друг за другом» — волны 1-2 можно вести параллельно по разным
крейтам; внутри волны порядок = приоритет. Каждая волна — один или несколько коммитов ядра;
пуш apex-ecs ДО движка; после КАЖДОЙ волны — гейт.

**Волна 0 ✅ — инфраструктура гейтов** (выполнено `138f0c1`; Miri-smoke как обязательный гейт
отложен до волны 3 из-за блокера linkme↔Miri, см. Журнал волн). Мусор удалён, план в репо,
Miri установлен.

**Волна 1 ✅ — SOUNDNESS: достижимый UB из safe-кода (P0; S/M-фиксы).**
A1 dup-bundle → panic+dedup · B1 арена-align · B3 zeroed-ZST assert · B2 stale-lease
(+`cmds.clear()` в планировщике) · B4 template Arc · C1 SubWorld лайфтаймы · B8 insert_raw
size-assert · E1(Lua _meta валидация) · E2 (Clone-bridge) · D10 SystemBuilder лайфтайм ·
C7 unsafe trait WorldQuery.
Зависимости: B2 вместе с B-Н15. **C2 перенесена в волну 3** (co-located с В1(б) runtime
borrow-чекером — там полная детекция write-write+write-read, см. §4).
*Гейт: новые регресс-тесты на каждый пункт (вкл. Miri на арену/dup-bundle), полный сьют,
clippy net-neutral, criterion+frag_world без регресса, goldens движка байт-идентичны.*

**Волна 2 ✅ — КОРРЕКТНОСТЬ поведения (P0/P1).**
D1 FixedUpdate-старвация · D2+F3 пустой access/Ctx → single-task+full-access · F1 lag-ветка
Events · F2+F4 курсор-per-system · B9+C4+C5 ChildOf EXCLUSIVE + анти-цикл + reparent-dirty ·
D9+D4 единый исполнитель стадии + recompute индексов · D5 explicit-порядок для симметричных ·
D6 окно при пропущенной стадии · D7 states-фиксы · A7 hook-guard · E4 reapply per-instance ·
E5 цикл префабов · E9 watch_config-регистрация · E3 Lua leak · F6 guard двух query ·
F7 Scriptable tuple/enum · E10 Lua id c generation.
*Гейт: тесты на каждый пункт (вкл. «сегодня упадут»: две FixedUpdate-системы, цикл ChildOf,
lag-reader); примеры ядра 14/14 до конца; goldens движка.*

**Волна 3 ✅ — PANIC-SAFETY + формальный UB (P1).**
A6 drop-guard spawn-путей · A8 swap_remove порядок · A2 TickCell(UnsafeCell) · A3 Resources
UnsafeCell · D3 ASD без алиасящихся &mut · F5 EventIterator (по вердикту Miri) · B-Н17 арена
panic-guard · **В1(б) runtime borrow-флаги per-ComponentId (debug-режим)** — инструмент,
делающий aliasing-нарушения ловимыми тестами до целевой модели В1(в) · catch_unwind-тест-пакет.
*Предусловие гейта: снять блокер linkme↔Miri — `cfg(miri)` форсирует ленивую регистрацию
компонентов (как wasm-путь TD-25), иначе distributed_slice даёт overflow на любом тесте с
`World`. Гейт: Miri-smoke становится ОБЯЗАТЕЛЬНЫМ гейтом коммита ядра (расширенный сьют:
query/dense/transform/events/commands); goldens движка.*

**Волна 4 ✅ — §0.2a ГРОМКОСТЬ + мёртвый код (P2).**
Warn-волна: B7/B10/A9/A10/E8/E12(bincode-drop)/S15/S23/D-«молчаливые» — единый стиль
(throttled `log::warn` с entity/типом и причиной). Мёртвое (решения §10.3/§10.5): удалить
SparseSet, row-split 5.7 (prepare_sub_worlds/make_sub_world/storage), assign_masks+
ComponentMask, archetype_indices_for_conflict_detection, 13 allow(dead_code), протухшие
атрибуты. QueryBuilder НЕ удаляется — дорастает в волне 6 (§10.4). Гигиена: A11
checked_mul, A12 len/is_empty, лишний unsafe ×4, QueryCache poison, pipeline unwrap,
prefab expect→Result, атомарная запись сейвов, версионирование migrate()-путь, крейт-wide
allow(missing_safety_doc) → точечные SAFETY-доки.
*Гейт: clippy строже (снятые allow), сьют, grep-чек «молчаливых no-op» по чек-листу аудита.*

**Волна 5 ✅ — ПЕРФ (P2; каждый пункт с A/B в одном прогоне).**
Восстановление split-par_for_each (§7) · пулинг буферов планировщика + кэш метаданных стадий ·
ленивая entity в par · B-Н16 bulk без двойного копирования · A13 get_mut→Mut (ложные Changed
— тоже перф) · string-table снапшота (E-S21) · O(R²) диффы.
*Гейт: criterion 3-way — нет регресса ни в одной группе >5% (шум), целевые группы улучшены
воспроизводимо; frag_world; many_foxes движка A/B; goldens.*

**Волна 6 ✅ — АРХИТЕКТУРА/API (P3; все развилки решены — §10).** СДЕЛАНО:
make_bundle→`Bundle::static_component_ids` · D8a детерминизм Custom-стадий · E6 MapEntities +
E7 ресурсы/версии (snapshot-дифференциатор) · F7 generics в derive · **QueryBuilder → dynamic
query (read+write)** · **B1(в) borrow-модель** (UnsafeWorldCell + ReadOnlyWorldQuery +
`&mut World`/`new_mut`/`unsafe new_unchecked` write-конструкторы — soundness в типах, §10.1
целиком). Ветка `core-audit-wave6`. *Гейт каждого пункта пройден: workspace+clippy net-neutral+
целевой Miri TB 0 UB+goldens 656/656.* ОСТАЛОСЬ (В4 IsolatedWorld-дифференциатор) — не входило в
исходный wave-6 scope этой сессии.

**Волна 6б ✅ — SOUNDNESS + ДЕТЕРМИНИЗМ (закрыта 2026-07-04 — см. «Журнал волн» + архив плана
`plans/archive/WAVE6B_SOUNDNESS_DETERMINISM.md`). Сделано: F3 (ctx-ужатие) + D8b (детерминизм id).
В3 — ОТЛОЖЕН как долг C6 (переоценка §0.2b).** Исходный scope (для истории):
В3 единый `Query<'w,'s>` поверх per-system QueryState (⚠ ROI-гейт: A/B перед внедрением —
класс arch_cols; arch-индексы уже кэшируются, выигрыш = только fill_ids) · F3-target SystemContext
ужатие (убрать resource_mut/event_writer/произвольный-Q из публичного ctx — миграция AutoSystem'ов
или debug-валидация access) · D8b per-system command-буферы (детерминизм Entity id) · D6-полное
(per-system last_run).
*Гейт: A/B-замер для В3 ОБЯЗАТЕЛЕН до внедрения; migration adoption-стиль; полный сьют оба репо;
goldens; руководство актуализировано.*

**Волна 7 — EN-МИГРАЦИЯ + ТЕСТ-КАМПАНИЯ + ДОКИ (P3/P4).**
⚠ **ПОРЯДОК (координация с `plans/archive/API_GOLDEN_PATH.md` §8, правила A/B):** EN-миграция rustdoc/
комментариев и декомпозиция `scheduler/lib.rs` идут **ПОСЛЕ API-волн 1–4** — перевод/сплит должны
касаться ФИНАЛЬНЫХ имён и структуры (после naming-sweep и C6), иначе делается дважды. Переписывание
руководства пользователя — **НЕ здесь**, а в API-волне 5 (один раз, супер­седит прежний пункт «сверка
руководства после всех волн»).
Кириллица ≈6.3k строк: (1) user-facing литералы (compile_error!/panic/expect/log) — можно сразу
(не блокируются API-порядком); (2) rustdoc/комментарии по-крейтово (core→scheduler→остальные),
механические коммиты в .git-blame-ignore-revs — ПОСЛЕ API-волн. Тест-дыры по реестрам агентов
(scripting с нуля; isolated кросс-поточные + живые ассерты; serialization round-trip relations/
error-path/fuzz; hot-reload watcher; events lag/threads; макро trybuild; par-пути core) — от
API-порядка НЕ зависят, можно вести параллельно. Декомпозиция scheduler/lib.rs (после API-волны 3).
Rustdoc-полировка + CHANGELOG.
*Гейт: grep-ноль кириллицы в *.rs (решено: да, §10.2); tests count↑.*

> **СТАТУС Волны 7 (2026-07-06): ✅ по сути завершена.** EN-миграция ✅ (grep-ноль кириллицы в *.rs),
> декомпозиция scheduler/lib.rs ✅ (6856→1090), **ТЕСТ-КАМПАНИИ ✅ ВСЕ ЗАКРЫТЫ** (7 коммитов,
> +8 тест-таргетов, workspace зелёный 40 `test result: ok`, clippy net-neutral): trybuild (10 compile-fail),
> serialization round-trip+fuzz+error-path, isolated кросс-поточные (6), hot-reload (temp-фильтр+OS-watch E2E),
> scripting E2E (8), events (gated no-loss + concurrent send_sync), par-пути core (par_for_each/_chunk).
> **D9 ✅ ЗАКРЫТ** — решение: НЕ фолд (испортил бы seq-перф-базлайн + сменил id-семантику ради нуля),
> а дифференциальный parity-гейт `run_sequential`↔`run` (`apex-scheduler/tests/executor_parity.rs`, 5
> тестов incl. форс-ASD): дрейф между исполнителями теперь ГРОМКИЙ (§0.2a). Детали — TECH_DEBT D9.
> **Волна 7 ✅ ЗАВЕРШЕНА ПОЛНОСТЬЮ** (EN + декомпозиция + тест-кампании + D9), открытого долга нет.
> CHANGELOG/rustdoc-полировка — по желанию, не блокирует.

---

## 10. Развилки — РЕШЕНИЯ (приняты 2026-07-03; критерий — золотой путь §0.2a/б, §0.9, §0.10)

1. **Borrow-модель → ДА, целевая модель (в) целиком; поэтапно (а)→(б)→(в).**
   (а) rustdoc-контракты + `pub(crate)` поля — волны 1/4; (б) runtime borrow-флаги
   per-ComponentId в debug — волна 3 (инструмент, делающий нарушения ловимыми до целевой
   модели); (в) UnsafeWorldCell + `&mut World`-конструкторы write-путей — волна 6, ОДНИМ
   migration-проходом с В3. Обоснование: «крепкий internal-core, не-sound как библиотека» —
   это полумера (§0.2b); ядро — публичная поверхность движка, редактора и скриптинга,
   AAA-планка = soundness, выраженная в типах. Анти-mimicry-чек пройден: паттерн Bevy тут не
   компенсация отсутствующих у нас фич, а идиоматически корректный Rust — перенимаем.
2. **Кириллица в ядре → ДА, ноль кириллицы в *.rs apex-ecs** (≈6.3k строк, волна 7;
   user-facing литералы — раньше, волной 4). Код экосистемы един; правило движка
   распространяется на ядро дословно. `.md`-документы остаются русскими.
3. **SparseSet → УДАЛИТЬ** (волна 4). Мёртвый код с подтверждённым багом iter_mut и без
   единого потребителя — ровно то, что §0.2b запрещает держать в pub API. Будущий
   sparse-storage (если появится ROI) — осознанный дизайн с нуля, не реанимация.
4. **QueryBuilder → ДОРАСТИТЬ до полноценного dynamic query** (волна 6). Консумеры уже
   существуют: инспектор редактора (запросы по именам типов), agent-IPC/MCP, скриптинг —
   который сегодня строит СВОЙ динамический путь поверх ядра (после E1-фикса обязан встать
   на общий, валидируемый ядром механизм). Удаление было бы анти-стратегично: editor/agent —
   наш дифференциатор, dynamic query — его фундамент.
5. **Row-split 5.7 → УДАЛИТЬ мёртвую машинерию** (волна 4). Фича не работает сегодня и жрёт
   время на каждом росте мира; реальный row-split УЖЕ делает ASD (run_stage_parallel).
   «Одинаковые системы делят строки архетипа» — без консумера и без замеренного ROI;
   §0.2b требует доводить нужное, а не всё, что когда-то начато.
6. **IsolatedWorld → ДОТЯГИВАТЬ до дифференциатора** (волна 6: Entity-ремаппинг/протокол
   обмена, bounded-каналы с телеметрией, кросс-поточные тесты, живые ассерты). Прямое
   следствие §0.9: IsolatedWorld назван структурным козырем проекта — козырь-прототип хуже
   отсутствия козыря. Замораживание противоречило бы стратегии анти-mimicry.
7. **Детерминизм (D8) → ДА, заявленная цель, не nice-to-have** (волна 6: per-system
   command-буферы в порядке систем стадии + сортировка Custom-стадий по имени).
   `independent()` уже ПРОДАЁТ детерминизм для replay/netcode — недетерминированные Entity ID
   делают это обещание ложью (§0.2a). Бонус: детерминизм — дешёвая страховка
   воспроизводимости golden-тестов движка.
8. **Scripting → ВКЛАДЫВАТЬСЯ, с гейтом на расширение.** Довести СУЩЕСТВУЮЩЕЕ до полного
   стандарта: soundness/утечки/громкость (E1/E3/E8/E10 — волны 1-2), тест-кампания с нуля +
   EN (волна 7), пересадка на общий dynamic query (волна 6, п.4). НОВЫЕ фичи — только вместе
   с реальным консумером редактора (gameplay-скрипты/assistant). Это полный §0.2b для того,
   что есть, без спекулятивного роста.
9. **FixedUpdate → ДА, семантика (A;B)×N** (Bevy/стандартный game-loop; волна 2 = фикс D1).
   Слом «A×N, потом B×N» безопасен: текущее поведение никем не может осмысленно
   использоваться — вторая exec-стадия просто мертва (старвация). Физический конвейер
   (integrate→collide→resolve на каждый шаг) корректен только в новой семантике.
10. **make_bundle-контракт → ЧЕСТНОЕ решение**: `Bundle::static_component_ids` без
    конструирования значения (волна 6; derive/кортежи знают состав статически, ручные impl —
    документированный fallback на probe). До волны 6 — временная rustdoc-пометка о двойном
    вызове `make_bundle(0)` (волна 2, строка в A-Н11). Полумера «только задокументировать»
    отклонена: контракт «замыкание должно быть чистым» — скрытый футган.


## Внеплановая работа 2026-08-29 — `propagate_transforms` на ПЛОСКОЙ подвижной массе

**Пришло из движка, инструментом, а не догадкой.** Пер-системный профиль движка
(`APEX_MAIN_PROF=1`, стенд `many_transforms` 100k подвижных) назвал крупнейшую CPU-статью главного
потока: `apex_core::transform::propagate_transforms` **7.77 мс/вызов** — вдвое дороже коммита
экстракта. Ни одна bench-ячейка ядра эту ФОРМУ сцены не покрывала: `propagate` меряет 200 корней ×
цепочка 50 (глубокая и узкая, форма many-foxes), `propagate_static` — что ничего не движется, а
движок платит за 100 001 бездетный корень, грязный каждый кадр.

**Инструменты (поставлены до правки):**
- `APEX_PROP_LADDER=1` — лестница атрибуции внутри спуска (семь ступеней, печать в stderr:
  зондовый бинарь ядра логгера не ставит);
- `apex-bench --bin propagate_shapes` — зонд формы сцены: плоская масса + цепочка + обе в одном
  мире, в ОДНОМ прогоне. CPU-only, GPU не занимает.

**Что назвала лестница:** вся пер-узловая работа 100k корней — 0.8 мс, а ещё ~2 мс стоил
`visited.fetch_add(n)`, выполняемый РАЗ НА КОРЕНЬ: на плоской массе это 100k read-modify-write по
одной кэш-линии двенадцатью потоками ради числа, которое никто не читает до конца спуска.

**Форма решения сверена с Bevy ДО правки:** там бездетные корни без родителя вынесены в отдельную
систему `sync_simple_transforms` (`Without<ChildOf>, Without<Children>` → `*global =
GlobalTransform::from(*transform)`, параллельный запрос, никакого фронтира). У нас дорога была одна
на всех: грязный список → сид-вектор `Vec<(Entity, GlobalTransform)>` (72 Б на строку, ~7 МБ записи
за кадр) → его копия → DFS по 100k «поддеревьев» из одного узла.

**Сделано** (`crates/apex-core/src/transform.rs`): один проход по грязному набору классифицирует и
разрешает сущность сразу (бездетный корень пишет `Global = Local` на месте; у кого грязный предок —
пропуск; остальные — сид со своей чистой родительской матрицей); на спуске — предвзятые
`ComponentId`/kind-индекс вместо хэша по `TypeId` на узел, стек DFS на ЗАДАЧУ (`map_init`) вместо на
корень, счёт посещений редукцией вместо общего атомика.

**Почему классификация сращена с сидом:** сначала она была отдельным проходом, и зонд немедленно
показал цену — плоская масса 7.10 → 0.62 мс, но цепочка 10k узлов 0.255 → **0.408 (+60 %)**: каждый
узел платил лукап родителя дважды. Сращённый проход спрашивает один раз.

**Числа (A/B на одном бинаре зонда, форма «до» — `git stash`):**

| форма | до | после | |
|---|--:|--:|---|
| плоская 100k, всё грязное | 7.099 | **0.665** | ×10.7 |
| плоская, один мувер | 0.025 | 0.025 | = |
| цепочка 200×50, всё грязное | 0.255 | **0.231** | −9 % |
| цепочка, только корни (каскад) | 0.126 | 0.121 | = |
| смешанная 100k + 10k иерархии | 7.194 | **0.935** | ×7.7 |

**Гейт:** `a_mass_of_simple_movers_and_a_hierarchy_are_both_correct_in_one_frame` — 5000 простых
муверов И иерархия, грязные в ОДНОМ кадре (простой проход переписывает список, который затем
потребляет сид: сущность, попавшая не на ту дорогу, либо потеряет обновление, либо будет обработана
дважды); половина массы спавнится БЕЗ `GlobalTransform`, чтобы отложенный авто-инсерт тоже был
пройден. Проверен на дефекте двумя инъекциями (простая дорога ничего не пишет; простая дорога
забирает узлы С ДЕТЬМИ) — красный в обоих случаях, вместе с шестью старыми тестами распространения.

**Гейты захода:** `cargo test --workspace` ядра EXIT=0, `cargo clippy -p apex-core --lib` = 0
варнингов. Движковая половина (переснять `APEX_MAIN_PROF` на пересобранном движке) — за движковой
кампанией `PERF_SUPERIORITY` PS.12.

## Внеплановая работа 2026-08-30 — где ядро отстаёт от bevy: РАЗЛОЖИТЬ, прежде чем чинить

**Заход начался с двух названных предметов** (сравнительный прогон 30.08): `relations` 0.73× и
`events_frame_loop` 0.66×. Обе цифры — одно число на ТРИ работы сразу, и обе оказались не тем, чем
выглядели. Инструмент ставился ДО механики, и это единственная причина, по которой правка не ушла
не в ту половину.

**Инструменты (оба CPU-only, GPU не занимают):**
- `apex-bench --bin relations_shapes` — раскладывает ячейку `relations` на spawn / link / walk, в
  ДВУХ обрамлениях (пакетном и чередующемся) и по лестнице 1k/10k/100k. Второе обрамление
  добавлено после ПЕРВОГО прогона, который показал, что половины на паритете, а целое — нет.
- `apex-bench --bin events_shapes` — лестница размера пачки (1/8/64/512 событий на кадр) с
  чередованием A/B внутри одного окна; прямая через рунги делит цену на пер-кадровую (свободный
  член) и пер-событийную (наклон).

### Предмет 1 — `relations`: виноват не relations, а СПАВН, и цена растёт с ШИРИНОЙ бандла

Первое разложение (10k детей): `spawn only` 1.02×, `link only` 0.98×, `walk` ~0 — **половины на
паритете**, а целое 0.85×. Значит предмет не в половине, а в том, чего половины не меряют.
Лестница по ширине бандла назвала это в одну строку (100k одиночных спавнов):

| фаза | apex | bevy | ×bevy |
|---|--:|--:|--:|
| spawn 1 компонент | 5708 мкс | 4939 | 0.87 |
| spawn 4 компонента | **11021 мкс** | 6192 | **0.56** |
| ТРИ лишних компонента стоят | **5313 мкс** | **1252** | **4.2× дороже** |

**Диагноз по исходнику, а не по догадке.** `spawn_at` выводил композицию бандла НА КАЖДЫЙ ВЫЗОВ:
`static_component_ids` — по одному хэш-поиску `TypeId`→`ComponentId` на компонент; сортировка;
`get_or_create_archetype` — хэш по отсортированному списку id; затем внутри `write_into` ЕЩЁ по
одному `get_or_register` на компонент плюс скан `column_index`. Для четырёх компонентов — **девять
хэш-поисков на спавн** ради факта, который принадлежит ТИПУ и никогда не меняется. Тот же класс,
что урок 24 движка (производное значение принадлежит читателю), в другой проекции: **вывод,
принадлежащий ТИПУ, выполнялся на КАЖДЫЙ вызов**.

**Форма решения сверена с эталоном ДО правки.** У bevy это `Bundles`/`BundleInfo`
(`bundle/info.rs:373,428`): `TypeId::of::<T>()` → `BundleId` → `BundleInfo` с готовым списком
компонентов, плюс кэш перехода архетипа. Один хэш-поиск на спавн вместо девяти, независимо от
ширины бандла — отсюда и ровно плоская цена ширины у bevy.

**Сделано** (`crates/apex-core/src/world.rs`): `BundleCache` — пер-МИРОВОЙ реестр `BundleInfo`
(`decl_ids` в порядке объявления, `sorted_ids` = ключ архетипа и порядок хуков, `archetype`,
`cols` — колонка каждого объявленного компонента внутри этого архетипа), ключ `TypeId::of::<B>()`.
`Bundle: Sized + 'static` (бесплатно: `Component: Send + Sync + 'static` уже; и это ровно
эталонная сигнатура `Bundle: DynamicBundle + Send + Sync + 'static`). Одиночный спавн теперь пишет
через `write_into_batch` с готовыми индексами колонок — та же запись (данные + тики + `col.len`),
только колонка уже известна.

**Попутно закрыта настоящая дыра, а не только цена.** Один и тот же вывод был выписан ТРИЖДЫ —
`spawn_at`, `spawn_many_inner`, `spawn_bundles_bulk`, — и каждая копия заканчивалась `filter_map`,
который МОЛЧА укоротил бы `col_indices`, если бы колонка когда-нибудь не нашлась; а короткий
`col_indices` заставляет кортежный `write_into_batch` резать не тот поддиапазон, то есть писать
компонент в чужую колонку (ровно та UB, о которой предупреждали комментарии рядом). Теперь вывод
один, а отсутствующая колонка отказывает громко при регистрации бандла (§0.2a).

**Числа после правки** (тот же зонд, 100k одиночных спавнов):

| фаза | было | стало | ×bevy было → стало |
|---|--:|--:|---|
| spawn 4 компонента | 11021 мкс | **7166** | 0.56 → **0.96** |
| три лишних компонента | 5313 мкс | **1972** | 4.2× дороже → **паритет** (bevy 2016) |
| spawn 1 компонент | 5708 | 5194 | 0.87 → 0.93 |
| INTER spawn only | 5734 | 5227 | 0.87 → 0.97 |

**Что именно вернулось к паритету, а что нет — раздельно.** Устойчива и однозначна ЦЕНА ШИРИНЫ:
она берётся как разность внутри ОДНОГО прогона (`spawn 4` минус `spawn 1`), и она упала
5313 -> 1972 мкс при bevy 2016 — паритет. Абсолют же зависит от рунга и от места сборки: на 100k
одиночных спавнов зонд даёт 0.96×, а НОВАЯ ячейка компаратора на 10k записала **apex 788.0 мкс
против bevy 598.2 (0.76×)**. Остаток — не ширина бандла (её мы больше не переплачиваем), а
пер-спавновая константа: три касания таблицы сущностей (`get_location` + `ensure_record` +
`set_location`) и по ДВА `Vec::push` тиков плюс подъём агрегатов `max_change_tick`/`max_added_tick`
на каждую колонку. Последние — не накладной расход, а плата за `changed_iter_static` (14 нс, ×232 к
bevy): у эталона таких агрегатов нет вовсе. Названо здесь числом, а не списано молча (§0.2a);
взятие остатка — отдельный, измеряемый предмет, и ячейка `spawn_wide` теперь его держит.

**Гейт поставлен на то, что чинили.** Ни одна ячейка компаратора не мерила ОДИНОЧНЫЙ спавн
широкого бандла: `simple_insert` идёт пакетом (`spawn_many`), `commands_spawn` — через
`spawn_bundles_bulk`, а узкие ячейки прячут дефект (два поиска вместо девяти). Заведена ячейка
**`spawn_wide`** — 10k одиночных спавнов четырёхкомпонентного бандла, apex vs bevy. Плюс два теста
в `world.rs`: `bundle_layout_is_resolved_per_world_not_per_type` (два мира с РАЗНЫМ порядком
`ComponentId` для одних типов — кэш, общий между мирами, положил бы поля в чужие колонки;
компоненты в тесте объявлены БЕЗ `#[derive(Component)]` именно затем, чтобы id выдавались лениво и
миры могли разойтись) и `spawn_and_spawn_many_share_one_layout` (обе дороги обязаны сойтись на
одном архетипе и одних колонках).

### Предмет 2 — `events_frame_loop`: ячейка стоит на рунге, где сигнала нет

Лестница с чередованием A/B внутри одного окна, два прогона одного бинаря:

| событий на кадр | apex нс/кадр | bevy нс/кадр | ×bevy |
|---|--:|--:|--:|
| 1 | 3.85 | 3.83 | 0.99 |
| 8 (**рунг ячейки**) | 10.9–11.1 | 11.5–12.5 | 1.05–1.12 |
| 64 | 42.8–52.4 | 78.5–84.7 | 1.50–1.98 |
| 512 | 275.7–276.8 | 483.6–495.6 | 1.75–1.79 |

**Устойчиво через оба прогона только одно: пер-событийная цена apex в ~1.8× ДЕШЕВЛЕ** (0.53 против
0.93 нс/событие) — мы кладём в буфер 8 байт, bevy кладёт `MessageInstance` (id + сообщение), 16.
Свободный член (пер-кадровая ротация + курсоры) между двумя прогонами ОДНОГО бинаря скакал
9.28 против 6.26 у нас и 8.01 против 10.15 у bevy, то есть на этой точности он не разрешается вовсе.

**А сама ячейка воспроизводится и говорит обратное:** criterion на том же коде даёт apex 160.7 мкс
против bevy 104.6 (0.65×) с доверительным интервалом ±0.7 %. Перекрёстная проверка: если позвать
СТРУКТУРЫ САМОЙ ЯЧЕЙКИ (`apex_bench::apex::events::FrameLoopBench` и её bevy-двойника) из зондового
бинаря, получается 11.81 против 10.81 (0.92×) — то есть те же операторы, скомпилированные в другом
месте, меняют вердикт в полтора раза. **Ячейка на рунге 8 меряет не `Events` против `Messages`, а
собственную раскладку кода.**

**Что записал переставленный рунг.** `events_frame_loop` (1000 x 512): **apex 288.6 мкс против
bevy 510.1 — 1.77× впереди**, ровно та устойчивая величина, которую называла лестница.
`events_frame_idle` (10k x 1): apex 47.9 против bevy 34.8 — **0.73×**, то есть пер-кадровая
ротация с курсорами у нас на ~1.3 нс/кадр дороже. Это цена нашей семантики: `update()` сливает
`sync_pending`, обнуляет курсоры и пересчитывает `lagging_count` — то, чем куплена гарантия
«отставший читатель ничего не теряет» (у bevy сообщения просто истекают через две ротации, и его
`update` это swap + clear + счётчик). Названо числом и оставлено сознательно; ячейка его держит.

**Решение — чинить ИНСТРУМЕНТ, а не код.** Правка ради `events_frame_loop` пошла бы в путь, где
мы и так впереди по единственной устойчивой величине. И ячейка немедленно доказала свой дефект
сама: правка `BundleCache`, тронувшая ТОЛЬКО `world.rs`, вызвала в компараторе
`events_frame_loop/apex` 134.0 -> 198.5 мкс (+36 %, REGRESSION) — при неподвижном bevy-двойнике
(104.2) и ПОДЕШЕВЕВШЕЙ соседней ячейке `events` того же типа (13.4 -> 12.4); зонд на тех же
структурах после правки дал **10.37 нс/кадр против 11.81 до неё**. Ложный красный ценой в целый
прогон.
Поэтому рунг переставлен: `events_frame_loop` теперь **1000 кадров x 512 событий** (пер-событийная
работа в полсотни раз выше пер-кадрового члена — судится величина, которая между движками
действительно различается и устойчива), а пер-кадровый член получил СВОЮ ячейку
**`events_frame_idle`** (10k кадров x 1 событие), где ротация и курсоры это ~80 % кадра. Гарантия
честности выводит ожидаемую сумму из формы бенча (`event_count()`) и проверяет ОБА рунга —
захардкоженная константа пережила бы перестановку и продолжила бы утверждать форму, которой нет.
Запись — **BENCH-EVENTS-0830** в `plans/TECH_DEBT.md`; зонд `events_shapes` остаётся инструментом,
которым это читается впредь.

**Проверено и отклонено попутно:** гипотеза «`add_relation` дорог из-за `get_or_register::<R>()`
на каждый вызов» — зонд поднял вариант с разово разрешённым kind-индексом
(`add_relation_by_kind_idx`): весь заход ячейки дешевеет на 2–8 %, то есть один хэш-поиск стоит
~8 нс и это НЕ главная статья. У эталона та же цена в той же форме (`Components::component_id::<T>`
— такой же поиск по `TypeId`), и лечится она у него не инлайн-кэшем в реестре, а кэшем на СТРУКТУРЕ
вызова — что у нас уже есть (`add_relation_by_kind_idx`, `add_relation_batch`). Инлайн-кэш в
`RelationRegistry` не заводился сознательно.

**Что осталось непокрытым и почему.** `fragmented_iter` 0.73× (176 нс против 130 на 26 архетипах ×
20 сущностей) — это ~1.8 нс пер-архетипной диспетчеризации; на формах, где архетипов сотни, а
сущностей в них тысячи, константа не окупает риска. `commands_insert` 0.90× при том, что прямой
`add_remove_component` идёт 1.61× ВПЕРЕДИ, — значит предмет в машинерии Commands, а не в переходе
архетипа. Оба остаются названными, не взятыми.

---
---

## Внеплановая работа 2026-08-30 (вторая) — ПРИБОР ПРЕЖДЕ МЕХАНИКИ: две лестницы атрибуции

Заход начат с решения пользователя: сначала два дешёвых прибора, а не механика. Обе строки —
семья спавна и `commands_insert` — стояли «правдоподобно, но непроверено»: гипотезы были названы,
но ни одна не измерена. Прибор обязан дать один из ДВУХ равно ценных ответов — либо назвать
предмет числом, либо показать, что зазор в самом приборе. Он дал первый, дважды, и попутно
опроверг обе гипотезы, которые план считал главными.

### Что за приборы

`apex-bench --bin spawn_ladder` и `--bin commands_ladder` (оба CPU-only). Лестница внутри
производственного тела: проход на ступень, каждая ступень исполняет на один этап больше;
читаются РАЗНОСТИ. Форма взята у движкового `APEX_EXTRACT_LADDER`, описание —
`apex-engine/docs/TESTING.md`, реестр — LADDER-SPAWN-0830 / LADDER-CMD-0830.

**Три дефекта самих приборов, найденные и починенные ДО того, как их числами воспользовались** —
записаны, потому что каждый из них однажды уже стоил бы захода:

1. **Ступени мерились блоками.** Первая версия давала ОТРИЦАТЕЛЬНЫЕ разности при разбросе до 66 %:
   дрейф машины между минутами доставался той ступени, которая в этот момент бежала. Чередование
   ступеней внутри окна — и разбросы стали 2–14 %. (Тот же урок, которым живёт `ab_bench.ps1` в
   движке; лестница его не унаследовала, потому что писалась как «просто несколько прогонов».)
2. **Копия расходилась с оригиналом на 20 %** на ширине 8: копия обходила колонки ОДИН РАЗ НА
   СТУПЕНЬ, а производство интерлейвит их per-component. Сведено к трём проходам (рост ёмкости
   обязан идти до generic-записи данных, учёт — после), ступени выше записи переключаются ВНУТРИ
   одного прохода учёта. Дрейф ≤4 %. Если бы эту строку не печатали, разности ширины 8 читались бы
   как находка о ядре, а были бы находкой о копии.
3. **Сток данных инвертировал порядок ступеней.** В половине apply ступень 0 печаталась ДОРОЖЕ
   ступени 1, которая делает строго больше: `black_box` кортежа на ступени 0 стоил ~9 нс стековой
   записи, которых ступень 1 не платила. Один скалярный сток, который платят ВСЕ ступени, порядок
   инвертировать не может.

Плюс планка эталона: ранняя форма брала абсолют bevy отдельным блоком после всех наших проходов и
печатала **0.47×** там, где чередование внутри окна читает **0.65×**. Абсолюты между окнами не
сравнивают — правило известно, но зонд, написанный «в лоб», нарушает его молча.

### Предмет 1 — спавн: 46 % цены сидело в ВЫДАЧЕ ID, а не там, где искали

Лестница на бандле самой ячейки (4 компонента, 100 Б), ns/спавн:

| ступень | было | стало |
|---|---|---|
| конструктор бандла | 1.8 | 1.8 |
| **`entities.allocate`** | **+30.2** | **+7.0** |
| `get_location` (касание 1) | +0.6 | +1.0 |
| `ensure_record` (касание 2) | −0.6 | +0.2 |
| кэш бандла + скретч колонок | +3.4 | +3.0 |
| `entities.push` архетипа | +3.0 | +1.9 |
| запись данных компонентов | +21.8 | +26.6 |
| ячейки тиков (2 на компонент) | +8.6 | +7.6 |
| агрегаты тиков | +0.8 | +5.9 |
| `set_location` (касание 3) | −1.4 | −5.5 |
| **настоящий `World::spawn`** | **66.0** | **46.4** |

**Гипотеза плана — «три касания таблицы сущностей против двух у bevy» — ОПРОВЕРГНУТА:** касания
стоят в пределах шума. Гипотеза «два `Vec::push` тиков на компонент» подтвердилась, но оказалась
ВТОРОЙ статьёй (4.1 нс на компонент по подгонке ширины), а первой — `allocate` с шестью атомарными
операциями на сущность. Разбор и фикс — ALLOC-LEASE-0830.

Поворот лестницы по ШИРИНЕ (то, чего ячейка не умеет — она держит ширину 4 фиксированной) дал
разделение «на сущность / на компонент», и без него `allocate` не был бы опознан как главный:
на ширине 8 его 30 нс разбавлены до 25 % кадра, на ширине 1 это 65 %. Планка чередованием с bevy
по ширинам 1/2/4/8: **0.65/0.78/0.87/0.94 → 1.36/1.39/1.17/1.03**.

### Предмет 2 — `commands_insert`: дорога только ЗАПИСЬ, и её цена разложена надвое

Вычитание двух ячеек говорило «дело в машинерии Commands». Измерение говорит точнее (10k вставок,
всё внутри одного окна, ns/вставку):

| | apex | bevy | ×bevy |
|---|---|---|---|
| прямой `World::insert` | 35.2 | 43.6 | **1.24 впереди** |
| половина ЗАПИСИ | 21.2 | 7.4 | **0.35 позади** |
| половина ПРИМЕНЕНИЯ | 36.0 | 48.2 | **1.34 впереди** |
| отложенный путь целиком | 57.2 | 55.6 | 0.97 |

Внутри записи: `arena.alloc` 3.2, `queue.push` **16.1**. Два варианта, снятые чередованием друг с
другом, делят 16.1 надвое и называют обе половины: **6.7 нс — перерост аллокации**, которую
`apply` выбрасывает каждый раз (в зарезервированную очередь 13.2 против 19.9), и **~7.5 нс —
ширина самой записи** (в 12-байтовую вместо 48-байтовой 5.7).

Форма решения — та же, что у BUNDLE-RESOLVE-0830, в другой проекции: три функциональных указателя
на КАЖДОЙ команде это свойство ТИПА. Записано как **CMD-RECORD-0830**, с оговоркой, которая важнее
самой правки: **половину «ёмкость» ячейка не увидит** — `commands_insert` заводит `Commands::new()`
на каждый прогон, а выигрыш живёт там, где `Commands` переживает кадр. Мерить придётся зондом с
рукой «переиспользованный `Commands`», иначе правка выйдет одновременно бесплатной и бесполезной.

**Взято и закрыто тем же заходом.** Обе половины, в форме эталона и на наших козырях:
ширина — пер-типовая константа `&'static InsertVtable`/`&'static SpawnVtable` (то же, чем
`BundleCache` лечил спавн: ответ, принадлежащий ТИПУ, не пишется на каждый вызов) плюс `Box` для
редких широких вариантов, `size_of::<Command>()` **48 → 32**; ёмкость — `apply` меняет живую
очередь на запасной буфер и вычитывает команды сырым указателем после `set_len(0)`, так что
аллокация возвращается, а реэнтрантный `push` попадает в очередь, которую проход не обходит.

| | было | стало | bevy |
|---|---|---|---|
| запись, ХОЛОДНЫЙ `Commands` | 21.2 | 18.5 | 7.4 |
| **запись, ВТОРОЙ кадр** | 21.2 | **7.5** | 7.4 |
| обход очереди в применении | 12.4 | **2.8** | — |
| применение целиком | 36.0 | 36.7 | 49.3 |
| **отложенный путь целиком (тёплый)** | — | **1.20× впереди** | — |

Зонд по дороге предъявил ещё один свой дефект и он записан: его копия `apply` не последовала за
производством и продолжала обходить очередь через `into_iter().peekable()` — строка `copy drift`
показала −5.9 нс, то есть настоящий путь ДЕШЕВЛЕ копии. Копия доведена, дрейф −0.1. И строка
«вердикт» зонда, делившая разность разностей, выдавала 1.83× / 2.12× / 3.26× / 4.26× на четырёх
прогонах ОДНОГО бинаря, пока каждая её половина стояла в пределах нескольких процентов, — величина,
чей разброс есть её вердикт, судьёй быть не может (урок 25.4). Заменена на половины.

---

## Внеплановая работа 2026-09-07 — рефлективная дверь несла СВОЙ контекст вместо контекста вызывающего

**Заведено движком по цене потерянной авторской работы** (apex-engine TD-467; нашёл пользователь
редактора: «иногда с объёма тумана слетает текстура»).

`World::component_json` / `set_component_json` / `apply_component_json` зашивали `&mut NoContext`.
Для компонента, чей документный вид совпадает с оперативным, это верно. Для компонента, чей
документный вид есть ССЫЛКА (путь к ассету там, где живое значение держит хэндл), назвать и
разрешить её умеет только контекст, знающий проект, — и через зашитый `NoContext` такой компонент
не переживал ни одну из трёх дверей: чтение возвращало опустошённую ссылку, запись клала пустоту
обратно.

**Дороже всех третья дверь:** она единственная ЧИТАЕТ И ПИШЕТ одним жестом, а частичное значение
молчит о полях, которых не называет, — поэтому опустошённая в базе ссылка переживала слияние и
уезжала в мир. Автор правил одно число и терял ассет, которого не касался.

Взято (`decisions/ADR-013`): у каждой двери появился `*_with(…, ctx)`, бесконтекстные делегируют в
них с `NoContext`. Обязательным сделано не наличие контекста, а ВОЗМОЖНОСТЬ его передать: до правки
корректный вызывающий не мог поступить правильно, как бы ни старался. Что значит «меня нельзя
читать без контекста» — остаётся ответом СЕРДЕ компонента; ядро не знает, что такое ассет.

Гейт `a_reflective_door_carries_the_callers_serde_context` проходит тот самый жест пользователя —
частичную правку одного не-ссылочного поля; на инъекции даёт `Ref { id: None, other: 42 }` против
`Ref { id: Some(7), other: 42 }`, ровно форму утраченной текстуры. Набор ядра 618/618.

## Внеплановая работа 2026-09-07 (вторая) — зонд формы платил вводом-выводом за вопрос, которого автор не задавал

**Заведено движком по цене 🔴-долга** (apex-engine TD-465 и TD-471; второй стоял красным как
«щелчок в списке пишет чужие значения в чужое свойство» — и записей не было ни одной).

Рефлективный инспектор движка узнаёт ФОРМУ узла единственным доступным способом: подставляет
кандидата и прогоняет дерево через настоящий `deserialize_fn` типа, читая, что вернулось. Ничто
другое не отличит `u8` от `f32`, `{"Px": 3}` от `Val::Percent`, перечисление от `String`.

Компонент, чей документный вид — ССЫЛКА, разрешал каждого такого кандидата против проекта: **один**
просмотр `FogVolume` дал **45** предупреждений «texture reference `Bokeh` could not be loaded» и 45
неудачных обращений к диску. Имена в них (`Bokeh`, `Monday`, `1970-01-01`, пустая строка) — весь
словарь перечислений редактора, предложенный узел за узлом. Обе половины цены настоящие: чтения, и
предупреждение, которое кричит 45 раз и потому перестаёт значить хоть что-нибудь.

Взято (`decisions/ADR-014`): `SerdeContext` получил ОДИН бит с умолчанием — `probing()` /
`set_probing(on) -> прежнее`. Ядро владеет им потому, что владеет ВЫЗОВОМ: бит говорит, ДЛЯ ЧЕГО
проход, и не называет ничего из того, что резолвит потребитель. Ни один компонент не менялся.
`set_probing` возвращает прежнее значение, а не `()`, — зонд обязан вернуть вызывающему его режим,
а не предположить, что тот был обычным чтением.

Форма выбрана сверкой с эталонами ДО правки: Unity отвечает форму `SerializedProperty`, Unreal —
`FProperty` (и `FSoftObjectPath` намеренно НЕ разрешается, пока не попросят), Godot —
`get_property_list()` с `PROPERTY_HINT_RESOURCE_TYPE`. Все трое: форму отвечает система типов,
разрешение ссылки — отдельный явный акт.

Гейт живёт у ПОТРЕБИТЕЛЯ, потому что обязанность его (движок,
`a_shape_probe_says_nothing_about_the_authors_document_and_still_answers`): 46 предупреждений → 0
при неизменных ответах о форме. Вторая половина гейта обязательна — тишину можно купить, сломав
зонд, и это доказано отдельной инъекцией. В ядре — `the_probe_bit_is_readable_and_restorable_through_the_trait_object`.

## Внеплановая работа 2026-10-16 — полевой отчёт интеграции: стадии планировщика и `system!`

**Заведено отчётом проекта-потребителя** (боевой крейт игрового проекта: 8 стадий, параллельные и
эксклюзивные системы; HEAD `213f303`). Три пункта, все воспроизведены стендом против `213f303`:

1. **Ложный `CircularDependency` между упорядоченными стадиями.** Отчёт видел только
   `configure_stages`. Разбор нашёл класс шире: один граф на все стадии, порядок стадий применялся
   ПОСЛЕ сортировки. Отсюда та же ложная ошибка между встроенными стадиями, молча нарушенный явный
   порядок против порядка стадий (§0.2a) и дробление поздней стадии на последовательные подстадии
   (тихая потеря параллелизма). Решение — `decisions/ADR-021`: ни одно ребро не пересекает
   ранжированные стадии, порядок против них — ошибка `OrderingAgainstStages`.
2. **`system!` без видимости.** Известно с ADR-002 (его остаток), в реестр долга не попадало.
3. **Имя системы перехватывало привязки** (unit-структура в пространстве образцов). CamelCase из
   отчёта в `macro_rules` невыполним, `const`/`static` перехватывают так же. Решение для 2 и 3 —
   `decisions/ADR-022`: форма без состояния объявляет функцию, во всех формах есть видимость и атрибуты.

Гейты и инъекции — в обоих ADR: шесть инъекций планировщика (каждую ловит свой тест; инвариант
`no_graph_edge_crosses_ranked_stages` проверяет рёбра графа напрямую) и пять инъекций макроса.
Движок собрался против нового ядра без правок.

## Внеплановая работа 2026-11-12 — полевой отчёт интеграции: сохранение мира

**Заведено отчётом проекта-потребителя** (null-ark, сейв мира сектора; HEAD `895dd68`). Три места,
где игра обходила ядро своим кодом; решение — `decisions/ADR-024`:

1. **Формат нагрузки задавала регистрация типа**, хотя обе пары функций выводятся из одной
   реализации `serde`. Теперь формат выбирает запись (`SnapshotOptions::payloads`), `restore` читает
   нагрузку функциями её формата.
2. **Документ зависел от истории мира.** Игра сама сортировала и перенумеровывала снимок — неверно
   для ссылок на сущности и связей. Теперь — канонический снимок (`SnapshotOptions::canonical`):
   ссылки переписываются через собственный `serde` типа, мир не трогается.
3. **`serde_json` писал `inf` и `NaN` как `null`** — документ записывался и не открывался. Теперь
   это ошибка записи (`apex_core::text::to_vec`), у поля — написание `text::non_finite`.

Гейты и девять инъекций — в ADR-024. Остаток — `plans/TECH_DEBT.md`, SERDE-BOTH.

## Внеплановая работа 2026-11-12 — бинарное сохранение (продолжение полевого отчёта)

**Заведено вопросом того же потребителя** после ADR-024: так ли велик «самоописываемый бинарный
формат», отложенный там до замера полного мира. Проба на его сейве (людная система, 141 флот,
1,15 МБ документа): таблица имён в заголовке после сжатия не меньше имён в каждом значении
(172 против 160 КБ), а стоит собственного кодека; готовый MessagePack с именами полей пишется в
5 раз быстрее документа и читается в 3 раза быстрее, все типы игры проходят без правок. Решение —
`decisions/ADR-025`: третий формат нагрузки `apex_core::named`, `Payloads::Named`, метка формата в
обоих контейнерах без смены версии. Гейты и шестнадцать инъекций — в ADR-025.

## Внеплановая работа 2026-12-13 — внешние предложения по производительности

**Заведено двумя документами 2026-12-11/12** («Apex ECS предложения по производительности»,
«Apex_ECS_проверка_идей_планировщика») и архивом патчей `apex_patches.zip` (4 патча + пробы). Числа
предложений сняты на облачной 2-ядерной машине, патчи — с рабочего дерева, переформатированного
2026-12-08 под широкие строки (к HEAD не применялся ни один). Переформатирование токен-в-токен
равно HEAD (проверено по всем 119 файлам с не-пробельными отличиями) и снято в `git stash`
«reformat of 2026-12-08»; патчи перенесены руками в стиле HEAD.

**Разбор по коду** (до правок): патч 1 (запись по типу, `needs_drop`) корректен; патч 2 (бандлы
`Commands` из арены прямо в колонки) терял бандлы при панике посреди пакета — арена только
освобождает память и ничего не дропает; патч 3 (блочные тики `Changed`) — гонка в параллельных
листьях и потеря раннего выхода в `settle`; патч 4 (плоский `propagate`) — эпоха на все виды
связей. Исправление потерянного изменения из патча 4 — настоящий баг HEAD, подтверждён тестом.
Всё открытое — `plans/TECH_DEBT.md`, PROPAGATE-BLOCKED (🔴) и PERF-PROPOSALS-1212 (🟡).

**Шаг 1 сделан** — патчи 1 и 2:
- типизированная запись компонента (`Bundle for T`: `write_into`, `write_into_batch`,
  `write_data_into_batch`; требуемый компонент — `write_required_default`) копирует
  `size_of::<T>()` вместо `col.item_size` времени выполнения; `debug_assert` равенства;
- `ComponentInfo::needs_drop` / `Column::needs_drop`: деструктор колонки не обходит строки типа без
  drop glue;
- `World::spawn_bundles_bulk(entities, count, next)` берёт бандлы замыканием; `spawn_apply_batch`
  читает каждый прямо из арены, а ещё не взятые при раскрутке дропает охранник `Unmoved` — так, как
  дропал хвост промежуточный `Vec<B>`.

Стенд `apex-bench --bin spawn_drop_ab`, 10 000 сущностей, медианы 8 поочерёдных пар «до/после»
(по 31 повтору в каждой; мкс):

| строка | до | после | × |
|---|--:|--:|--:|
| `spawn_many` (бандл `simple_insert`) | 416.6 | 388.3 | 1.07 |
| уничтожение мира | 155.9 | 112.7 | 1.38 |
| `simple_insert` целиком | 610.4 | 533.9 | 1.14 |
| `spawn` по одной | 914.5 | 891.4 | 1.03 |
| `Commands::spawn` запись + `apply` | 1282.2 | 995.3 | 1.29 |
| `despawn` | 371.1 | 370.7 | 1.00 |
| контроль: спавн типов с drop glue | 1385.4 | 1295.0 | 1.07 |
| контроль: уничтожение такого мира | 345.0 | 335.4 | 1.03 |

Обещанное документом (×3,7 `simple_insert`, ×43 уничтожение мира) здесь не воспроизвелось: на этой
машине и этом тулчейне `memcpy` и пустые вызовы деструктора не были главной ценой — уничтожение мира
и после правки стоит 113 мкс, то есть его держит не обход строк. Регресса нет ни в одной строке.
Абсолюты выше августовского байзлайна критериона (машина под нагрузкой в день замера); байзлайн
`tools/baselines/core_bench.baseline.json` и §14.0 руководства не переснимались — это полный прогон
с эталонами на тихой машине и чистом дереве.

**Шаг 2 сделан — PROPAGATE-BLOCKED закрыт** (🔴, заведён тем же днём). Цепочка R → M → X → C, у M
нет `LocalTransform`, в одном кадре меняются R и C: сид-шаг отбрасывал C как «покрытый грязным
предком R», а каскад R обрывается на M — `GlobalTransform` C оставался прошлокадровым. Обрыв
`None => continue` стоял на всех трёх дорогах спуска: расширение узкого фронта, параллельный спуск
широкого и последовательный DFS остатка. Исправление — `rescue_below_blocked` из патча 4 в стиле
HEAD: узел без трансформа при спуске обходит своё поддерево и отдаёт каждого ПЕРВОГО встреченного
изменившегося потомка новым сидом с сохранённой мировой матрицей его родителя — той же парой, что
сид-шаг строит для изменившейся сущности под чистым родителем. Холодная функция: обычная иерархия
не платит ничего (горячий путь не тронут — замер не нужен).

Тесты `transform::blocked_cascade` — по одному на дорогу (форма мира выбирает дорогу: фронт растёт
и меньше 1024 — расширение; от 64 корней — параллельный спуск) и вложенный обрыв (спасённый сид
встречает второй узел без трансформа). Инъекция по дороге (спасение убрано на одной из трёх): падает
ровно тест этой дороги — расширение 1/4, параллельный 1/4, последовательный 2/4 (его и вложенный).

**Шаг 3 сделан — блочные тики `Changed<T>`** (патч 3, перенесён с исправлениями). У колонки —
граница тиков на каждые 256 строк (`Column::block_change_ticks`) и водяная отметка: ниже неё
границы точны, добавление строки ложится выше, удаление опускает отметку до дыры, а строки выше
досчитывает `catch_up_blocks` перед чтением. Чтение `Changed<T>` (`for_each`, `par_for_each`,
сканер грязных `propagate_transforms`) пропускает блоки, где ничего не менялось; если проходят три
блока из четырёх — плоский цикл, как прежде. Запись поднимает границу: немедленно (`get_mut`,
`iter_mut`, `set_change_tick`, `write_at`, `stamp_range`, ремап) или в сведении после цикла
(`for_each_mut`), порциями по 32 строки до первой отметки.

Исправлено против патча:
- досчёт границ — один раз в драйвере ДО разбиения (`prepare_block_bounds`), не в
  `fetch_state` каждого листа (гонка с записью соседнего листа в форме `(&mut T, Changed<T>)`);
- **гонка HEAD:** параллельный лист сводил агрегат по тикам ВСЕЙ колонки, пока соседние листья их
  пишут; теперь лист сводит только свои строки (`set_scope`);
- указатель на блок у `Mut` — под настоящим `assert` покрытия при выдаче состояния; он сразу
  поймал, что колонка ZST растила `len` без ёмкости (теперь растёт и она — ёмкость задаёт блоки);
- отложенный `Mut` не вычисляет указатель на блок в цикле (было −13 % на полной записи).

Тесты `query::block_ticks`: фаззер (80 раундов: despawn, spawn, перемещения между архетипами,
`get_mut`, последовательная и параллельная запись с листьями поперёк блоков, `(&mut T, Changed<T>)`
параллельно, `iter_mut`, динамическая запись, `insert` поверх живого, плотные срезы,
`check_change_ticks`) сверяет `for_each` и `par_for_each` с построчным чтением тиков и проверяет
инвариант границ после каждого шага; плюс «запись без изменений не поднимает блоков» и «запись
поднимает блок своей строки». Инъекции 8 из 8 (штамп `Mut`, сведение, отметка, досчёт,
`set_change_tick`, `write_at`, `stamp_range`, сканер `propagate`); `set_change_tick` сначала не
ловился — в фаззер добавлена динамическая запись.

Стенд `apex-bench --bin changed_blocks_ab`, 100 000 сущностей, 8 пар по 101 повтору, порядок
чередуется (мкс):

| строка | до | после | × |
|---|--:|--:|--:|
| чтение 0,1 % вразброс | 25.9 | 9.7 | 2.68 |
| чтение 1 % вразброс | 30.7 | 31.0 | 0.99 |
| чтение 1 % кучно | 24.7 | 1.2 | 20.6 |
| чтение 100 % | 37.7 | 36.2 | 1.04 |
| `par_for_each`, 0,1 % | 20.6 | 16.6 | 1.23 |
| запись всех строк | 50.9 | 49.9 | 1.02 |
| запись без изменений | 50.2 | 31.4 | 1.60 |
| запись первой строки | 50.2 | 56.0 | 0.90 |
| запись 1 % | 58.5 | 62.5 | 0.94 (в прошлом прогоне 1.14) |
| параллельная запись всех | 21.5 | 22.9 | 0.94 (в прошлом прогоне 0.86) |
| `get_mut` ×1000 | 5.8 | 6.8 | 0.87 |
| `propagate`, 0,1 % | 29.0 | 13.1 | 2.22 |
| `propagate`, 100 % | 550.5 | 569.1 | 0.97 |

Цены записи приняты пользователем: первые строки — сведение отвечает за каждый блок и дочитывает
колонку (старое останавливалось на первой отметке); `get_mut` — штамп поднимает и блок;
параллельная запись — границы соседних листьев в одной кэш-линии (атрибуция: вариант без записи
границ — около 20 мкс). Обещанное документом ×5–49 подтвердилось на кучных изменениях (×20), на
рассеянных — ×2,7.

**Шаг 4 сделан — плоский порядок иерархии в `propagate_transforms`** (патч 4, перенесён с
исправлениями). Иерархия `ChildOf` держится массивами в порядке обхода в глубину
(`FlatHierarchy`: родитель раньше потомка, поддерево — непрерывный диапазон слотов), и кадр
проходит их линейно: узел пересчитывается, если изменился сам или пересчитан родитель, — без
обхода индекса связей и подъёма к предкам на каждую изменившуюся сущность. Семантика — ровно
классической дороги, включая узел без `LocalTransform` (PROPAGATE-BLOCKED).

Исправлено против патча:
- **эпоха — своя у каждого вида связей** (`TargetIndex::kind_epoch`) и сдвигается только
  добавлением или удалением пары: в патче она была общей и билась любым despawn сущности с любой
  связью (и даже `take_subjects` без найденной записи), а также перестановкой соседей, которая
  ребра не меняет;
- **ожидание перед пересборкой адаптивно** (`FlatPlan`): не меньше 2 стабильных прогонов; массивы,
  снесённые раньше, чем прослужили два ожидания, удваивают ожидание (до 256), прослужившие восемь —
  половинят. В патче хватало одного стабильного кадра — иерархия, меняющаяся через кадр, платила
  полную пересборку на каждый второй;
- **неудачная пересборка не повторяется** для той же эпохи;
- **параллельность решает объём работы, а не число изменённых узлов** — нашёл сторож
  `propagate_shapes`: 200 сдвинутых корней цепочек по 50 шли последовательно, ×0,54 к HEAD. Работа —
  поддеревья изменённых узлов без изменённого предка; много работы режется на ~4 куска на поток по
  границам поддеревьев, а если поддеревьев меньше — узлы иерархии отдаются классической дороге
  (у неё есть расширение фронта), бездетные к тому времени уже записаны;
- простые (бездетные, без родителя) сущности на плоской дороге разбираются параллельно при
  большом числе изменений (в патче — последовательно);
- `slot_of` при пересборке чистится только по слотам прошлых массивов, не по всем индексам.

Тесты `transform::flat_hierarchy`: фаззер (240 кадров на лесе из ~6000 узлов: фазы правок графа —
смена и снятие родителя, despawn, снятие и возврат `LocalTransform`, новые узлы — и фазы одних
движений: мало, десятая часть, все, ничего) сверяет плоскую дорогу с классической побитово на каждой
сущности каждый кадр; прицельные «одна правка графа между кадрами» (снятие родителя, новый родитель,
despawn родителя), «каскад от двух корней уходит классической дороге», «разрозненные поддеревья
большого леса — параллельно»; правила `FlatPlan` (пересборка один раз, отступление, возврат,
неудача), эпоха `ChildOf` (чужой вид связей и перестановка не двигают, удаление родителя двигает).
Инъекции: эпоха при удалении / добавлении / каскадном удалении пары, обрыв каскада, обход поддерева,
смещения в параллельном куске, разрез по корням, разметка в параллельном проходе, использование
устаревших массивов — все пойманы. Две первоначальные инъекции поведения не меняли и заменены
(свежая матрица родителя равна сохранённой: родитель уже записан в мир; сброс устаревших массивов
срабатывал раньше проверки); `epoch_remove` фаззер сначала не видел — устаревшее окно проявляется,
только если удаление пары последнее перед стабильной фазой, — отсюда прицельные тесты.

Стенды, 6 поочерёдных пар (мкс; `propagate_flat_ab` — медиана 100 кадров после прогрева):

| строка | до | после | × |
|---|--:|--:|--:|
| лес 300×20, сдвинуто 0,1 % | 4.9 | 3.2 | 1.53 |
| лес, 10 % | 145.4 | 74.9 | 1.94 |
| лес, все | 181.9 | 158.7 | 1.15 |
| лес, правится каждый кадр | 4.8 | 4.8 | 1.00 |
| риг 50×200×27 (~280k), 1000 листьев | 287.9 | 109.7 | 2.63 |
| риг, все | 6290.9 | 5072.9 | 1.24 |
| масса 100k + лес, все | 845.8 | 687.8 | 1.23 |
| `propagate_shapes`: масса 100k, все | 753.5 | 787.5 | 0.96 (2/6; в прошлом прогоне 1.10) |
| `propagate_shapes`: цепочки 200×50, все | 259.0 | 236.0 | 1.10 |
| `propagate_shapes`: цепочки, двигаются корни | 131.0 | 89.5 | 1.46 |
| `propagate_shapes`: смешанная, все | 928.5 | 750.5 | 1.24 |

`APEX_PROP_FLAT=0` выключает плоскую дорогу (диагностика, контроль внутри одной сборки).

**Шаг 5 сделан — замер простоя планировщика** (пункт 0 документа о планировщике). Прибор
`apex_core::idle_probe` (`APEX_IDLE_PROBE=1`; выключенный — одно чтение `OnceLock` на регион):
каждая задача стадии исполнителя и каждый лист `par_for_each` пишет свой интервал и поток, регион
сворачивается в эффективность (занятость / (стена × потоки пула)), хвост документа (от конца первой
задачи до конца последней) и **хвост по потокам** (от момента, когда первый поток остался без
задач, до конца). Хвост документа при множестве мелких задач читается ~1 без единого простаивающего
потока — освободившийся поток берёт следующую задачу, — поэтому вывод сделан по второму.

Поправка к документу: `par_skew` и `heavy_compute` идут не через исполнитель, а через
`par_for_each` (`par_split_run_ranges`); через ASD-исполнитель — `schedule` и скошенная стадия
стенда.

Стенд `apex-bench --bin sched_idle`, медианы по 200–400 регионам, два прогона совпали:

| сценарий | потоки | стена, мкс | эффективность | хвост документа | хвост по потокам | задач |
|---|--:|--:|--:|--:|--:|--:|
| `schedule` (параллельно 10–13 кадров из 400) | 4 | 28.8 | 0.39 | 0.47 | 0.06 | 17 |
| | 12 | 25.8 | 0.21 | 0.69 | 0.82 | 49 |
| скошенная стадия (тяжёлая неделимая 13,3 мс) | 4 | 13 226 | 0.50 | 0.96 | 0.67 | 25 |
| | 12 | 13 320 | 0.19 | 0.98 | 0.89 | 73 |
| `par_skew` | 4 | 2 810 | 0.85 | 0.65 | 0.30 | 13 |
| | 12 | 1 138 | 0.85 | 0.67 | 0.33 | 37 |
| `par_skew` ровный | 4 | 2 814 | 0.85 | 0.65 | 0.32 | 8 |
| | 12 | 1 133 | 0.86 | 0.67 | 0.33 | 32 |
| `heavy_compute` | 4 | 1 014 | 0.83 | 0.65 | 0.32 | 8 |
| | 12 | 551 | 0.61 | 0.48 | 0.48 | 16 |

На 2 потоках `par_*` и `heavy_compute` — 0,98.

Выводы:
- **LPT отклонён:** стадия `schedule` почти всегда идёт последовательно (модель стоимости,
  40 мкс), а параллельная длится 20–30 мкс — её съедают накладные rayon, не хвост. В скошенной
  стадии тяжёлая задача — 13,3 мс из 13,3–13,4 мс стены и стартует через 30–60 мкс: длинная
  первой выиграла бы ≤0,5 %. Хвост здесь — неделимость задачи (она пишет ресурс), а не порядок.
- **Простой есть в `par_for_each`:** ~15 % мощности на 4–12 потоках, на ровном контроле столько же —
  не перекос архетипов, а зернистость (~2 листа на поток, стена ≈ два самых длинных листа подряд);
  `heavy_compute` на 12 потоках теряет 39 % — минимальный кусок `dynamic_min_chunk` = 64 строки
  даёт 16 задач на 12 потоков. Это пункт 2 (GSS), но в `par_split_run_ranges` /
  `adaptive_chunk_size`, а не в ASD исполнителя, — следующий шаг A/B против цены лишних листьев.
- Простой реальных стадий движка не мерян: нужен живой прогон с `APEX_IDLE_PROBE=1` (прибор пишет
  сводку в лог раз в ~2 с).

**Шаг 6 сделан — убывающие куски (GSS) в `par_for_each`** (пункт 2 документа о планировщике, но
там, где шаг 5 нашёл простой). Деление пополам (`par_split_run_ranges`) даёт листья числом в степень
двойки не меньше `2 × потоков`, зажатые снизу 64 строками: на 12 потоках это 32 листа (2,7 волны)
или, у `heavy_compute`, 16 листьев на 12 потоков — вторая волна занята на треть. Guided
self-scheduling (Polychronopoulos & Kuck, 1987, `par_utils::par_guided_run_ranges`): строки режутся
на куски `remaining / P`, убывающие к концу до пола в 1/8 ровной доли потока (не меньше 8 строк), и
`P` заборщиков (дерево `rayon::join`, без аллокаций) берут следующий кусок с одного атомарного
счётчика на своей кэш-линии. Поток, которому достался тяжёлый кусок, просто берёт меньше кусков —
хвост равен последнему, самому мелкому куску, а не целому листу.

Стенд `apex-bench --bin par_leaves_ab`: обе политики в одном процессе, поочерёдно по раундам, на
пулах 2/3/4/8/12 потоков, медиана 21 раунда; × = деление / guided (выше 1 — guided быстрее).

| строка | 3 | 4 | 8 | 12 |
|---|--:|--:|--:|--:|
| `heavy_compute` (1000 строк × 100 обращений матрицы) | 1.01 | 1.18 | 1.07 | 1.37 |
| `par_skew` (7000 тяжёлых строк, шесть архетипов) | 1.12 | 1.08 | 1.06 | 1.04 |
| `par_skew` ровный | 1.10 | 0.98 | 1.09 | 1.10 |
| горячий хвост 20k (последние 5 % строк в 40 раз тяжелее) | 1.16 | 1.49 | 2.67 | 2.45 |
| лёгкая 2k (`pos += vel`) | 1.09 | 1.04 | 1.02 | 1.16 |
| лёгкая 20k | 1.05 | 1.07 | 1.04 | 1.03 |
| лёгкая 200k | 1.13 | 1.14 | 1.11 | 1.09 |
| лёгкая 2M | 0.97 | 1.06 | 1.02 | 1.06 |
| лёгкая, шесть архетипов по 10k | 1.02 | 1.23 | 1.08 | 1.02 |

На 2 потоках обе колонки — один и тот же код (деление): разброс 0,98–1,08 — это полоса шума
стенда; две строки ниже 1 в таблице (0,97–0,98) лежат в ней, и в прежних прогонах те же строки были
выше 1 (ровный `par_skew` на 4 потоках — 1,05/1,16/1,14).

Прибор простоя (`sched_idle`, деление → guided): `heavy_compute` на 12 потоках — эффективность
0,62 → 0,90, хвост по потокам 0,48 → 0,11 (листьев 16 → 35); на 4 потоках 0,82 → 0,86;
`par_skew` — 0,83–0,84 → 0,92–0,93, хвост 0,33 → 0,11–0,12. Самая длинная задача guided почти
равна стене — по построению: первый кусок и есть ровная доля потока.

Отклонено тем же стендом:
- **guided с `P = 2 × потоков`** — горячий хвост ×4,1–4,4 на 8–12 потоках, но лёгкая работа
  ×0,65–0,87 (больше кусков — больше заборов счётчика);
- **factoring** (Hummel, Schonberg, Flynn, 1992; партии по `P` кусков `remaining / 2P`) — между
  двумя: на тяжёлых строках вровень с guided (±4 %), на лёгкой ×0,77–0,91;
- **пол в 8 строк** без доли — лёгкая 20k ×0,82 и шесть архетипов ×0,86 на 12 потоках; пол 1/4
  доли отдавал половину выигрыша горячего хвоста (×1,4 против ×2,5 на 12 потоках), 1/16 — снова
  терял лёгкую 2k (×0,82);
- **guided на двух потоках** — ни в одной строке не впереди (деление и так режет четыре ровных
  листа), а лёгкая 2k платит ~0,3 мкс заборов (×0,75, два прогона по 41 раунду). Поэтому на одном
  и двух потоках остаётся деление.

Деление осталось контролем: `APEX_PAR_LEAVES=split` (или скрытый `par_utils::set_leaf_policy`)
режет по-старому на любом пуле. ASD-нарезку исполнителя (равные куски) не трогал: прибор простоя
там не нашёл (стадия `schedule` почти всегда последовательна, хвост скошенной — неделимая задача).
`par_for_each_chunk` (плотные срезы, `compute_par_chunks`) — другая дорога, не менялась.

Гейты: свидетели `par_utils::leaf_policy_tests` (каждая строка ровно раз на 1/2/3/12/64
заборщиках и пяти формах, куски убывают и не ниже пола, решение «guided с трёх потоков», проводка
по политике — guided отдаёт кусок крупнее порога, деление никогда, куски берёт больше одного потока)
и `query::par_leaves` (реальный мир, пулы 2/3/5/12 × обе политики: каждая строка записи ровно раз и
видна `Changed`). Семь инъекций — все пойманы: потерянная первая строка куска, потерянный
последний кусок, пропуск архетипа, пол без доли, guided на двух потоках, проводка всегда в деление,
один заборщик (последнюю поймал только добавленный свидетель «больше одного потока»).

### Часть 2 внешних предложений (2026-12-13)

Документ «Apex ECS предложения по производительности — часть 2» и серия из четырёх патчей
`apex_part2_on_head.zip`, нарезанная поверх `a34484f` (до прибора простоя и GSS). Числа документа
сняты на облачной 2-ядерной машине; каждый патч переснят здесь стендом `struct_ops_ab`
(поочерёдно, 8 пар; A/A: ±2 %, строка `added 1/100k` двухрежимна — 23 или 43 мкс от запуска к
запуску в ОБОИХ бинарях, сравнивать её можно только на порядок). Порядок: 3 → 4 → 2 → 1 (4 берёт
`copy_small` из 3; 1 переносится поверх GSS руками).

**Патч 3 — перемещение между архетипами одним слиянием.** Оба архетипа берутся один раз
(`split_at_mut`), колонки сопоставляются проходом по двум отсортированным спискам компонентов
(инвариант `get_or_create_archetype`; порядок колонок = порядок `component_ids`, на нём же стоит
`column_index`), строка переносится `Column::move_row_to`, мелкие размеры (4/8/12/16 байт) —
`copy_small` без вызова `memcpy`. Документ обещал −5,5 % / −13,7 %; здесь:

| строка | до | после | × |
|---|--:|--:|--:|
| insert + remove, 1 компонент, 10k | 541.1 | 514.6 | 1.05 |
| то же, 4 компонента (104 Б) | 1066.2 | 905.8 | 1.18 |
| `Commands::insert` 10k | 572.8 | 562.9 | 1.02 |
| despawn / spawn (контроль) | — | — | 0.99–1.01 |

Свидетель — `world::archetype_move` (компоненты 1/4/8/12/16/20 байт и ZST, четыре круга
перемещений: каждый байт и оба тика). Инъекции: хвост 12 байт, 16 как 8, 4 как 2, тики
переставлены, «никогда не совпадает», перенос в соседнюю колонку — пойманы; «слияние на шаг
короче» поведения не меняет (компонента больше всех `to_ids` в цели нет) — недействительна.

**Патч 4 — despawn без связей прямой дорогой.** Если у компонентов нет подписок на удаление
(`any_flags`), сущность не цель (`has_target`) и не субъект (новый `SubjectIndex::has_none`),
каскад делал бы только стек и пустые опросы индексов — прямая дорога снимает строку и освобождает id
тем же порядком (сверено с каскадом построчно). Колонка без деструктора (`needs_drop == false`)
закрывает дыру копией последней строки (`copy_small`) без обмена байтами и без вызова пустого drop —
это ускоряет и `remove` компонента. Документ обещал −20…−40 %; здесь больше:

| строка | до (патч 3) | после | × |
|---|--:|--:|--:|
| despawn 10k по порядку, 4 компонента | 377.4 | 227.7 | 1.66 |
| despawn 10k вразброс (установившийся режим) | 335.4 | 212.8 | 1.58 |
| то же с `String` | 543.4 | 327.4 | 1.66 |
| despawn детей `ChildOf` (дорога каскада, контроль) | 337.6 | 328.0 | 1.03 |
| перемещения, spawn, `Commands::insert` (контроль, 12 пар) | — | — | 1.00–1.01 |

Свидетели: `world::despawn_direct_road` (простые, ZST и Drop-колонки после despawn каждой третьей;
субъект `ChildOf` и цель некаскадного `Owns` идут каскадом). Семь инъекций — все пойманы (дорога
без проверки подписок / целей / субъектов, положение перенесённой не записано, нет опускания
водяного знака, копия не в ту сторону, added-тик снят `pop`).

**Патч 2 — блоки по 256 строк для `Added<T>`.** У колонки второй массив границ
(`block_added_ticks`) рядом с границами изменений. Added-тики только дописываются (spawn, вставка
нового компонента, перенос строки) и на месте не переписываются — кроме ограничения возраста, которое
тянет и эти границы, — поэтому ни одна запись их не ведёт: всё делают общий водяной знак (его опускает
`swap_remove`) и досчёт в драйвере до разбиения на листья, как у `Changed<T>`. **Поправка к патчу:**
досчёт сворачивает оба массива ОДНИМ проходом, а не двумя — версия патча стоила первому читателю
`Changed` после спавна 1000 строк +0,8 мкс (×0,68), общий проход дешевле прежнего досчёта одного
массива (×1,13, видимо, векторизуется). 10–14 пар против патча 4:

| строка | до | после | × |
|---|--:|--:|--:|
| `Added<A>`: 1 новая среди 100k | 24.5 | 0.8 | 30.6 |
| spawn 1000 + `Changed<A>` (досчёт новых строк) | 1.70 | 1.50 | 1.13 |
| `Changed<A>`: 1 из 100k (контроль) | 0.80 | 0.80 | 1.00 |
| перемещения, despawn, spawn, `Commands::insert` | — | — | 0.99–1.02 |

Цена — 4 байта на 256 строк ёмкости. Свидетели в `query::block_ticks`: фаззер
`an_added_scan_answers_what_the_row_ticks_answer` (все дороги дописывания и переноса, уход и
возврат компонента, запись, параллельная форма `(&mut T, Added<T>)`, ограничение возраста;
`for_each` и `par_for_each` против построчного чтения), `one_added_row_leaves_every_other_block_skippable`
(пропуск действительно берётся), `the_age_clamp_keeps_both_bounds_above_their_rows`,
`a_block_above_the_watermark_always_may_pass` (защитная ветка, до которой дороги с досчётом не
доходят, — спрошена у состояния напрямую). Шесть инъекций (set вместо raise, нет свёртки added,
границы не размечены, не ограничены по возрасту, ветка «выше знака» снята, нет досчёта) — все
пойманы; две последние — только добавленными свидетелями (первый вариант теста ограничения ничего не
проверял: архетип без новых строк отсекается агрегатом раньше досчёта — тот же класс, что на шаге 3).

**Патч 1 — проба перед параллельностью: взят СУЖЕННЫМ.** Патч: вызывающий поток сам гонит первые
строки порциями 1, 4, 16, … ~2 мкс, экстраполирует остаток и будит пул, только если оценка ≥ 20 мкс;
порог по числу строк остаётся ПЕРЕД пробой. Стенд `par_probe_ab` (лёгкая / средняя / тяжёлая работа,
горячий пул и после 1 мс простоя, 2/4/8/12 потоков, эталон на пуле из одного потока; «до» —
отдельный worktree HEAD) показал на HEAD три вещи:
- лёгкие 1k строк: последовательно 0,6 мкс, параллельно 1,0–7,4 — проба тут нужна;
- **баг HEAD:** 100 строк × 30 мкс на 8–12 потоках идут ПОСЛЕДОВАТЕЛЬНО (4,4 мс против 1,3 мс на 4
  потоках) — меньше 16 строк на поток, и порог по числу строк не знает цены строки; патч этого не
  чинил (его проба стоит после порога);
- безубыточность параллельности растёт с числом потоков: ~0,6 мкс работы на поток пула (1,5 мкс на 2,
  ~8 мкс на 12); после простоя пула — выше.

Полная проба (любой фиксированный порог 2/5/10/20 мкс, проба 0,3/0,5/0,8/2 мкс, порог на поток) на
этом стенде регрессий не избегает: оценка по первым порциям, где постоянная цена вызова (состояние,
сведение, холодный кэш) сравнима с работой, шатается в обе стороны — без поправки завышает (лёгкие
5k уходят в пул и платят и пробу, и пробуждение: ×0,64), с вычетом первого вызова занижает (лёгкие
10k на 8 потоках последовательно: 4,7 → 10,2 мкс), а длинная проба сама становится ценой. Шум стенда
(A/A) на 8–12 потоках ±10–25 %. Поэтому взято только то, что проиграть не может:

- **проба — только для числа строк, которое и так пошло бы последовательно** (не больше одного
  адаптивного куска): первая строка, затем порция 15; в пул уходят остаток, если одна строка уже
  стоит пробуждения (`par_wake_ns_per_worker × потоков`, по умолчанию 600 нс × потоков) или если его
  стоит остаток по темпу порции; решившая пул проба режет остаток мелкими листьями (без пола 64
  строки);
- выше этого числа всё как на HEAD; `par_wake_ns_per_worker = 0` (`APEX_PAR_WAKE_NS=0`) — проба
  выключена; `par_for_each_chunk` не менялся (плотные срезы — лёгкая работа, а проба меняла бы им
  размеры срезов).

| строка (8 пар) | 2 | 4 | 8 | 12 |
|---|--:|--:|--:|--:|
| тяжёлые 60 строк × 3 мкс | 1.92 | 2.82 | 1.89 | 1.88 |
| тяжёлые 100 строк × 30 мкс | (не в зоне) | (не в зоне) | 5.26 | 6.38 |
| лёгкие 150 строк | (не в зоне) | (не в зоне) | (не в зоне) | 0.67 (0,20 → 0,30 мкс) |
| средние 150 строк (~30 нс) | (не в зоне) | (не в зоне) | (не в зоне) | 0.89 (1,6 → 1,8 мкс) |

Цена — +0,1–0,2 мкс на вызов, который остаётся последовательным (один лишний вызов листа и три
чтения часов); строки вне зоны идут кодом HEAD, их разброс — полоса шума A/A. **Открыто** (реестр,
PERF-PROPOSALS-1212, к пункту 3 — Томпсону): выигрыш на крошечной работе выше зоны (лёгкие 1k ×1,1–9)
и после простоя пула (лёгкие 10k ×1,2–2,8) требует порога, который учится на машине и на «горячести»
пула, — фиксированный порог его не даёт.

Свидетели: `par_utils::probe_tests` (каждая строка ровно раз при любом исходе; тяжёлая строка — в
пул после себя, пустые — на месте, средние — по темпу порции) и `query::par_leaves`
(`few_heavy_rows_go_to_the_pool_and_the_probe_can_be_switched_off`,
`a_row_count_past_one_chunk_is_not_probed` — число потоков на реальном мире через ожидание второго
потока). Семь инъекций — все пойманы; одну (выключатель пробы) первый вариант свидетеля пропустил:
его строка ждала второй поток внутри самой пробы, где поток всегда один, — переделан (строки за
пробой), 10 прогонов подряд стабильны.

**Прочее из документа части 2:** «`propagate_static` +30 нс — лечится ранним выходом» — неверно,
ранний выход при пустом списке изменённых уже стоит до плоской дороги; добавка, если она есть, — от
переноса выросшего `TransformScratch` из ресурса и обратно (30 нс за кадр, не задача). Лист
`par_for_each` не векторизуется (на 40 % медленнее `for_each` на строку лёгкой работы) и `get_by_id`
в 1,5–2,5 раза быстрее `get` — в реестр (PERF-PROPOSALS-1212).

**Сверка criterion 3-way перед пушем (2026-12-13, HEAD `0df53b4`, bevy 0.18.1, legion 0.4.0).**
`tools/bench_baseline.ps1` против снимка `274b09b`: «no regression», медианный дрейф эталонов
+2–3 % (машина та же). Пачка против снимка: despawn −48 %, simple_insert −29 %, heavy_compute −26 %,
changed_iter −17 %, spawn_wide −10 %, schedule −8 % (28,1 мкс; цель 26,6). Против настоящего «до»
(`a34484f`, поочерёдно 4–8 раундов) все группы 0,99–1,02.
**Под порогом 20 % прибор показал два дрейфа уже запушенного кода** — `relations` +14 % и
`propagate_static` +13 % к снимку. Бисекция по точкам окна (`415bc30`, `4a860c9`, `bf6b35d`,
`75cf61d`, `a34484f`; стенды в окне не менялись) назвала один коммит — `a34484f` (плоская иерархия):
propagate_static 101 → 114 нс, relations 584 → 650 мкс. Обе причины — его, и обе не в алгоритме:
- эпоха вида связи бралась из глобального атомарного счётчика (`fetch_add`) на КАЖДОЕ добавление
  пары — 10k детей платили ~6 нс за атомик ради эпохи, которую `propagate_transforms` читает раз
  за кадр. Теперь ленивая: правка пишет метку «устарела», свежий номер берёт первое чтение после
  неё (`compare_exchange`, читатели через `&self` сходятся на одном значении);
- `FlatHierarchy` (10 векторов + план, ~310 байт) лежала внутри `TransformScratch`, который кадр
  дважды переносит из ресурсов и обратно — статический кадр тоже. Теперь в `Box`. Здесь же выше
  эта добавка была названа «не задачей» — прибор поправил: 13 % кадра, вся работа которого —
  доказать, что работы нет.
После (поочерёдно, 6 раундов против `0df53b4`): propagate_static 113 → 102,5 нс (×0,91, уровень до
`a34484f`), relations 650 → 611 мкс (×0,94; остаток внутри собственного разброса стенда 548–650),
propagate 0,99. Три инъекции в ленивую эпоху (правка не метит; чтение не закрепляет; метка
отдаётся как эпоха) — пойманы (7 / 8 / 21 тест). Ядро 729 / 0, clippy net-neutral, движок
`check --all-targets` зелёный, фильтрованный рендер 119 / 0.

**Эталон — bevy 0.20.1 (`c8c442b`), снимок переснят.** Стенд собрался на 0.20 без правок, тесты
честности 8 / 0. Снимок — второй из двух полных прогонов (первый держал выброс `propagate/apex`
287 мкс; перепроверка 250–256). Стоянка против bevy 0.20 (× = во сколько раз мы быстрее):
changed_iter_static ×237, changed_iter_frag ×10,1, events_frame_loop ×2,78, despawn_recursive
×2,25, events ×2,24, despawn ×2,21, commands_spawn ×2,13, add_remove ×1,39, changed_iter ×1,23,
heavy_compute ×1,14, schedule ×1,12, get_component ×1,09, spawn_wide ×1,07, relations ×1,02;
паритет — simple_iter / wide_iter 0,99; позади — simple_insert 0,97, commands_insert 0,96,
events_frame_idle 0,75, fragmented_iter 0,63 (TECH_DEBT STANDING-BEVY020). Сдвиг самого bevy при
переходе 0.18 → 0.20 (legion как контроль машины ±5 %): вставка −11…−16 % (simple_insert,
add_remove), despawn +9 %, events_frame_loop +24 %, changed_iter +12 %.

**Почему `fragmented_iter` позади bevy (0,63×) — прибор `--bin frag_profile`.** Один запрос на
лестнице форм (1×1, 1×520, 26×20, 26×1, 128×4, 128×1; запись/чтение; `for_each_mut` и `iter_mut`)
для обоих движков в одном прогоне; цена строки = (1×520 − 1×1)/519, архетипа = (128×1 − 1×1)/127.
| нс | apex | bevy 0.20 |
|---|--:|--:|
| вызов (1 строка, запись) | 17–19 | 3,7 |
| пустой вызов (`query_mut`) | 7,5–7,8 | 3,0 |
| архетип, запись | 7,05–7,34 | 1,53 |
| архетип, чтение | 2,9–3,2 | 1,24 |
| строка, запись (`for_each`) | 0,07 | 0,08 |
| строка, запись `iter_mut` | 0,77–0,81 | 0,45 |
Кандидаты выключались по одному поверх сохранённых копий (3 прогона на вариант, минимум; HEAD
дважды — 219 и 219 нс): без закрытия тиков блоков 191 (архетип 5,81); плюс колонка без поиска
(в приборе `Data` всегда колонка 0) — **141** (2,56); плюс без записи тика строки — 121 (2,19).
`assert` покрытия блоков и `assert_no_self_alias` — по нулям. Итог: поиск колонки 3,25 нс и
закрытие тиков 1,5 нс на архетип покрывают почти весь разрыв по архетипам; цена вызова (+13–15 нс)
не разложена; `iter_mut` медленнее bevy и на строку (0,8 против 0,45 нс) — отдельно.

**Починка поиска колонки — взята, но `fragmented_iter` она НЕ лечит.** У архетипа прямой массив
«`ComponentId` → колонка» (`Box<[u16]>`, длина = наибольший id + 1) вместо линейного прохода по
`component_ids` (и `FxHashMap` у архетипов шире восьми). Прибор обещал 219 → 193 нс, но в бинаре
criterion картина другая — **один и тот же код раскладывается по-разному в разных бинарях**, и
цена архетипа там упирается не в поиск. Чистое сравнение (оба бинаря из одних зависимостей,
конфигурация гейта `bevy legion`, короткий режим, 3 раунда): changed_iter **0,755**,
get_component **0,903**, changed_iter_frag 0,939, add_remove / commands_spawn / spawn_wide /
commands_insert 0,98; fragmented_iter 1,027 и events_frame_loop 1,045 — шум раскладки (события
архетипов не касаются вовсе). Варианты в бинаре criterion (без bevy, 3 раунда): прямой массив
198 против 197 нс HEAD; **без закрытия тиков блоков — 169 (0,86)**; `#[inline(never)]` на
`advance_archetype` — 209. Закрытие тиков — сознательная цена блочных тиков (~1 нс на архетип:
граница блока и агрегат колонки); поднимать границы заранее нельзя — система, берущая `&mut` и
меняющая две строки из 100k, пометила бы все блоки и отняла у `Changed` пропуск. Урок для
прогонов: сравнение двух бинарей с РАЗНЫМИ зависимостями (bevy 0.18 против 0.20) дало
`fragmented_iter` +7 % и `changed_iter` −24 % вперемешку — первое оказалось раскладкой, второе
настоящим; сравнивать только сборки из одних зависимостей. Тест
`column_index_answers_present_absent_and_out_of_range_ids`; три инъекции (отсутствующий
компонент читается колонкой; соседние колонки перепутаны; `has_component` — «да» в пределах
массива) — пойманы (20 / 212 / 5 тестов, третья ещё и роняет бинарь). Ядро 730 / 0, clippy
net-neutral, движок `check --all-targets` зелёный, фильтрованный рендер 119 / 0.

**Вызов и диспетчеризация архетипа разложены (2026-12-13).** Прибор `frag_profile` теперь гоняет и
запись с продвижением тика перед каждым вызовом (колонка `w-tick`): ячейка criterion тик не двигает,
и каждая запись после первой застаёт границы изменений уже на текущем тике, а расписание двигает
часы между стадиями — настоящий проход записи их поднимает. Решение, выигрывающее только на
неподвижном тике, — подгонка под стенд.
- **Вызов: 7 нс сидели не в работе, а в срыве пересылки записи в загрузку.** Микроприбор (0 / 1 / 2
  совпавших архетипа; построение отдельно, `for_each` на заранее построенном запросе отдельно):
  построение 7,8 нс (bevy 3,0), `for_each` на готовом запросе 1,4 / 3,2 / 4,6 нс — как у bevy; а
  вместе «построить → пройти» первый архетип стоил +9 нс, второй +1. `from_state_parts` копировал ids
  состояния в `SmallVec` запроса (4-байтные записи), запрос возвращался 192-байтной структурой
  (16-байтные переносы), и первый архетип тут же читал `ids[0]` — широкая загрузка поверх узких
  записей не пересылается и ждёт их отставки. При нуле архетипов ids не читаются — и штрафа нет.
  Выключение проверки алиасинга, копия через `from_slice`, `assert` покрытия блоков — по нулям.
  **Починка:** `IdSrc` — запрос из `QueryState` ОДАЛЖИВАЕТ ids (как уже одалживал список архетипов,
  `StateSrc`), разовый держит свои. Построение 7,8 → 3,2 нс, чтение 1×1 16,8 → 4,2 нс (bevy 4,6),
  запись 1×1 20,8 → 9,7 нс (bevy 3,7). На 26×20 срыв перекрывался работой архетипов и почти не
  виден — но маленький запрос (система над десятком сущностей) теперь на уровне bevy.
- **Архетип: охранник `ScopedState` стоил, пока в цикле строк было ребро паники.** Плотный проход
  брал сущность индексом `entities[offset]`, который компилятор не доказывает, — проверка границ в
  хвосте цикла это вызов, способный раскрутить стек, и ради посадочной площадки охранника состояние
  писалось в память на каждом архетипе. Итерация по срезу (`entities.iter().enumerate()`, как уже
  было в параллельном листе) убирает ребро: 26×20 194 → 170 нс, с тиком 215 → 195 — ровно столько
  же, сколько давало удаление охранника целиком (вариант «settle явным вызовом» 171 нс), а settle при
  панике остаётся (тест `a_panic_mid_archetype_still_settles_the_aggregate`).
- **Остаток поверх этого (26×20, без тика / с тиком):** `assert` ~3 / 0; **settle 28–31 / 56 нс**;
  запись тика строки 28 / 24 — честная: bevy за свою платит столько же (113 против 82 нс с
  `bypass_change_detection`); без settle и записи тика — 111 / 117 при bevy 110 со своей записью.
  Значит, разрыв = settle + ~1 нс на архетип, рассыпанная по раскладке.
- **Отклонено числами:** проверка «граница и агрегат уже на тике» до цикла строк (26×1 −22 нс,
  26×20 ноль); короткий путь settle для одного блока перед общей петлёй — с чтением границы блока
  и с чтением агрегата (оба +10 нс: дело не в загрузке из отдельного выделения, а в форме кода);
  холодный вынесенный медленный путь settle (без тика −20, **с тиком +45 нс** — вызов на каждом
  архетипе настоящего кадра); признак ZST и вынос инвариантов цикла в локальные (шум, с тиком
  хуже); `get_unchecked` сущности в фильтрованных проходах (тот же класс «ребро паники в цикле») —
  `changed_iter_frag` 318 → 381 нс, `changed_iter` +4 % лоб в лоб: класс в фильтрованные проходы не
  переносится. Поднять границы ДО цикла нельзя по-прежнему: проход, не записавший ничего
  (`set_if_neq`), пометил бы все блоки.
- **Criterion** (оба бинаря из одних зависимостей, конфигурация гейта, короткий режим, 3 раунда,
  против `c3a2a3c`): changed_iter_static **0,394** (15,6 → 6,1 нс — весь стенд и есть вызов),
  changed_iter_frag **0,809**, fragmented_iter **0,891** (214 → 190 нс), changed_iter 0,952,
  остальные 9 групп 0,986–1,009. Тест `query_state_hands_every_element_of_a_shape_its_own_column`
  (форма из трёх ids с фильтром через `QueryState`, обратный порядок формы, `get`, поздняя
  регистрация компонента) — до него инъекция «ids в обратном порядке» не ловилась НИКЕМ (392 / 0);
  с ним — роняет бинарь на своём тесте. Инъекции «сущности плотного прохода в обратном порядке» и
  «охранник без settle» — пойманы (5 / 1 тест).

### Хвост блочных тиков: Miri и restore (2026-12-15)

Пункт 1 PERF-PROPOSALS-1212. Кода ядра не меняли, только стенды.
- **Miri Tree Borrows** (`-Zmiri-tree-borrows -Zmiri-disable-isolation -Zmiri-ignore-leaks`) по
  `query::block_ticks`: 7 passed, 0 UB. Фаззеры `Changed` и `Added` под `cfg(miri)` идут на 600
  строках и 6 раундах (три блока; листья 37–100 строк поперёк блоков), так что под Miri идут и
  параллельное сведение формы `(&mut T, Changed<T>)`, и досчёт в драйвере до разбиения.
- **Restore.** Пишет колонки через `World::insert_dyn`: у свежей сущности — дописывание над
  отметкой (`push`), у найденной apply-back — замена на месте (`replace_at` → `write_at`, обычно
  ниже отметки, где граница поднимается самой записью). Дорога добавлена в оба фаззера; плюс
  интеграционный тест `restored_rows_are_seen_by_the_block_bounds_of_changed_and_added` (настоящие
  `restore` и `restore_merge_with`, `for_each` и `par_for_each`, отметка внутри блока, куда ложатся
  дописанные строки). Дефекта нет.
- **Инъекции** (поверх копии, откат `cp` + `touch`): J1 — досчёт не поднимает блок, внутри которого
  отметка; J2 — `write_at` не поднимает свой блок. Обе пойманы обоими фаззерами и тестом restore
  (J1 — после restore, J2 — после apply-back).
- **Урок стенда.** Первая версия теста restore J1 не ловила: скан, у которого агрегат колонки не
  показывает изменений, пропускает архетип без досчёта, отметка оставалась на 0, и после restore все
  блоки пересобирались целиком — ветка «поднять блок с отметкой» не работала. Стенд, проверяющий
  отметку, сначала доводит её до конца колонки сканом, который находит изменение.

## Приложение: верификация утверждений памяти агента (код ↔ память)

| Утверждение памяти | Вердикт |
|---|---|
| Lease-аллокатор (TD-39), ретирование gen==MAX (W3-3) | ✓ подтверждено (entity.rs:89-239, 357-368) + найдена дыра B2 |
| Страж size_of::<Command>()≤48, spawn_bundles_bulk, FIFO | ✓ (commands.rs:197-200, 557-589) |
| col_indices decl-order фикс + регресс-тест | ✓ для spawn_many (world.rs:928, тест :3778); bulk-путь БЕЗ зеркального теста |
| despawn_recursive делегация в despawn | ✓ (relations.rs:775-790) |
| Relations: 2 индекс-вставки, каскад стеком, warn на мёртвых | ✓ (relations.rs:227-409, 590-620; world.rs:1369-1457) |
| TD-37 гейты ASD | ✓ частично — дыра пустого access (D2) |
| independent() детерминированный | ✓ (lib.rs:1396-1421, 2199-2242) |
| TD-52 per-stage окно по exec-index | ✓ (lib.rs:2334-2344) + 2 оговорки (D6) |
| has_row_filter/fetch_item_unchecked контракт | ✓ согласован по всем in-crate формам |
| match_verified | ✓ корректен во всех трёх режимах |
| par_for_each на rayon::iter::split | ✗ ПАМЯТЬ ВРЁТ — в коде фикс-чанкинг (работа потеряна, §7) |
| propagate widen-then-descend + parallel write | ✓ алгоритм; ✗ контракт дизъюнктности нарушаем циклами/мульти-родителем (C4) |
| «Часть перф-работы потеряна» | ✓ подтверждено и закрыто расследованием §7 |
