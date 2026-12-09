# Translations

Linder uses gettext. Every user-facing string in the app is wrapped in `i18n::tr("...")`.
Only English exists for now.

Extract the message template (list the files containing strings in `po/POTFILES.in`):

```
xgettext -L C --from-code=UTF-8 --keyword=tr -f po/POTFILES.in -o po/linder.pot
```

Compile a catalog and run from a source checkout:

```
msgfmt po/<lang>.po -o /tmp/locale/<lang>/LC_MESSAGES/linder.mo
LINDER_LOCALEDIR=/tmp/locale cargo run -p linder-app
```

Rules: never build user-facing strings by concatenation; `CoreError`'s `Display` text is for
logs only and is mapped to translated messages in the app.
