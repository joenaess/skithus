# crates/skit-daemon — Module Guide

- `axum` HTTP server + authenticated Smart HTTP Git (`/usr/lib/git-core/git-http-backend`) + plain zero-JS HTML/Markdown UI.
- Always authenticate mutating API and Git routes; never bind `0.0.0.0` without `allow_public_bind`.
- Keep UI plain, clean, straight, and funny; credit Jonas Lind & HejAI AB in footer.
- Test: `CARGO_BUILD_JOBS=4 cargo test -p skit-daemon`.
