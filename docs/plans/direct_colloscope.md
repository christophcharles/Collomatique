# Plan : Édition directe depuis le Colloscope (`direct_colloscope`)

## 1. Objectif et périmètre

Rendre le panneau **Colloscope** (et sa fenêtre **Groupes de colle**) autonome pour la majorité des opérations courantes d'édition : semaines, périodes, matières, colleurs, créneaux et listes de groupes. Le modèle de données (`collomatique-state-colloscopes`) et le format de fichier restent inchangés. Ce plan ne touche pas encore aux anciens panneaux (leur nettoyage ou suppression pourra être décidé et fait ensuite, y compris en fin de cette branche), mais conçoit l'architecture pour ne rien y coupler.

### Dans le périmètre
- **Semaines** : activer/désactiver les colles d'une semaine directement dans le popover Semaine.
- **Fenêtre Groupes de colle** :
  - Renommer un groupe inline dans le popover de groupe (vue par liste).
  - Ouvrir les paramètres, vider ou supprimer une liste de groupes depuis la vue générale (popover d'en-tête de colonne) et depuis la vue par liste (encart résumé + actions sous le vaisseau « Sans groupe »).
  - Créer une nouvelle liste de groupes depuis la barre d'onglets en bas.
- **Périodes** : cliquer sur un en-tête de période → popover résumé + modifier la durée, découper, fusionner avec la précédente, supprimer.
- **Colleurs et créneaux** :
  - Séparer le clic sur la colonne **Colleur** (popover Colleur : résumé, éditer, supprimer) du clic sur la colonne **Horaire** (popover Créneau : résumé, orientation du texte, éditer, monter/descendre, supprimer).
  - En-tête de colonne **Colleur** : sous-titre discret `N sans créneau` s'il y en a, et clic → popover listant tous les colleurs (avec tag `sans créneau`, éditer, supprimer).
- **Matières** :
  - Clic sur un bloc **Matière** → popover résumé, switches d'activation par période, éditer, monter/descendre (en sautant d'éventuelles matières sans colles intercalées), ajouter un créneau, supprimer.
  - Ligne placeholder sur la grille pour les matières avec colles qui n'ont pas encore de créneau (avec invitation / accès direct à l'ajout du premier créneau).
  - En-tête de colonne **Matière** : sous-titre discret `N sans colle` s'il y en a, et clic → popover listant toutes les matières dans leur ordre exact (avec tag `sans colle`, éditer, monter/descendre d'un cran, supprimer).
