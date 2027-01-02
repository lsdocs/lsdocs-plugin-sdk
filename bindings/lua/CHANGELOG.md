# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0](https://github.com/lsdocs/lsdocs-plugin-sdk/releases/tag/lsdocs-plugin-lua/v0.1.0) - 2027-01-02

### Added

- fonts for renderers, and commands for each plugin ([#90](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/90))
- [**breaking**] hooks for each format, and plugins that draw their nodes ([#86](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/86))
- the ports of transform-toc list marked nodes ([#82](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/82))
- links in code blocks, and optional references (protocol 0.10.1) ([#74](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/74))
- [**breaking**] spans in other files (protocol 0.10.0) ([#73](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/73))
- list the sections inside custom nodes in the toc ports ([#70](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/70))
- [**breaking**] plugin commands and the generated command line ([#63](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/63))
- [**breaking**] protocol 1.0-rc.6: output prefixes, Context::site() as Arc<SiteInfo> ([#56](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/56))
- [**breaking**] protocol 1.0-rc.5: hook priorities ([#55](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/55))
- [**breaking**] stage names draft, edit, layout, index, audit ([#53](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/53))
- *(sdk)* [**breaking**] collections, typed syntax items and parser built-ins ([#50](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/50))
- *(sdk)* [**breaking**] hook API with typed results and exports ([#43](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/43))
- *(lua)* prebuilt modules on GitHub releases and luarocks.org ([#33](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/33))
- [**breaking**] project info and fragment parsing for protocol 1.0-rc.1 ([#32](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/32))
- *(lua)* Lua bindings for the plugin SDK, with mlua ([#23](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/23))

### Fixed

- sys.exit in a Python command, and Lua's out-of-range exit codes ([#66](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/66))

### Other

- bindings keep their own versions (no version_group) ([#52](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/52))
- run the toc port tests in lsdocs' CI ([#54](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/54))
- name the parser-myst builtin in place of parser-markdown ([#28](https://github.com/lsdocs/lsdocs-plugin-sdk/pull/28))
