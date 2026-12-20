# Scripts d'importation intégrés / Built-in import scripts

## Français

Les fichiers `.py` placés dans ce dossier sont automatiquement découverts et
embarqués dans le binaire à la compilation par `colloscopes/settings/build.rs`.

### Convention

- **Identifiant (`id`)** : nom du fichier sans l'extension `.py` (par exemple
  `import_pronote_web.py` → `"import_pronote_web"`). Cet identifiant doit rester
  stable car il sert de clé pour mémoriser la date de dernière exécution.
- **Nom affiché (`name`)** : extrait de la première ligne de commentaire d'en-tête
  au format `# name: <Nom affiché>` (après un éventuel shebang `#!` et les lignes
  vides initiales). En l'absence de cette directive, le nom du fichier sans
  extension est utilisé par défaut.

Exemple :

```python
#!/usr/bin/env python3
# name: Import Pronote Web
```

---

## English

Any `.py` file placed in this directory is automatically discovered and embedded
into the binary at compile time by `colloscopes/settings/build.rs`.

### Convention

- **Identifier (`id`)**: the filename stem without the `.py` extension (e.g.
  `import_pronote_web.py` → `"import_pronote_web"`). Keep it stable, as it is
  used as the persistence key for `last_used_at`.
- **Display name (`name`)**: parsed from the first leading comment line matching
  `# name: <Display Name>` (skipping an optional `#!` shebang and leading blank
  lines). Falls back to the filename stem if absent.