- **Barre de titre simplifiée du Colloscope** (toujours visible, même sur document vide) : uniquement 3 boutons à côté du titre (*menu `+`* pour Nouvelle période / Nouvelle matière / Nouveau colleur, *Groupes de colle*, et un *menu d'options* regroupant Figer les volets, Apparence et Effacer le colloscope).
- **États vides de la grille** : la grille s'affiche dès qu'il y a au moins une période (avec semaines) et une matière avec colles (plus besoin d'un créneau existant), et les cartes d'état vide proposent directement le bouton d'action correspondant.

### Hors périmètre (volontairement reporté)
- Édition de la date de première semaine (`first_week`).
- Suppression ou nettoyage des panneaux existants (`Planning général`, `Matières`, `Colleurs`, `Créneaux`, `Listes de groupes`) : hors périmètre de ce plan initial, à évaluer une fois ces étapes en place (potentiellement en suite directe sur cette branche).
- Édition des associations `(période, matière) → liste de groupes` depuis la grille.
- Gestion des matières sans colles depuis le panneau Incompatibilités.

---

## 2. Décisions d'architecture transversales

### 2.1 Où vivent les modales partagées ?

Nous devons ouvrir 6 modales existantes depuis de nouveaux points d'entrée :
- `general_planning::period_duration::Dialog`
- `general_planning::period_cut::Dialog`
- `subjects::subject_params::Dialog`
- `teachers::dialog::Dialog`
- `slots::slot_params::Dialog`
- `group_lists::edit_dialog::Dialog`

#### Pourquoi ne pas router vers les anciens panneaux ?
1. Les anciens panneaux (`GeneralPlanning`, `Subjects`, `Teachers`, `Slots`, `GroupLists`) sont voués à être simplifiés ou supprimés à terme : coupler le Colloscope à eux irait à contre-courant.
2. Chaque ancien panneau émet des ops que `Editor` tague avec son propre `PanelNumbers` (`PanelNumbers::Subjects`, etc.), ce qui casserait le comportement attendu d'Annuler/Rétablir depuis le Colloscope.

#### Cas particulier de la fenêtre *Groupes de colle* (`group_lists_window::Dialog`)
La fenêtre *Groupes de colle* est un `adw::Window` indépendant (pas un onglet de la fenêtre principale). Une modale ouverte depuis cette fenêtre **doit** avoir `.transient_for(&group_lists_window)` et rappeler `group_lists_window.present()` à sa fermeture (notamment sous Windows), sinon elle passe derrière ou ramène le focus sur la fenêtre principale.
→ **`group_lists::edit_dialog::Dialog` doit donc être instancié directement dans `group_lists_window::Dialog`**, avec `transient_for` sur cette fenêtre.

#### Pour les 5 modales de la fenêtre principale : `editor/entity_dialogs.rs` possédé par `Editor`

- On expose en `pub(crate)` les 5 modules de dialogues existants (`period_duration`, `period_cut`, `subject_params`, `teachers::dialog`, `slots::slot_params`).
- Un nouveau composant léger `editor::entity_dialogs::EntityDialogs` (sans vue propre, `root` = fenêtre principale via `transient_for`) possède une **unique instance** de chacune de ces 5 modales et gère son propre état « quelle opération est en cours + quel `PanelNumbers` l'a demandée ».
- `Editor` lui pousse `Update(Parameters)` (ce qui rafraîchit aussi `WeekPatternContext` en un seul endroit), reçoit ses `UpdateOp(op, panel)` (avec `PanelNumbers::WeekPatterns` pour les `WeekPatternOp` issus des pickers) et `PresentParent`.
- `Colloscope` n'a plus à posséder aucun `Controller<Dialog>` pour ces entités : il émet simplement `ColloscopeOutput::DirectEdit(DirectEditRequest)` vers `Editor` (`AddPeriod`, `EditPeriodDuration(id)`, `CutPeriod(id)`, `AddSubject`, `EditSubject(id)`, `AddTeacher`, `EditTeacher(id)`, `AddSlot(subject_id)`, `EditSlot(slot_id)`).
- **Avantages** : une seule instance en mémoire des 5 modales, zéro alourdissement de `colloscope.rs`, gestion centralisée de `WeekPatternContext` et `PresentParent`, et le jour où on migre ou supprime les anciens panneaux, tout est déjà au niveau de `Editor`.

### 2.2 Décomposition interne de `colloscopes/gtk4/src/editor/colloscope/`

`colloscope.rs` dépasse déjà 1 700 lignes. Pour garder le code lisible :
- Regrouper tous les popovers du colloscope dans un sous-dossier `colloscope/popovers/` :
  - Existants (déplacés) : `interrogation.rs`, `week.rs` (ancien `week_color_popover.rs`), `slot.rs` (ancien `slot_orientation_popover.rs`).
  - Nouveaux : `period.rs`, `subject.rs`, `teacher.rs`, `subjects_list.rs`, `teachers_list.rs`.
- Garder `colloscope_display.rs` concentré sur la coordination canvas ↔ popovers et l'émission d'actions haut niveau (`DisplayOutput`), tandis que `colloscope.rs` route les actions vers `Editor` (`UpdateOp` directs ou `DirectEditRequest` pour les actions nécessitant une modale).

### 2.3 Nouvelle opération `SubjectsUpdateOp::ChangeSubjectPosition`

Actuellement, `SubjectsUpdateOp` ne possède que `MoveSubjectUp(SubjectId)` et `MoveSubjectDown(SubjectId)` (qui déplacent de `±1` dans `ordered_subject_list`). Or, si une matière sans colles est intercalée entre deux matières visibles sur la grille, cliquer « Descendre » sur la première avec `MoveSubjectDown` la ferait passer derrière la matière cachée sans aucun changement visible sur la grille.

- Ajouter `SubjectsUpdateOp::ChangeSubjectPosition(SubjectId, usize)` dans `colloscopes/ops/src/subjects.rs` (qui délègue directement à `SubjectOp::ChangePosition(id, new_pos)`, déjà supporté par `collomatique-state-colloscopes`, avec une erreur dédiée `ChangeSubjectPositionError::{InvalidSubjectId, PositionOutOfBounds}`).
- Libellé d'historique : `"Déplacer une matière"` (ou `"Remonter une matière"` / `"Descendre une matière"` selon le sens par rapport à la position actuelle — à trancher, `"Déplacer une matière"` est simple et uniforme, mais `get_desc` ne reçoit que `&self`, pas l'état, donc `"Déplacer une matière"` est naturel).
- Mettre à jour `colloscopes/property-tests/tests/property_update_ops.rs` (génération aléatoire de `ChangeSubjectPosition`).
- Exposer la méthode correspondante côté Python (`colloscopes/python/src/collections/subjects.rs`, ex. `move_to(id, position)` ou `change_position`) + test dans `subjects_write.py` pour garder la parité API Python / `ops`.
- Sur la grille : dans le popover d'un bloc matière, « Monter » / « Descendre » calcule la position dans `ordered_subject_list` de la matière **avec colles** précédente / suivante, et émet un unique `ChangeSubjectPosition(id, target_pos)` (une seule entrée Undo). Dans le popover de l'en-tête `Matière` (qui affiche toutes les matières), on garde `MoveSubjectUp` / `MoveSubjectDown`.

### 2.4 Règles UX communes à tous les popovers

- Même mécanique que les popovers existants : `autohide: false`, fermeture au scroll / clic extérieur / ouverture d'un autre popover, protection anti-réouverture immédiate (`dismissed_target_on_press`), synchronisation live sur `Update` (et fermeture propre si la cible a été supprimée entre-temps).
- Libellés en français sans tirets cadratins (`—`/`―`) : utiliser `:` ou `·`.
- Actions destructives (supprimer, vider) clairement identifiées (`destructive-action` ou icône `user-trash-symbolic` avec style discret + tooltip explicite) ; les cascades éventuelles continuent de passer automatiquement par `warning_op` côté `Editor`.
- Boutons indisponibles : **grisés** (`set_sensitive(false)`) plutôt que cachés, avec tooltip explicatif (cohérent avec notre convention sur le bouton Vider).

---

## 3. Spécification détaillée par brique

### Brique 1 : Switch « Semaine avec colles » dans le popover Semaine
- Fichier : `colloscope/popovers/week.rs` (actuellement `week_color_popover.rs`).
- Remplacer le label statique `"Semaine sans colle"` dans la section entre le titre et les pastilles de couleurs par une ligne dédiée :
  - Label `"Semaine avec colles"` + `gtk::Switch` (état = `has_interrogations`).
  - Changement immédiat via `GeneralPlanningUpdateOp::UpdateWeekStatus(period_id, week_in_period, active)`.
  - Garde `suppress_switch_changed` pour éviter les boucles lors des `Open` / `Sync`.
- Mettre à jour le tooltip de l'en-tête de semaine dans `grid_model.rs` (`"Cliquer pour configurer la semaine"` au lieu de `"Cliquer pour choisir la couleur de la semaine"`).

### Brique 2 : Édition directe dans la fenêtre « Groupes de colle »
- **Renommage inline d'un groupe** (`group_members_popover.rs`) :
  - Ajouter en haut du popover (juste sous le titre/sous-titre, avant la liste des élèves) une ligne d'édition du nom du groupe : `gtk::Entry` (placeholder = numéro/nom par défaut du groupe, texte = nom personnalisé ou vide) + bouton de validation explicite (icône `object-select-symbolic`, grisé si non modifié, activation sur `Enter`), exactement sur le même modèle que les annotations de semaine dans `week_color_popover.rs`.
  - À la validation : clone du `GroupList`, mise à jour de `group_names[group_index]` (chaîne trimmée, `None` si vide), émission de `GroupListsUpdateOp::UpdateGroupList(group_list_id, updated)`.
- **Vue générale (`overview_display.rs`, `overview_canvas.rs`, `overview_layout.rs`)** :
  - Retirer le bouton corbeille dessiné directement dans chaque en-tête de colonne (`ColClearButton` / `CLEAR_BTN_*`).
  - Rendre l'en-tête de colonne (`HitTarget::ColHeader { col }`) entièrement cliquable (avec survol visuel + tooltip `"Cliquer pour gérer la liste de groupes"`).
  - Nouveau popover `group_list_header_popover.rs` :
    - Titre : nom de la liste ; sous-titre : statut (`Complet`, `N sans groupe`, `Aucune matière associée`).
    - Résumé compact : nombre de groupes, taille des groupes (`min à max élèves / groupe`), matières associées (si présentes).
    - Boutons d'action : **Paramètres…** (ouvre `group_lists::edit_dialog`), **Vider les affectations** (grisé si déjà vide), **Supprimer la liste** (destructive).
- **Vue par liste (`per_list_display.rs`, `per_list_canvas.rs`, `per_list_layout.rs`)** :
  - Retirer `GroupsClearButton` de l'en-tête de la table de gauche et renommer l'en-tête `"Groupes"` → `"Groupe"` (au singulier).
  - Placer en bas du volet droit (sous le vaisseau flottant « Sans groupe ») un encart GTK (`card`) via `gtk::Overlay` aligné en bas à droite :
    - Largeur synchronisée sur la largeur du vaisseau (`vessel_card.width`, y compris lors du redimensionnement du séparateur), et `PerListLayout` réduit la hauteur de `vessel_card` de `footer_h + PANE_GAP` pour que les deux cartes ne se chevauchent jamais et que le drag-and-drop sur le canvas unique reste intact.
    - Contenu : résumé compact (taille des groupes, nb de groupes, matières associées) + boutons **Paramètres…**, **Vider** (grisé si aucune affectation), **Supprimer**.
- **Barre d'onglets en bas de `group_lists_window.rs`** :
  - Ajouter un bouton `+` (`list-add-symbolic`, tooltip `"Ajouter une liste de groupes"`) dans la barre d'onglets (à droite de la zone scrollable, ou juste après les onglets, toujours accessible même quand il n'y a aucune liste).
  - Clic → ouvre `group_lists::edit_dialog` en mode création (`GroupList::default()`), validation → `GroupListsUpdateOp::AddNewGroupList(gl)` et bascule automatique sur l'onglet de la nouvelle liste dès sa réception dans `Update` (en mémorisant l'ensemble des `GroupListId` existants avant l'ajout pour détecter le nouvel identifiant).
