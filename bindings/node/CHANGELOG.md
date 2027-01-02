# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs-plugin-sdk/compare/lsdocs-plugin-node/v0.1.0...lsdocs-plugin-node/v0.2.0) - 2027-01-02

### Added

- fonts for renderers, and commands for each plugin ([#90](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/90))
- [**breaking**] hooks for each format, and plugins that draw their nodes ([#86](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/86))
- [**breaking**] hooks declared from a plugin's settings, protocol 0.10.2 ([#84](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/84))
- the ports of transform-toc list marked nodes ([#82](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/82))
- links in code blocks, and optional references (protocol 0.10.1) ([#74](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/74))
- [**breaking**] spans in other files (protocol 0.10.0) ([#73](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/73))
- fragments with a dialect preset (protocol 0.9.1) ([#71](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/71))
- list the sections inside custom nodes in the toc ports ([#70](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/70))
- [**breaking**] Origin.spans fragment mapping and a shutdown callback (protocol 0.9.0) ([#68](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/68))
- [**breaking**] plugin commands and the generated command line ([#63](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/63))
- protocol 1.0-rc.7: descriptions in declarations ([#61](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/61))
- Fix.safe in the Node binding ([#60](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/60))
- shift fix edits with their diagnostics; type fixes and lint ([#59](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/59))
- [**breaking**] sub/superscript kinds; cell spans and image sizing in the Node.js types ([#58](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/58))
- [**breaking**] protocol 1.0-rc.6: output prefixes, Context::site() as Arc<SiteInfo> ([#56](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/56))
- [**breaking**] protocol 1.0-rc.5: hook priorities ([#55](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/55))
- [**breaking**] stage names draft, edit, layout, index, audit ([#53](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/53))
- *(sdk)* [**breaking**] collections, typed syntax items and parser built-ins ([#50](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/50))
- *(sdk)* [**breaking**] hook API with typed results and exports ([#43](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/43))
- [**breaking**] project info and fragment parsing for protocol 1.0-rc.1 ([#32](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/32))

### Fixed

- sys.exit in a Python command, and Lua's out-of-range exit codes ([#66](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/66))
- port tests launch the plugins with command, not runtime ([#64](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/64))

### Other

- a directory among the dependencies ([#72](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/72))
- bindings keep their own versions (no version_group) ([#52](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/52))
- run the toc port tests in lsdocs' CI ([#54](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/54))
- *(deps)* update dependency @types/node to v26.6.11 ([#30](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/30))
- name the parser-myst builtin in place of parser-markdown ([#28](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/28))
- *(deps)* update dependency @types/node to v26.6.7 ([#26](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/26))
- *(deps)* update dependency @napi-rs/cli to v3.11.1 ([#22](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/22))

## [0.1.0](https://github.com/lsdocs/lsdocs-plugin-sdk/releases/tag/lsdocs-plugin-node/v0.1.0) - 2026-11-22

### Added

- release automation ([#3](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/3))
- tests/site for the toc ports, binding tasks, README, AGENTS.md
- *(render-html)* search
- *(transform-toc)* the toc as page data
- *(render-html)* the lsd- markup contract
- *(@lsdocs/plugin)* settings from .config/
- *(host)* plugin settings in .config/ (Phase 13)
- protocol 1.0-rc.0, finalized spec and docs site (Phase 9)
- *(parser-rst)* reStructuredText parser plugin (Phase 8e)
- *(bindings)* render/site for Python and Node renderers (Phase 7d)
- content-hash build cache (Phase 7b)
- adopt the shared document shape in plugins (Phase 6d-3 to 6d-5)
- *(doctree)* add the shared document shape (Phase 6d-1)
- add site navigation and a sitemap (Phase 6b)
- check links, fill cross-references and add backlinks (Phase 6a)
- *(bindings)* add Node.js bindings (Phase 5b)

### Fixed

- settings of the wrong kind are errors; stale options wording

### Other

- *(deps)* update dependency typescript to v7 ([#8](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/8))
- rename sdk-dynamic, built-ins behind features
- the renamed pipeline methods
- *(@lsdocs/plugin)* follow the renamed pipeline methods
- *(protocol)* rename pipeline methods (Phase 13)
- *(bindings)* group bindings by library (Phase 10a)
- deny unwrap, expect and panic outside tests
- License lsdocs under Apache-2.0 OR MIT
- Scaffold the lsdocs workspace (roadmap Phase 0)
