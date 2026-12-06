#!/usr/bin/env python3
"""Bate AgentCore Local Eval Suite & Tern-Style Model Gateway CLI.

Examples:
  # Discover all installed CLIs, gateways, and API keys on this machine:
  python3 evals/run.py discover

  # Self-test all 16 tasks against real compiled agentcore using built-in mock LLM (0 API cost):
  python3 evals/run.py --mock --engine target/debug/agentcore --out /tmp/bate-eval-mock

  # Run live against OpenAI / OpenRouter / omp auth-gateway / native Anthropic:
  python3 evals/run.py --url https://api.anthropic.com/v1 --api anthropic --model claude-sonnet-4-5 --out /tmp/eval-ant

  # Run via embedded Tern-style gateway (translates Anthropic / Gemini / omp stdio / CLI):
  python3 evals/run.py --gateway anthropic --model claude-sonnet-4-5 --out /tmp/eval-gw

  # Run installed CLIs directly through `agentcore cli <kind>` or `agentcore acp <cmd>`:
  python3 evals/run.py --cli claude --out /tmp/eval-claude
  python3 evals/run.py --cli codex --out /tmp/eval-codex
  python3 evals/run.py --acp "opencode acp" --out /tmp/eval-opencode

  # Start / control the standalone Tern-style model gateway daemon:
  python3 evals/run.py gateway serve --bind 127.0.0.1:4100 --control /tmp/bate-gw.sock --backend omp
  python3 evals/run.py gateway ctl --control /tmp/bate-gw.sock status

  # Multi-backend matrix + ranked leaderboard + McNemar comparisons:
  python3 evals/run.py matrix --spec mock=mock --spec claude=cli:claude --spec codex=cli:codex --out /tmp/eval-matrix
  python3 evals/run.py compare /tmp/eval-a /tmp/eval-b
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import socket
import sys
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))

from analyze import compare_runs, enrich_run, leaderboard
from driver import run_trial
from gateway import GatewayServer, _default_target, send_ctl
from tasks import all_tasks


_SPEC_LABEL_RE = re.compile(r"^[A-Za-z0-9._-]+$")


def _validate_spec_label(label: str) -> str:
    if not label or label in (".", "..") or not _SPEC_LABEL_RE.fullmatch(label):
        raise ValueError(
            f"invalid spec label `{label}` (must match ^[A-Za-z0-9._-]+$ and not be `.` or `..`)"
        )
    return label


def _parse_bind(bind: str) -> tuple[str, int]:
    if not bind:
        raise ValueError("expected host:port or [ipv6]:port")
    if bind.startswith("["):
        end = bind.find("]")
        if end == -1 or end + 1 >= len(bind) or bind[end + 1] != ":":
            raise ValueError("expected [ipv6]:port")
        host = bind[1:end]
        port_s = bind[end + 2 :]
        if not host:
            raise ValueError("empty IPv6 host")
    else:
        if bind.count(":") != 1:
            raise ValueError("expected host:port (use [ipv6]:port for IPv6)")
        host, port_s = bind.split(":", 1)
        host = host or "127.0.0.1"
    if not port_s or not (port_s.isascii() and port_s.isdigit()):
        raise ValueError(f"invalid port `{port_s}`")
    port = int(port_s)
    if not (0 <= port <= 65535):
        raise ValueError(f"port {port} out of range 0..65535")
    return host, port


def _parse_url_spec(raw: str) -> tuple[str, str]:
    if not raw:
        raise ValueError("missing URL in url: spec")
    scheme_end = raw.find("://")
    if scheme_end == -1:
        raise ValueError("url: spec must include http:// or https:// scheme")
    scheme = raw[:scheme_end].lower()
    if scheme not in ("http", "https"):
        raise ValueError(f"unsupported URL scheme `{scheme}`")
    auth_start = scheme_end + 3
    auth_end = len(raw)
    for sep in ("/", "?", "#"):
        idx = raw.find(sep, auth_start)
        if idx != -1 and idx < auth_end:
            auth_end = idx

    authority = raw[auth_start:auth_end]
    tail = raw[auth_end:]
    model = "default"
    if "@" in tail:
        tail_url, model_part = tail.rsplit("@", 1)
        if not model_part:
            raise ValueError("missing model name after `@` in url: spec")
        url = raw[:auth_end] + tail_url
        model = model_part
    elif authority.count("@") >= 2:
        auth_url, model_part = authority.rsplit("@", 1)
        if not model_part:
            raise ValueError("missing model name after `@` in url: spec")
        url = raw[:auth_start] + auth_url
        model = model_part
    else:
        url = raw

    parsed = urlsplit(url)
    if parsed.scheme.lower() not in ("http", "https") or not parsed.hostname:
        raise ValueError(f"invalid URL `{url}`")
    _ = parsed.port
    return url, model


def _parse_command(raw: str, label: str) -> list[str]:
    try:
        parts = shlex.split(raw)
    except ValueError as exc:
        raise ValueError(f"invalid {label} command: {exc}") from exc
    if not parts:
        raise ValueError(f"{label} command must not be empty")
    return parts


def _validate_run_params(k: int, steps: int, timeout: int) -> str | None:
    if k < 1:
        return f"--k must be >= 1 (got {k})"
    if steps < 1:
        return f"--steps must be >= 1 (got {steps})"
    if timeout < 1:
        return f"--timeout must be >= 1 (got {timeout})"
    return None


def _default_engine() -> Path:
    repo = Path(__file__).resolve().parent.parent
    for candidate in [
        repo / "target" / "release" / "agentcore",
        repo / "target" / "debug" / "agentcore",
    ]:
        if candidate.exists():
            return candidate
    found = shutil.which("agentcore")
    if found:
        return Path(found)
    return repo / "target" / "debug" / "agentcore"


def _tcp_open(host: str, port: int, timeout: float = 0.4) -> bool:
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


def _cmd_discover() -> int:
    engine = _default_engine()
    clis = ["claude", "codex", "opencode", "pi", "omp", "tern", "ollama", "claude-agent-acp", "codex-acp"]
    endpoints = [
        ("omp auth-gateway (127.0.0.1:4100)", "127.0.0.1", 4100),
        ("LM Studio (127.0.0.1:1234)", "127.0.0.1", 1234),
        ("Ollama (127.0.0.1:11434)", "127.0.0.1", 11434),
    ]
    env_keys = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "OPENROUTER_API_KEY", "BATE_EVAL_API_KEY"]

    print("# Bate AgentCore Benchmark Backend Discovery\n")
    print(f"- **agentcore binary**: `{engine}` ({'found' if engine.exists() else 'not built yet — run `cargo build -p agentcore`'})")
    print("\n## Installed CLIs")
    for name in clis:
        path = shutil.which(name)
        status = f"`{path}`" if path else "not installed"
        print(f"- `{name}`: {status}")
    print("\n## Local Model Endpoints")
    for label, host, port in endpoints:
        print(f"- {label}: {'UP' if _tcp_open(host, port) else 'down'}")
    print("\n## API Key Environment Variables (presence only)")
    for k in env_keys:
        print(f"- `{k}`: {'set' if os.environ.get(k) else 'unset'}")
    return 0


def _cmd_gateway(argv: list[str]) -> int:
    gp = argparse.ArgumentParser(prog="run.py gateway", description="Tern-style local model gateway daemon.")
    sub = gp.add_subparsers(dest="action", required=True)

    sp = sub.add_parser("serve", help="Start the loopback model gateway HTTP + Unix control server.")
    sp.add_argument("--bind", default="127.0.0.1:4100", help="Listen host:port (default 127.0.0.1:4100).")
    sp.add_argument("--control", type=Path, default=Path("/tmp/bate-gw.sock"), help="Unix control socket path.")
    sp.add_argument(
        "--backend",
        default="openai",
        help="Default backend: openai | anthropic | gemini | omp | cli | cli:<kind> | mock.",
    )
    sp.add_argument("--upstream", default="", help="Upstream base URL or CLI binary path.")
    sp.add_argument("--api-key", default="", help="Upstream API key (optional; defaults to env).")
    sp.add_argument("--trace", type=Path, default=None, help="Optional JSONL trace output path.")

    cp = sub.add_parser("ctl", help="Send a control command to a running gateway.")
    cp.add_argument("--control", type=Path, default=Path("/tmp/bate-gw.sock"), help="Unix control socket path.")
    cp.add_argument("cmd", choices=["status", "stats", "dump", "route", "stop"], help="Control command.")
    cp.add_argument("rest", nargs="*", help="Arguments for `route <prefix> <backend> [upstream]` or `dump [limit]`.")

    args = gp.parse_args(argv)
    if args.action == "serve":
        try:
            host, port = _parse_bind(args.bind)
        except ValueError as exc:
            print(f"invalid --bind `{args.bind}`: {exc}", file=sys.stderr)
            return 2
        target = _default_target(args.backend, upstream=args.upstream, api_key=args.api_key)
        gw = GatewayServer(
            host=host,
            port=port,
            default_target=target,
            control_path=args.control,
            trace_path=args.trace,
        )
        gw.start()
        print(
            json.dumps({"listening": gw.base_url, "control": str(args.control), "backend": target.backend}),
            flush=True,
        )
        gw.wait_forever()
        return 0

    payload: dict[str, Any] = {"cmd": args.cmd}
    if args.cmd == "dump" and args.rest:
        try:
            limit = int(args.rest[0])
        except ValueError:
            print(f"invalid dump limit `{args.rest[0]}` (expected positive integer)", file=sys.stderr)
            return 2
        if limit < 1:
            print(f"invalid dump limit `{args.rest[0]}` (must be >= 1)", file=sys.stderr)
            return 2
        payload["limit"] = limit
    elif args.cmd == "route":
        if len(args.rest) < 2:
            print("Usage: gateway ctl route <prefix> <backend> [upstream] [model_override]", file=sys.stderr)
            return 2
        payload["prefix"] = "" if args.rest[0] == "*" else args.rest[0]
        payload["backend"] = args.rest[1]
        if len(args.rest) >= 3:
            payload["upstream"] = args.rest[2]
        if len(args.rest) >= 4:
            payload["model"] = args.rest[3]
    resp = send_ctl(args.control, payload)
    print(json.dumps(resp, indent=2))
    return 0 if resp.get("ok") else 1


def _configure_cli_via_gateway(
    cli_cmd: list[str] | None,
    acp_cmd: list[str] | None,
    gw_base_url: str,
    model: str,
    trial_dir: Path,
) -> tuple[list[str] | None, list[str] | None, str, dict[str, str]]:
    """Wire a CLI or ACP agent subprocess to talk to our local Tern-style gateway via documented env/config."""
    env: dict[str, str] = {}
    root_url = gw_base_url[:-3] if gw_base_url.endswith("/v1") else gw_base_url
    effective_model = model if model and model != "default" else "anthropic/claude-haiku-4-5"

    if cli_cmd:
        kind = cli_cmd[0].lower()
        if kind in ("claude", "claude-code"):
            env["ANTHROPIC_BASE_URL"] = root_url
            env["ANTHROPIC_API_KEY"] = "bate-local-gw"
            # Claude CLI expects bare model name or Anthropic id; gateway normalizes `claude-*` -> `anthropic/claude-*`.
            claude_model = effective_model.split("/", 1)[-1] if effective_model.startswith("anthropic/") else effective_model
            return cli_cmd, acp_cmd, claude_model, env
        if kind == "pi":
            pi_dir = trial_dir / "pi-agent"
            pi_dir.mkdir(parents=True, exist_ok=True)
            (pi_dir / "models.json").write_text(
                json.dumps(
                    {
                        "providers": {
                            "bate": {
                                "baseUrl": gw_base_url,
                                "api": "openai-completions",
                                "apiKey": "bate-local-gw",
                                "models": [
                                    {
                                        "id": effective_model,
                                        "name": effective_model,
                                        "reasoning": False,
                                        "input": ["text"],
                                        "contextWindow": 200000,
                                        "maxTokens": 8192,
                                    }
                                ],
                            }
                        }
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
            env["PI_CODING_AGENT_DIR"] = str(pi_dir)
            extra = list(cli_cmd)
            if "--" not in extra:
                extra.append("--")
            extra.extend(["--provider", "bate"])
            return extra, acp_cmd, effective_model, env
        if kind == "opencode":
            env["OPENCODE_CONFIG_CONTENT"] = json.dumps(
                {
                    "provider": {
                        "bate": {
                            "npm": "@ai-sdk/openai-compatible",
                            "name": "Bate Gateway",
                            "options": {"baseURL": gw_base_url, "apiKey": "bate-local-gw"},
                            "models": {effective_model: {"name": effective_model, "tool_call": True}},
                        }
                    },
                    "model": f"bate/{effective_model}",
                }
            )
            return cli_cmd, acp_cmd, f"bate/{effective_model}", env
        if kind == "codex":
            env["OPENAI_BASE_URL"] = gw_base_url
            env["OPENAI_API_KEY"] = "bate-local-gw"
            return cli_cmd, acp_cmd, effective_model, env

    if acp_cmd and Path(acp_cmd[0]).name == "opencode":
        env["OPENCODE_CONFIG_CONTENT"] = json.dumps(
            {
                "provider": {
                    "bate": {
                        "npm": "@ai-sdk/openai-compatible",
                        "name": "Bate Gateway",
                        "options": {"baseURL": gw_base_url, "apiKey": "bate-local-gw"},
                        "models": {effective_model: {"name": effective_model, "tool_call": True}},
                    }
                },
                "model": f"bate/{effective_model}",
            }
        )
        return cli_cmd, acp_cmd, effective_model, env

    return cli_cmd, acp_cmd, effective_model, env


def _run_suite(
    tasks: list[Any],
    out_dir: Path,
    *,
    engine: Path,
    url: str | None,
    model: str,
    api_key: str | None,
    api_style: str | None,
    fallback_model: str | None,
    k: int,
    steps: int,
    timeout: int,
    context: int | None,
    check: bool,
    mock: bool,
    acp_cmd: list[str] | None,
    cli_cmd: list[str] | None,
    gateway_backend: str | None = None,
    gateway_upstream: str = "",
) -> dict[str, Any]:
    out_dir.mkdir(parents=True, exist_ok=True)
    gw: GatewayServer | None = None
    effective_url = url
    if gateway_backend:
        target = _default_target(gateway_backend, upstream=gateway_upstream, api_key=api_key or "")
        gw = GatewayServer(
            host="127.0.0.1",
            port=0,
            default_target=target,
            trace_path=out_dir / "gateway_trace.jsonl",
        )
        gw.start()
        effective_url = gw.base_url

    try:
        for task in tasks:
            for trial_idx in range(1, k + 1):
                trial_dir = out_dir / task.id / f"t{trial_idx}"
                if trial_dir.exists():
                    shutil.rmtree(trial_dir)
                trial_cli = cli_cmd
                trial_acp = acp_cmd
                trial_model = model
                trial_env: dict[str, str] | None = None
                if gw and (cli_cmd or acp_cmd):
                    trial_cli, trial_acp, trial_model, trial_env = _configure_cli_via_gateway(
                        cli_cmd, acp_cmd, gw.base_url, model, trial_dir
                    )
                res = run_trial(
                    task,
                    trial_dir,
                    engine_bin=engine.resolve(),
                    model_url=effective_url,
                    model_name=trial_model,
                    api_key=None if gw else api_key,
                    api_style=None if gw else api_style,
                    fallback_model=fallback_model,
                    steps=steps,
                    timeout_s=timeout,
                    check=check,
                    context=context,
                    mock=mock,
                    acp_command=trial_acp,
                    cli_command=trial_cli,
                    env_overrides=trial_env,
                )
                status = "PASS" if res["passed"] else "FAIL"
                print(
                    f"[{status}] {task.id} (t{trial_idx}) {res['wall_ms']}ms — {res['verify_detail'][:90]}",
                    flush=True,
                )
    finally:
        if gw:
            gw.stop()

    return enrich_run(out_dir)


def _cmd_matrix(argv: list[str]) -> int:
    mp = argparse.ArgumentParser(prog="run.py matrix", description="Run multi-backend matrix and emit leaderboard.")
    mp.add_argument(
        "--spec",
        action="append",
        required=True,
        help="Backend spec `<label>=<mode>` where mode is `mock`, `cli:<kind>`, `acp:<cmd>`, `url:<url>[@<model>]`, or `gateway:<backend>[:<model>]`.",
    )
    mp.add_argument("--engine", type=Path, default=_default_engine())
    mp.add_argument("--tasks", default=None)
    mp.add_argument("--k", type=int, default=1)
    mp.add_argument("--steps", type=int, default=60)
    mp.add_argument("--timeout", type=int, default=180)
    mp.add_argument("--out", type=Path, default=Path("evals/runs/matrix"))
    args = mp.parse_args(argv)

    param_err = _validate_run_params(args.k, args.steps, args.timeout)
    if param_err:
        print(param_err, file=sys.stderr)
        return 2

    tasks = all_tasks()
    if args.tasks is not None:
        wanted = {x.strip() for x in args.tasks.split(",") if x.strip()}
        tasks = [t for t in tasks if t.id in wanted or t.category in wanted]
        if not tasks:
            print(f"No tasks matched {wanted}", file=sys.stderr)
            return 2

    parsed_specs: list[tuple[str, str, dict[str, Any]]] = []
    for raw in args.spec:
        if "=" not in raw:
            print(f"invalid --spec `{raw}` (expected label=mode)", file=sys.stderr)
            return 2
        label, spec = raw.split("=", 1)
        try:
            _validate_spec_label(label)
        except ValueError as exc:
            print(str(exc), file=sys.stderr)
            return 2
        kwargs: dict[str, Any] = dict(
            engine=args.engine,
            url=None,
            model="default",
            api_key=None,
            api_style=None,
            fallback_model=None,
            k=args.k,
            steps=args.steps,
            timeout=args.timeout,
            context=None,
            check=False,
            mock=False,
            acp_cmd=None,
            cli_cmd=None,
            gateway_backend=None,
        )
        try:
            if spec == "mock":
                kwargs["mock"] = True
            elif spec.startswith("cli+gw:"):
                parts = spec[7:].split("@")
                kwargs["cli_cmd"] = _parse_command(parts[0], "cli+gw:")
                kwargs["gateway_backend"] = parts[1] if len(parts) >= 2 and parts[1] else "omp"
                if len(parts) >= 3 and parts[2]:
                    kwargs["model"] = parts[2]
            elif spec.startswith("acp+gw:"):
                parts = spec[7:].split("@")
                kwargs["acp_cmd"] = _parse_command(parts[0], "acp+gw:")
                kwargs["gateway_backend"] = parts[1] if len(parts) >= 2 and parts[1] else "omp"
                if len(parts) >= 3 and parts[2]:
                    kwargs["model"] = parts[2]
            elif spec.startswith("cli:"):
                kwargs["cli_cmd"] = _parse_command(spec[4:], "cli:")
            elif spec.startswith("acp:"):
                kwargs["acp_cmd"] = _parse_command(spec[4:], "acp:")
            elif spec.startswith("gateway:"):
                rest = spec[8:].split(":", 1)
                if not rest[0]:
                    raise ValueError("missing backend in gateway: spec")
                kwargs["gateway_backend"] = rest[0]
                if len(rest) == 2 and rest[1]:
                    kwargs["model"] = rest[1]
            elif spec.startswith("url:"):
                url, model = _parse_url_spec(spec[4:])
                kwargs["url"] = url
                kwargs["model"] = model
            else:
                print(f"unknown spec mode `{spec}`", file=sys.stderr)
                return 2
        except ValueError as exc:
            print(f"invalid --spec `{raw}`: {exc}", file=sys.stderr)
            return 2
        parsed_specs.append((label, spec, kwargs))

    if not args.engine.exists():
        print(f"agentcore binary not found at {args.engine}", file=sys.stderr)
        return 2

    root = args.out.resolve()
    root.mkdir(parents=True, exist_ok=True)
    completed: list[tuple[str, Path]] = []

    for label, spec, kwargs in parsed_specs:
        run_dir = root / label
        print(f"\n=== Running backend `{label}` ({spec}) ===", flush=True)
        _run_suite(tasks, run_dir, **kwargs)
        completed.append((label, run_dir))

    board = leaderboard(completed)
    (root / "leaderboard.md").write_text(board, encoding="utf-8")
    print("\n" + board)
    return 0


def main(argv: list[str] | None = None) -> int:
    args_in = sys.argv[1:] if argv is None else argv
    if args_in:
        cmd = args_in[0]
        if cmd == "discover":
            return _cmd_discover()
        if cmd == "gateway":
            return _cmd_gateway(args_in[1:])
        if cmd == "matrix":
            return _cmd_matrix(args_in[1:])
        if cmd == "analyze":
            if len(args_in) < 2:
                print("Usage: run.py analyze <run_dir>", file=sys.stderr)
                return 2
            rep = enrich_run(Path(args_in[1]))
            print(rep["summary_md"])
            return 0
        if cmd == "compare":
            if len(args_in) < 3:
                print("Usage: run.py compare <run_a_dir> <run_b_dir>", file=sys.stderr)
                return 2
            print(compare_runs(Path(args_in[1]), Path(args_in[2])))
            return 0
        if cmd == "leaderboard":
            if len(args_in) < 2:
                print("Usage: run.py leaderboard <run_dir> [<run_dir>...]", file=sys.stderr)
                return 2
            dirs = [(Path(d).name, Path(d)) for d in args_in[1:]]
            print(leaderboard(dirs))
            return 0

    p = argparse.ArgumentParser(description="Run Bate AgentCore deterministic eval suite.")
    p.add_argument("--list", action="store_true", help="List available tasks and exit.")
    p.add_argument("--mock", action="store_true", help="Run with built-in deterministic mock LLM (0 API cost).")
    p.add_argument("--engine", type=Path, default=_default_engine(), help="Path to compiled `agentcore` binary.")
    p.add_argument("--url", default=os.environ.get("BATE_EVAL_URL"), help="Model server base URL.")
    p.add_argument("--model", default=os.environ.get("BATE_EVAL_MODEL", "default"), help="Model name.")
    p.add_argument(
        "--api-key",
        default=os.environ.get("BATE_EVAL_API_KEY") or os.environ.get("OPENAI_API_KEY"),
        help="API key (optional).",
    )
    p.add_argument("--api", choices=["chat", "responses", "anthropic"], default=None, help="Wire API style.")
    p.add_argument("--fallback-model", default=None, help="Optional fallback model.")
    p.add_argument(
        "--gateway",
        default=None,
        help="Auto-start embedded Tern-style gateway (`openai|anthropic|gemini|omp|cli|mock`).",
    )
    p.add_argument("--gateway-upstream", default="", help="Optional upstream URL or CLI path for --gateway.")
    p.add_argument("--acp", default=None, help="Run an installed ACP agent via `agentcore acp <cmd>`.")
    p.add_argument(
        "--cli",
        default=None,
        help="Run an installed headless CLI via `agentcore cli <claude|codex|pi|omp|opencode [bin]>`.",
    )
    p.add_argument("--tasks", default=None, help="Comma-separated task IDs or categories to run.")
    p.add_argument("--k", type=int, default=1, help="Trials per task (for pass@1 and pass^k).")
    p.add_argument("--steps", type=int, default=60, help="Step limit per turn.")
    p.add_argument("--timeout", type=int, default=180, help="Wall-clock timeout per trial (seconds).")
    p.add_argument("--context", type=int, default=None, help="Override context window tokens.")
    p.add_argument("--check", action="store_true", help="Enable Bate's check-before-finish pass.")
    p.add_argument("--out", type=Path, default=Path("evals/runs/latest"), help="Output directory.")
    args = p.parse_args(args_in)

    tasks = all_tasks()
    if args.list:
        for t in tasks:
            print(f"{t.id:<26} [{t.category:<15}] {t.description}")
        return 0

    param_err = _validate_run_params(args.k, args.steps, args.timeout)
    if param_err:
        print(param_err, file=sys.stderr)
        return 2

    if args.tasks is not None:
        wanted = {x.strip() for x in args.tasks.split(",") if x.strip()}
        tasks = [t for t in tasks if t.id in wanted or t.category in wanted]
        if not tasks:
            print(f"No tasks matched {wanted}", file=sys.stderr)
            return 2

    acp_cmd: list[str] | None = None
    cli_cmd: list[str] | None = None
    try:
        if args.acp is not None:
            acp_cmd = _parse_command(args.acp, "--acp")
        if args.cli is not None:
            cli_cmd = _parse_command(args.cli, "--cli")
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 2

    if not any([args.mock, args.url, acp_cmd, cli_cmd, args.gateway]):
        print("Pass --mock, --url <endpoint>, --gateway <backend>, --cli <kind>, or --acp '<command>'", file=sys.stderr)
        return 2

    if not args.engine.exists():
        print(f"agentcore binary not found at {args.engine} (build with `cargo build -p agentcore`)", file=sys.stderr)
        return 2
    report = _run_suite(
        tasks,
        args.out.resolve(),
        engine=args.engine,
        url=args.url,
        model=args.model,
        api_key=args.api_key,
        api_style=args.api,
        fallback_model=args.fallback_model,
        k=args.k,
        steps=args.steps,
        timeout=args.timeout,
        context=args.context,
        check=args.check,
        mock=args.mock,
        acp_cmd=acp_cmd,
        cli_cmd=cli_cmd,
        gateway_backend=args.gateway,
        gateway_upstream=args.gateway_upstream,
    )
    print("\n" + report["summary_md"])
    print(f"EvalKit results written to: {report['evalkit_jsonl']}")
    return 0 if report["passed"] == report["total"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
