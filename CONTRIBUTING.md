# Contributing to PRISM

Thanks for helping build PRISM! Beginners are welcome.

## How to contribute

1. **Find something to do.** Look for issues labeled `good first issue`. If you want to work on something bigger, open an issue first so we can agree on the approach.
2. **Fork** the repository and create a branch for your change.
3. **Make your change.** Keep it small and focused on one thing.
4. **Check it** before you open a pull request:
   ```
   cargo fmt --all
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
5. **Open a pull request** that explains what you changed and why.

A maintainer reviews every pull request. Nothing is merged without review and passing checks.

## The lean code rules

PRISM aims to be small and easy to read.

- No unused code, dependencies or features.
- Prefer a data table over a long chain of `if` or `match` arms.
- Avoid `unsafe`. If it is truly needed, explain why in a `// SAFETY:` comment.
- Each crate has a line budget. A change that grows a crate past its budget needs a good reason.
- Add a test for every bug fix and new behavior.

## Licensing of contributions

By submitting a contribution, you agree that it is licensed under the [Mozilla Public License 2.0](LICENSE), the same license as the project.

## Conduct

Everyone taking part must follow the [Code of Conduct](CODE_OF_CONDUCT.md).
