# Кампания: резерв имён и публикация на crates.io (ApexForge_ECS)

> **🗄 АРХИВ — кампания ЗАКРЫТА 2026-12-15.** Заморожен; правки не вносить.
>
> **Что сделано:** все 10 крейтов ядра на crates.io, собраны из коммита `fdf76e1`. Версии `0.1.0`:
> `apex-ecs` (фасад), `apex-core`, `apex-macros`, `apex-scheduler`, `apex-serialization`,
> `apex-isolated`, `apex-scripting`, `apex-hot-reload`. Бренд-имена `apexforge` и `apexforge-ecs` —
> `0.0.1`. Публиковал пользователь (Часть C): пять крейтов одной командой 2026-12-15 в 00:42 UTC,
> после ответа crates.io 429 (лимит на новые имена) остальные пять — по одному в 08:12–08:13 UTC.
> docs.rs собрал документацию всех десяти. Часть A (метаданные, фасад, плейсхолдеры,
> `proc-macro-crate`, гейт-крейт `apex-release-check`) — `bde383c`, `45a6e04`; решения B — §4.
> **Где теперь истина:** релизная секция `[0.1.0]` в `CHANGELOG.md`; гейты публикуемости —
> `crates/apex-release-check`; документация — книга (ADR-026). Следующие версии требуют токена с
> правом `publish-update` и пробы в чистом `CARGO_TARGET_DIR` (C-4).
>
> *Ниже — план в том виде, в каком он закрыт.*
> **Руководство («волна 5») — кампания `plans/archive/DOCS_BOOK.md` (ADR-026, закрыта 2026-12-14): книга `book/`,
> по-английски, код из запускаемых тестов. Передано 2026-12-14 (Д.9): книга покрывает темы старого
> руководства, оно удалено; README в корне есть (A-7 — осталось поле `readme` в крейтах). Открыты в
> DOCS_BOOK: Д.2 (Pages — включает пользователь) и Д.10 (русский перевод) — публикацию не блокируют.**
> **Момент старта — за пользователем.** Решение (2026-07-05): резервируем/публикуем ПОСЛЕ полировки
> всех волн API_GOLDEN_PATH (в частности волны 5 — руководство), «профессионально, под руководством
> ассистента». До первого релиза ломать имена бесплатно; после публикации любой ренейм = major-bump —
> поэтому naming/prelude/deprecated-дисциплина (волны 3/4/P) закрыта ДО этой кампании (сделано).
>
> **Разделение труда (по договорённости):** всё, что готовится **внутри крейтов** (метаданные,
> LICENSE, README, dry-run) — делает ассистент (Часть A). Всё, что требует **аккаунта/секретов/
> необратимой публикации** — делает пользователь по пошаговой инструкции (Часть C), решения продукта —
> Часть B. Связано: `decisions/ADR-004-api-golden-path-canon.md` (Р-2 брендинг + свободные имена;
> план в `plans/archive/API_GOLDEN_PATH.md`), `docs/CONVENTIONS.md`.

---

## 0. TL;DR

Ядро функционально и по API готово к публикации, но **метаданными — нет**: `cargo publish` СЕЙЧАС
падает по двум жёстким причинам (ни у одного крейта нет `description`; path-зависимости без `version`).
Плюс нет LICENSE-файла, README, продуктовых метаданных (keywords/categories/repository). Кампания
доводит метаданные до publish-ready, резервирует бренд-имена (`apexforge-ecs`, `apexforge`, `apex-ecs`)
и публикует 7 крейтов ядра в топологическом порядке. **crates.io-имена проверены свободными 2026-07-05**
(Р-2): `apexforge-ecs`, `apexforge`, `apex-ecs`, `apex-core`, `apex-scheduler`, `apex-serialization`,
`apex-macros`, `apex-isolated`, `apex-scripting`, `apex-hot-reload`, `apex-graph` — все 404/FREE.

---

## 1. Текущее состояние (аудит 2026-07-05)

