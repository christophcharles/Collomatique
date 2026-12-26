# Plan 2 — Grand ménage & vérification instantanée dans GTK4 & Python

*Date : 26 décembre 2026 — Feuille de route parente : `docs/plans/solver_architecture_roadmap.md` (§1, §2.2, §3.1, §3.2, §6 Plan 2).*

---

## 1. Résumé exécutif & invariants de périmètre

### Objectif

Basculer **l'intégralité de la vérification de colloscope** (panneau GTK4 et API Python `ColloscopeModel::blame`) sur l'évaluateur natif IR (`ColloscopeEvaluator` / `CompiledEvaluator` de `collomatique-model-ir`), et supprimer toute la plomberie ILP / sous-processus CoinCBC / debounce / vue debug devenue caduque.

Gains immédiats attendus :
- **GTK4** : passage de ~2–3 s (debounce 500 ms + build ILP 4 matrices + spawn `SolverSubprocess` CoinCBC) à **~2 ms synchrones** sur toute édition de colloscope ou de liste de groupes (zéro rebuild IR, zéro sous-processus), et **~30 ms off-thread** (sur `examples/hogwarts.collomatique`) uniquement lorsque `Parameters` change.
- **Python (`model.blame`)** : évaluation en mémoire en **~2 ms** (après une compilation IR paresseuse unique de ~30 ms au premier `blame`), **sans sous-processus ni variable `COLLOMATIQUE_ENGINE`**, tout en préservant **100 %** de la sémantique de `SolveConfig` (contraintes filtrées, cross-period objectifiées vs dures, pins `SeverityLevel.FIXED`, incompatibilités `ValueError`).
- **Outils avancés (GTK4)** : déblocage définitif du bouton *Exporter le problème ILP (MPS)* (qui ne dépendait plus de rien) et suppression des compteurs ILP de fond.
- **Dette retirée** : suppression de `merge_minimal_blame`, des alias ILP morts (`IlpInnerProblem`, `ProblemConstraintSource`, `ProblemInternalVar`), du réexport `SolutionFromDataError`, et de la dépendance `collomatique-ilp` dans `colloscopes/python`.

### Périmètre STRICT (hors périmètre explicite)

