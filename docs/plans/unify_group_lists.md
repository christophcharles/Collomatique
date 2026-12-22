# Plan : Unification des listes de groupes (préremplies / automatiques)

## 1. Contexte et objectifs

Aujourd'hui, une liste de groupes (`GroupList`) porte un mode de remplissage exclusif (`GroupListFilling::Prefilled` vs `GroupListFilling::Automatic`), ce qui duplique une grande partie de l'architecture :
- Les placements des listes préremplies vivent dans `Parameters` (`GroupListFilling::Prefilled { groups }`), tandis que ceux des listes automatiques vivent dans `Colloscope.group_lists`.
- Seules les listes automatiques disposent d'une liste d'exclusion explicite (`excluded_students`), alors que la notion d'élèves concernés par une liste découle directement des associations `(période, matière) -> liste`.
- De nombreux composants (`ops`, `python`, `xlsx`, `export_panel`, `group_lists_window`, `greedy-groups`, `constraints-colloscopes`) maintiennent deux chemins parallèles pour ce qui est, côté utilisateur, une seule entité.

### Modèle cible

1. **Une seule sorte de liste de groupes** :
   - Dans `Parameters` (`GroupList`) : uniquement la définition structurelle de la liste (`name`, `students_per_group`, `group_names`). Plus de `GroupListFilling`, plus de `PrefilledGroup`, plus de `excluded_students`, plus d'affinité persistée.
   - Dans `Colloscope` (`Colloscope.group_lists`) : les placements `StudentId -> u32` de **toutes** les listes sans exception.
2. **Élèves concernés dérivés des associations** :
   - Pour une liste $L$, l'ensemble des élèves concernés est :
     $$S(L) = \bigcup_{(p, m) \mapsto L} \text{inscrits}(p, m)$$
   - Une liste non associée a $S(L) = \emptyset$.
3. **Séparation entre validité structurelle et cohérence métier** :
   - **Invariants de `Data` (`state-colloscopes`)** : uniquement structurels (`group_list_id` existe, `student_id` existe, `group < group_names.len()`, au plus un groupe par élève). **Aucun** invariant dur n'impose $s \in S(L)$ : retirer temporairement une association ou décocher un élève en *Affectations* ne provoque aucune cascade destructive sur les placements, et l'import d'un ancien fichier reste toujours possible sans perte silencieuse.
   - **Cohérence métier (`constraints-colloscopes` + UI)** : un élève placé dans $L$ alors que $s \notin S(L)$, ou un élève de $S(L)$ sans groupe, est détecté, signalé et réparable.
4. **Performance ILP préservée et améliorée** :
   - La distinction « liste figée vs liste libre » cesse d'être une propriété statique du document et devient un **paramètre de construction du modèle ILP** (`constraints-colloscopes`).
   - Les listes figées n'instancient aucune variable `StudentAtInterrogationInGroup`, éliminant l'explosion combinatoire aussi bien lors d'une résolution partielle que lors de la vérification du colloscope.
5. **Format de fichier propre (spec 3) avec rétrocompatibilité spec 2** :
   - Nouveau bloc spec 3 pour les définitions de listes de groupes, nettoyage d'`ExportSettings` (suppression des deux feuilles redondantes *Groupes automatiques* et *Groupes préremplis*).
   - Décodage complet des anciens fichiers spec 2 (`GroupLists` et `ExportConfig`), avec système de `Caveat` adapté pour avertir en cas de perte/ajustement lors de la migration.

---

## 2. Décisions d'architecture détaillées

### 2.1. Modèle ILP paramétré par listes fixées vs libres (`constraints-colloscopes`)

Aujourd'hui, `extras.rs` (`build_student_at_interrogation`, `build_group_has_students`), `vars.rs`, `groups/forbidden_groups.rs` et `groups/students_per_group_for_subject.rs` lisent `gl.filling()` pour décider s'ils peuvent courts-circuiter `StudentInGroup` / `StudentAtInterrogationInGroup`. De plus, `SolveConfig::build_model` construit d'abord le modèle complet non figé avant de poser des pins, et la vérification du colloscope construit aussi un modèle non figé.

