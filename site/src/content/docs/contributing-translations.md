---
title: Contributing Translations
description: Help bring Claudette to your language. No Rust or TypeScript required.
---

Claudette is built by a small team and a growing community. One of the most impactful contributions you can make — especially if you're not a developer — is **translating the app into your language**.

:::tip[Just want to switch your language?]
If you're looking to *use* Claudette in another language rather than contribute a translation, see [Internationalization](/claudette/features/internationalization/) for where to find the language picker and what's translated today.
:::

## What's localized today

The app ships seven languages: English (`en`, the baseline), Spanish (`es`), Brazilian Portuguese (`pt-BR`), Japanese (`ja`), Simplified Chinese (`zh-CN`), German (`de`), and French (`fr`).

Coverage varies. French is nearly complete. The others have the factory, dashboard, and scheduler strings, but large parts of chat, settings, and dialogs are still untranslated, which makes them a good place to help.

Missing translation keys fall back to English at runtime, so a partially translated language is safe to ship.

## How it works

Translations live in the [Claudette repository](https://github.com/utensils/Claudette) as plain JSON files, one folder per language:

- **App strings** live in `assets/ui/locales/<lang>/`, split into files by area (`common`, `chat`, `modals`, `settings`, `sidebar`, and others). The build packs every folder there into the app.
- **Tray, notification, and quit-dialog strings** live in `src/locales/<lang>/tray.json`.

Both use the same `{{name}}` placeholder syntax for dynamic values.

## How to contribute a translation

1. **Open an issue** on GitHub to claim the language, so two people don't duplicate effort.
2. **Fork the repository** and create a feature branch.
3. **Edit or add the files.** For a new language, copy the English folders to a folder named with your language code and translate the values. Keep the keys exactly as they are.
4. **Register a new language** with a few lines of Rust. The steps are in the [Contributing Guide](https://github.com/utensils/Claudette/blob/main/CONTRIBUTING.md#translating-claudette).
5. **Open a pull request.** CI checks that `tray.json` has the same keys in every language, that the factory files are complete, and that no translation uses a placeholder English doesn't have.

To fix a typo or polish wording, edit the JSON file and open a PR. No registration step is needed.

## A few translator tips

- **Don't translate `{{placeholder}}` tokens.** They're swapped in at runtime; translating them will break the rendered string.
- **Watch for tight UI space.** Some labels (especially in the sidebar and tray menu) have limited room. Prefer concise wording where the language allows.
- **Plural forms** use the `_one` / `_other` key convention. If English provides both, please provide both in your language too; the app picks one based on the count.

## Questions?

Hop into our [Discord](https://discord.gg/JQdfT3Z67F) and ask in the contributors channel, or open a discussion on GitHub. Translations are a fantastic way to make Claudette accessible to people who would otherwise have to work in a second language — thank you for helping out.
