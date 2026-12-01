#!/usr/bin/env python3
"""Exercise the actual release executable in an isolated directory; never touch user data."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ["PRISM_SMOKE_BIN"]) if os.environ.get("PRISM_SMOKE_BIN") else ROOT / "target/release" / ("tui-mc.exe" if os.name == "nt" else "tui-mc")


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="prism smoke 世界 ") as temporary:
        root = Path(temporary) / "portable"
        count = 0

        def run(*args: str, success: bool = True):
            nonlocal count
            output = subprocess.run([str(BIN), "--root", str(root), *args], capture_output=True, env={**os.environ, "NO_COLOR": "1"}, timeout=10)
            assert (output.returncode == 0) == success, (args, output.returncode, output.stderr)
            assert b"\x1b" not in output.stdout + output.stderr
            if not success:
                assert not output.stdout, (args, output.stdout)
                assert output.stderr
            count += 1
            return output

        def report(code: int, *args: str):
            # Report commands (verify/check/scan) print findings and exit 3.
            nonlocal count
            output = subprocess.run([str(BIN), "--root", str(root), *args], capture_output=True, env={**os.environ, "NO_COLOR": "1"}, timeout=10)
            assert output.returncode == code and output.stdout, (args, output.returncode, output.stderr)
            count += 1
            return output

        for args in [("--version",), ("--help",), ("doctor",), ("instance", "list"), ("system", "info"), ("config", "paths"), ("config", "show")]:
            run(*args)
        assert not root.exists()
        run("config", "init", "--dry-run")
        run("instance", "create", "survival", "--version", "1.21.1", "--dry-run")
        assert not root.exists()
        run("config", "init")
        run("config", "init", success=False)
        run("instance", "create", "survival", "--version", "1.21.1", "--name", "世界 Survival")
        out = run("--json", "instance", "info", "survival")
        assert json.loads(out.stdout)["name"] == "世界 Survival"
        run("instance", "list")
        run("instance", "create", "survival", "--version", "1.21.1", success=False)
        run("instance", "create", "../escape", "--version", "1.21.1", success=False)
        run("--invalid", success=False)
        path = root / "config/config.toml"
        path.write_text("broken = [", encoding="utf-8")
        run("config", "show", success=False)
        doctor = subprocess.run([str(BIN), "--root", str(root), "--json", "doctor"], capture_output=True, timeout=10)
        # Doctor returns its failed check report on stdout and a nonzero status, not an exception.
        assert doctor.returncode == 1
        assert not json.loads(doctor.stdout)[0]["passed"]
        assert path.read_text(encoding="utf-8") == "broken = ["
        count += 1
        path.write_text("schema_version = 1\n", encoding="utf-8")
        run("doctor")
        run("instance", "recover")
        run("version", "list", "--offline", success=False)
        run("version", "info", "latest-release", "--offline", success=False)
        run("java", "test", "definitely-absent-java", success=False)
        run("java", "resolve", "--major", "0", success=False)
        run("java", "list")
        run("java", "managed")
        run("account", "setup")
        run("account", "list")
        run("account", "login", success=False)
        run("launch", "survival", success=False)
        run("launch", "survival", "--detach", success=False)
        run("instance", "prepare", "survival", "--offline", success=False)
        run("process", "info", "survival", success=False)
        run("process", "stop", "survival", "--force", success=False)
        run("logs", "survival", "--history")
        run("process", "crashes", "survival")
        # dev.5 loader and content commands: offline/invalid paths only (no network).
        for loader in ["fabric", "quilt", "forge", "neoforge"]:
            run(loader, "--help")
            run(loader, "versions", "--minecraft", "1.21.1", "--offline", success=False)
            run(loader, "remove", "survival", success=False)  # requires --yes
            run(loader, "remove", "survival", "--yes", "--offline", success=False)  # not installed
        run("fabric", "inspect", "--minecraft", "1.21.1", "--offline", success=False)  # no installer
        run("forge", "install", "survival", "--offline", "--java", "/definitely/absent/java", success=False)
        run("instance", "create", "bad-loader", "--version", "1.21.1", "--loader", "optifine", success=False)
        run("mod", "--help")
        run("mod", "list", "--instance", "survival")
        run("mod", "install", "sodium", "--instance", "survival", success=False)  # Vanilla instance
        run("mod", "remove", "sodium", "--instance", "survival", success=False)  # requires --yes
        run("mod", "disable", "sodium", "--instance", "survival", success=False)  # not managed
        run("mod", "search", "x", "--loader", 'fabric"]', success=False)  # injection refused
        run("mod", "info", "../etc", success=False)
        run("mod", "info", "..", success=False)  # dev.5 accepted `..` (path normalization)
        # dev.6: shared content commands, modpacks, shader settings, completions, diagnostics.
        for group in ("shader", "resourcepack", "modpack"):
            run(group, "--help")
        run("mod", "update", "--instance", "survival", "--dry-run", success=False)  # Vanilla
        run("mod", "rollback", "sodium", "--instance", "survival", success=False)
        run("mod", "pin", "sodium", "--instance", "survival", success=False)
        run("mod", "channel", "--instance", "survival")
        run("mod", "channel", "beta", "--instance", "survival")
        run("mod", "scan", "--instance", "survival")
        run("mod", "import", str(root / "missing.jar"), "--instance", "survival", success=False)
        run("resourcepack", "list", "--instance", "survival")
        run("resourcepack", "packs", "--instance", "survival")
        run("resourcepack", "enable", "../x", "--instance", "survival", success=False)
        run("resourcepack", "enable", "missing.zip", "--instance", "survival", success=False)
        run("shader", "packs", "--instance", "survival")
        run("shader", "list", "--instance", "survival")
        report(3, "shader", "check", "--instance", "survival")  # no shader loader
        run("shader", "select", "x.zip", "--instance", "survival", success=False)
        run("shader", "settings", "show", "../../etc", "--instance", "survival", success=False)
        run("modpack", "inspect", str(root / "missing.mrpack"), success=False)
        run("modpack", "verify", "survival", success=False)  # not from a modpack
        run("modpack", "recover")
        run("modpack", "export", "survival", "--output", str(root / "out.zip"), success=False)  # extension
        out = run("modpack", "export", "survival", "--output", str(root / "世界 pack.mrpack"))
        run("modpack", "inspect", str(root / "世界 pack.mrpack"))
        run("modpack", "export", "survival", "--output", str(root / "世界 pack.mrpack"), success=False)  # no overwrite
        for shell in ("bash", "zsh", "fish"):
            assert b"tui-mc" in run("completions", shell).stdout
        run("completions", "powershell", success=False)
        # dev.7: lifecycle, import and pack update commands.
        run("instance", "duplicate", "survival", "survival-copy")
        run("instance", "rename", "survival-copy", "Copy 世界")
        run("instance", "duplicate", "survival", "survival-copy", success=False)  # never overwrites
        run("instance", "delete", "survival-copy", success=False)  # requires --yes
        run("instance", "delete", "survival-copy", "--yes")
        run("import", "prism", "--list", "--source", str(root))
        run("import", "prism", "missing", "--id", "x", "--source", str(root), success=False)
        run("modpack", "update", "survival", success=False)  # not from a modpack
        run("modpack", "rollback", "survival", success=False)
        # dev.8: worlds, servers, crash analysis, Prism export, batch syntax.
        assert json.loads(run("--json", "world", "list", "survival").stdout) == []
        run("world", "backup", "survival", "missing", success=False)
        run("world", "duplicate", "survival", "missing", "../x", success=False)
        run("world", "delete", "survival", "missing", success=False)  # requires --yes
        run("server", "add", "survival", "Local 世界", "127.0.0.1:25565")
        run("server", "add", "survival", "Bad", "host/../x", success=False)
        assert json.loads(run("--json", "server", "list", "survival").stdout)[0]["name"] == "Local 世界"
        run("server", "move", "survival", "1", "1")
        run("server", "remove", "survival", "Local 世界")
        log = root / "crash 世界.log"
        log.write_text("java.lang.OutOfMemoryError: Java heap space\n", encoding="utf-8")
        analysis = json.loads(run("--json", "crash", "analyze", "--file", str(log)).stdout)
        assert analysis[0]["findings"][0]["certainty"] == "confirmed"
        run("crash", "analyze", "survival", success=False)  # no log yet: said so, not invented
        run("export", "prism", "survival", str(root / "export 世界"), "--dry-run")
        assert not (root / "export 世界").exists()
        run("export", "prism", "survival", str(root / "export 世界.zip"))
        run("export", "prism", "survival", str(root / "export 世界.zip"), success=False)  # no overwrite
        run("mod", "install", "a", "b", "--instance", "survival", "--version", "x", "--dry-run", success=False)  # --version is single-project
        # dev.9: direct join, backup policies, transfers, datapacks.
        run("world", "join", "survival", "missing", "--dry-run", success=False)  # no such world: said so
        run("server", "add", "survival", "Home 世界", "[2001:db8::1]:25566")
        run("server", "join", "survival", "Home 世界", "--dry-run", success=False)  # not prepared: refused, never faked
        run("launch", "survival", "--world", "x", "--server", "y", success=False)  # conflicting targets
        policy = json.loads(run("--json", "world", "backup-policy", "survival").stdout)
        assert policy["before_risky"] is True and policy["prune_manual"] is False
        run("world", "backup-policy", "survival", "--interval-minutes", "2", success=False)  # minimum 5
        run("world", "backup-policy", "survival", "--max-count", "3")
        run("world", "auto-backup", "survival")
        run("instance", "create", "other", "--version", "1.21.1")
        run("world", "transfer", "survival", "missing", "other", "--dry-run", success=False)
        run("world", "transfer", "survival", "missing", "other", "--move", success=False)  # needs --yes and a world
        run("datapack", "list", "survival", "missing", success=False)
        tui = subprocess.run([str(BIN), "--root", str(root), "tui"], capture_output=True, stdin=subprocess.DEVNULL, timeout=10)
        assert tui.returncode != 0 and not tui.stdout, "the TUI never starts without a terminal"
        count += 1
        info = json.loads(run("--json", "system", "info").stdout)
        assert info["system"]["architecture"] and "sandbox" in info["system"]
        print(f"Passed {count} release smoke checks; spaces, Unicode, invalid input and error recovery included.")


if __name__ == "__main__":
    main()