Le Plan 2 est un **nettoyage pur + bascule de vérification**, **sans ajout de nouvelle fonctionnalité UX ni modification du moteur de résolution** :
- **HORS PÉRIMÈTRE** : affichage du score objectif en direct (`BuildMode::Full`, `ObjectiveTag`), `evaluate_all`, évaluation incrémentale (*dirty-DAG*).
- **HORS PÉRIMÈTRE** : refonte de `SolveConfig::build_model` → `SolveConfig::build_ir` (Plan 3), suppression du double build `ilp-modeler`, migration de l'export MPS sur `lower_to_ilp_problem` (Plan 3), renommage de `checker_extension.rs`.
- **HORS PÉRIMÈTRE** : toute modification de `generic/strategies`, `ConductorStrategy`, `colloscopes/gtk4/src/editor/run_solver.rs`, `colloscopes/python/src/solve.rs`, `generic/rpc*`, `generic/subprocesses`, `generic/ilp-modeler`, ou `rooms/*`.
- **HORS PÉRIMÈTRE** : ajout de nouvelles opérations `collomatique-ops` (aucune opération n'est ajoutée ou modifiée ; parité Python préservée).
- **INVARIANT GTK4 (`AGENTS.md`)** : aucune modification du modèle d'interaction panneaux/modales. Le panneau Colloscope applique toujours immédiatement ses actions, `blame_dialog` reste une fenêtre non modale de lecture seule, et `advanced_tools` conserve le même workflow modal `mps::Workflow`.

---

## 2. Découpage en étapes atomiques commitables

| Étape | Scope | Commit logique |
|---|---|---|
| **2.1** | `colloscopes/constraints-colloscopes` | Polishs (`concerned_by_gl`, sentinelle `student_offsets`) + `validate_compatible` + `ConfiguredColloscopeEvaluator` + oracle différentiel |
| **2.2** | `colloscopes/gtk4` | Bascule temps réel de `colloscope.rs` sur `ColloscopeEvaluator`, nettoyage `blame_dialog.rs`, `editor.rs`, `advanced_tools.rs` (déblocage MPS) |
| **2.3** | `colloscopes/python` (+ doc & e2e comments) | Bascule de `ColloscopeModel::blame` sur `ConfiguredColloscopeEvaluator`, retrait `SolverSubprocess` & `collomatique-ilp`, nouveaux tests in-process sans moteur |
| **2.4** | `colloscopes/constraints-colloscopes` & tests | Retrait du code devenu mort (`merge_minimal_blame`, `From<GroupListViolation> for ConfiguredConstraintDesc`, alias ILP morts) & validation workspace complet |

Chaque étape compile et passe les tests de manière autonome.

---

## 3. Détail étape par étape

---

### Étape 2.1 — Polishs & évaluateur configuré dans `colloscopes/constraints-colloscopes`

#### Objectifs
1. Éliminer la duplication de calcul des élèves concernés $S(L)$ entre `ir_builder.rs` et `evaluator.rs`.
2. Durcir `GroupListsCore::new` contre toute dérive silencieuse entre `student_offsets` et `eval.base_vars()`.
3. Fournir dans `constraints-colloscopes` les deux briques nécessaires à l'Étape 2.3 :
   - validation stricte de compatibilité d'un `Colloscope` externe (`ColloscopeEvaluator::validate_compatible`),
   - évaluateur configuré (`ConfiguredColloscopeEvaluator`) reproduisant au bit près le blâme de `ConfiguredColloscopeModel` (`SolveConfig` + pins `Fixed` + listes de groupes) en mémoire sans `SolverSubprocess`.

#### Fichiers touchés
- `colloscopes/constraints-colloscopes/src/ir_builder.rs`
- `colloscopes/constraints-colloscopes/src/evaluator.rs`
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/tests/configured_evaluator.rs` *(nouveau fichier de tests)*

#### Changements précis

##### 2.1.1 Factorisation de `concerned_by_gl`
- Dans `src/ir_builder.rs`, extraire la boucle dupliquée (lignes 727–738 de `compute_group_list_tables`, identique aux lignes 78–89 de `evaluator.rs::GroupListsCore::new`) dans une fonction dédiée :
  ```rust
  /// Compute the concerned student set S(L) for all group lists (or only `only_group_list`).
  pub(crate) fn compute_concerned_students_by_group_list(
      params: &Parameters,
      only_group_list: Option<GroupListId>,
  ) -> BTreeMap<GroupListId, BTreeSet<StudentId>>
  ```
- Appeler `compute_concerned_students_by_group_list(params, only_group_list)` :
  - dans `ir_builder.rs::compute_group_list_tables`,
  - dans `evaluator.rs::GroupListsCore::new`.

##### 2.1.2 Sentinelle et `debug_assert!` dans `GroupListsCore::new`
- Dans `src/evaluator.rs::GroupListsCore::new` (lignes 100–138) :
  - Initialiser chaque élève concerné dans `student_offsets` avec la sentinelle `usize::MAX` au lieu de `0` :
    ```rust
    for &student in students {
        student_offsets.insert(student, usize::MAX);
    }
    ```
    *(Inoffensif lorsque `group_count == 0`, car `encode_list_into` retourne immédiatement quand `meta.group_count == 0`, et `contains_key` reste l'oracle exact pour `StudentNotConcerned`.)*
  - Dans la boucle linéaire sur `eval.base_vars()` :
    - Pour `g_idx == 0` :
      ```rust
      let prev = meta.student_offsets.insert(*student, idx);
      debug_assert_eq!(
          prev,
          Some(usize::MAX),
          "StudentInGroup(g=0) must correspond to a pre-registered concerned student without duplicates"
      );
      ```
    - Pour `g_idx > 0` : conserver le `debug_assert_eq!(meta.student_offsets[student] + g_idx, idx, ...)`.
  - Après la boucle sur `eval.base_vars()`, ajouter :
    ```rust
    #[cfg(debug_assertions)]
    for (&gl_id, meta) in &group_lists {
        if meta.group_count == 0 {
            debug_assert!(
                meta.student_offsets.values().all(|&off| off == usize::MAX),
                "zero-group list {gl_id:?} must not have StudentInGroup base vars"
            );
        } else {
            debug_assert!(
                meta.student_offsets
                    .values()
                    .all(|&off| off != usize::MAX && off + meta.group_count <= eval.num_base_vars()),
                "every concerned student in {gl_id:?} must have a valid contiguous StudentInGroup slice"
            );
        }
    }
    ```

##### 2.1.3 Validation de compatibilité : `ColloscopeEvaluator::validate_compatible`
- Ajouter sur `ColloscopeEvaluator` dans `src/evaluator.rs` :
  ```rust
  pub fn validate_compatible(
      &self,
      params: &Parameters,
      colloscope: &Colloscope,
      fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
  ) -> Result<(), crate::convert::ConvertError>
  ```
- Règles exactes vérifiées (équivalence stricte avec `convert::build_complete_config` + vérification `fixed_group_lists` + rejet `BuildConfigError` de `ilp-modeler`) :
  1. **Placements de listes de groupes** (`for (gl_id, placements) in colloscope.group_lists_iter()`) :
     - `gl_id` doit exister dans `params.group_lists.group_list_map` (sinon `Err(ColloscopeNotCompatibleWithParams)`).
     - Pour chaque `(&student_id, &g)` de `placements` :
       - `params.students.student_map.contains(&student_id)` doit être vrai,
       - `(g as usize) < group_count` doit être vrai.
     - *Important* : un élève existant dans `student_map` mais **non concerné** par `gl_id` est **accepté** ici (il produira une violation `StudentNotConcernedByGroupList`, pas une erreur de compatibilité) — sauf s'il contredit une liste fixée à l'étape 2.
  2. **Égalité stricte sur les listes fixées** (`for (&gl_id, fixed_placements) in fixed_group_lists`) :
     - `colloscope.group_list(gl_id).unwrap_or(&empty) == fixed_placements`, sinon `Err(ColloscopeNotCompatibleWithParams)`.
  3. **Interrogations** (`for ((slot_id, week_id), assigned_groups) in colloscope.iter()`) :
     - *(Note : `Colloscope::set_interrogation` canonicalise les ensembles vides, donc chaque entrée de `iter()` est non vide.)*
     - `slot_id` présent dans `self.slot_index` et `week_id` présent dans `self.week_index`,
     - `params.is_interrogation_possible(slot_id, week_id)` est vrai (rejette périodes exclues, semaines sans colles, motifs de semaines inactifs, matières sans colles),
     - `self.cell_offsets[si * self.num_weeks + wi]` est `Some((_offset, group_count))` (vérifie également qu'une liste de groupes est bien associée à `(period, subject)`),
     - pour chaque `&g` de `assigned_groups`, `(g as usize) < group_count`.

##### 2.1.4 Évaluateur configuré : `ConfiguredColloscopeEvaluator`
- Ajouter dans `src/evaluator.rs` (et réexporter depuis `src/lib.rs`) :
  ```rust
  #[derive(Debug, Clone)]
  pub struct ConfiguredColloscopeEvaluator {
      evaluator: ColloscopeEvaluator,
      active_constraint_ids: Vec<ConstraintId>,
      fixed_pins: Vec<(BaseVarId, Var, OrderedFloat<f64>)>,
  }
  ```
- Méthodes publiques :
  - `pub fn new(params: &Parameters, model: &ConfiguredColloscopeModel, fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>) -> Self`
    1. Construit `evaluator = ColloscopeEvaluator::new(params)` (`BuildMode::CheckerOnly`).
    2. Parcourt `model.checker_problem().get_constraints()` :
       - Ignore `ConstraintSource::DefiningExtra { .. }`.
       - Pour `ConstraintSource::User(ConfiguredConstraintDesc::Inner(inner))` : insère `inner` dans `kept_descs: HashSet<&ConstraintDesc>`.
       - Pour `ConstraintSource::User(ConfiguredConstraintDesc::Fixed { var, value })` : déduplique par `(var.clone(), *value)` (`HashSet<(Var, OrderedFloat<f64>)>`), résout `base_id = evaluator.full_evaluator().base_var_id(var)` (avec `debug_assert!` si absent), et ajoute `(base_id, var.clone(), *value)` à `fixed_pins`.
    3. Construit `active_constraint_ids: Vec<ConstraintId>` en parcourant `evaluator.full_evaluator().iter_constraints()` et en retenant chaque `(cid, _, desc)` tel que :
       `kept_descs.contains(desc) || is_pure_group_list_constraint_for(desc, fixed_group_lists)`.
  - `pub fn new_scratch(&self) -> ColloscopeEvalScratch`
  - `pub fn evaluator(&self) -> &ColloscopeEvaluator`
  - `pub fn validate_compatible(&self, params: &Parameters, colloscope: &Colloscope, fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>) -> Result<(), crate::convert::ConvertError>`
  - `pub fn check(&self, colloscope: &Colloscope) -> MinimalBlame<ConfiguredConstraintDesc>`
  - `pub fn check_with_scratch(&self, colloscope: &Colloscope, scratch: &mut ColloscopeEvalScratch) -> MinimalBlame<ConfiguredConstraintDesc>` :
    1. `self.evaluator.encode_full(colloscope, &mut scratch.full_base_values);`
    2. `self.evaluator.full_eval.minimal_blame_subset(&scratch.full_base_values, &self.active_constraint_ids, &mut scratch.full_eval_scratch)`
    3. Construit `blame: MinimalBlame<ConfiguredConstraintDesc>` en poussant `ConfiguredConstraintDesc::Inner((*desc).clone())` pour chaque élément de `ir_blame`, puis `self.evaluator.gl_core.collect_all_not_concerned_descs(colloscope, |desc| blame.push(ConfiguredConstraintDesc::Inner(desc)))`.
    4. Pour chaque `&(base_id, ref var, expected)` de `&self.fixed_pins` :
       - `let actual = scratch.full_base_values[base_id.index()] as f64;`
       - Si `(actual - expected.into_inner()).abs() > 0.5`, pousse `ConfiguredConstraintDesc::Fixed { var: var.clone(), value: expected }`.
    5. Retourne `blame`.

#### Preuve de fidélité sémantique & cas limites de `ConfiguredColloscopeEvaluator`
1. **Unicité de l'empreinte période par `ConstraintDesc`** : chaque variante de `ConstraintDesc` (`src/types.rs`) inclut ses coordonnées temporelles exactes (`week` ou `first_week..last_week` ou portée globale pour `BalancingYearRotation` / `InfeasibleConstraint` / contraintes pures de groupes). Il n'existe donc jamais deux contraintes IR de même `ConstraintDesc` dont l'une serait `Keep` et l'autre `Drop`/`Store`.
2. **Contraintes simplifiées à `true` par `specialize_for_fixed_group_lists`** : absentes de `kept_descs`, mais sur tout `colloscope` passant `validate_compatible` (qui impose l'égalité exacte sur `fixed_group_lists`), ces contraintes sont également toujours satisfaites dans `full_eval` → aucune divergence possible.
3. **Contraintes simplifiées à `ConstraintExpr::Infeasible`** : abaissées en `0 <= -1` avec `ConstraintSource::User(Inner(desc))` dans `checker_problem()`, donc présentes dans `kept_descs` et violées dans `full_eval`.
4. **Contraintes `Store` (cross-period objectifiées) et ancres L1 (`use_current_values` sur période recomputée / `previous_values_as_objective`)** : objectifiées en variables d'objectif sans `ConstraintSource::User` dans `checker_problem()`, donc absentes de `kept_descs` et non blâmées (identique à l'ancien comportement).
5. **Listes de groupes fixées** : leurs 7 familles pures de contraintes sont retirées de `checker_problem()` par `specialize_for_fixed_group_lists`, mais réintégrées par `is_pure_group_list_constraint_for(desc, fixed_group_lists)` + `collect_all_not_concerned_descs`, exactement comme le faisait `merge_minimal_blame(sol.minimal_blame(), check_group_lists(...))`.
6. **Pins `Fixed`** : `ConfiguredConstraintDesc::violation_category()` renvoie `None` pour `Fixed` ; les pins ne subsument donc jamais et ne sont jamais subsumés par les contraintes `Inner`. Tous les pins violés survivent individuellement.
7. **`Send + Sync`** : `ConfiguredColloscopeEvaluator` ne contient que des types standards `Send + Sync` (requis pour `OnceLock` dans `#[pyclass(frozen)] ColloscopeModel` à l'Étape 2.3). Ajouter un `const _: fn() = || { fn assert_send_sync<T: Send + Sync>() {} assert_send_sync::<ConfiguredColloscopeEvaluator>(); };` dans les tests.

#### Validation Étape 2.1
- Écrire `colloscopes/constraints-colloscopes/tests/configured_evaluator.rs` avec :
  - Oracle différentiel `ConfiguredColloscopeEvaluator::check` vs `ConfiguredColloscopeModel::checker_solution_from_data_with` + `check_group_lists` sur :
    1. `SolveConfig::default()` (toutes périodes recomputées, toutes listes fixées) — document vide et document résolu,
    2. Période 0 non recomputée (`recompute: false, use_current_values: false`) avec modification de la période 0 → pins `Fixed` identiques, contraintes touchant la période 0 absentes du blâme,
    3. Période 0 non recomputée (`recompute: false, use_current_values: true`) avec `objectify_cross_fixed_period: Some(1000.0)` → contraintes cross-period absentes du blâme,
    4. Même configuration avec `objectify_cross_fixed_period: None` → contraintes cross-period présentes dans le blâme,
    5. Liste de groupes avec `recompute: Some(...)` et placements cassés (élève non placé, groupe surchargé, élève non concerné) → blâme identique,
    6. `examples/hogwarts.collomatique` (et variante avec colloscope partiel).
  - Tests unitaires exhaustifs de `validate_compatible` (liste inconnue, élève inconnu, groupe hors bornes, créneau inconnu, semaine inconnue, cellule impossible par motif/vacances/période exclue, désaccord sur liste fixée, élève non concerné accepté sur liste libre).
- Commande :
  ```bash
  cargo test -p collomatique-constraints-colloscopes
  ```

---

### Étape 2.2 — Vérification temps réel dans GTK4 & suppression de la plomberie ILP/debug morte

#### Objectifs
1. Remplacer la machine à états asynchrone ILP + debounce 500 ms + `SolverSubprocess` dans `colloscopes/gtk4/src/editor/colloscope.rs` par un cache `(Parameters, Arc<ColloscopeEvaluator>, ColloscopeEvalScratch)` avec vérification instantanée (~2 ms) sur édition du colloscope/des groupes et reconstruction off-thread mono-slot à numéro de génération sur changement de `Parameters`.
2. Nettoyer `blame_dialog.rs` (retrait des états `Debouncing` / `RecomputingWarnings`, de l'erreur devenue impossible et du bouton terminal / `DebugView`).
3. Nettoyer `editor.rs` et `advanced_tools.rs` (retrait de `UpdateIlpProblem`, `IlpProblemInfo`, lignes ILP, et déblocage permanent du bouton *Exporter le problème ILP (MPS)*).

#### Fichiers touchés
- `colloscopes/gtk4/src/editor/colloscope.rs`
- `colloscopes/gtk4/src/editor/colloscope/blame_dialog.rs`
- `colloscopes/gtk4/src/editor.rs`
- `colloscopes/gtk4/src/editor/advanced_tools.rs`

*(Aucun changement dans `colloscopes/gtk4/Cargo.toml` : `collomatique-ilp`, `collomatique-ilp-modeler` et `collomatique-subprocesses` restent utilisés par `run_solver.rs`, `diagnostics.rs`, `install_package.rs`, `python_repl.rs`, `run_python_script.rs`, et le chemin de résolution de `colloscope.rs`.)*

#### Changements précis

##### 2.2.1 `colloscopes/gtk4/src/editor/colloscope/blame_dialog.rs`
- **Supprimer** :
  - `use crate::widgets::debug_view::{DebugView, DebugViewInput};` et `ToggleButtonExt` inutilisé,
  - `const MAX_DEBUG_LINES: usize = 10_000;`,
  - champs `show_debug: bool` et `debug_view: Controller<DebugView>` de `Dialog`,
  - bouton `#[name(terminal_toggle)]` dans `adw::HeaderBar`,
  - boîte `append: model.debug_view.widget()`,
  - variantes `DialogInput::ToggleDebug(bool)` et `DialogInput::DebugAppend(String)`,
  - méthodes `is_debouncing`, `is_constructing_constraints`, `is_rebuilding_warnings`,
  - boîtes UI « En attente des données… », « Contraintes en cours de construction… », et la boîte d'erreur `ResultAvailable(Err(_))`.
- **Simplifier `ComputationState`** :
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum ComputationState {
      Computing,
      Ready(Vec<(SeverityLevel, String)>),
  }
  ```
- **Adapter `Dialog`** :
  - `init` : `warnings: ComputationState::Computing`.
  - Méthodes :
    - `is_computing(&self) -> bool { matches!(self.warnings, ComputationState::Computing) }`
    - `has_warnings(&self) -> bool { matches!(&self.warnings, ComputationState::Ready(w) if !w.is_empty()) }`
    - `is_valid(&self) -> bool { matches!(&self.warnings, ComputationState::Ready(w) if w.is_empty()) }`
  - `view!` : 3 états exclusifs propres :
    1. `model.is_computing()` → spinner + `"Vérification du colloscope en cours…"`
    2. `model.is_valid()` → icône `object-select-symbolic` (classe `success`) + `"Toutes les contraintes sont satisfaites"`
    3. `model.has_warnings()` → `ScrolledWindow` contenant `messages_listview` (`TypedListView<BlameEntry, gtk::SingleSelection>`).
  - `update_messages` : remplit `self.messages` si `ComputationState::Ready(warnings)`.

##### 2.2.2 `colloscopes/gtk4/src/editor/colloscope.rs`
- **Supprimer** :
  - `const DEBOUNCE_DURATION`
  - `type FixedGroupListPlacements`
  - `pub struct IlpProblem` et `impl IlpProblem`
  - `pub struct IlpRepr`
  - `struct ReprControl` et `impl ReprControl`
  - `pub enum ComputationArtifact` et `impl ComputationArtifact`
  - `pub enum InflightComputation`
  - `pub struct InflightCommand`
  - `ColloscopeInput::DebugLog(String)`
  - `ColloscopeOutput::UpdateIlpProblem(...)`
  - `ColloscopeCommandOutput::{DebounceElapsed, IlpProblemComputed, IlpReprComputed}`
  - Champs de `Colloscope` : `last_update`, `computation_artifact`, `inflight_cmd`, `repr_ctl`
  - Méthodes de `Colloscope` : `is_settled`, `settled_warnings`, `get_ilp_problem`, `is_debouncing`, `is_constructing_constraints`, `is_rebuilding_warnings`, `has_evaluation_error`, `evaluation_error_text`, `launch_debounce`, `debug_log`, `kill_inflight_repr`, `launch_ilp_problem`, `launch_ilp_repr`, `check_state_and_launch_computation`.
- **Ajouter** :
  ```rust
  struct EvaluatorCache {
      params: collomatique_state_colloscopes::colloscope_params::Parameters,
      evaluator: std::sync::Arc<collomatique_constraints_colloscopes::ColloscopeEvaluator>,
      scratch: collomatique_constraints_colloscopes::ColloscopeEvalScratch,
  }

  #[derive(Debug)]
  pub enum ColloscopeCommandOutput {
      EvaluatorBuilt {
          generation: u64,
          params: collomatique_state_colloscopes::colloscope_params::Parameters,
          evaluator: std::sync::Arc<collomatique_constraints_colloscopes::ColloscopeEvaluator>,
      },
  }
  ```
- **Nouveaux champs sur `Colloscope`** :
  ```rust
  /// `false` tant que le premier `ColloscopeInput::Update` n'a pas été reçu.
  initialized: bool,
  /// Cache `(Parameters, Arc<ColloscopeEvaluator>, ColloscopeEvalScratch)` conservé
  /// même pendant une reconstruction en cours (permet une réutilisation instantanée
  /// sur Undo qui revient aux paramètres cachés).
  evaluator_cache: Option<EvaluatorCache>,
  /// Compteur monotone incrémenté à chaque changement de `Parameters` (et au premier `Update`).
  /// Tout `EvaluatorBuilt` dont `generation != self.evaluator_generation` est obsolète.
  evaluator_generation: u64,
  /// Garde mono-slot : au plus une tâche bloquante `ColloscopeEvaluator::new` en vol à la fois,
  /// évitant toute saturation du pool de threads lors d'une rafale d'éditions de `Parameters`.
  evaluator_build_in_flight: bool,
  /// `None` avant le premier `Update` ou pendant la reconstruction de l'évaluateur pour
  /// de nouveaux `Parameters` ; `Some(warnings)` dès que la vérification est à jour.
  warnings: Option<Vec<(collomatique_constraints_colloscopes::SeverityLevel, String)>>,
  ```
- **Cycle de vie exact dans `update` (`ColloscopeInput::Update(params, colloscope, display_config)`)** :
  1. Calculer :
     ```rust
     let params_changed = !self.initialized || params != self.params;
     let colloscope_changed = !self.initialized || colloscope != self.colloscope;
     let display_changed = params_changed || colloscope_changed || display_config != self.display_config;
     ```
  2. Mettre à jour `self.initialized = true; self.params = params; self.colloscope = colloscope; self.display_config = display_config;`.
  3. Si `params_changed || colloscope_changed` :
     - Mettre à jour la redondance d'import pour les fenêtres solveur ouvertes (`push_import_redundancy`, comme avant).
     - **Branche 1 — `params_changed`** :
       - Incrémenter `self.evaluator_generation += 1` (invalide toute tâche de build en vol pour d'anciens `Parameters`).
       - Si `self.evaluator_cache.as_ref().is_some_and(|c| c.params == self.params)` (ex. : Undo revenant aux paramètres encore cachés, ou ouverture d'un 2e document ayant exactement les mêmes `Parameters`) :
         - Réutilisation immédiate ! Appeler `self.evaluate_current_colloscope()`.
       - Sinon :
         - `self.warnings = None;`
         - Si `!self.evaluator_build_in_flight`, appeler `self.launch_evaluator_build(sender.clone())`.
       - Appeler `self.notify_blame_dialog()`.
     - **Branche 2 — `!params_changed && colloscope_changed`** *(cas ultra-fréquent : clic dans une cellule du colloscope ou déplacement d'un élève dans un groupe)* :
       - Si `self.evaluator_cache.as_ref().is_some_and(|c| c.params == self.params)` :
         - Appeler `self.evaluate_current_colloscope()` **immédiatement et de façon synchrone** (~2 ms sur Hogwarts, 0 allocation DAG grâce à `cache.scratch`, 0 reconstruction IR).
         - Appeler `self.notify_blame_dialog()`.
       - Sinon *(cas rare : édition du colloscope arrivée pendant les ~30 ms d'une reconstruction `Parameters` encore en vol)* : ne rien faire — dès l'arrivée de `EvaluatorBuilt`, la vérification portera sur le dernier `self.colloscope`.
  4. Si `display_changed` : appeler `self.update_colloscope_display()`.
- **Cycle de vie exact dans `update_cmd` (`ColloscopeCommandOutput::EvaluatorBuilt { generation, params, evaluator }`)** :
  1. `self.evaluator_build_in_flight = false;`
  2. Si `generation == self.evaluator_generation || params == self.params` *(réutilise aussi le build dans le cas rare d'un aller-retour P1 → P2 → P1 pendant que P1 était encore en vol)* :
     - `let scratch = evaluator.new_scratch();`
     - `self.evaluator_cache = Some(EvaluatorCache { params, evaluator, scratch });`
     - `self.evaluate_current_colloscope();`
     - `self.notify_blame_dialog();`
  3. Sinon *(résultat obsolète)* :
     - Jeter le résultat.
     - Si `self.warnings.is_none() && self.initialized` :
       - *(Cela signifie que `self.params` a encore changé pendant le build et ne correspond pas au cache courant ; toutes les éditions intermédiaires sont fusionnées en un seul rebuild.)*
       - Appeler `self.launch_evaluator_build(sender)`.
- **Méthodes helpers** :
  - `launch_evaluator_build(&mut self, sender: ComponentSender<Self>)` :
    ```rust
    debug_assert!(!self.evaluator_build_in_flight);
    self.evaluator_build_in_flight = true;
    let generation = self.evaluator_generation;
    let params = self.params.clone();
    sender.spawn_oneshot_command(move || {
        let evaluator = std::sync::Arc::new(
            collomatique_constraints_colloscopes::ColloscopeEvaluator::new(&params),
        );
        ColloscopeCommandOutput::EvaluatorBuilt {
            generation,
            params,
            evaluator,
        }
    });
    ```
  - `evaluate_current_colloscope(&mut self)` :
    ```rust
    let cache = self
        .evaluator_cache
        .as_mut()
        .expect("evaluate_current_colloscope requires a matching evaluator cache");
    debug_assert_eq!(cache.params, self.params);
    let blame = cache
        .evaluator
        .check_with_scratch(&self.colloscope, &mut cache.scratch);
    let mut warnings: Vec<_> = blame
        .iter()
        .map(|desc| (desc.severity_level(), desc.user_readable(&self.params)))
        .collect();
    // Tri déterministe (sévérité croissante, puis message) pour éviter tout saut
    // d'ordre entre deux vérifications successives (MinimalBlame s'appuie sur HashSet).
    warnings.sort();
    self.warnings = Some(warnings);
    ```
  - `notify_blame_dialog(&self)` :
    ```rust
    let state = match &self.warnings {
        None => blame_dialog::ComputationState::Computing,
        Some(w) => blame_dialog::ComputationState::Ready(w.clone()),
    };
    self.blame_dialog
        .sender()
        .send(blame_dialog::DialogInput::Update(state))
        .unwrap();
    ```
- **Simplification du bandeau de statut dans `view!`** (lignes 928–1035) :
  - Conserver 3 sous-boîtes exclusives au lieu de 6 :
    1. `model.is_computing()` (`self.warnings.is_none()`) → `adw::Spinner` + `"Vérification en cours…"`,
    2. `model.has_success()` (`matches!(&self.warnings, Some(w) if w.is_empty())`) → `"Colloscope valide"`,
    3. `model.has_warnings()` (`matches!(&self.warnings, Some(w) if !w.is_empty())`) → icône/classe selon `worst_severity_level()` + `generate_warning_text()`.
  - Supprimer les boîtes `is_debouncing()`, `is_constructing_constraints()` et `has_evaluation_error()`.

##### 2.2.3 `colloscopes/gtk4/src/editor.rs`
- Supprimer `EditorInput::UpdateIlpProblem(Option<std::sync::Arc<colloscope::IlpProblem>>)` (ligne 200).
- Supprimer le bras `ColloscopeOutput::UpdateIlpProblem(problem) => EditorInput::UpdateIlpProblem(problem)` (lignes 1364–1366).
- Supprimer le handler `EditorInput::UpdateIlpProblem(problem) => { ... }` (lignes 2511–2519).

##### 2.2.4 `colloscopes/gtk4/src/editor/advanced_tools.rs`
- Supprimer :
  - `use collomatique_constraints_colloscopes::IlpInnerProblem;` (ligne 9),
  - `pub struct IlpProblemInfo` et `impl IlpProblemInfo` (lignes 142–185),
  - champ `ilp_info: Option<IlpProblemInfo>` (lignes 208, 964),
  - variante `AdvancedToolsInput::UpdateIlpProblemInfo(Option<IlpProblemInfo>)` et son handler (lignes 222, 979–981),
  - méthodes `ilp_variables_stat`, `ilp_constraints_stat`, `export_mps_tooltip` (lignes 298–321, 348–354),
  - lignes 14 et 15 (`Variables ILP`, `Contraintes ILP`) de la grille statistiques dans `view!` (lignes 893–925).
- Débloquer le bouton **Exporter** de la ligne « Exporter le problème ILP (MPS) » (lignes 480–488) :
  ```rust
  add_suffix = &gtk::Button {
      set_valign: gtk::Align::Center,
      set_label: "Exporter",
      set_tooltip_text: Some("Exporter le problème d'optimisation au format MPS"),
      connect_clicked => AdvancedToolsInput::ExportMpsClicked,
  },
  ```
  *(Justification : `mps::Workflow` reconstruit déjà un `ConfiguredColloscopeModel` à la demande via `config_dialog` + `loading_dialog` à partir d'un snapshot du document, sans jamais utiliser le problème ILP de fond.)*

#### Cas limites & risques (Étape 2.2)
- **Ouverture d'un nouveau fichier (`EditorInput::NewFile`)** : `editor.rs` envoie `ResetSolveConfig` puis `ColloscopeInput::Update(new_params, new_colloscope, new_display_config)`. Si `new_params != self.params`, `params_changed == true` déclenche un rebuild ; si `new_params == self.params` (ex. deux documents vides), le cache est encore valide et ré-évalue `new_colloscope` immédiatement.
- **Édition rapide de `Parameters` sur très gros document** (ex. 48 élèves / 30 sem. `AllWindows` où `build_ir` prend ~745 ms) : la garde mono-slot `evaluator_build_in_flight` + compteur `evaluator_generation` empêche d'empiler N tâches bloquantes concurrentes et coalesce toutes les éditions intermédiaires en un seul rebuild final.
- **Édition de `DisplayConfig` seul** (couleurs/apparence) : `params_changed == false && colloscope_changed == false`, donc 0 ré-évaluation et 0 reconstruction IR, seule la grille est redessinée.
- **Fenêtre `blame_dialog` ouverte pendant les éditions** : reçoit immédiatement `ComputationState::Ready(warnings)` à chaque clic sur une cellule du colloscope ou sur un groupe.

#### Validation Étape 2.2
```bash
cargo check -p collomatique-gtk4 --all-targets
cargo clippy -p collomatique-gtk4 --all-targets
```
Vérification manuelle rapide (`cargo rr` sur `examples/hogwarts.collomatique`) :
1. Cliquer sur une cellule du colloscope ou modifier un groupe → bandeau de vérification mis à jour instantanément sans spinner 500 ms ni sous-processus.
2. Ouvrir « Vérification du colloscope » → liste des contraintes sans bouton terminal ni log CBC.
3. Modifier un paramètre (ex. créneau ou périodicité) → mise à jour fluide sans freeze de l'UI.
4. Ouvrir « Outils avancés » → bouton *Exporter* (MPS) actif immédiatement ; les 2 lignes ILP obsolètes ont disparu.

---

### Étape 2.3 — Migration de la vérification Python (`ColloscopeModel::blame`)

#### Objectifs
1. Remplacer intégralement le chemin `SolverSubprocess` / `checker_solution_from_data_with` / `check_group_lists` / `merge_minimal_blame` dans `colloscopes/python/src/model.rs::blame` par `ConfiguredColloscopeEvaluator` (construit paresseusement dans un `OnceLock`).
2. Préserver **100 %** de la sémantique existante : ordre de refus (`TypeError` → `ValueError(INCOMPATIBLE)`), filtrage par `SolveConfig`, pins `SeverityLevel.FIXED`, contraintes de listes de groupes, `StudentNotConcerned`, tri déterministe `(severity, message_text)`.
3. Retirer la dépendance `collomatique-ilp` de `colloscopes/python/Cargo.toml` (elle ne servait plus qu'à `solution_to_config_data` dans `model.rs`).
4. Ajouter de vrais tests unitaires Python **in-process sans moteur** couvrant le happy path et tous les cas `SolveConfig`.

#### Fichiers touchés
- `colloscopes/python/src/model.rs`
- `colloscopes/python/Cargo.toml`
- `colloscopes/python/tests/module.rs`
- `colloscopes/python/tests/scripts/blame_incompatible.py`
- `colloscopes/python/tests/scripts/blame_happy_path.py` *(nouveau script de test)*
- `colloscopes/gtk4/tests/e2e/blame.rs` *(mise à jour des commentaires uniquement)*
- `colloscopes/gtk4/tests/e2e/scripts/blame_e2e.py` *(mise à jour des commentaires uniquement)*
- `docs/python/new_api_design.md` *(mise à jour §10.4)*

#### Changements précis

##### 2.3.1 Arbitrage de signature : retrait de `engine` et `on_log` sur `model.blame`
- **Choix retenu** : simplifier la signature en :
  ```rust
  #[pyo3(signature = (colloscope))]
  fn blame(&self, py: Python<'_>, colloscope: &Bound<'_, PyAny>) -> PyResult<Vec<ConstraintViolation>>
  ```
- **Justification** :
  - `collomatique-python` est en pré-version `0.1.0-alpha.5` ; `git grep '\.blame('` confirme qu'**aucun** script, test ou exemple du dépôt ne passe `engine=` ou `on_log=` à `model.blame(...)`.
  - Accepter silencieusement `engine="/mauvais/chemin"` ou `on_log=callback` en no-op serait trompeur (aucun moteur n'est lancé, aucune ligne de log n'est produite, aucune erreur `NoEngine` ou `SolveError` n'est levée).
  - Le test existant `model.blame(intact, None)` dans `blame_incompatible.py` continue de lever `TypeError` (seul le commentaire est mis à jour).
- *(Alternative notée au cas où une rétrocompatibilité stricte avec d'éventuels scripts externes serait souhaitée lors de la revue : conserver `#[pyo3(signature = (colloscope, *, engine=None, on_log=None))]` en émettant un `DeprecationWarning` via `warnings.warn` si l'un des deux est non-`None`. Sauf contre-ordre, on applique le retrait propre ci-dessus.)*

##### 2.3.2 `colloscopes/python/src/model.rs`
- **Nettoyage des imports** :
  - Supprimer `BTreeSet`, `std::sync::mpsc::{self, RecvTimeoutError}`, `std::sync::{Arc, Mutex}`, `std::time::Duration`, `collomatique_subprocesses::{IlpSolverConfig, SolverSubprocess}`, `SolutionFromDataError`, `check_group_lists`, `convert`, `merge_minimal_blame`, `SolveError`.
  - Ajouter `std::sync::OnceLock` et `ConfiguredColloscopeEvaluator` (depuis `collomatique_constraints_colloscopes`).
- **Champ sur `ColloscopeModel`** :
  ```rust
  #[pyclass(module = "collomatique", frozen)]
  pub struct ColloscopeModel {
      model: ConfiguredColloscopeModel,
      params: Parameters,
      fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
      /// Lazily compiled IR evaluator for `blame()`: zero overhead for scripts that
      /// only call `export_mps()` or `solve()`, and ~2 ms per subsequent `blame()`.
      evaluator: OnceLock<ConfiguredColloscopeEvaluator>,
  }
  ```
  Initialisé à `OnceLock::new()` dans `ColloscopeModel::new`.
- **Nouveau corps de `ColloscopeModel::blame`** :
  1. `let contents = crate::data::detached_colloscope(colloscope)?;` *(lève `TypeError` si ce n'est pas un `ColloscopeData` à clés IDs)*.
  2. Reconstruire `rebuilt: Colloscope` depuis `contents.interrogations` et `contents.group_lists` *(identique à l'existant)*.
  3. Sous `py.detach(|| ...)`:
     ```rust
     let blame = py.detach(|| -> Result<_, collomatique_constraints_colloscopes::convert::ConvertError> {
         let evaluator = self.evaluator.get_or_init(|| {
             ConfiguredColloscopeEvaluator::new(
                 &self.params,
                 &self.model,
                 &self.fixed_group_lists,
             )
         });
         evaluator.validate_compatible(&self.params, &rebuilt, &self.fixed_group_lists)?;
         Ok(evaluator.check(&rebuilt))
     })
     .map_err(|_| PyValueError::new_err(INCOMPATIBLE))?;
     ```
  4. Convertir `blame` en `Vec<ConstraintViolation>` exactement comme avant (lignes 464–489 de `model.rs`) :
     - `ConfiguredConstraintDesc::Inner(inner)` → `inner.user_readable(self.params())`
     - `ConfiguredConstraintDesc::Fixed { var, value }` → `collomatique_ui_text::solver::fixed_pin_violation_text(var, value.into_inner(), self.params())`
     - `SeverityLevel::from_desc(desc)`
     - Tri déterministe `violations.sort_by(|a, b| a.severity().cmp(&b.severity()).then_with(|| a.message_text().cmp(b.message_text())))`.
  5. Mettre à jour la docstring de `blame` (plus de sous-processus, plus de `engine=` / `on_log=` / `NoEngine` / `SolveError` ; exécution instantanée en mémoire).

##### 2.3.3 `colloscopes/python/Cargo.toml`
- Supprimer la dépendance `collomatique-ilp = { path = "../../generic/ilp" }` et son commentaire (lignes 38–42), devenue 100 % inutilisée dans `colloscopes/python`.
- Conserver `collomatique-subprocesses` (toujours utilisé par `src/solve.rs`).

##### 2.3.4 Tests Python & documentation
- Dans `colloscopes/python/tests/scripts/blame_incompatible.py` :
  - Mettre à jour le commentaire des lignes 85–92 (`model.blame(intact, None)` teste désormais que `blame` n'accepte qu'un seul argument).
  - Ajouter un cas testant une interrogation sur une cellule impossible (semaine sans colles ou période exclue) → lève `ValueError` contenant `"not compatible with the model"`.
- Dans `colloscopes/python/tests/scripts/blame_happy_path.py` + test dans `colloscopes/python/tests/module.rs` *(tournant sans aucun moteur !)* :
  1. Colloscope vide sur un document solvable → violations non vides, triées worst-first, aucune `FIXED` ni `INFEASIBILITY`.
  2. Colloscope valide → `model.blame(...) == []`.
  3. `PeriodSolveConfig(recompute=False, use_current_values=False)` : modifier une colle de la période fixée → `SeverityLevel.FIXED` présent, contraintes de cette période non blâmées.
  4. `PeriodSolveConfig(recompute=False, use_current_values=True)` avec `objectify_cross_fixed_period=1000.0` vs `None` : une contrainte inter-périodes est ignorée du blâme quand `objectify` est actif et blâmée quand `objectify=None`.
  5. `GroupListSolveConfig(recompute=GroupListRecompute())` : déplacer un élève dans la liste est accepté (pas de `ValueError`), les violations de liste de groupes (et `StudentNotConcerned` si un élève non concerné est placé) remontent dans le blâme.
  6. Appels répétés sur le même `model` (vérification du cache `OnceLock` et du déterminisme exact de la liste renvoyée).
- Dans `colloscopes/gtk4/tests/e2e/blame.rs`, `colloscopes/gtk4/tests/e2e/scripts/blame_e2e.py`, et `docs/python/new_api_design.md` §10.4 :
  - Mettre à jour les commentaires / paragraphes expliquant que `model.blame` s'exécute en mémoire sans moteur ni `engine=`/`on_log=`/`SolveError` (le test e2e `blame_e2e.py` continue de passer tel quel sur Hogwarts vide & résolu).

#### Validation Étape 2.3
```bash
cargo test -p collomatique-python
cargo test -p collomatique-gtk4 --features e2e blame
```

---

### Étape 2.4 — Suppression du code devenu mort & validation globale

#### Objectifs
1. Supprimer les fonctions, implémentations et alias devenus 100 % morts dans `colloscopes/constraints-colloscopes` après les Étapes 2.2 et 2.3.
2. Adapter les 3 tests d'oracles / unification qui appelaient encore `merge_minimal_blame`.
3. Valider l'ensemble du workspace (tests unitaires, clippy, e2e, property-tests).

#### Fichiers touchés
- `colloscopes/constraints-colloscopes/src/group_list_checker.rs`
- `colloscopes/constraints-colloscopes/src/config.rs`
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/tests/ir_equivalence.rs`
- `colloscopes/constraints-colloscopes/tests/group_lists_unification.rs`
- `colloscopes/property-tests/tests/property_ir_equivalence.rs`

#### Changements précis

1. **`colloscopes/constraints-colloscopes/src/group_list_checker.rs`** :
   - Supprimer `pub fn merge_minimal_blame<C>(...)` (lignes 191–206).
   - Supprimer l'import désormais inutilisé `use collomatique_ilp_modeler::{MinimalBlame, ViolationImplication};` (ligne 3) et `std::hash::Hash` si inutilisé (vérifier : `GroupListViolation` utilise `#[derive(Hash)]`, donc l'import `use std::hash::Hash;` ligne 1 n'est plus nécessaire non plus).
2. **`colloscopes/constraints-colloscopes/src/config.rs`** :
   - Supprimer `impl From<crate::group_list_checker::GroupListViolation> for ConfiguredConstraintDesc` (lignes 61–65), qui n'existait que pour la borne générique `C: From<GroupListViolation>` de `merge_minimal_blame`.
3. **`colloscopes/constraints-colloscopes/src/lib.rs`** :
   - Retirer `merge_minimal_blame` du `pub use group_list_checker::{...}` (ligne 24).
   - Retirer `SolutionFromDataError` du `pub use collomatique_ilp_modeler::{...}` (ligne 39).
   - Retirer les trois alias devenus inutilisés dans tout le workspace (lignes 55–57) :
     - `pub type ProblemConstraintSource = ...;`
     - `pub type ProblemInternalVar = ...;`
     - `pub type IlpInnerProblem = ...;`
4. **Adaptation des 3 fichiers de tests (y compris commentaires et noms de tests)** :
   - `colloscopes/constraints-colloscopes/tests/ir_equivalence.rs` : retirer l'import `merge_minimal_blame`, actualiser le doc-comment de module, et inliner la fusion de 6 lignes dans le helper privé `ilp_check_blame_with_model` (lignes 246–251) en utilisant `MinimalBlame::new()` + `.push(...)`.
   - `colloscopes/property-tests/tests/property_ir_equivalence.rs` : retirer l'import `merge_minimal_blame`, actualiser le doc-comment de module, et inliner la fusion de 6 lignes dans l'Oracle 1 (lignes 72–77).
   - `colloscopes/constraints-colloscopes/tests/group_lists_unification.rs` : retirer l'import `merge_minimal_blame`, actualiser le doc-comment de module, et renommer/adapter le test `merge_minimal_blame_deduplicates_group_implications_and_matches_free_ilp_end_to_end` (ex. `minimal_blame_deduplicates_group_implications_and_matches_free_ilp_end_to_end`, lignes 735–860) ainsi que ses commentaires/messages d'assertion :
     - Partie (a) : pousser directement les `ConstraintDesc::from(GroupListViolation::...)` dans `MinimalBlame::new()` pour tester la déduplication par `ViolationImplication`.
     - Partie (b) : comparer `ColloscopeEvaluator::new(&fx.inner.params).check(&fx.inner.colloscope)` à l'ILP libre (`free_minimal`) *(et éventuellement l'ILP fixé + `check_group_lists` fusionné localement dans `MinimalBlame::new()`)*.

#### Inventaire explicite de ce qui RESTE volontairement (Plans 3–5)
Pour éviter toute suppression prématurée lors de l'implémentation :
- **Conservé (pérenne ou utile en Plan 2)** :
  - `GroupListViolation`, `check_group_list`, `check_group_lists` (`group_list_checker.rs`) : consommés par `colloscopes/gtk4/src/editor/build_model/config_dialog.rs` (`summarize_group_list_violations` matche exhaustivement les 7 variantes) et les tests.
- **Conservé jusqu'au Plan 3 (`SolveConfig::build_ir`)** :
  - `build_model`, `build_model_with_log`, `fixed_all_group_lists`, `fixed_group_lists_subset` (`builder.rs`),
  - `convert::build_complete_config` (`convert.rs`, appelé par `SolveConfig::build_model` dans `config.rs:343` et les tests),
  - `Model::checker_problem()` (utilisé par `advanced_tools/mps.rs`, `python/src/model.rs::export_mps`, `ConfiguredColloscopeEvaluator::new`, et `generic/strategies`).
- **Conservé jusqu'au Plan 5 (retrait d'`ilp-modeler` et de l'ancien `Conductor`)** :
  - `Model::checker_solution_from_data` / `checker_solution_from_data_with` (utilisés par `rooms/rooms/src/lib.rs` et les tests oracles `ir_equivalence.rs`, `property_ir_equivalence.rs`, `generic/model-ir/src/ilp_tests.rs`),
  - `SolverSubprocess` dans `generic/subprocesses` (utilisé par `subprocess_solve_backend.rs` pour `generic/strategies`),
  - `collomatique-ilp`, `collomatique-ilp-modeler`, `collomatique-subprocesses` dans `colloscopes/gtk4/Cargo.toml`.

#### Validation globale finale (Étape 2.4)
```bash
# 1. Suite complète standard du workspace
cargo test --workspace

# 2. Vérification clippy sur toutes les cibles (y compris gtk4, python, tests, benches)
cargo clippy --workspace --all-targets

# 3. Tests end-to-end (notamment blame_e2e sur le vrai binaire)
cargo test -p collomatique-gtk4 --features e2e blame
# (ou suite e2e complète si temps disponible : cargo e2e)

# 4. Oracle différentiel randomisé sur IR vs ILP
cargo test -p collomatique-property-tests --features fuzz property_ir_equivalence

# 5. Vérification d'absence de résidus morts
git grep -n "merge_minimal_blame\|UpdateIlpProblem\|IlpProblemInfo\|IlpInnerProblem\|IlpRepr\|ReprControl\|DEBOUNCE_DURATION"
```
Le dernier `git grep` ne doit plus remonter aucun match dans le code source (`colloscopes/`, `generic/`, `rooms/`).
