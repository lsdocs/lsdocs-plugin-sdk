"""Plugin commands: declared, run standalone by ``main()``, and run by a
host over a pipe with the handler's prints on stdout."""

import subprocess
import sys
import textwrap
import time

import pytest
from lsdocs_plugin import PROTOCOL_VERSION, Plugin, testing

SCRIPT = textwrap.dedent(
    """
    import signal
    import sys
    import time

    from lsdocs_plugin import Plugin

    plugin = Plugin("py-commands", "0.1.0")

    @plugin.command("echo", "Print each argument on its own line")
    def echo(args, cwd, ctx):
        for arg in args:
            print(arg)
        return 0

    @plugin.command("exit-with", "Exit with the code given")
    def exit_with(args, cwd, ctx):
        return int(args[0])

    @plugin.command("sys-exit", "Call sys.exit with the argument given")
    def sys_exit(args, cwd, ctx):
        if not args:
            sys.exit()
        sys.exit(int(args[0]) if args[0].lstrip("-").isdigit() else args[0])

    @plugin.command("interrupted", "Get SIGINT (as from Ctrl+C), then wait")
    def interrupted(args, cwd, ctx):
        signal.raise_signal(signal.SIGINT)
        time.sleep(10)
        return 0

    if __name__ == "__main__":
        plugin.main()
    """
)


def script(tmp_path):
    path = tmp_path / "commands_plugin.py"
    path.write_text(SCRIPT)
    return str(path)


def run(tmp_path, *args):
    return subprocess.run(
        [sys.executable, script(tmp_path), *args], capture_output=True, text=True, timeout=60
    )


def test_command_declared():
    plugin = Plugin("p", "0")

    @plugin.command("lint", "Check the files")
    def lint(args, cwd, ctx):
        return 0

    @plugin.command("fonts", "List the fonts", each=True)
    def fonts(args, cwd, ctx):
        return 0

    assert plugin.capabilities["commands"] == [
        {"name": "lint", "summary": "Check the files"},
        {"name": "fonts", "summary": "List the fonts", "each": True},
    ]


def test_command_runs_standalone(tmp_path):
    out = run(tmp_path, "echo", "a", "--b")
    assert out.returncode == 0, out.stderr
    assert out.stdout.splitlines() == ["a", "--b"]
    assert run(tmp_path, "exit-with", "7").returncode == 7


def test_command_prints_to_stdout(tmp_path):
    result = testing.run_command([sys.executable, script(tmp_path)], "echo", ["hi"])
    assert result.exit_code == 0, result.stderr
    assert result.stdout.decode().splitlines() == ["hi"]
    assert "hi" not in result.stderr.decode()


def test_main_version(tmp_path):
    out = run(tmp_path, "--version")
    assert out.returncode == 0
    assert out.stdout.strip() == f"py-commands 0.1.0 (protocol {PROTOCOL_VERSION})"
    assert PROTOCOL_VERSION == "0.11.1"


def test_unknown_command_is_usage_error(tmp_path):
    out = run(tmp_path, "nope")
    assert out.returncode == 2
    assert "nope" in out.stderr


def test_sys_exit_is_the_exit_code(tmp_path):
    argv = [sys.executable, script(tmp_path)]
    for args, code in [(["3"], 3), ([], 0), (["bad argument"], 1)]:
        served = testing.run_command(argv, "sys-exit", args)
        assert (served.exit_code, served.status) == (code, 0), served.stderr
        assert run(tmp_path, "sys-exit", *args).returncode == code
    served = testing.run_command(argv, "sys-exit", ["bad argument"])
    assert "bad argument" in served.stderr.decode()


def test_ctrl_c_ends_a_served_plugin(tmp_path):
    # A served command runs on a worker thread while the main thread waits
    # in native code, so Python's SIGINT handler would never run, and Ctrl+C
    # (which lsdocs leaves to the plugin) must end the process instead.
    start = time.monotonic()
    with pytest.raises(RuntimeError):
        testing.run_command([sys.executable, script(tmp_path)], "interrupted")
    assert time.monotonic() - start < 8