**Жёсткие блокеры (publish падает):**
1. **Ни у одного крейта нет `description`** — crates.io требует непустой `description`. (10 из 10
   Cargo.toml без него.)
2. **Path-зависимости без `version`** — при публикации path вырезается, нужен `version`. Пример:
   `apex-core = { path = "../apex-core" }` → должно стать
   `apex-core = { path = "../apex-core", version = "0.1.0" }`. Иначе publish зависимого крейта падает.

**Мягкие (не блокируют publish, но обязательны для профессионального релиза):**
3. **Нет `LICENSE`-файла** (в `[workspace.package]` заявлен `license = "MIT"`, но текст-файла нет).
4. **Нет README** и поля `readme` — это лендинг крейта на crates.io/docs.rs.
5. `authors = ["You"]` — плейсхолдер (поле устаревшее, но чинить).
6. Нет `repository`, `keywords` (≤5), `categories` (из фикс-списка crates.io), `homepage`,
   `documentation` (по умолчанию docs.rs — ок), `rust-version` (MSRV).
7. `apex-examples` / `apex-bench` **не должны публиковаться** → `publish = false`.
8. Умбрелла-крейты `apexforge-ecs` / `apexforge` / `apex-ecs` **не существуют** — нужна стратегия
   (фасад-реэкспорт vs squat-плейсхолдер) — см. Часть B.

**Известные факты:**
- Версия воркспейса — `0.1.0` (единая, `[workspace.package]`). Гайд местами говорил «0.3.0» — это
  была ошибка дока (правится волной 5).
- Rust toolchain разработки — 1.95.0. MSRV формально не установлен (см. B-6).
- Git-remote: `https://github.com/StanislavMal/apex-ecs` (для поля `repository`).

---

## 2. Порядок публикации (топологический, по факту графа зависимостей)

`cargo publish` — по одному крейту; зависимость должна УЖЕ быть на crates.io. Граф (внутренние deps):

```
apex-macros  (proc-macro, без внутр. deps)   ─┐
apex-core        → apex-macros                │
apex-serialization → apex-core                │
apex-scheduler   → apex-core                  │
apex-scripting   → apex-core, apex-macros     │
apex-isolated    → apex-core, apex-scheduler  │
apex-hot-reload  → apex-core, apex-serialization
apex-ecs (фасад) → все семь (apex-scripting — под фичей `scripting`)
apexforge, apexforge-ecs → ничего (плейсхолдеры 0.0.1)
apex-examples / apex-bench / apex-test-dir / apex-wasm-smoke / apex-release-check / book/code
                 → publish = false (НЕ публикуются; гейт `exactly_the_release_crates_are_published`)
```

**Линейный порядок публикации (7 крейтов; `apex-graph` 2026-12-14 стал частным модулем
планировщика — PUBLIC-SURFACE; до того стоял `publish = false` при зависимом публикуемом планировщике):**
1. `apex-macros`
2. `apex-core`
3. `apex-serialization`
4. `apex-scheduler`
5. `apex-scripting`
6. `apex-isolated`
7. `apex-hot-reload`
8. фасад `apex-ecs` — последним из настоящих (зависит от всех).
9. плейсхолдеры `apexforge`, `apexforge-ecs` (ни от чего не зависят — в любой момент).

С Cargo 1.90 этот порядок делает сам `cargo publish --workspace`: публикует члены воркспейса по графу
и после каждого ждёт, пока crates.io его проиндексирует (§5, C-5). Ручной порядок — только для
повтора после сбоя посередине.

---

## 3. Часть A — подготовка ВНУТРИ крейтов (задачи ассистента)

> Выполняется когда пользователь даёт старт кампании (после полировки волн). Каждый шаг — свой коммит,
> гейты как обычно (workspace build + tests + clippy net-neutral + goldens byte-identical).

- **A-1. Метаданные `[workspace.package]`** (наследуются крейтами через `.workspace = true`): добавить
  `repository = "https://github.com/StanislavMal/apex-ecs"`, `rust-version = "<MSRV>"` (см. B-6),
  заменить `authors` (см. B-3), при желании `homepage`/`documentation`. `license = "MIT"` — оставить.
