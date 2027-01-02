# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs-plugin-sdk/compare/lsdocs-plugin-sdk/v0.1.0...lsdocs-plugin-sdk/v0.2.0) - 2027-01-02

### Added

- fonts for renderers, and commands for each plugin ([#90](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/90))
- what printed books share ([#88](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/88))
- [**breaking**] hooks for each format, and plugins that draw their nodes ([#86](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/86))
- [**breaking**] hooks declared from a plugin's settings, protocol 0.10.2 ([#84](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/84))
- links in code blocks, and optional references (protocol 0.10.1) ([#74](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/74))
- [**breaking**] spans in other files (protocol 0.10.0) ([#73](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/73))
- fragments with a dialect preset (protocol 0.9.1) ([#71](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/71))
- [**breaking**] Origin.spans fragment mapping and a shutdown callback (protocol 0.9.0) ([#68](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/68))
- [**breaking**] plugin commands and the generated command line ([#63](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/63))
- Fix.safe in the Node binding ([#60](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/60))
- shift fix edits with their diagnostics; type fixes and lint ([#59](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/59))
- [**breaking**] sub/superscript kinds; cell spans and image sizing in the Node.js types ([#58](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/58))
- [**breaking**] protocol 1.0-rc.6: output prefixes, Context::site() as Arc<SiteInfo> ([#56](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/56))
- [**breaking**] protocol 1.0-rc.5: hook priorities ([#55](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/55))
- [**breaking**] stage names draft, edit, layout, index, audit ([#53](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/53))
- *(sdk)* [**breaking**] collections, typed syntax items and parser built-ins ([#50](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/50))
- *(sdk)* [**breaking**] hook API with typed results and exports ([#43](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/43))
- *(config)* keep settings tables in the order written ([#40](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/40))
- *(sdk)* plugins can write output files without rendering ([#36](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/36))
- *(plugin-sdk)* fragment helpers (finish, shift, pin, nest sections) ([#34](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/34))
- [**breaking**] project info and fragment parsing for protocol 1.0-rc.1 ([#32](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/32))

### Fixed

- `seealso` is purple in print, not gray ([#89](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/89))
- a paragraph that ends in a line break has a place in its file ([#75](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/75))

### Other

- a directory among the dependencies ([#72](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/72))

## [0.1.0](https://github.com/lsdocs/lsdocs-plugin-sdk/releases/tag/lsdocs-plugin-sdk/v0.1.0) - 2026-11-22

### Added

- release automation ([#3](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/3))
- *(lsdocs-plugin)* settings from .config/
- *(host)* plugin settings in .config/ (Phase 13)
- *(apidoc)* the API documentation framework (Phase 12b)
- *(host)* result dependencies and site/parse (Phase 12a)
- *(sphinx-addons)* index page, toctree navigation and numbering, rubric (Phase 11)
- *(sphinx-addons)* syntax extensions and Sphinx's directives and roles (Phase 11)
- protocol 1.0-rc.0, finalized spec and docs site (Phase 9)
- content-hash build cache (Phase 7b)
- *(host)* normalize parsed documents (Phase 6d-2)
- add site navigation and a sitemap (Phase 6b)
- check links, fill cross-references and add backlinks (Phase 6a)
- render a real site from CommonMark with templates (Phase 4)
- add plugin SDK, host pipeline and CLI (Phase 3)

### Fixed

- settings of the wrong kind are errors; stale options wording

### Other

- *(protocol)* rename pipeline methods (Phase 13)
- deny unwrap, expect and panic outside tests
- parallel pipeline, faster node decoding, benchmarks (Phase 7a)
- License lsdocs under Apache-2.0 OR MIT
- Scaffold the lsdocs workspace (roadmap Phase 0)
