# Introduction

ApexForge_ECS is an Entity Component System for Rust. You describe your program's state as
*entities* that carry plain-data *components*, and its behaviour as *systems* that run over every
entity with a given set of components. The library stores components by archetype, runs systems
in parallel when their data does not overlap, and keeps track of what changed.

It is built for programs where the world keeps changing and most of the work is reacting to it -
games, simulations and editors:

- **Change detection is nearly free to read.** A query for what changed since a system last ran
  skips whole columns and 256-row blocks where nothing did, instead of checking every row.
- **Structural changes are cheap.** Spawning, despawning and adding or removing components go
  straight to their archetypes, and deferred commands are batched.
- **Relations are built in.** Parent-child hierarchies and other entity-to-entity links are part
  of the world, with transform propagation over them.
- **Worlds can be isolated.** An `IsolatedWorld` has its own scheduler and exchanges events and
  entities with the main world over a channel, so it can live on a thread of its own.

## How this book is organised {#how-this-book-is-organised}

[Quick start](quick-start.md) builds a world, a system and a schedule in a few lines. The chapters
after it explain one idea each: the data model, queries, systems and the scheduler, then relations,
entity templates, serialization, isolated worlds, hot reload and scripting. The last part covers
performance and what changes if you know Bevy.

Every code example in this book is part of a test in the repository (`book/code`). The tests are
compiled and run with the rest of the library, so an example that stopped matching the API would
fail the build before it reached you.

For the full API, see the reference documentation generated from the source.