- **A-2. `description` на каждый публикуемый крейт** (уникальный, ≤ ~120 симв., EN — это код-метадата).
  Черновики (на утверждение B-4):
  - `apex-macros` — "Derive macros for the Apex ECS (Component, Bundle)."
  - `apex-core` — "Archetypal ECS core: entities, components, queries, relations, events, snapshots."
  - `apex-serialization` — "World snapshot/restore and prefab serialization for the Apex ECS."
  - `apex-scheduler` — "Cost-model system scheduler for the Apex ECS."
  - `apex-scripting` — "Lua scripting integration for the Apex ECS."
  - `apex-isolated` — "Isolated-world bridge (cross-thread messaging) for the Apex ECS."
  - `apex-hot-reload` — "Hot-reload support for the Apex ECS."
- **A-3. `version` на все внутренние path-deps** — `{ path = "…", version = "0.1.0" }` во всех Cargo.toml
  (apex-core/scheduler/serialization/isolated/hot-reload/scripting). Хранить path И version: локальная
  сборка идёт по path, публикация — по version.
- **A-4. `keywords` (≤5) + `categories`** (из фикс-списка crates.io: напр. `game-development`,
  `data-structures`, `concurrency`, `simulation`) на каждый крейт — черновик на утверждение B-5.
- **A-5. `publish = false`** в `apex-examples` и `apex-bench`.
- **A-6. LICENSE.** Положить `LICENSE` (MIT, с правообладателем/годом из B-3) в корень; при отдельной
  публикации каждый крейт включает файл (либо `license-file`, либо копия — уточнить при A).
- **A-7. README.** Корневой `README.md` (лендинг репо) + `readme`-поле. По желанию — короткий per-crate
  README; минимально — общий с указанием `readme = "../../README.md"` (проверить, что cargo включит).
- **A-8. Умбрелла-крейт(ы)** — по решению B-1 (создать фасад или пропустить до squat).
- **A-9. `cargo publish --dry-run -p <crate>`** по каждому крейту (в порядке §2) — валидирует упаковку,
  метадату и что в архив не попадает лишнее (проверить `cargo package --list`). Ошибки чиню на месте.
  Это финальный гейт готовности Части A. `--dry-run` НЕ загружает ничего и не требует токена.

**✅ Часть A сделана 2026-12-14** (решения B — §4). Что получилось и где теперь истина:
- A-1/A-3: `[workspace.package]` — `authors`, `license`, `repository`, `homepage` (книга), `readme`;
  межкрейтовые зависимости — в `[workspace.dependencies]` с `path` + `version` (поднимать версию — там).
  `rust-version` не заявлен (B-6).
- A-2/A-4: тексты и наборы B-4/B-5 — в манифестах крейтов.
- A-5: публикуются ровно 10 крейтов (7 + фасад `apex-ecs` + плейсхолдеры `apexforge`/`apexforge-ecs`
  `0.0.1`), остальные `publish = false`.
- A-6: `LICENSE` (MIT, B-3) в корне и копией в каждом публикуемом крейте (MIT требует текст в копии).
- A-7: `readme` — корневой README; у плейсхолдеров свой короткий.
- A-8: фасад `apex-ecs` — корень = `apex-core`, модули `scheduler`/`serialization`/`isolated`/
  `hot_reload`/`scripting` (фича `scripting`: Lua из C-исходников), `prelude` = прелюдии ядра и
  планировщика. Derive-макросы находят путь сами (`proc-macro-crate`: сам крейт, переименование,
  фасад), ручной путь — `#[apex(crate = path)]`.
- **Гейт:** крейт `crates/apex-release-check` (не публикуется) — программа на одном фасаде (derive,
  `#[require]`, generic, `system!`, `Scriptable`), compile-fail на `#[apex(...)]`, и манифесты по
  `cargo metadata`: ровно эти 10 публикуются, у каждого метаданные и LICENSE = корневой, зависимости
  на публикуемые — с версией.
