# Translations with Weblate

[Versión en castellano](TRANSLATIONS.ES.md)

How the translation platform is set up. For translating, see [CONTRIBUTING.md](../CONTRIBUTING.md#translating).

## Why Weblate

- It is free software and works directly with the `.po` files of the repository.
- [Its hosting is free of charge](https://weblate.org/en/hosting/) for public free software projects.
- Every translator can be asked to accept the CLA first, which the dual license needs.
- Crowdin's free plan [excludes projects with related commercial products](https://crowdin.com/product/for-open-source),
  and Rustlook offers a commercial license.

## Set it up (once)

1. Sign up at [hosted.weblate.org](https://hosted.weblate.org) with GitHub and connect the GitHub
   account there. Install the Hosted Weblate application only on this repository. It can write to
   the repository and open pull requests.
2. Create the project `Rustlook`, with the address of the repository as its website, and in it a
   component from the repository, with the settings below.
3. On the page of the project, choose *Request approval for Libre hosting* (the free plan). Without
   that approval, Weblate removes the project when its trial ends.
4. Put the link to the project in `CONTRIBUTING.md` and `CONTRIBUTING.ES.md`.

| Setting | Value |
|---|---|
| Version control system | GitHub pull request |
| Repository branch | `main` |
| Push branch | `weblate` |
| File format | gettext PO file |
| File mask | `crates/rustlook-i18n/po/*.po` |
| Template for new translations | `crates/rustlook-i18n/po/rustlook.pot` |
| Language filter | `^(?!es$)[^.]+$` |
| Source language | English |
| Translation license | GPL-3.0-or-later |
| Contributor license agreement | The text below |
| Enforced checks | Python brace format |
| Add-ons | *Update PO files to match POT (msgmerge)* and *Squash Git commits* |

The filter leaves Spanish out because it is translated along with the code: if Weblate also wrote to
`es.po`, there would be conflicts.

Text of the agreement:

> I have read and accept the Rustlook CLA, version 1.0:
> https://github.com/valenciaj/Rustlook/blob/main/CLA.md
>
> My translations are published under the GPL-3.0-or-later, and the owner of the project may also
> distribute them under other licenses, including commercial ones.

## From then on

- Weblate opens a pull request with the new translations. CI checks the placeholders; if it passes,
  merge it.
- When the texts in the code change, `rustlook.pot` changes with them, and Weblate updates each
  language.
- When a language reaches 70%, the build includes it. Add it then to `CFBundleLocalizations` in
  `data/Info.plist`, for the dialogs of macOS. The desktop entry, the AppStream file and the Windows
  installer have their own texts, which are translated by hand.