- **Instanciation de `edit_dialog`** :
  - Rendre `group_lists::edit_dialog` `pub(crate)`.
  - Instancié dans `group_lists_window::Dialog` avec `.transient_for(&root_window)` et gestion de `PresentParent` vers `root_window.present()`.
  - `group_lists_window::DialogOutput` ajoute `UpdateGroupListsOp(GroupListsUpdateOp)` relayé par `Colloscope` vers `Editor` avec `PanelNumbers::Colloscope`.
  - Mettre aussi à jour l'état vide de `overview_display` (quand il n'y a aucune liste de groupes) pour proposer directement un bouton `"Ajouter une liste de groupes"`.

### Brique 3 : Infrastructure `EntityDialogs`, `ChangeSubjectPosition` et rangement `colloscope/popovers/`
- **`collomatique-ops` + `property-tests` + `collomatique-python`** :
  - Ajout de `SubjectsUpdateOp::ChangeSubjectPosition(SubjectId, usize)` et tests unitaires / property-tests / binding Python.
- **`colloscopes/gtk4/src/editor/colloscope/popovers/`** :
  - Déplacer `interrogation_popover.rs`, `week_color_popover.rs`, `slot_orientation_popover.rs` dans `colloscope/popovers/` (`mod.rs`, `interrogation.rs`, `week.rs`, `slot.rs`) sans changement fonctionnel.