- A-9: `cargo publish --workspace --dry-run` 2026-12-14 — зелёный: 10 крейтов упакованы и собраны из
  пакетов (apex-core 74 файла, 1,5 МиБ; фасад и плейсхолдеры — по 7), предупреждений, кроме
  «aborting upload due to dry run», нет. Инъекций по гейту `apex-release-check` — 7, пойманы все 7.
Реальная загрузка — Часть C (пользователь).

---

## 4. Часть B — решения, которые нужны от пользователя (продукт)

- **B-1. Стратегия бренд-имён `apexforge-ecs` / `apexforge` / `apex-ecs`.** Варианты:
  (а) **умбрелла-фасад** — создать крейт `apexforge-ecs` (или `apex-ecs`), который реэкспортирует
  golden-path (`pub use apex_core::prelude::*` и т.п.) = «батарейки в комплекте», один `use`; бренд
  `ApexForge_ECS` получает реальный крейт-вход; (б) **squat-плейсхолдер** — опубликовать пустой `0.0.1`
  «name reserved», заполнить позже; (в) **не резервировать** бренд-имена сейчас. Рекомендация: (а) для
  `apex-ecs` как умбрелла + (б) squat для `apexforge-ecs`/`apexforge` (бренд, могут понадобиться позже).
  ⚠ derive-макросы генерируют пути `::apex_core` / `::apex_scripting` — через фасад без прямой
  зависимости на эти крейты они не соберутся; при фасаде — реэкспорт под теми же именами или путь
  крейта в атрибуте (как `#[bevy_ecs(...)]`). Решить вместе с B-1 (перенесено из DOC-INTERNAL-REFS).
  **✅ Решено пользователем 2026-12-14: по рекомендации** — `apex-ecs` = фасад-реэкспорт, `apexforge-ecs`
  и `apexforge` = плейсхолдеры `0.0.1`. Имена проверены свободными ещё раз 2026-12-14 (все 10 — 404).
- **B-2. Момент резерва.** Публиковать реальные `0.1.0` сразу после Части A, ИЛИ сначала squat-резерв
  всех имён (`0.0.0`), а реальный релиз — позже. Squat защищает имена немедленно; реальный релиз
  привязывает `0.1.0`-контракт (breaking changes после = major).
  **Черновик ассистента 2026-12-14 (правится до Части C):** сразу настоящие `0.1.0` — 7 крейтов + фасад
  `apex-ecs`, одновременно плейсхолдеры `apexforge`/`apexforge-ecs` `0.0.1`; отдельного squat `0.0.0` для
  настоящих имён нет (имена свободны, Часть A — один заход, пустой резерв дал бы ненастоящую версию в
  истории). ⚠ Поправка к тексту выше: по semver у `0.x` ломающее изменение = минорная версия
  (`0.1` → `0.2`), не major — `0.1.0` почти ничем не связывает.
- **B-3. Идентичность автора и правообладатель LICENSE.** Имя + email для `authors`/copyright
  (сейчас плейсхолдер `["You"]`; git-автор — `stanislav_m` / `allrightsm@gmail.com`).
  **✅ Решено пользователем 2026-12-14:** `authors = ["Stanislav Malinovsky <allrightsm@gmail.com>"]`,
  LICENSE (MIT) — `Copyright (c) 2026 Stanislav Malinovsky` (2026 — год первого коммита, 2026-04-18).
