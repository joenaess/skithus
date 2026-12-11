# tests/ — Module Guide

- Managed with `uv` (`pyproject.toml` + `uv.lock`), linted with `ruff`, run via `pytest`.
- Always spawn ephemeral `skitd` on `127.0.0.1:0` with `tmp_path` data dirs.
- Assert non-zero execution and exact outcomes; never pass vacuously on missing fixtures.
- Run: `pixi run lint-py && pixi run test-py`.