- **`colloscopes/gtk4/src/editor/entity_dialogs.rs`** :
  - Rendre `pub(crate)` les 5 modules de dialogues : `general_planning::{period_duration, period_cut}`, `subjects::subject_params`, `teachers::dialog`, `slots::slot_params`.
  - Créer `EntityDialogs` et l'enum `DirectEditRequest` :
    - `AddPeriod`, `EditPeriodDuration(PeriodId)`, `CutPeriod(PeriodId)`
    - `AddSubject`, `EditSubject(SubjectId)`
    - `AddTeacher`, `EditTeacher(TeacherId)`
    - `AddSlot(SubjectId)`, `EditSlot(SlotId)`
  - Brancher `EntityDialogs` dans `Editor` (`EditorInput::DirectEdit(DirectEditRequest, PanelNumbers)`), avec mise à jour de `Parameters` / `WeekPatternContext` dans `update_all_views`.
  - Ajouter `ColloscopeOutput::DirectEdit(DirectEditRequest)` et `ColloscopeOutput::UpdateAnyOp(collomatique_ops::UpdateOp)` (ou variantes dédiées par famille : `UpdateSubjects`, `UpdateTeachers`, `UpdateSlots`, `UpdateGroupLists`, etc. — une variante unique `UpdateOp(collomatique_ops::UpdateOp)` simplifierait d'ailleurs beaucoup `ColloscopeOutput` !).

### Brique 4 : Barre de titre simplifiée, menu `+` et popover Périodes
- **Simplification de la barre de titre et menu `+` dans `colloscope.rs`** :
  - Rendre la barre de titre du panneau Colloscope **toujours visible** (même sur document vide).
  - Réduire la barre à **3 boutons** à côté du titre `"Colloscope"` :
    1. **Bouton `+`** (`gtk::MenuButton`, `list-add-symbolic`, tooltip `"Ajouter…"`) : ouvre un popover menu contenant dans un premier temps *Nouvelle période* (puis *Nouveau colleur* à l'étape 5 et *Nouvelle matière* à l'étape 6).
    2. **Bouton Groupes de colle** (`system-users-symbolic`, toujours accessible).
    3. **Bouton d'options** (`gtk::MenuButton`, `view-more-symbolic`, tooltip `"Options du colloscope"`, visible quand `has_colloscope_grid()`) : ouvre un popover menu regroupant les 3 actions précédemment éparses dans la barre :
       - **Figer les volets** (ligne avec `gtk::Switch`, état = `freeze_headers`)
       - **Apparence du colloscope…**
       - Séparateur
       - **Effacer le colloscope** (style action destructive, grisé avec tooltip `"Le colloscope est déjà vide"` si vide).
- **Clic sur `PeriodHeader`** (`grid_canvas.rs`, `colloscope_display.rs`) :
  - Brancher le clic et le survol visuel sur `HitTarget::PeriodHeader { period_idx }` + tooltip explicite.
  - Créer `colloscope/popovers/period.rs` :
    - Titre : `"Période N"`, sous-titre : dates (`Du … au …`, si `first_week` définie) et durée (`X semaines · Y avec colles`).
    - Actions :
      - **Modifier la durée…** → `DirectEditRequest::EditPeriodDuration(period_id)`
      - **Découper la période…** (grisé si `week_count <= 1`) → `DirectEditRequest::CutPeriod(period_id)`
      - **Fusionner avec la précédente** (grisé si première période) → `GeneralPlanningUpdateOp::MergeWithPreviousPeriod(period_id)`
      - **Supprimer la période** (destructive) → `GeneralPlanningUpdateOp::DeletePeriodAndWeeks(period_id)`

### Brique 5 : Séparation Colleur / Créneau et en-tête Colleur
- **Séparation du hit-testing** (`grid_canvas.rs`, `colloscope_display.rs`) :
  - Remplacer `OpenPopoverTarget::RowHeader(SlotId)` par deux cibles distinctes :
    - `OpenPopoverTarget::TeacherCell(SlotId)` (clic sur `FixedColKind::Teacher`)
    - `OpenPopoverTarget::SlotCell(SlotId)` (clic sur `FixedColKind::Time`)
  - Mettre à jour le survol et les tooltips des deux colonnes séparément (survol individuel de la cellule Colleur vs la cellule Horaire).
- **Nouveau popover Colleur (`colloscope/popovers/teacher.rs`)** :
  - Titre : prénom + nom du colleur.
  - Résumé compact : email, téléphone (si renseignés), matières enseignées, nombre de créneaux.
  - Actions : **Modifier…** (`DirectEditRequest::EditTeacher(teacher_id)`), **Supprimer** (`TeachersUpdateOp::DeleteTeacher(teacher_id)`).
- **Enrichissement du popover Créneau (`colloscope/popovers/slot.rs`)** :
  - Conserver le bloc orientation du texte (`Par défaut / Horizontal / Vertical`).
  - Ajouter au-dessus : résumé du créneau (jour/heure, modèle de semaines si défini, coût si non nul, informations supplémentaires si présentes).
  - Ajouter en dessous : **Modifier…** (`DirectEditRequest::EditSlot(slot_id)`), **Monter** / **Descendre** (`SlotsUpdateOp::MoveSlotUp` / `MoveSlotDown`, grisés aux extrémités dans la matière), **Supprimer** (`SlotsUpdateOp::DeleteSlot(slot_id)`).
- **En-tête de colonne `Colleur` + popover liste des colleurs (`colloscope/popovers/teachers_list.rs`)** :
  - Splitter `HitTarget::CornerHeader` en `HitTarget::CornerHeader { col: CornerColKind }` (`Subject`, `Teacher`, `Time`).
  - Dans `grid_canvas.rs`, afficher sous `"Colleur"` le sous-titre discret `1 sans créneau` / `N sans créneau` lorsque des colleurs n'ont aucun créneau.
  - Clic sur l'en-tête `Colleur` (actif dès qu'il y a au moins 1 colleur) → popover `teachers_list.rs` listant **tous les colleurs** (triés comme dans le panneau Colleurs), chacun avec :
    - Nom + tag discret `sans créneau` s'il n'a aucun créneau.
    - Boutons compacts : éditer (`document-edit-symbolic`), supprimer (`user-trash-symbolic`).
    - Bouton **Nouveau colleur…** en bas du popover (`DirectEditRequest::AddTeacher`).