- **B-4. Тексты `description`** — утвердить/поправить черновики A-2 (продуктовый голос).
  **Черновик ассистента 2026-12-14 (правится до Части C; бренд в описаниях — «ApexForge ECS»):**
  - `apex-ecs` — "ApexForge ECS: an archetype ECS with entity relations, world snapshots, Lua scripting and isolated worlds - one crate, one prelude."
  - `apex-core` — "Archetype ECS core: world, entities, queries with change detection, resources, events and entity relations."
  - `apex-macros` — "Derive macros for ApexForge ECS (Component, Bundle, Scriptable); use them through apex-core and apex-scripting."
  - `apex-scheduler` — "Parallel system scheduler for ApexForge ECS: stages, explicit ordering, conflict-free batches from declared access."
  - `apex-serialization` — "Save and load ECS worlds: whole-world snapshots, diffs between them, and prefabs of entity hierarchies."
  - `apex-scripting` — "Lua 5.4 scripting for ApexForge ECS: systems written in Lua and reloaded without a rebuild."
  - `apex-isolated` — "Isolated ECS worlds, each with its own scheduler, that exchange events over channels."
  - `apex-hot-reload` — "Hot reload of data files - configs and prefabs - into a running ApexForge ECS world."
  - `apexforge`, `apexforge-ecs` — "Name reserved for the ApexForge project. The ECS is published as `apex-ecs`."
- **B-5. `keywords`/`categories`** — утвердить набор A-4 (влияет на находимость).
  **Черновик ассистента 2026-12-14 (правится до Части C):**
  - `apex-ecs` — ecs, gamedev, archetype, entity-component, game-engine / game-development, game-engines, simulation, concurrency, data-structures
  - `apex-core` — ecs, gamedev, archetype, entity, component / game-development, data-structures
  - `apex-macros` — ecs, derive, gamedev / development-tools::procedural-macro-helpers, game-development
  - `apex-scheduler` — ecs, scheduler, parallel, gamedev / game-development, concurrency
  - `apex-serialization` — ecs, serialization, snapshot, prefab, gamedev / game-development, encoding
  - `apex-scripting` — ecs, lua, scripting, gamedev / game-development
  - `apex-isolated` — ecs, channels, multithreading, gamedev / game-development, concurrency
  - `apex-hot-reload` — ecs, hot-reload, config, gamedev / game-development, config
- **B-6. MSRV (`rust-version`).** Зафиксировать минимальную Rust-версию (напр. `1.80`?) — потребует
  прогон на этой версии (ассистент проверит), либо не заявлять MSRV в первом релизе.
  **✅ Решено пользователем 2026-12-14: не заявлять** (`rust-version` в первом релизе нет).
- **B-7. Публичность репозитория.** `repository`-ссылка ведёт на GitHub — репо должен быть публичным к
  моменту релиза (сейчас проверить). Приватный repository-URL в метадате = битая ссылка на crates.io.
  **✅ Проверено 2026-12-14: репозиторий публичный** (`gh repo view` → PUBLIC; на нём же Pages книги).

---

## 5. Часть C — пошаговая последовательность действий ПОЛЬЗОВАТЕЛЯ

> Эти шаги ассистент выполнить не может (аккаунт, секретный токен, необратимая публикация). Выполняются
> ПОСЛЕ зелёной Части A. Публикация крейта **необратима** (можно только `yank`, но имя+версия заняты
> навсегда) — поэтому дежурит ассистент, а «кнопку» жмёт пользователь.

**C-1. Аккаунт crates.io.** Зайти на https://crates.io → «Log in with GitHub» (под аккаунтом
`StanislavMal`). В https://crates.io/settings/profile подтвердить email (без верифицированного email
publish запрещён).

**C-2. API-токен.** https://crates.io/settings/tokens → «New Token». Для первой публикации дать scope
`publish-new` + `publish-update` (можно ограничить конкретными crate-паттернами `apex-*`, `apexforge*`).
**Токен — секрет, показывается один раз.** Скопировать.

**C-3. Логин локально.** В терминале (в любой папке):
```
cargo login <вставить-токен>
```
Токен сохранится в `~/.cargo/credentials.toml` (в репозиторий НЕ коммитить — его там и нет).