**Architecture cible :**
- `VarEnv` embarque la politique par liste de groupes :
  - `Free` : variables `StudentInGroup` créées pour $s \in S(L)$, contraintes de remplissage incluses dans l'ILP, `StudentAtInterrogation` passe par `StudentAtInterrogationInGroup`.
  - `Fixed(placements)` : aucun `StudentAtInterrogationInGroup` instancié ; `StudentAtInterrogation` se réduit directement à `GroupInInterrogation { slot, week, groupe_connu } >= 1` (pour $s \in S(L)$ placé dans `groupe_connu`) ou `infeasible` (si non placé). `GroupHasStudents` et `GroupHasStudentsForSubject` s'évaluent directement en constantes. Les contraintes pures de remplissage (`StudentHasGroup`, `StudentsPerGroup*`, `GroupFilledByAscendingOrder`) sont omises du modèle ILP pour les listes `Fixed`.
- **`SolveConfig::build_model`** : passe toutes les listes avec `recompute: None` en mode `Fixed(colloscope.group_list(id))` directement dès `build_model_with_log`. Les listes en `recompute: Some(...)` sont passées en mode `Free` (avec ancrage L1 optionnel sur les placements actuels).
  - *Conséquence sur les élèves hors $S(L)$* : en mode `Free`, l'ILP ne crée pas de variable pour $s \notin S(L)$, donc un recalcul nettoie naturellement les élèves non concernés.
- **Vérification du colloscope (`colloscope.rs`)** :
  - Passe **toutes** les listes en mode `Fixed(colloscope.group_list(id))` au modèle ILP.
  - Le modèle ILP de vérification est mis en cache sur `(params, colloscope.group_lists)` : modifier les colles du colloscope ne le reconstruit toujours pas, et sa construction devient très rapide même quand plusieurs listes étaient auparavant automatiques.

### 2.2. Vérificateur programmatique unifié des listes de groupes

Puisque les listes `Fixed` n'embarquent pas les contraintes pures de remplissage dans le modèle ILP, un vérificateur programmatique direct en $O(N)$ dans `constraints-colloscopes` (`check_group_lists(params, colloscope)` et `check_group_list(params, colloscope, gl_id)`) évalue en quelques microsecondes toutes les contraintes de remplissage.

Pour éviter d'obliger les appelants spécialisés (`config_dialog`, et à terme `group_lists_window`) à filtrer le gros enum `ConstraintDesc` avec un `_ =>` fragile, le vérificateur renvoie un **enum dédié et exhaustif `GroupListViolation`** muni d'un `impl From<GroupListViolation> for ConstraintDesc` :
- `StudentHasGroup { student, group_list }` → `Level1(StructuralConstraint::StudentHasGroup { ... })` : élève $s \in S(L)$ sans groupe.
- `StudentNotConcerned { student, group_list }` → `Level2(QualityConstraint::StudentNotConcernedByGroupList { ... })` *(nouvelle variante)* : **jamais émise par le modèle ILP**, émise uniquement par le vérificateur programmatique lorsqu'un élève $s \notin S(L)$ est placé dans un groupe de $L$. Niveau `Level2` (`Quality` : même affichage d'erreur rouge que `Level1`, mais trié après les collisions structurelles puisqu'un élève non inscrit ne perturbe pas les colles).
- `StudentsPerGroupMax { ... }` / `StudentsPerGroupForSubjectMax { ... }` → `Level2(QualityConstraint::...)` : dépassement de l'effectif max d'un groupe non vide (en ne comptant que les élèves concernés $s \in S(L)$ / inscrits à la matière).
- `StudentsPerGroupMin { ... }` / `StudentsPerGroupForSubjectMin { ... }` → `Level3(ProgressiveConstraint::...)` : sous-effectif d'un groupe non vide.
- `GroupFilledByAscendingOrder { ... }` → `Level4(PreferenceConstraint::...)` : trou dans la numérotation des groupes remplis.

**Système unifié de violations et filtrage minimal sur l'union :**
- Pour la vérification globale du colloscope, on convertit les `GroupListViolation` via `.into()` en `ConstraintDesc`, puis on rassemble dans un **unique `MinimalBlame<ConstraintDesc>`** les éléments issus de `sol.minimal_blame()` et ceux issus de `check_group_lists(params, colloscope)`.
- Par réflexivité et transitivité de `violation_implies`, filtrer dans un `MinimalBlame` sur $\min(A) \cup B$ produit exactement l'ensemble minimal de l'union complète $\min(A \cup B)$ : les implications intra-groupes (ex. `StudentsPerGroupForSubjectMax` $\Rightarrow$ `StudentsPerGroupMax`) sont dédupliquées, et d'éventuelles futures implications croisées entre erreurs programmatiques et erreurs ILP fonctionneront sans changer le pipeline.
- Toute la chaîne aval (`user_readable`, `ui-text`, `blame_dialog`, et future mise en évidence des erreurs dans le colloscope) manipule ainsi un seul type `ConstraintDesc` unifié.