- **Menu `+`** : ajouter *Nouveau colleur* → `DirectEditRequest::AddTeacher`.

### Brique 6 : Popover Matières, lignes placeholder, en-tête Matière et états vides
- **Lignes placeholder pour matières avec colles sans créneau** (`grid_model.rs`, `grid_layout.rs`, `grid_canvas.rs`) :
  - Dans `GridModel::from_document`, inclure toute matière dont `parameters.interrogation_parameters.is_some()`, même si `subject_slots` est vide.
  - Introduire une distinction dans `GridRow` (ex. `GridRowKind::Slot(SlotRowModel)` vs `GridRowKind::EmptySubjectPlaceholder { subject_id, subject_name, subject_block_index }`) :
    - Le `SubjectBlockHeader` s'affiche normalement à gauche (hauteur `ROW_HEIGHT`).
    - À droite (colonnes Colleur + Horaire + semaines), afficher un texte atténué centré/aligné à gauche : `"Aucun créneau · Cliquer pour en ajouter un"` (ou `"Aucun créneau"` dans la partie gauche).
    - Clic sur la zone placeholder → ouvre directement `DirectEditRequest::AddSlot(subject_id)` (ou le popover Matière si aucun colleur n'existe encore pour cette matière, avec explication claire).
  - Mettre à jour `Display::update_display_issue()` et `Colloscope::has_colloscope_grid()` :
    - La grille s'affiche dès qu'il y a au moins une période avec semaines **et** au moins une matière avec colles (`DisplayIssue::NoSlots` disparaît ; `DisplayIssue::NoSubjects` s'adapte en `"Aucune matière avec colles"`).
- **Nouveau popover Matière (`colloscope/popovers/subject.rs`)** :
  - Titre : nom de la matière.
  - Résumé compact : durée, groupes par colle, élèves par groupe, périodicité, modèle de semaines (en réutilisant la mise en forme déjà présente dans `subjects_display.rs`).
  - Section **Périodes actives** : liste compacte des périodes avec un `gtk::Switch` par période → `SubjectsUpdateOp::UpdatePeriodStatus(subject_id, period_id, active)`.
  - Actions :
    - **Modifier…** (`DirectEditRequest::EditSubject(subject_id)`)
    - **Ajouter un créneau…** (`DirectEditRequest::AddSlot(subject_id)`, grisé avec tooltip `"Associez d'abord un colleur à cette matière"` s'il n'existe aucun colleur enseignant cette matière)
    - **Monter** / **Descendre** : calcule l'index dans `ordered_subject_list` de la matière avec colles précédente / suivante et émet `SubjectsUpdateOp::ChangeSubjectPosition(subject_id, target_pos)` (grisés si première / dernière matière visible)
    - **Supprimer** (`SubjectsUpdateOp::DeleteSubject(subject_id)`)
- **En-tête de colonne `Matière` + popover liste des matières (`colloscope/popovers/subjects_list.rs`)** :
  - Dans `grid_canvas.rs`, afficher sous `"Matière"` le sous-titre discret `1 sans colle` / `N sans colle` lorsqu'il existe des matières sans colles (`interrogation_parameters.is_none()`).
  - Clic sur l'en-tête `Matière` (actif dès qu'il y a au moins 1 matière) → popover `subjects_list.rs` listant **toutes les matières dans leur ordre exact**, chacune avec :
    - Nom + tag discret `sans colle` (style atténué) si `interrogation_parameters.is_none()`.
    - Boutons compacts : éditer, monter (`MoveSubjectUp`), descendre (`MoveSubjectDown`), supprimer.
    - Bouton **Nouvelle matière…** en bas du popover (`DirectEditRequest::AddSubject`).
- **Menu `+` et états vides** :
  - Ajouter *Nouvelle matière* au menu `+` → `DirectEditRequest::AddSubject`.
  - Dans les cartes d'état vide de `colloscope_display.rs` (`NoPeriods`, `NoSubjects`), ajouter un bouton d'action direct (`"Ajouter une période"`, `"Ajouter une matière"`) et adapter les textes pour ne plus renvoyer vers les autres panneaux.

---

## 4. Plan de découpage en commits

Chaque étape compile, passe `cargo test --workspace` + `cargo fmt --all --check` + `cargo check --workspace --all-targets --features collomatique-gtk4/e2e,collomatique-property-tests/fuzz`, et peut être commitée indépendamment :

1. **Étape 1 — Switch « Semaine avec colles » dans le popover Semaine**
   - `week_color_popover.rs`, `colloscope_display.rs`, `grid_model.rs`.
2. **Étape 2 — Édition directe dans la fenêtre Groupes de colle**
   - Renommage inline dans `group_members_popover.rs`, `group_list_header_popover.rs` en vue générale, encart résumé+actions sous le vaisseau en vue par liste (et en-tête `"Groupe"` au singulier), bouton `+` et `edit_dialog` dans `group_lists_window.rs`.
3. **Étape 3 — `SubjectsUpdateOp::ChangeSubjectPosition`, `EntityDialogs` et réorganisation `colloscope/popovers/`**
   - Nouvelle op dans `collomatique-ops` + `property-tests` + binding Python.
   - Déplacement des 3 popovers existants vers `colloscope/popovers/`.
   - Création de `editor/entity_dialogs.rs` et branchement dans `editor.rs` + `colloscope.rs`.
4. **Étape 4 — Barre de titre simplifiée, menu `+` et popover Périodes**
   - Barre de titre toujours visible avec 3 boutons (`+`, Groupes de colle, menu d'options regroupant Figer les volets / Apparence / Effacer le colloscope).
   - `colloscope/popovers/period.rs`, câblage `PeriodHeader` dans `grid_canvas.rs` / `colloscope_display.rs`.
5. **Étape 5 — Séparation Colleur / Créneau et en-tête `Colleur`**
   - Split `TeacherCell` / `SlotCell`, `colloscope/popovers/teacher.rs`, enrichissement de `colloscope/popovers/slot.rs`, `CornerHeader { col }`, `colloscope/popovers/teachers_list.rs` (avec *Nouveau colleur…*), *Nouveau colleur* dans `+`.
6. **Étape 6 — Popover Matières, lignes placeholder, en-tête `Matière` et états vides**
   - Lignes placeholder dans `grid_model.rs` / `grid_layout.rs` / `grid_canvas.rs`, `colloscope/popovers/subject.rs`, `colloscope/popovers/subjects_list.rs` (avec *Nouvelle matière…*), *Nouvelle matière* dans `+`, boutons d'action dans les états vides.
