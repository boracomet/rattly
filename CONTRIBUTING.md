# Contributing to Rattly

Thanks for helping! Rattly (the `rattle_web` crate) is a young project, and
contributions of every size are welcome: bug reports, docs, tests, examples and
features.

## How changes land

1. **Open an issue first** for anything larger than a small fix, so we can agree
   on the shape before you spend time on it.
2. **Fork, branch and open a pull request** against `main`.
3. **The maintainer reviews every pull request.** Nothing merges without an
   approving review from [@boracomet](https://github.com/boracomet), and CI must
   pass. Expect questions and requests for changes; that's normal.

## Setting up

You need Rust for the fast loop, and optionally the Rattle toolchain.

```sh
cargo test                      # unit and end-to-end tests, in seconds
cargo run --example hello       # a server on 127.0.0.1:8080
```

The crate is written in Rattle's [Rust dialect](https://github.com/anthropics/rattle/blob/main/rattle/tests/dialect/README.md),
which accepts Rust syntax, so `rustc` builds the same sources. The real target is
Rattle: if you have its toolchain (x86-64 Linux, see Rattle's README), also run
`bazel build //...` and `bazel test //...`.

## Writing code that Rattle accepts

Rattle's dialect is close to Rust but not identical. Please keep to these rules,
or the crate may build with `cargo` and fail with `rattle`:

- **Only `std`.** Rattle has no package manager, so no crates.
- **No procedural macros** and no `derive` beyond the standard traits.
  `macro_rules!` is fine.
- **Overflow panics, and a panic aborts the whole process.** Use `checked_*`,
  `saturating_*` or `wrapping_*` arithmetic on anything that comes from a
  request, and return an `HttpError` instead of panicking.
- **Don't rely on `String` turning into `&str` by deref coercion.** Write
  `name.as_str()` when you pass a `String` to a `&str` parameter.
- **Avoid `Any`, downcasting and `Arc<dyn Trait>`.** Store a `Box<dyn Fn>` or a
  concrete type instead.
- **No `#[cfg]` other than `#[cfg(test)]`** in code that may later carry contracts.

## Style

- Run `cargo fmt` before committing.
- Every public item gets a doc comment that says what it does.
- Every change in behaviour gets a test. End-to-end tests use
  `rattle_web::testing::TestClient`, which needs no socket.
- Keep the security defaults safe (escaping on, `HttpOnly` cookies, size
  limits). If a change weakens one, say so in the pull request.

## Reporting security problems

Please don't open a public issue for a vulnerability. Use GitHub's
"Report a vulnerability" button on the Security tab instead.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE), like the rest of the project.