### 2.3. Pré-cochage intelligent dans le dialogue de résolution (`SolveConfig` / `config_dialog`)

Plus d'affinité stockée dans le document :
- Par défaut, dans `SolveConfig` / `config_dialog`, les listes de groupes sont **figées** (`recompute: None`).
- À l'ouverture du dialogue de résolution, on lance `check_group_list` sur chaque liste et on inspecte directement les `GroupListViolation` par un `match` exhaustif :
  - Si une liste est **valide** (ou sans erreur bloquante — voir §5 pour le seuil de sévérité), elle est **décochée** (« ne pas recalculer ») par défaut.
  - Si une liste présente des **erreurs de remplissage** (ex. liste vide, élèves manquants, élèves en trop, effectifs invalides), elle est **pré-cochée** (« recalculer ») par défaut, avec un court sous-texte explicatif dans la ligne du dialogue (ex. « Recalcul proposé : 3 élèves sans groupe » ou « Recalcul proposé : liste incomplète ou incohérente »).
- L'utilisateur reste libre de cocher ou décocher n'importe quelle liste (y compris de demander le recalcul d'une liste déjà remplie, éventuellement avec ancrage sur les valeurs actuelles).

### 2.4. Générateur glouton (`greedy-groups`)

- `kept_lists` accepte désormais **toute** liste de groupes non vide dans `Colloscope.group_lists` (plus limité aux anciennes listes préremplies).
- La génération crée les définitions de listes dans `Parameters` et écrit leurs placements dans `Colloscope.group_lists` dans une même opération/transaction.

### 2.5. Export XLSX et `ExportSettings`

- Suppression des deux feuilles redondantes *Groupes automatiques* (`automatic_groups_*`) et *Groupes préremplis* (`prefilled_groups_*`) dans `ExportSettings` (spec 3, non encore publié), `colloscopes/xlsx/`, `export_panel.rs`, `ops` et `python`.
- Conservation des deux vues utiles :
  1. **Tous les groupes** (vue tableau élèves $\times$ listes de groupes).
  2. **Une feuille par liste de groupes**.
- **Migration depuis un fichier spec 2 (`ExportConfig`)** :
  - Cas courant (défaut spec 2) : `automatic_groups_enabled == false && prefilled_groups_enabled == false` → conversion sans perte, aucun `Caveat`.
  - Si `all_groups_enabled == false` et qu'une seule des deux feuilles (`automatic_groups_enabled` ou `prefilled_groups_enabled`) était activée → activer `all_groups_enabled = true` en reprenant sa config (`show_emails`, `show_tel`, `orientation`, etc.) + émettre un `Caveat`.
  - Si plusieurs feuilles étaient activées simultanément avec des configs différentes → conserver `all_groups_config` si `all_groups_enabled` était `true` (sinon fusionner/choisir une des deux configs, ex. `prefilled` ou `automatic` prioritaire) + activer `all_groups_enabled = true` + émettre un `Caveat` explicite.

### 2.6. Format de fichier (spec 3) et système de `Caveat`

- **Nouveau bloc spec 3** (nom à confirmer, ex. `GroupListDefinitions` ou `GroupListsV2`, `minimum_spec_version: 3`, `needed_entry: true`) :
  - Chaque entrée : `{ id, name, students_per_group, group_names }`.
  - Mutuellement exclusif avec le bloc spec 2 `GroupLists` (`DecodeError::ConflictingBlocks`).
- **Bloc `Colloscope`** : schéma JSON inchangé (`interrogations`, `group_lists`), simplement autorisé à contenir les placements de toutes les listes (la contrainte `InvalidColloscopeGroupList` ne s'applique plus qu'au décodage d'un fichier contenant le bloc spec 2 `GroupLists`).
- **Décodage rétrocompatible du bloc spec 2 `GroupLists`** :
  - `Prefilled { groups }` → définition de liste + placements copiés dans `Colloscope.group_lists`.
  - `Automatic { excluded_students }` → définition de liste ; placements déjà dans `Colloscope.group_lists` conservés tels quels ; `excluded_students` abandonné (car remplacé par $S(L)$).
- **Adaptation du système de `Caveat`** :
  - Aujourd'hui `Caveat` n'a que deux variantes (`CreatedWithNewerVersion`, `UnknownEntry`), et le tooltip du bouton « Enregistrer » dans `editor.rs` ainsi que le message `CaveatedOverwrite` dans `python/src/document.rs` supposent tous qu'un caveat provient d'un fichier *plus récent*.
  - Il faut ajouter des variantes de `Caveat` dédiées à la **migration d'ancien format** (ex. `LegacyExcludedStudentsDropped { ... }` ou générique par liste, `LegacySplitGroupExportMerged`), et adapter :
    - `colloscopes/ui-text/src/caveats.rs` : phrases claires en français.
    - `colloscopes/gtk4/src/editor.rs` : tooltip du bouton « Enregistrer » neutre ou adapté selon la nature des caveats (distinguant « version plus récente » vs « ancien format migré avec ajustements »), tout en conservant la sécurité « Enregistrer demande un nouvel emplacement » pour ne pas écraser l'ancien fichier sans confirmation.
    - `colloscopes/python/src/caveats.rs` et `document.rs` : exposer les nouvelles variantes et adapter le message de `CaveatedOverwrite`.

### 2.7. Interface utilisateur GTK4

- **Dialogue d'édition d'une liste de groupes (`group_lists/edit_dialog.rs`)** :
  - Suppression complète du panneau droit (choix automatique/prérempli, liste d'exclusions, édition manuelle des groupes préremplis).
  - La fenêtre devient une boîte de dialogue simple et focalisée sur les paramètres de la liste : nom, min/max élèves par groupe, nombre et noms des groupes.
- **Fenêtre des groupes du Colloscope (`group_lists_window`)** :
  - Unification complète des modèles (`overview_model.rs`, `per_list_model.rs`) : plus de distinction visuelle « Automatique » / « Prérempli » (ni deux couleurs d'accent, ni tri séparé auto puis prérempli : ordre uniforme par nom).
  - Élèves concernés par colonne/onglet = $S(L)$.
  - Si une liste n'a aucune matière associée ($S(L) = \emptyset$) : aucun élève disponible dans « Sans groupe » (avec éventuellement un court texte discret / tooltip « Aucune matière associée »).
  - Si des élèves hors $S(L)$ sont quand même placés dans une liste (ex. après retrait d'une association ou import d'un ancien fichier) : ils restent visibles dans la liste/vue générale (pour qu'on puisse les voir et les retirer, individuellement ou via le bouton vider), avec une indication visuelle discrète (ex. style d'alerte / tooltip « Élève non inscrit dans les matières associées »).
  - Édition toujours routée vers `ColloscopeUpdateOp` (plus de contournement `OpCategory::Colloscope` pour des ops `GroupLists`).

---

## 3. Stratégie de transition par « super-structure »

Pour éviter un big bang impossible à relire et garder des commits qui compilent et passent les tests à chaque étape, on procède en **3 phases** :

1. **Phase A (Super-structure transitoire dans `state-colloscopes`)** :
   - Déplacer *tous* les placements dans `Colloscope.group_lists`.
   - Remplacer `GroupListFilling` dans `GroupList` par une structure plate unifiée portant temporairement deux champs de transition (`legacy_prefilled: bool`, `legacy_excluded_students: BTreeSet<StudentId>`) permettant à `storage` de continuer à lire et écrire le format spec 2 sans perte pendant la migration des consommateurs.
   - Retirer l'invariant `ColloscopeGroupListPrefilled` (et assouplir `ColloscopeStudentExcluded` côté état interne si besoin, avec garde-fou côté encodeur spec 2 transitoire).
2. **Phase B (Migration des consommateurs un par un)** :
   - Migrer successivement `constraints-colloscopes`, `greedy-groups`, `ops`, `python`, `xlsx`, puis `gtk4` afin qu'aucun consommateur ne dépende plus de `legacy_prefilled` ni de `legacy_excluded_students`, et que tous s'appuient sur `Colloscope.group_lists` et $S(L)$.
3. **Phase C (Nettoyage final et format de fichier spec 3)** :
   - Supprimer les champs transitoires de `state-colloscopes`.
   - Introduire le bloc spec 3 de définitions de listes de groupes, nettoyer `ExportSettings`, implémenter le décodage/migration spec 2 + nouveaux `Caveat`s, et mettre à jour `docs/file_format/file_format.md`.

---

## 4. Découpage en étapes (commits cohérents)

### Phase A : Fondations internes (super-structure unifiée)

- **Étape 1 — `state-colloscopes` : placements unifiés dans `Colloscope.group_lists` et super-structure `GroupList`**
  - Remplacer `GroupListFilling` par une `GroupList` plate (`params` + champs transitoires `legacy_prefilled: bool`, `legacy_excluded_students: BTreeSet<StudentId>`).
  - Supprimer `PrefilledGroup`, `GroupListBuildError` (plus d'invariant interne de longueur/doublon sur `Prefilled`), `Convergence::ColloscopeGroupListPrefilled` et `StudentRefSite::GroupListPrefilledStudent`.
  - Ajouter un helper centralisé sur `Parameters` : `concerned_students_for_group_list(&self, group_list_id: GroupListId) -> BTreeSet<StudentId>` calculant $S(L)$.
  - Adapter `colloscopes.rs` (`members_by_group`, `student_sits_at_interrogation`), `invariants.rs`, `refs.rs`, `resolution.rs`, `compact.rs` et les tests unitaires de `state-colloscopes`.
  - Adapter temporairement `storage` (decode/encode spec 2) pour traduire entre `format::GroupLists` (spec 2) et la super-structure (les placements préremplis vont dans/viennent de `Colloscope.group_lists`), plus les adaptateurs minimaux pour que tout le workspace compile et passe les tests.
  - *Validation* : `cargo check --workspace --all-targets`, `cargo test -p collomatique-state-colloscopes -p collomatique-storage`.

### Phase B : Migration des consommateurs

- **Étape 2 — `constraints-colloscopes` : modèle paramétré (listes fixées vs libres), $S(L)$ et vérificateur programmatique**
  - Ajouter `QualityConstraint::StudentNotConcernedByGroupList { student, group_list }` (`Level2`) dans `types.rs` + `user_readable.rs` + `colloscopes/ui-text/src/solver/`.
  - Définir l'enum exhaustif `GroupListViolation` + `impl From<GroupListViolation> for ConstraintDesc`.
  - Paramétrer `VarEnv` / `build_model` par les listes fixées (`BTreeMap<GroupListId, BTreeMap<StudentId, u32>>` ou équivalent) ; basculer `students_for_group_list` sur `params.concerned_students_for_group_list(gl_id)` (plus de dépendance à `legacy_prefilled` / `legacy_excluded_students`).
  - Implémenter `check_group_lists(params, colloscope)` / `check_group_list(params, colloscope, gl_id)` retournant des `GroupListViolation`, ainsi qu'un helper de fusion dans un unique `MinimalBlame<ConstraintDesc>` (`sol.minimal_blame()` + `check_group_lists(...).into_iter().map(ConstraintDesc::from)`).
  - Mettre à jour `SolveConfig::sanitize` (toutes les listes, par défaut `recompute: None`) et `SolveConfig::build_model` (passe les listes `recompute: None` en mode fixé dès la construction du modèle ILP).
  - Ajouter des tests dédiés : absence de variables `StudentAtInterrogationInGroup` pour listes fixées, détection de `StudentNotConcernedByGroupList`, équivalence vérificateur programmatique vs ILP, et filtrage minimal sur l'union.
  - *Validation* : `cargo test -p collomatique-constraints-colloscopes -p collomatique-ui-text`.

- **Étape 3 — `greedy-groups` : lecture/écriture unifiée via `Colloscope.group_lists`**
  - `default_generation_request` et `build_generation_plan` lisent les `kept_lists` depuis `Colloscope.group_lists` (toute liste non vide) au lieu de `is_prefilled()`.
  - Adapter le résultat/application de génération pour écrire les définitions dans `Parameters` et les placements dans `Colloscope.group_lists`.
  - *Validation* : `cargo test -p collomatique-greedy-groups`.

- **Étape 4 — `ops` et `property-tests` : unification des opérations de listes de groupes**
  - Supprimer `GroupListsUpdateOp::ClearPrefilledGroupList` (remplacé par `ColloscopeUpdateOp::EraseGroupList` qui fonctionne désormais sur toutes les listes) et retirer les gardes `PrefilledGroupListInColloscope` / `StudentExcluded` dans `colloscopes/ops/src/colloscope.rs`.
  - Simplifier `GroupListsUpdateOp` (plus de manipulation de `PrefilledGroup` ni de `excluded_students` dans les nouvelles ops ; la génération gloutonne applique paramètres + placements dans `Colloscope`).
  - Retirer `automatic_groups_*` et `prefilled_groups_*` de `ExportConfig` / `ops/src/export_config.rs` (ou en étape dédiée si on préfère séparer).
  - Mettre à jour `colloscopes/property-tests/tests/property_update_ops.rs` et `property_build_colloscopes.rs`.
  - *Validation* : `cargo test -p collomatique-ops`, `cargo test -p collomatique-property-tests --features fuzz`.

- **Étape 5 — `xlsx` : lecture unique depuis `Colloscope.group_lists` et simplification des feuilles**
  - Lire tous les placements uniquement depuis `Colloscope.group_lists` dans `per_student_groups_sheet.rs`, `per_group_list_sheet.rs`, `colloscope_sheet.rs`, `lib.rs`.
  - Retirer les deux feuilles *Groupes automatiques* et *Groupes préremplis* (ne garder que *Tous les groupes* et *Une feuille par liste*).
  - *Validation* : `cargo test -p collomatique-xlsx`.

- **Étape 6 — `python` : API unifiée pour les listes de groupes et l'export**
  - Simplifier `GroupList` côté Python (`colloscopes/python/src/values.rs`, `collections/group_lists.rs`, `collections/colloscope.rs`, `data.py`) : plus de `filling` / `Automatic` / `Prefilled` / `excluded_students`, plus de `group_lists.clear_groups` (remplacé par `colloscope.erase_group_list`).
  - Adapter les options d'export Python (retrait de `automatic_groups_*` / `prefilled_groups_*`), l'assistant d'import (`import_assistant/codegen.rs`), les scripts exemples et `docs/python/new_api_design.md`.
  - *Validation* : `cargo test -p collomatique-python`.

- **Étape 7 — `gtk4` : UI unifiée (édition de liste, fenêtre des groupes, vérificateur rapide, solveur intelligent, export)**
  - `group_lists/edit_dialog.rs` + `group_lists_display.rs` : suppression du panneau droit préremplissage/exclusions ; affichage simplifié.
  - `group_lists/generate_dialog.rs` : `kept_lists` sur toutes les listes remplies dans `Colloscope`.
  - `colloscope/group_lists_window/*` : unification complète (ordre uniforme, $S(L)$ dérivé des associations, gestion des listes non associées et des élèves placés hors $S(L)$, tout passe par `ColloscopeUpdateOp`).
  - `colloscope.rs` : vérification du colloscope avec **toutes** les listes passées en mode fixé (`(params, colloscope.group_lists)` en clé de cache) + fusion des violations de `check_group_lists` dans le `MinimalBlame` affiché par `blame_dialog`.
  - `build_model/config_dialog.rs` : afficher toutes les listes ; appeler `check_group_list` à l'ouverture pour pré-cocher celles en erreur avec un message explicatif.
  - `export_panel.rs` : suppression des deux lignes *Groupes automatiques* et *Groupes préremplis*.
  - *Validation* : `cargo test -p collomatique-gtk4` + test manuel de l'application.

### Phase C : Nettoyage final, format spec 3 et migration spec 2

- **Étape 8 — Suppression des champs transitoires + nouveau format spec 3 + `Caveat`s de migration**
  - Retirer `legacy_prefilled` et `legacy_excluded_students` de `state-colloscopes` (et `ColloscopeStudentExcluded` si encore présent).
  - Introduire le nouveau bloc spec 3 (ex. `GroupListDefinitions`) dans `colloscopes/storage/src/format/` et nettoyer `ExportSettings` (spec 3).
  - Mettre à jour `encode/spec2.rs` pour émettre le nouveau bloc spec 3.
  - Mettre à jour `decode/spec2.rs` pour :
    - décoder le nouveau bloc spec 3 ;
    - migrer les fichiers spec 2 (`GroupLists` + `ExportConfig`) vers le modèle unifié ;
    - émettre les nouveaux `Caveat`s de migration uniquement lorsqu'une donnée est effectivement perdue ou fusionnée.
  - Adapter `ui-text/src/caveats.rs`, `gtk4/src/editor.rs` (tooltip « Enregistrer »), `python/src/caveats.rs` et `python/src/document.rs` (`CaveatedOverwrite`).
  - Mettre à jour les fixtures, tests de round-trip et de rejet dans `colloscopes/storage/tests/`.
  - *Validation* : `cargo test -p collomatique-storage -p collomatique-ui-text -p collomatique-python -p collomatique-gtk4`.

- **Étape 9 — Documentation du format de fichier et passe finale**
  - Mettre à jour `docs/file_format/file_format.md` (nouveau bloc spec 3, mise à jour de `Colloscope` et `ExportSettings`, règles de coexistence et migration depuis spec 2).
  - Vérifier l'ouverture des fichiers réels de référence.
  - Suite complète : `cargo fmt --all --check`, `cargo check --workspace --all-targets`, `cargo test`, `cargo test -p collomatique-property-tests --features fuzz`.

---

## 5. Points ouverts à trancher lors de la relecture

1. **Nom du nouveau bloc spec 3** :
   - `GroupListDefinitions` ? `GroupListsV2` ? `UnifiedGroupLists` ? (Pour info, les autres blocs spec 3 s'appellent `SubjectWeekPatterns`, `DisplayConfig`, `IncompatLevels`, `IncompatOverrides`, `ExportSettings` — plutôt des noms métier sans suffixe `V2`.)
2. **Critère de pré-cochage « Recalculer » dans `config_dialog`** :
   - Pré-cocher une liste dès qu'elle a au moins une erreur de niveau 1, 2 ou 3 (`StudentHasGroup`, `StudentNotConcernedByGroupList`, `StudentsPerGroupMin/Max`, `StudentsPerGroupForSubjectMin/Max`), en ignorant le niveau 4 (`GroupFilledByAscendingOrder`) ? Ou inclure le niveau 4 aussi ?
   - Et si une liste n'est associée à aucune matière ($S(L) = \emptyset$) et est vide : elle n'a aucune erreur, donc décochée par défaut (logique). Si elle a des élèves placés hors $S(L)$, elle a des erreurs `Level2` (`StudentNotConcernedByGroupList`), donc pré-cochée (et recalculer la videra) — est-ce le comportement voulu ?
3. **Critères exacts des `Caveat`s lors de la migration d'un fichier spec 2** :
   - Pour `GroupLists` (spec 2) :
     - Ancienne liste `Prefilled` : aucune perte (les placements migrent dans `Colloscope.group_lists`) → **aucun caveat**.
     - Ancienne liste `Automatic` :
       - Émettre un caveat uniquement si `excluded_students` diverge réellement de $\text{Tous} \setminus S(L)$ ? Ou plus finement : uniquement si un élève de $S(L)$ était exclu, ou si un élève hors $S(L)$ n'était pas exclu (et a/n'a pas de placement) ?
   - Pour `ExportConfig` (spec 2) :
     - Si `automatic_groups_enabled` et `prefilled_groups_enabled` sont `false` → **aucun caveat**.
     - Si l'un (ou les deux) était `true` : quelle règle de priorité exacte pour choisir les réglages (`sheet_name`, `orientation`, `show_emails`, `show_tel`) de la feuille unique `all_groups` ?
       - Proposition : si `all_groups_enabled` était `true`, garder `all_groups_config` ; sinon si `automatic_groups_enabled` seul, prendre `automatic_groups_config` ; sinon si `prefilled_groups_enabled` seul, prendre `prefilled_groups_config` ; sinon (les deux à `true`, `all_groups` à `false`), garder `all_groups_config` par défaut (ou `automatic_groups_config`) — et dans tous ces cas émettre un `Caveat`.
4. **Règle de `StudentsPerGroupMin/Max` quand un élève hors $S(L)$ est placé** :
   - Dans le vérificateur programmatique, doit-on compter uniquement les élèves de $S(L)$ pour la taille d'un groupe (cohérent avec l'ILP), sachant que l'élève hors $S(L)$ déclenche déjà sa propre erreur `Level2(StudentNotConcernedByGroupList)` ?
