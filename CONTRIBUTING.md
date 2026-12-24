# Contributing

Bug reports, ideas and pull requests are welcome.

- **Found a bug or have an idea?** [Open an issue](https://github.com/shipwithdhairya/otium-code/issues/new/choose). Remove names, tokens and links to private tickets first.
- **Want to change something?** For anything bigger than a small fix, open an issue first, so we can agree on it.

## Pull requests

1. Fork the repository and make a branch.
2. Make the change. Keep it small and the app simple: no extra fields, text or settings that people don't need.
3. Run the checks:

   ```bash
   npm install
   npm run typecheck
   npm run build:web
   cd src-tauri && cargo test --lib tests::
   ```

4. Open a pull request to `main`. The maintainer reviews and merges it.

Styles use the CSS variables in `web/src/styles.css`, so that all themes work. Labels and buttons use Title Case.

Your contribution is licensed under the [Apache License 2.0](LICENSE). Please be kind and respectful to everyone here.
