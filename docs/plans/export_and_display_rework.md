# Plan : Refonte Export XLSX, Apparence du Colloscope et Format de Fichier (spec 3)

Branche de travail : `export_changes` (à partir de `dev`).

## 1. Contexte et objectifs

Ce chantier regroupe deux évolutions structurellement liées :

1. **Séparer l'apparence visuelle du colloscope de la configuration d'export XLSX** :
   - Les couleurs (fond, zébrage, semaines sans colle, annotations, incompatibilités), les couleurs personnalisées par semaine et l'orientation du texte par créneau sont désormais utilisées à la fois dans le panneau **Colloscope** et à l'export XLSX.
   - Ils migrent dans un nouveau domaine dédié (`DisplayConfig`) éditable directement depuis le panneau **Colloscope**, tandis que `ExportConfig` ne conserve que les paramètres purement propres à la génération `.xlsx`.
   - Les `extra_colors` indexées par chaîne d'annotation sont remplacées par des **couleurs par semaine (`WeekId -> Color`)**, indépendantes de la présence d'une annotation.
2. **Ajouter les nouvelles options d'export XLSX** :
   - Format du nom des **colleurs** (paramètre global d'export).
   - Format du nom des **élèves** (paramètre global d'export).
   - Affichage ou masquage de la **ligne supérieure des périodes** sur la feuille Colloscope (`display_periods`).
3. **Faire évoluer le format de fichier (spec 3 non encore publiée) avec rétrocompatibilité spec 2** :
   - La dernière version publiée (`v0.1.0-alpha.4`) est en **spec 2** (16 blocs figés).
   - La **spec 3** n'ayant pas encore été publiée, ses blocs peuvent être mis au propre directement (remplacement de `SlotExportOrientations` et `ExportIncompatViolationColor` par `DisplayConfig` et `ExportSettings`, tous deux `minimum_spec_version: 3`, `needed_entry: false`).
   - Les fichiers spec 2 existants (avec l'ancien bloc `ExportConfig` + `extra_colors`) restent lus et migrés automatiquement.

---

## 2. Décisions de conception actées

### 2.1 Nouveaux paramètres d'export
- **Format du nom des colleurs** (`TeacherNameFormat`, global à l'export, **défaut : `SurnameOnly`**) :
  - `SurnameOnly` : `Dupont`
  - `FirstnameOnly` : `Alice`
  - `SurnameFirstname` : `Dupont Alice`
  - `FirstnameSurname` : `Alice Dupont`
  - `InitialSurname` : `A. Dupont` (repli propre sur le nom si le prénom est vide, et sans espaces/points parasites si un champ est vide)
- **Format du nom des élèves** (`StudentNameFormat`, global à l'export, **défaut : `SurnameAndFirstname`**) :
  - `SurnameAndFirstname` : 2 colonnes `Nom` | `Prénom` (comportement actuel)
  - `SurnameOnly` : 1 colonne `Nom`
  - `FirstnameOnly` : 1 colonne `Prénom`
- **Ligne des périodes sur la feuille Colloscope** :
  - `display_periods: bool` (**défaut : `true`**) dans `ColloscopeConfig`.
  - Quand `false`, la ligne 0 de titres fusionnés « Période N du ... au ... » n'est pas écrite et les lignes suivantes remontent d'un cran.
- Dans l'application GTK4 elle-même, l'affichage des noms reste complet (ces options ne concernent que l'export).

### 2.2 Couleurs par semaine (remplacement de `extra_colors`)
- Table sparse `week_colors: Table<WeekId, Color>` portée par `DisplayConfig`.
- Participe au registre de références (`refs.rs`), au vérificateur d'invariants (`invariants.rs`), aux cascades de suppression (`resolution.rs` : supprimer une semaine efface sa couleur) et à `compact()`.
- **Priorité de couleur de fond d'une colonne de semaine** (identique dans la grille GTK4 et dans l'export XLSX) :
  1. Couleur explicite de la semaine (`week_colors[week_id]`) — gagne toujours, avec ou sans annotation, avec ou sans colles.
  2. Semaine sans colles (`!week.interrogations`) -> `no_interrogation_color`.
  3. Semaine annotée (`week.annotation.is_some()`) -> `annotation_color` (si `annotation_color_enabled`).
  4. Fond par défaut (`background_color` ou `stripes_color` selon la parité de la ligne).

### 2.3 Couleur des incompatibilités vs futures erreurs
- Une **seule** couleur configurable dans `DisplayPalette` : `incompat_violation_color` + booléen `incompat_violation_color_enabled` (**défaut : `true`**, couleur `(255, 140, 105)`).
- Ce réglage s'applique **à l'identique** dans le panneau Colloscope et dans l'export XLSX, sur **toutes** les violations d'incompatibilité (`Hard`, `Soft`, `NotEnforced`) sans distinction : un brouillon incohérent exporté pour discussion continue donc de montrer les conflits.
- **Aucune couleur d'erreur** n'est stockée ni implémentée dans cette branche : le futur système de diagnostic/blame d'erreurs viendra se superposer au-dessus dans l'éditeur uniquement (hiérarchie cible : *base < incompatibilité / colle à ajuster < erreur éditeur*).

### 2.4 Placement de `DisplayConfig` dans `InnerData`
- `DisplayConfig` est placé directement en champ frère sur `InnerData` (et **non** sur `Parameters`), et `export_orientations` est déplacé hors de `Parameters` vers `DisplayConfig` :
  ```rust
  pub struct InnerData {
      pub params: colloscope_params::Parameters,
      pub colloscope: colloscopes::Colloscope,
      pub display_config: display_config::DisplayConfig,
      pub export_config: export_config::ExportConfig,
  }
  ```
- **Bénéfice majeur** : `Parameters` redevient strictement réservé aux contraintes de résolution. Modifier une couleur, le zébrage, une couleur de semaine ou l'orientation d'un créneau ne déclenche **plus** la reconstruction ni la révérification du modèle ILP dans `colloscope.rs`.
- **Undo/Redo** : une nouvelle `OpCategory::DisplayConfig` renvoie sur `PanelNumbers::Colloscope` (tandis que `OpCategory::ExportConfig` reste sur `PanelNumbers::Export`).

---

## 3. Architecture détaillée par couche

### 3.1 `colloscopes/state-colloscopes`

#### Nouveau module `display_config.rs` (remplace `export_orientations.rs`)
- `Color { red: u8, green: u8, blue: u8 }` (`Copy`, `Clone`, `impl_content_ord_atom!(Color)`).
- `TextOrientation { Horizontal, Vertical }` (`Copy`, `Clone`, `impl_content_ord_atom!(TextOrientation)`), avec `TextOrientation::default_for_subject(&Subject)`.
- `DisplayPalette` (`impl_content_ord_atom!(DisplayPalette)`):
  - `background_color: Color` — défaut `(255, 255, 255)`
  - `stripes_color_enabled: bool` — défaut `true`
  - `stripes_color: Color` — défaut `(220, 220, 230)`
  - `no_interrogation_color: Color` — défaut `(140, 140, 140)`
  - `annotation_color_enabled: bool` — défaut `true`
  - `annotation_color: Color` — défaut `(255, 255, 0)`
  - `incompat_violation_color_enabled: bool` — défaut `true`
  - `incompat_violation_color: Color` — défaut `(255, 140, 105)`
- `DisplayConfig` (`derive(Clone, Debug, Default, PartialEq, Eq, ContentOrd)`):
  - `palette: DisplayPalette`
  - `week_colors: Table<WeekId, Color>` (sparse)
  - `slot_orientations: Table<SlotId, TextOrientation>` (sparse)
  - Méthodes : `forced_week_color`, `forced_slot_orientation`, `resolved_slot_orientation`, `collect_ids`, `remap_ids`.
- Opérations élémentaires `DisplayConfigOp` / `AnnotatedDisplayConfigOp` :
  - `UpdatePalette(DisplayPalette)` (infaillible)
  - `SetWeekColor(WeekId, Option<Color>)` (précondition : `InvalidWeekId(WeekId)`)
  - `SetSlotOrientation(SlotId, Option<TextOrientation>)` (précondition : `InvalidSlotId(SlotId)`)
- Références & cascades :
  - `WeekRefSite::DisplayWeekColorKey` -> `SetWeekColor(week, None)`
  - `SlotRefSite::DisplaySlotOrientationKey` -> `SetSlotOrientation(slot, None)`
  - `InnerData::walk_refs` parcourt `&self.display_config`.
  - `compact.rs` collecte et remappe les IDs de `self.display_config`.

#### Module `export_config.rs` (allégé)
- `PageOrientation { Portrait, Landscape }`
- `TeacherNameFormat { SurnameOnly, FirstnameOnly, SurnameFirstname, FirstnameSurname, InitialSurname }` (défaut `SurnameOnly`)
- `StudentNameFormat { SurnameAndFirstname, SurnameOnly, FirstnameOnly }` (défaut `SurnameAndFirstname`)
- `GlobalConfig { teacher_name_format: TeacherNameFormat, student_name_format: StudentNameFormat }`
- `ColloscopeConfig`:
  - `sheet_name: String`
  - `extra_info_column_enabled: bool`, `extra_info_column_name: String`
  - `teacher_email_enabled: bool`, `teacher_email: String`
  - `teacher_tel_enabled: bool`, `teacher_tel: String`
  - `orientation: PageOrientation`
  - `display_periods: bool` (nouveau, défaut `true`)
  - `display_week_dates: bool`
  - `display_annotations: bool`
- `PerStudentGroupsConfig`, `PerGroupListConfig` : inchangés.
- `ExportConfigOp` : uniquement `Update(ExportConfig)` (purement valeur, aucune précondition).

### 3.2 Format de fichier spec 3 (`docs/file_format/file_format.md` & `colloscopes/storage`)

#### Blocs en écriture (spec 3)
On remplace les blocs non publiés `SlotExportOrientations` et `ExportIncompatViolationColor` par deux blocs alignés 1-à-1 avec `InnerData`, tous deux déclarés **`minimum_spec_version: 3` et `needed_entry: false`** (pure présentation : un lecteur spec 2 les ignore avec avertissement au lieu de refuser le fichier ; et en forme canonique ils sont omis si à leur état par défaut) :

1. **`DisplayConfig`** (§4.18) :
   - Enregistrement contenant :
     - Les champs de palette (`background_color`, `stripes_color_enabled`, `stripes_color`, `no_interrogation_color`, `annotation_color_enabled`, `annotation_color`, `incompat_violation_color_enabled`, `incompat_violation_color`)
     - `week_colors`: collection à clé `week_id` (`[{ "week_id": 9, "color": { "red": ..., "green": ..., "blue": ... } }]`), libre (pas de neutral-content rule), `week_id` doit exister.
     - `slot_orientations`: collection à clé `slot_id` (`[{ "slot_id": 7, "orientation": "Vertical" }]`), libre, `slot_id` doit exister.
2. **`ExportSettings`** (§4.21) :
   - Enregistrement sans IDs contenant `global` (`teacher_name_format`, `student_name_format`), les 5 `*_enabled`, `colloscope_config` (avec `display_periods`, sans couleurs), `all_groups_config`, `automatic_groups_config`, `prefilled_groups_config`, `per_group_list_config`.
   - Encodage des nouveaux enums (chaînes nues, convention §3) :
     - `TeacherNameFormat`: `"SurnameOnly"`, `"FirstnameOnly"`, `"SurnameFirstname"`, `"FirstnameSurname"`, `"InitialSurname"`
     - `StudentNameFormat`: `"SurnameAndFirstname"`, `"SurnameOnly"`, `"FirstnameOnly"`

#### Rétrocompatibilité lecture spec 2 (`ExportConfig`, §4.16)
- Le bloc historique `ExportConfig` (`minimum_spec_version: 2`, `needed_entry: true`) reste reconnu **en lecture uniquement** (l'encodeur ne l'émet plus).
- **Règle de non-ambiguïté** : si un fichier contient à la fois l'ancien bloc `ExportConfig` (spec 2) ET un nouveau bloc `DisplayConfig` ou `ExportSettings` (spec 3), le décodeur retourne une erreur explicite (`DecodeError::ConflictingBlocks` ou équivalent).
- **Migration automatique** lors de la lecture d'un `ExportConfig` spec 2 :
  - `background_color`, `stripes_color_enabled`, `stripes_color`, `no_interrogation_color`, `annotation_color_enabled`, `annotation_color` -> `DisplayConfig.palette` (`incompat_violation_color_enabled = true`, couleur saumon par défaut).
  - `extra_colors` (`name -> color`) -> pour chaque semaine du `GeneralPlanning` dont `week.annotation == Some(name)`, insérer `(week_id, color)` dans `DisplayConfig.week_colors`. Les clés orphelines sans semaine correspondante sont ignorées.
  - Les champs purement export -> `ExportConfig` avec `teacher_name_format = SurnameOnly`, `student_name_format = SurnameAndFirstname`, `display_periods = true`.

### 3.3 Opérations (`colloscopes/ops`)
- Nouveau module `display_config.rs` + `OpCategory::DisplayConfig` + `UpdateOp::DisplayConfig(DisplayConfigUpdateOp)` :
  - `UpdatePalette(DisplayPalette)`
  - `SetWeekColor(WeekId, Option<Color>)`
  - `SetSlotOrientation(SlotId, Option<TextOrientation>)`
  - `UpdateDisplayConfig(DisplayConfig)` (utile pour réinitialisation globale ou édition groupée en une seule entrée d'historique)
- `ExportConfigUpdateOp` :
  - `UpdateColloscopeConfig(export_config::ColloscopeConfig)` (ne prend plus la map d'orientations).
  - `UpdateGlobalConfig(export_config::GlobalConfig)` (formats de noms).
- `warning_text.rs` : mettre à jour le libellé de cascade pour `DisplaySlotOrientationKey` et ajouter celui pour `DisplayWeekColorKey`.

### 3.4 Export XLSX (`colloscopes/xlsx`)
- `Config::from((&display_config, &export_config))` (ou `Config::from_configs(&DisplayConfig, &ExportConfig)`).
- `GlobalConfig` côté `xlsx` porte :
  - `background_color`, `stripes_color` (issus de `DisplayConfig.palette`, toujours utilisés par **toutes** les feuilles)
  - `teacher_name_format`, `student_name_format` (issus de `ExportConfig.global`)
- `ColloscopeConfig` côté `xlsx` :
  - Ajoute `display_periods: bool`.
  - Retire `extra_colors: BTreeMap<String, Color>` ; `colloscope_sheet::build` lit directement `data.display_config.week_colors` et `data.display_config.resolved_slot_orientation(*slot_id, subject)`.
  - Helper `format_teacher_name(surname, firstname, format)` testé unitairement sur les 5 variantes + cas vides.
  - Gestion propre des indices de lignes (`row = 0` si `!display_periods`, décalage de `header_row` et `data_start_row`).
- `per_student_groups_sheet.rs` & `per_group_list_sheet.rs` :
  - Adaptent les colonnes Nom / Prénom, bordures (médianes vs externes) et largeurs de colonnes selon `global.student_name_format`.

### 3.5 Bindings Python & script d'exemple (`colloscopes/python`, `scripts/`)
- Ajouter `doc.display_config` (vue + `DisplayConfigData`, `DisplayPaletteData`, `week_colors`, `slot_orientations`, `orientation_for(slot)`, `color_for(week)`, setters associés).
- Mettre à jour `doc.export_config` (retrait des couleurs et orientations, ajout `teacher_name_format`, `student_name_format`, `display_periods`, exposition des enums `TeacherNameFormat` et `StudentNameFormat`).
- Mettre à jour `colloscopes/python/src/data.py`, la suite de tests `colloscopes/python/tests/`, et `scripts/examples/custom_export_xlsx.py`.

### 3.6 Interface GTK4 (`colloscopes/gtk4`)

#### Panneau Export (`editor/export_panel.rs` et sous-dialogs)
- **`global_config_dialog.rs`** :
  - Retire les 3 lignes de couleurs (fond, zébrage).
  - Ajoute deux `adw::ComboRow` :
    - « Format du nom des colleurs » (`Nom`, `Prénom`, `Nom Prénom`, `Prénom Nom`, `P. Nom`)
    - « Format du nom des élèves » (`Nom et prénom`, `Nom uniquement`, `Prénom uniquement`)
- **`colloscope_config_dialog.rs`** :
  - Retire toutes les sections couleurs, `extra_colors` et orientations par créneau.
  - Ajoute un `adw::SwitchRow` « Afficher la ligne des périodes » (`display_periods`) au-dessus des dates de semaines et annotations.
- **`export_panel.rs` & `editor.rs`** :
  - Simplifie `ExportPanelInput::Update` (plus besoin de `annotations`, `subjects`, `teachers`, `slots`, `export_orientations` ; passe `(display_config, export_config, file_name)`).
  - Met à jour le libellé de la ligne globale (« Options générales » / « Format des noms dans les feuilles exportées »).

#### Panneau Colloscope (`editor/colloscope.rs`, `colloscope_display.rs`, `grid_model.rs`, `grid_canvas.rs`)
- **Flux de données** :
  - `ColloscopeInput::Update(Parameters, Colloscope, DisplayConfig)` : `DisplayConfig` ne fait **pas** partie de `model_data_changed`, donc aucune relance du modèle ILP lors d'un changement visuel.
  - `ColloscopeOutput::UpdateDisplayConfig(DisplayConfigUpdateOp)` câblé dans `editor.rs`, avec `OpCategory::DisplayConfig => Some(PanelNumbers::Colloscope)`.
- **`GridPalette::from_display_config(&DisplayConfig)`** :
  - `incompat_violation: Option<Rgb>` (suit directement `palette.incompat_violation_color_enabled` : plus de fallback forcé quand désactivé).
  - Résolution par `WeekId` : `display_config.forced_week_color(week_id)` > `!week.interrogations` > `week.annotation.is_some()`.
  - Orientation par `SlotId` : `display_config.resolved_slot_orientation(slot_id, subject)`.
- **Boîte de dialogue « Apparence » (`editor/colloscope/appearance_dialog.rs`)** :
  - Bouton icône dans la barre d'outils du panneau Colloscope (à côté du verrouillage des en-têtes / groupes à répartir), avec tooltip « Apparence du colloscope ».
  - Contient :
    - Groupe *Fond et zébrage* : couleur de fond, switch zébrage, couleur de zébrage.
    - Groupe *Couleurs spéciales* : couleur des semaines sans colle, switch + couleur des semaines annotées, switch + couleur des incompatibilités.
    - Bouton « Restaurer les valeurs par défaut » (palette + option de réinitialiser les surcharges par semaine / par créneau si présentes).
- **Édition contextuelle directe sur la grille (popovers non-modaux, même ergonomie que `interrogation_popover.rs`)** :
  - **Clic sur un en-tête de semaine (`HitTarget::WeekHeader { col }`)** -> `week_color_popover.rs` :
    - Affiche le titre de la semaine (numéro, dates si connues, annotation si présente).
    - Sélecteur de couleur (`gtk::ColorDialogButton`) + éventuelles pastilles rapides des couleurs personnalisées déjà utilisées sur d'autres semaines du document (pour harmoniser plusieurs semaines en un clic).
    - Bouton « Couleur par défaut » (visible/actif si une couleur personnalisée est définie -> `SetWeekColor(week_id, None)`).
  - **Clic sur l'en-tête Colleur ou Créneau d'une ligne (`HitTarget::RowHeader { row, col }`)** -> `slot_orientation_popover.rs` :
    - Affiche le créneau (matière, colleur, horaire).
    - 3 choix exclusifs : `Par défaut (horizontal/vertical)`, `Horizontal`, `Vertical` -> `SetSlotOrientation(slot_id, ...)`.
  - Indication visuelle discrète au survol (curseur pointer + léger surlignage d'en-tête cliquable + mention dans le tooltip).

---

## 4. Stratégie incrémentale (« expand-and-contract ») et découpage en commits

Pour garder un historique propre où **chaque commit compile et passe les tests sur tout le workspace** (`cargo check --workspace && cargo test --workspace`), on applique une migration en trois temps : **ajouter** les nouvelles structures en parallèle (*expand*), **migrer** chaque consommateur un par un, puis **retirer** le code devenu mort (*contract*).

### Étape 1 — Socle `DisplayConfig` et nouvelles options d'export (*Expand*)
- **Crates** : `state-colloscopes`, `ops`, `testgen-colloscopes`, `property-tests` (+ valeurs par défaut sur les constructeurs aval si nécessaire pour la compilation).
- **Contenu** :
  - Créer `state-colloscopes/src/display_config.rs` (`Color`, `DisplayPalette`, `DisplayConfig` avec `week_colors` et `slot_orientations`) et ajouter `display_config: DisplayConfig` sur `InnerData`.
  - Intégrer `DisplayConfig` dans `ops.rs`, `refs.rs` (`WeekRefSite::DisplayWeekColorKey`, `SlotRefSite::DisplaySlotOrientationKey`), `invariants.rs`, `resolution.rs`, `compact.rs`, `partial_order_tests.rs`.
  - Ajouter `TeacherNameFormat`, `StudentNameFormat` sur `export_config::GlobalConfig` et `display_periods: bool` sur `export_config::ColloscopeConfig` (sans encore supprimer les anciens champs de couleur ni `params.export_orientations`).
  - Créer `colloscopes/ops/src/display_config.rs` (`DisplayConfigUpdateOp`, `OpCategory::DisplayConfig`), mettre à jour `warning_text.rs`, et ajouter le routage `OpCategory::DisplayConfig => Some(PanelNumbers::Colloscope)` dans `editor.rs`.
  - Mettre à jour `testgen-colloscopes` et `property-tests`.
- **Validation** : `cargo fmt --all --check && cargo test --workspace`.

### Étape 2 — Spécification & stockage spec 3 (`DisplayConfig` + `ExportSettings`) et migration spec 2
- **Crates / docs** : `docs/file_format/file_format.md`, `colloscopes/storage`.
- **Contenu** :
  - Mettre à jour `docs/file_format/file_format.md` avec `DisplayConfig` (§4.18) et `ExportSettings` (§4.21), tous deux `minimum_spec_version: 3`, `needed_entry: false`, et documenter `ExportConfig` (§4.16) comme bloc spec 2 lu et migré.
  - Implémenter `format/display_config.rs`, `format/export_settings.rs`, l'encodage canonique spec 3, le décodage + migration spec 2 (`ExportConfig` + `extra_colors` -> `display_config.week_colors`), et le rejet explicite en cas de présence simultanée d'un ancien bloc `ExportConfig` et d'un nouveau bloc `DisplayConfig`/`ExportSettings`.
  - Retirer les blocs non publiés `SlotExportOrientations` et `ExportIncompatViolationColor` ; mettre à jour `spec2_populated_golden.json` et ajouter les tests dédiés de migration spec 2 et de conflits.
- **Validation** : `cargo fmt --all --check && cargo test --workspace`.

### Étape 3 — Export XLSX (`colloscopes/xlsx`)
- **Crates** : `colloscopes/xlsx` (+ passage de `(&display_config, &export_config)` aux points d'appel dans `gtk4` et `python`).
- **Contenu** :
  - Construire `xlsx::Config` à partir de `(&DisplayConfig, &ExportConfig)` et lire `data.display_config.week_colors` + `data.display_config.resolved_slot_orientation`.
  - Implémenter `format_teacher_name` (5 variantes + cas limites champs vides) dans `colloscope_sheet.rs`.
  - Implémenter `display_periods: bool` dans `colloscope_sheet.rs`.
  - Adapter les colonnes Nom / Prénom selon `student_name_format` dans `per_student_groups_sheet.rs` et `per_group_list_sheet.rs`.
  - Couvrir tous les cas par des tests unitaires dans `colloscopes/xlsx`.
- **Validation** : `cargo fmt --all --check && cargo test --workspace`.

### Étape 4 — Bindings Python & script d'exemple
- **Crates / scripts** : `colloscopes/python`, `scripts/examples/custom_export_xlsx.py`.
- **Contenu** :
  - Exposer `doc.display_config` (`DisplayConfigData`, `DisplayPaletteData`, `week_colors`, `slot_orientations`, `orientation_for`, `color_for`).
  - Mettre à jour `doc.export_config` (`TeacherNameFormat`, `StudentNameFormat`, `display_periods`, retrait des couleurs et orientations).
  - Mettre à jour `data.py`, la suite de tests `colloscopes/python/tests/`, et `scripts/examples/custom_export_xlsx.py`.
- **Validation** : `cargo fmt --all --check && cargo test --workspace`.

### Étape 5 — Interface GTK4 : Panneau Export allégé & nouvelles options
- **Crates** : `colloscopes/gtk4` (`export_panel.rs`, `global_config_dialog.rs`, `colloscope_config_dialog.rs`, `editor.rs`).
- **Contenu** :
  - Mettre à jour `global_config_dialog.rs` : `ComboRow` format des noms colleurs et élèves, retrait des couleurs.
  - Mettre à jour `colloscope_config_dialog.rs` : `SwitchRow` « Afficher la ligne des périodes », retrait des couleurs, `extra_colors` et orientations par créneau.
  - Alléger `ExportPanelInput::Update` et `editor.rs`.
- **Validation** : `cargo fmt --all --check && cargo test --workspace` + revue visuelle.

### Étape 6 — Interface GTK4 : Panneau Colloscope sur `DisplayConfig` + boîte « Apparence »
- **Crates** : `colloscopes/gtk4` (`colloscope.rs`, `appearance_dialog.rs`, `colloscope_display.rs`, `grid_model.rs`, `editor.rs`).
- **Contenu** :
  - Basculer le panneau Colloscope et `GridModel` sur `DisplayConfig` (sans déclencher `model_data_changed` ni reconstruction ILP).
  - Aligner `incompat_violation` sur `incompat_violation_color_enabled`, résoudre les couleurs via `week_colors` et les orientations via `slot_orientations`.
  - Ajouter le bouton « Apparence » et la modale `appearance_dialog.rs` (fond, zébrage, semaines sans colle, annotations, incompatibilités, restauration par défaut).
- **Validation** : `cargo fmt --all --check && cargo test --workspace` + revue visuelle.

### Étape 7 — Interface GTK4 : Édition contextuelle directe sur la grille du Colloscope
- **Crates** : `colloscopes/gtk4` (`week_color_popover.rs`, `slot_orientation_popover.rs`, `colloscope_display.rs`, `grid_canvas.rs`, `grid_layout.rs`, `colloscope.rs`).
- **Contenu** :
  - Popover de couleur de semaine au clic sur `HitTarget::WeekHeader` : sélecteur couleur + **pastilles rapides** des couleurs déjà utilisées sur d'autres semaines du document + bouton « Couleur par défaut ».
  - Popover d'orientation du texte au clic sur `HitTarget::RowHeader` (Colleur / Créneau) : `Par défaut` / `Horizontal` / `Vertical`.
  - Retour visuel discret au survol (curseur, surlignage léger, tooltip).
- **Validation** : `cargo fmt --all --check && cargo test --workspace` + revue visuelle.

### Étape 8 — Nettoyage final (*Contract*)
- **Crates** : `state-colloscopes`, `ops`, `testgen-colloscopes`, `property-tests`, `storage` (tests éventuels).
- **Contenu** :
  - Retirer les anciens champs devenus morts : champs couleur et `extra_colors` de `state-colloscopes/src/export_config.rs` (tout en conservant `storage/src/format/export_config.rs` intact pour la lecture spec 2), `params.export_orientations`, `export_orientations.rs`, `ExportConfigOp::SetSlotOrientation`, `SlotRefSite::ExportOrientationKey`, et le paramètre `BTreeMap<SlotId, TextOrientation>` de `ExportConfigUpdateOp::UpdateColloscopeConfig`.
  - Nettoyer les tests et générateurs associés.
- **Validation finale** : `cargo fmt --all --check && cargo check --workspace && cargo test --workspace && cargo clippy -p collomatique-gtk4 --all-targets --no-deps`.