**C-4. Проверка перед загрузкой** (ассистент уже прогнал, но перед реальной — ещё раз, из корня
`apex-ecs`, на чистом дереве — без незакоммиченных правок), в PowerShell, **в чистом каталоге
сборки**:
```
Remove-Item -Recurse -Force target/publish-check -ErrorAction SilentlyContinue
$env:CARGO_TARGET_DIR = "target/publish-check"
cargo publish --workspace --dry-run
```
Должно завершиться без ошибок: упакованы и собраны все 10 крейтов.
**✅ 2026-12-15:** проба в чистом `target/publish-check` на `fdf76e1` — все 10 упакованы, собраны и
дошли до загрузки (CI на том же коммите зелёный, run #56).

⚠ **Почему чистый каталог.** Проверка собирает каждый крейт против УПАКОВАННЫХ соседей, а cargo
считает пакет реестра неизменным при той же версии: в общем `target/` он берёт `apex-core 0.1.0`,
собранный в ПРОШЛОЙ пробе, сколько бы ядро ни менялось с тех пор. Найдено 2026-12-14: после `84048a1`
проба в общем `target/` упала на `apex-scheduler` («нет `ReleasedEventCursor` в `apex_core`» — тип,
которого в старом ядре не было), в чистом — все 10 зелёные. Обратный случай опаснее: проба ПРОХОДИТ
против старого ядра и не проверяет новое.

**C-5. Публикация всех 10 одной командой** (Cargo сам идёт в порядке §2 и ждёт индексации после
каждого; B-2 — настоящие `0.1.0` и плейсхолдеры `0.0.1` разом), в той же сессии PowerShell (каталог
сборки из C-4 свежий):
```
cargo publish --workspace
```
Сбой посередине (сеть, лимит частоты crates.io на новые имена) — уже опубликованные остаются;
остальные — по одному в порядке §2: `cargo publish -p <крейт>`.
**✅ 2026-12-15:** `cargo publish --workspace` в 00:42 UTC выложил `apex-macros`, `apexforge`,
`apexforge-ecs`, `apex-core`, `apex-scheduler`; на `apex-serialization` crates.io ответил 429 («too
many new crates», повтор после 00:52 UTC). Остальные пять (`apex-serialization`, `apex-hot-reload`,
`apex-isolated`, `apex-scripting`, `apex-ecs`) — `cargo publish -p` по одному в 08:12–08:13 UTC, уже
без ожидания. Лимит crates.io на новые имена — около пяти подряд: следующая публикация нескольких
НОВЫХ крейтов закладывает на него время.

**C-6.** (Поглощён C-5: плейсхолдеры — члены воркспейса и публикуются той же командой.)

**C-7. Постпубликация.** Проверить страницы на https://crates.io/crates/apex-core и docs.rs (docs.rs
собирает доки автоматически). При необходимости добавить co-owner:
`cargo owner --add <github-user> -p apex-core`. Ошибочную версию — `cargo yank --version 0.1.0 -p <crate>`
(имя остаётся занятым; повторно ту же версию не залить).
**✅ 2026-12-15:** все 10 видны на crates.io в своих версиях (API crates.io), docs.rs собрал
документацию всех 10 (`status.json` — `doc_status: true`). Co-owner не добавлялся.

**Что ассистент делает параллельно/до C:** держит Часть A зелёной, готовит точные команды, дежурит на
ошибках упаковки/зависимостей, но НЕ вводит токен и НЕ запускает реальный `cargo publish`.

---

## 6. Гейты кампании

- Часть A: `cargo publish --workspace --dry-run` зелёный (все 10); `cargo package --list` не тянет
  лишнего; тесты `apex-release-check` (фасад + манифесты) — в `cargo test --workspace`, то есть в CI;
  workspace tests + clippy + книга; движок `check --all-targets` (derive-макросы изменены) и
  рендер-набор перед пушем.
- Часть C: каждая версия видна на crates.io и собралась на docs.rs.

## 7. Ротация при закрытии (CLAUDE.md)

План → `plans/archive/`; факт публикации + версии → CHANGELOG ядра (релизная секция); поле `repository`/
README — сам deliverable; связать с `API_GOLDEN_PATH` (Р-2). Публикация движка (apex-render и пр.) — вне
этой кампании (отдельный разговор; здесь только крейты ядра apex-ecs + бренд-имена).
