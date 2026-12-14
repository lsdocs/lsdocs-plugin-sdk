# Helpers for building and testing the Python and Node.js binding packages
# (bindings/python, bindings/node). Used by the nurfile.

use org.nu
use org.nu run-cmd

# The checkout of lsdocs-protocol Cargo builds against (the revision in
# Cargo.lock, or a `nur link`ed one): its fixtures/ are what the bindings'
# fixture tests read.
export def protocol-fixtures []: nothing -> string {
    let meta = with-env (org org-env) { cargo metadata --format-version 1 | from json }
    let pkg = $meta.packages | where name == lsdocs-protocol | get -o 0
    if $pkg == null { error make --unspanned {msg: "lsdocs-protocol is not a dependency"} }
    $pkg.manifest_path | path dirname | path dirname | path dirname | path join fixtures
}

# LSDOCS_BIN, or "" (the toc port tests then skip).
export def given-lsdocs []: nothing -> string {
    $env | get -o LSDOCS_BIN | default ""
}

# The `lsdocs` binary for the end-to-end (toc port) tests: LSDOCS_BIN if
# set; otherwise lsdocs installed from git into target/lsdocs-bin, with this
# checkout's crates patched in so it runs the SDK under test. `--force`:
# cargo would otherwise keep an earlier install of the same lsdocs revision,
# built with an older SDK (it does not track patches).
export def lsdocs-bin []: nothing -> string {
    let given = $env | get -o LSDOCS_BIN
    if $given != null and $given != "" { return $given }
    let root = $env.PWD | path join target lsdocs-bin
    let patches = glob "{crates,bindings}/*/Cargo.toml" | each {|m|
        let name = open $m | get package.name
        let dir = $m | path dirname | str replace --all '\' '/'
        [--config $"patch.'($org.ORG_URL)/lsdocs-plugin-sdk'.($name).path='($dir)'"]
    } | flatten
    with-env (org org-env) {
        run-cmd cargo install --quiet --locked --force --git $"($org.ORG_URL)/lsdocs" --root $root ...$patches lsdocs
    }
    $root | path join bin (if $nu.os-info.name == "windows" { "lsdocs.exe" } else { "lsdocs" })
}

# Environment for running Node.js from mise (.node-version) when `node` is
# not already on PATH (an activated mise puts it there). Only PATH: mise's
# other variables (a global RUSTUP_TOOLCHAIN, say) would override the
# repository's own.
export def node-env []: nothing -> record {
    if (which node | is-not-empty) { return {} }
    if (which mise | is-empty) {
        error make --unspanned {msg: "Node.js not found: install mise, then run `mise install`"}
    }
    run-cmd mise install --quiet node
    # A string: nur does not convert list-valued PATH for children.
    {PATH: (^mise env --json | from json | get PATH)}
}

# An addon's file name, as napi's generated loader (native.js) expects.
export def node-addon-name [binary: string]: nothing -> string {
    let arch = match $nu.os-info.arch { "x86_64" => "x64", "aarch64" => "arm64", $a => $a }
    match $nu.os-info.name {
        "windows" => $"($binary).win32-($arch)-msvc.node"
        "macos" => $"($binary).darwin-($arch).node"
        _ => $"($binary).linux-($arch)-gnu.node"
    }
}

# Installs a Node package's dependencies, again whenever the platform
# changes (node_modules holds platform-specific packages).
export def npm-install []: nothing -> nothing {
    let marker = "node_modules/.lsdocs-platform"
    let platform = $"($nu.os-info.name)-($nu.os-info.arch)"
    if not ($marker | path exists) or (open --raw $marker | str trim) != $platform {
        run-cmd npm ci --no-fund --no-audit --loglevel=error
        $platform | save --force $marker
    }
}

# Builds the Python package's extension and runs pytest (needs uv). The
# venv is the uv workspace's, at the repository root; Windows and other
# platforms get separate ones.
export def test-python [env_extra: record]: nothing -> nothing {
    let venv = if $nu.os-info.name == "windows" { ".venv" } else { $".venv-($nu.os-info.name)" }
    let root = $env.PWD
    cd ($root | path join bindings python)
    with-env ((org org-env) | merge $env_extra | insert UV_PROJECT_ENVIRONMENT $venv) {
        run-cmd uv sync --quiet --group dev
        # Rebuild the extension so Rust changes are picked up.
        run-cmd uv run --quiet maturin develop --uv --quiet
        run-cmd uv run --quiet pytest -q
    }
}

# Builds the Node addon with plain cargo (a copy instead of `napi build`,
# which also works where napi cannot write atomically), type-checks and
# runs `node --test`.
export def test-node [crate: string, lib: string, binary: string, env_extra: record]: nothing -> nothing {
    let root = $env.PWD
    let target = cargo metadata --format-version 1 --no-deps | from json | get target_directory
    with-env ((org org-env) | insert PYO3_BUILD_EXTENSION_MODULE "1") { run-cmd cargo build --quiet --package $crate }
    let dylib = $target | path join debug (match $nu.os-info.name {
        "windows" => $"($lib).dll"
        "macos" => $"lib($lib).dylib"
        _ => $"lib($lib).so"
    })
    cd ($root | path join bindings node)
    cp --force $dylib (node-addon-name $binary)
    with-env (node-env | merge $env_extra) {
        npm-install
        run-cmd npm run --silent typecheck
        run-cmd node --test test/
    }
}

# Regenerates the Node loader and types (bindings/node/native.{js,d.ts})
# with napi's CLI, after changing the Rust API.
export def gen-node []: nothing -> nothing {
    cd bindings/node
    with-env ((org org-env) | merge (node-env)) {
        npm-install
        run-cmd npm run --silent build
    }
}
