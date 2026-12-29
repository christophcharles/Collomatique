# Plan 8 — Archive multi-critères passive (Front de Pareto / Profils par `ObjectiveTag`)

*Date : 29 décembre 2026 — Suite directe de [`docs/plans/plan7b_remove_coincbc_and_packaging.md`](plan7b_remove_coincbc_and_packaging.md) (terminé). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md).*

---

## 1. Objectif & Architecture Cible

À l'issue du Plan 7b, Collomatique dispose d'un moteur de résolution coopératif unique et unifié (**IR heuristique + LNS/ILS + portefeuille multi-graines** dans `generic/ir-solver`, couplé à **HiGHS *in-process* multicoeur** dans `generic/ir-coop`), avec un tableau de bord GTK4 déjà doté d'un `CandidateStore` (`colloscopes/gtk4/src/editor/ir_solver/candidates.rs`) et d'une décomposition du score sur les 10 familles de `ConfiguredObjectiveTag` (`score_breakdown.rs`).

Cependant, durant une résolution continue, le portefeuille heuristique et HiGHS produisent et valident des **centaines à des milliers de colloscopes 100 % faisables**, mais n'en retiennent qu'**un seul** : le minimum strict de la somme scalaire pondérée. Or, en pratique, deux colloscopes peuvent présenter des compromis métier très différents et tous deux pertinents (par exemple : un colloscope légèrement moins bon en rotations mais quasi identique au colloscope actuel, face à un colloscope mieux équilibré en rotations qui déplace davantage de séances).

Le **Plan 8** implémente la **capture multi-critères passive** (Niveau 1 de la feuille de route) : sans modifier l'algorithme de recherche ni alourdir la boucle chaude, le solveur collecte au fil de l'eau un front de Pareto borné sur des macro-axes métier, en extrait une sélection curée et lisible (au plus **8 solutions** par défaut), et permet à l'utilisateur de prévisualiser chaque profil dans la grande miniature du tableau de bord, de comparer ses écarts par famille face à la *Meilleure globale*, et d'importer le compromis retenu.

### 1.1 Architecture cible

```
                     ConfiguredIrModel (10 familles ConfiguredObjectiveTag)
                                           │
                      build_colloscope_pareto_plan(ir) [4 macro-axes métier]
                                           │
                                           ▼
                   ObjectiveAxisMap (table dense term_idx -> Option<axis>, 0..K)
                    [generic/model-ir : 100 % pur Rust, wasm32, 0 nouvelle dép.]
                                           │
      ┌────────────────────────────────────┴───────────────────────────────────┐
      ▼                                                                        ▼
  HeuristicSolver (constructif + LNS/ILS)                        HiGHS in-process (ir-coop)
  check_and_eval_objective_with_axes(...)                        try_accept_exact_solution(...)
  [1 SEUL passage DAG au lieu de 2 :                             [1 SEUL passage DAG :
   faisabilité + score + axis_scores[0..K],                       faisabilité + score + axis_scores]
   0 HashMap, 0 alloc boucle chaude]                                           │
      │                                                                        │
      ├─ ParetoFilter thread-local (L1, ~1,2 Ko, 0 verrou)                     │
      │    rejette ~98–99 % des non-incumbents dominés                         │
      └───────────────────────► SharedEliteHub / SearchEngine ◄────────────────┘
                                  │
                                  ├─ ParetoFront interne borné (max 32 non-dominées)
                                  │    • Rejet rapide zéro-clone en 3 passes (dominance ε)
                                  │    • Élagage par crowding protégeant GlobalBest + champions
                                  │    • Insertion non-incumbent sous `state` seul (0 `emitter`)
                                  │    • Mise à jour atomique GlobalBest + Pareto sous `state`
                                  │
                                  └─ Sélection curée (max 8 entrées) & émission bridée (~2 Hz max)
                                       • Slot 0 : GlobalBest épinglé (identique à best_solution)
                                       • Champions par axe actif (dédupliqués)
                                       • Compromis espacés (max-min normalisé hors outliers)
                                       • IrSolverEvent::ParetoArchive(ParetoArchive) [bridé 500 ms]
                                       • SolveOutcome::pareto_archive [calculé une fois à la fin]
                                           │
                                           ▼
                run_worker (hors thread UI, cache décodage par ParetoSolution::id)
                  • label_pareto_archive(...) -> libellés français automatiques
                  • decode_ir_solution + compute_score_breakdown uniquement sur nouveaux IDs
                  • WorkerMsg::ParetoArchive (try_send) + final_pareto_candidates (Finished, blocking_send)
                                           │
                                           ▼
      ┌────────────────────────────────────────────────────────────────────────────────┐
      │  ir_solver::Dialog (Tableau de bord GTK4 — 0 bouton console)                  │
      │                                                                                │
      │  • Colonne gauche (solution sélectionnée, préservée lors des mises à jour) :   │
      │      - En-tête + badge « Alternative » si idx > 0                              │
      │      - Grande ColloscopeMinimap de la candidate sélectionnée                   │
      │      - ScoreBreakdown avec colonne Δ vs Meilleure globale (vert/orange)        │
      │  • Colonne droite (mode continu) :                                             │
      │      - ConvergenceChart (~55–60 % hauteur)                                     │
      │      - Carte « Solutions retenues (N) » (~40–45 % hauteur, scrollable,         │
      │        masquée automatiquement si <= 1 candidate ou mode 1re solution)         │
      │  • Barre KPI & écart d'optimalité : toujours ancrés sur GlobalBest (Slot 0)    │
      │  • Bouton Importer / Accepter : cible la candidate sélectionnée (libellé       │
      │    explicite « Importer l'alternative » si idx > 0 ; import_redundant à jour)  │
      └────────────────────────────────────────────────────────────────────────────────┘
```

### 1.2 Partition métier en 4 macro-axes (`colloscopes/constraints-colloscopes`)

`generic/model-ir` et `generic/ir-solver` restent **100 % génériques** sur `0..K` axes anonymes. La partition métier des 10 variantes de `ConfiguredObjectiveTag` est strictement isolée dans `colloscopes/constraints-colloscopes/src/pareto.rs` :

| Indice | Variante `ColloscopeParetoAxis` | Libellé long | Libellé champion | Familles `ConfiguredObjectiveTag` regroupées |
|---:|---|---|---|---|
| `0` | `ProximityContinuity` | `"Proximité & continuité"` | `"Meilleure proximité"` | `L1Anchor`, `CrossPeriod` |
| `1` | `Rotations` | `"Rotations"` | `"Meilleures rotations"` | `Inner(TeacherRotation)`, `Inner(SlotRotation)` |
| `2` | `ComfortCosts` | `"Confort & coûts"` | `"Meilleur confort"` | `Inner(Incompat)`, `Inner(Limits)`, `Inner(AvoidTwiceInARow)`, `Inner(InterrogationCost)` |
| `3` | `Pairings` | `"Appariements"` | `"Meilleurs appariements"` | `Inner(SubjectPairing)`, `Inner(SlotPairing)` |

- **Règle d'activation stricte** : seuls les axes ayant au moins un terme d'objectif de poids non nul dans l'`IrModel` sont **actifs**. Si le nombre d'axes actifs est `<= 1`, ou si `config.stop_on_first_solution == true`, ou si `config.pareto.enabled == false`, l'archive multi-critères est **totalement inactive** (zéro allocation d'archive, zéro événement `ParetoArchive`, zéro panneau UI supplémentaire).

### 1.3 Invariants stricts & hors périmètre

1. **Pureté Rust & compatibilité `wasm32-unknown-unknown`** : `generic/model-ir`, `generic/ir-solver` (`--all-features`) et `colloscopes/constraints-colloscopes --lib` restent **100 % pur Rust / `wasm32-unknown-unknown`** avec **zéro nouvelle dépendance Cargo** dans tout le workspace (aucun changement dans `Cargo.lock` ni `pkgs/flatpak/cargo-sources.json`).
2. **Coût nul ou négatif en boucle chaude** : la fusion de `is_feasible` et `eval_objective` en un **unique parcours DAG** (`check_and_eval_objective_with_axes`) économise une évaluation complète des extras par solution faisable ; l'accumulation dans un slice dense `&mut [f64]` de taille `K = 4` n'alloue rien et n'utilise aucun `HashMap` ; un **`ParetoFilter` thread-local** léger (`<= 32` entrées `(axis_scores, objective)`, ~1,2 Ko en cache L1, 0 verrou) filtre ~98–99 % des non-incumbents LNS dominés avant même d'acquérir `hub.state` ; le rejet d'un point dominé sur le front interne ne clone jamais `base_values`.
3. **Hiérarchie de verrous acyclique & zéro auto-deadlock (`SharedEliteHub` + `ir-coop`)** :
   - L'insertion non-incumbent dans `ParetoFront` n'acquiert **que** `state` (jamais `emitter` ni `emit_lock`) ;
   - Toutes les écritures de `pareto_dirty` (`store(true)` et `store(false)`) s'effectuent **strictement sous le verrou `state`** (aucune perte de notification) ;
   - L'émission bridée `IrSolverEvent::ParetoArchive` réutilise le verrou `emitter` déjà détenu via `maybe_emit_pareto_archive_locked(&self, emitter: &mut EventEmitter<'a>, force: bool)` (jamais de ré-acquisition réentrante de `self.emitter.lock()` !) en respectant strictement `emitter -> state -> drop(state) -> on_event -> drop(emitter)` ;
   - `IrSolverEvent::Finished(outcome)` reste **strictement le dernier événement** émis, précédé du dernier `VisualSnapshot` (leader en dernier), ce qui préserve les assertions de fin de flux existantes (`events[events.len() - 2] == Snapshot`, `events.last() == Finished`).
4. **Rétrocompatibilité `serde` & API** :
   - Tous les nouveaux champs de `HeuristicConfig`, `SolveOutcome`, `ParetoConfig`, `ParetoArchive` et `ParetoSolution` portent `#[cfg_attr(feature = "serde", serde(default))]` ;
   - Toutes les signatures publiques existantes de `generic/ir-solver` et `generic/ir-coop` restent intactes (extension par fonctions compagnes `*_with_pareto*`).
5. **Conformité `AGENTS.md` (GTK4)** :
   - **Zéro bouton console** de bascule nulle part dans l'UI du solveur ;
   - Aucune modale ajoutée ni modifiée (sélection immédiate dans le tableau de bord non modal ; modale `solver_config_dialog.rs` inchangée et transactionnelle) ;
   - Aucune modification de `collomatique-ops` ni de `colloscopes/gtk4/src/editor/colloscope.rs`.
6. **Hors périmètre — `colloscopes/python`** : aucune nouvelle classe, méthode ou attribut Python dans le Plan 8. Seul l'ajout d'un bras d'exhaustivité d'une ligne (`| IrSolverEvent::ParetoArchive(_)`) dans le `match` interne de `colloscopes/python/src/solve.rs` est effectué pour maintenir la compilation et les tests Python 100 % verts, tout en gardant les APIs Rust (`SolveOutcome::pareto_archive`, `ColloscopeParetoAxis`, `label_pareto_archive`) prêtes pour une exposition Python ultérieure.
7. **Confidentialité** : aucune référence à un fichier `.collomatique` privé externe nulle part dans le code, les tests ou la documentation.

---

## 2. Découpage en 6 étapes atomiques

Chaque étape suit le cycle **Plan → Implémentation → Relecture → Commit**, laisse l'intégralité du workspace compilable et verte sur ses tests, et n'ajoute aucune dépendance externe.

| Étape | Fichiers principaux | Contenu |
|---|---|---|
| **8.1** | `generic/model-ir/src/{errors.rs, eval.rs, eval_tests.rs, lib.rs}` | `ObjectiveAxisMap` (table dense `term_axes` + `active_axes`), `EvalError::{WrongAxisCount, AxisMapObjectiveMismatch}`, méthodes mono-passe zéro-allocation `eval_objective_with_axes` et `check_and_eval_objective_with_axes`, tests unitaires exhaustifs |
| **8.2** | `generic/ir-solver/src/{pareto.rs, types.rs, lib.rs}` (+ bras exhaustifs `IrSolverEvent` / `SolveOutcome` dont 1 ligne dans `colloscopes/python/src/solve.rs`) | Moteur générique `ParetoFront` (`<= 32` interne, rejet zéro-clone en 3 passes, dominance $\varepsilon$, crowding avec repli garanti sans boucle infinie, `ParetoFilter` thread-local léger, sélection curée `<= 8` avec Slot 0 épinglé sur `GlobalBest` + champions + compromis max-min normalisés hors outliers), contrats publics `ParetoConfig`, `ParetoPlan`, `ParetoRole`, `ParetoSolution`, `ParetoArchive`, `IrSolverEvent::ParetoArchive`, `SolveOutcome::pareto_archive`, rétrocompatibilité `serde`, tests unitaires exhaustifs |
| **8.3** | `generic/ir-solver/src/{search.rs, portfolio.rs, lib.rs}`, `generic/ir-coop/src/{exact_common.rs, highs_worker.rs, lib.rs}` | Capture passive mono-passe dans `SearchEngine` (constructif + LNS/ILS, `ParetoFilter` thread-local en portefeuille, mono-thread/`wasm32`), `SharedEliteHub` / `CooperativeHub` (synchronisation atomique `GlobalBest` dans `publish_incumbent` & `submit_external_incumbent_with_axes`, `maybe_emit_pareto_archive_locked` sans réentrance `emitter`, `update_dual_bound` en `ExactOnly`, calcul unique en `finalize`) et HiGHS (`apply_exact_progress` + `finalize_exact_result`), APIs `*_with_pareto*`, tests mono-thread, multi-thread, HiGHS coopératif & vérification `wasm32` |
| **8.4** | `colloscopes/constraints-colloscopes/src/{pareto.rs, ir_solve.rs, lib.rs}`, `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` | `ColloscopeParetoAxis` (4 macro-axes sur les 10 `ConfiguredObjectiveTag`), `build_colloscope_pareto_plan`, auto-étiquetage français `label_pareto_archive`, branchement automatique dans `solve_configured_ir*`, tests unitaires & d'intégration réels sur fixtures (`soft_4w_2s`, `hogwarts_fixed`, `tight_coupled_33s`, `FirstSolution`) |
| **8.5** | `colloscopes/gtk4/src/editor/ir_solver/{candidates.rs, score_breakdown.rs, pareto_list.rs, dialog.rs, worker_views.rs, mod.rs}` | `CandidateStore::replace_from_pareto` (préservation stable de sélection en direct), deltas par famille `ScoreBreakdownDelta` + `format_score_delta`, cache de décodage par `ParetoSolution::id` dans `run_worker`, carte **« Solutions retenues (N) »** sous `ConvergenceChart` dans la colonne droite (masquée si `<= 1`), correction `Dialog::best_objective()` sur `global_best()`, deltas & badge `"Alternative"` colonne gauche, bouton **Importer** adapté + synchronisation `NewIncumbent` (`import_redundant`), tests unitaires headless |
| **8.6** | `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` *(tests headless `run_worker`)*, `docs/plans/solver_architecture_roadmap.md` | Tests headless complets de `run_worker` avec archive Pareto (continu, `FirstSolution`, sélection/deltas, `ExactOnly`/`HybridCooperative`), validation `colloscopes/python` inchangé, vérification `wasm32-unknown-unknown`, audit complet `fmt`/`clippy`/`test --workspace`, et mise à jour de `solver_architecture_roadmap.md` |

---

## 3. Détail technique des étapes

---

### Étape 8.1 — Évaluation mono-passe faisabilité + objectif + vecteur d'axes dans `generic/model-ir`

**Objectif** : permettre au solveur d'évaluer en **un seul parcours DAG** (`eval_extras_unchecked`) la faisabilité, le score scalaire exact et le vecteur dense `axis_scores[0..K]`, sans `HashMap` et sans aucune allocation mémoire par appel, tout en gardant `generic/model-ir` 100 % pur Rust / `wasm32`.

#### Fichiers modifiés
- `generic/model-ir/src/errors.rs`
- `generic/model-ir/src/eval.rs`
- `generic/model-ir/src/eval_tests.rs`
- `generic/model-ir/src/lib.rs`

#### Spécification détaillée

1. **Nouvelles variantes d'erreur dans `generic/model-ir/src/errors.rs`** :
   - Ajouter deux variantes à `EvalError` (non matché exhaustivement ailleurs dans le workspace) :
     ```rust
     #[error("expected {expected} objective axes, got {got}")]
     WrongAxisCount { expected: usize, got: usize },
     #[error("axis map was compiled for {expected} objectives, but evaluator has {got}")]
     AxisMapObjectiveMismatch { expected: usize, got: usize },
     ```

2. **Table précompilée `ObjectiveAxisMap` dans `generic/model-ir/src/eval.rs`** :
   ```rust
   /// Dense precompiled mapping from each [`ObjectiveTerm`] index of an [`IrModel`] /
   /// [`CompiledEvaluator`] to a compact macro-axis index `0..num_axes` (or `None` if
   /// ignored or zero-weighted).
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct ObjectiveAxisMap {
       num_axes: usize,
       /// Parallel to `objectives`: `Some(axis_idx)` with `axis_idx < num_axes`, or `None`.
       term_axes: Vec<Option<usize>>,
       /// `active_axes[a] == true` iff at least one non-zero-weight objective term maps to `a`.
       active_axes: Vec<bool>,
       num_active_axes: usize,
   }
   ```
   - Constructeur générique sur slice d'objectifs (évite de construire un `CompiledEvaluator` juste pour bâtir le plan) :
     ```rust
     impl ObjectiveAxisMap {
         pub fn from_objectives<O>(
             objectives: &[ObjectiveTerm<O>],
             num_axes: usize,
             mut tag_to_axis: impl FnMut(&O) -> Option<usize>,
         ) -> Self
     }
     ```
     - Pour chaque terme `term` dans `objectives` :
       - Si `term.weight.is_zero()`, pousse `None` (aucune contribution, n'active pas d'axe).
       - Sinon appelle `tag_to_axis(&term.tag)` ; si `Some(ax)` avec `ax < num_axes`, pousse `Some(ax)` et marque `active_axes[ax] = true` ; sinon (y compris hors bornes `ax >= num_axes`, sans `debug_assert!` afin que même les tests debug puissent valider le repli défensif), pousse proprement `None`.
     - Calcule `num_active_axes = active_axes.iter().filter(|&&a| a).count()`.
   - Accesseurs `#[inline]` : `num_axes(&self) -> usize`, `num_objectives(&self) -> usize`, `active_axes(&self) -> &[bool]`, `num_active_axes(&self) -> usize`, `is_axis_active(&self, axis: usize) -> bool`, `term_axes(&self) -> &[Option<usize>]`.
   - Méthode de commodité sur `CompiledEvaluator<B, C, O>` et `IrModel<B, E, C, O>` :
     - `CompiledEvaluator::compile_axis_map(&self, num_axes: usize, tag_to_axis: impl FnMut(&O) -> Option<usize>) -> ObjectiveAxisMap`
     - `IrModel::compile_axis_map(&self, num_axes: usize, tag_to_axis: impl FnMut(&O) -> Option<usize>) -> ObjectiveAxisMap`

3. **Évaluation mono-passe zéro-allocation sur `CompiledEvaluator`** (`generic/model-ir/src/eval.rs`) :
   - Factoriser un helper privé `fn eval_objectives_from_scratch(&self, base_values: &[i64], extra_values: &[i64], axis_map: Option<&ObjectiveAxisMap>, axis_out: &mut [f64]) -> f64` :
     - Si `axis_map.is_some()`, exécute `axis_out.fill(0.0)`.
     - Si `self.objectives.is_empty()`, retourne `0.0`.
     - Si `let Some(map) = axis_map` :
       ```rust
       let mut total = 0.0f64;
       for (term, &maybe_ax) in self.objectives.iter().zip(map.term_axes.iter()) {
           let val = self.eval_lin_expr(term.expr, base_values, extra_values);
           let contrib = Self::eval_objective_term(term.weight, val);
           total += contrib;
           if let Some(ax) = maybe_ax {
               axis_out[ax] += contrib;
           }
       }
       total
       ```
     - Sinon : même boucle sans écriture dans `axis_out`.
   - Exposer deux méthodes publiques :
     1. **`eval_objective_with_axes`** :
        ```rust
        pub fn eval_objective_with_axes(
            &self,
            base_values: &[i64],
            axis_map: &ObjectiveAxisMap,
            axis_out: &mut [f64],
            scratch: &mut EvalScratch,
        ) -> Result<f64, EvalError>
        ```
        Valide `base_values`, `axis_map.term_axes.len() == self.objectives.len()` (`AxisMapObjectiveMismatch`), `axis_out.len() == axis_map.num_axes()` (`WrongAxisCount`). Si `self.objectives.is_empty()`, remet `axis_out.fill(0.0)` et retourne `Ok(0.0)`. Sinon exécute `eval_extras_unchecked` puis `eval_objectives_from_scratch`.
     2. **`check_and_eval_objective_with_axes`** (point d'entrée chaud de `ir-solver` et `ir-coop`) :
        ```rust
        pub fn check_and_eval_objective_with_axes(
            &self,
            base_values: &[i64],
            axis_map: Option<&ObjectiveAxisMap>,
            axis_out: &mut [f64],
            scratch: &mut EvalScratch,
        ) -> Result<Option<f64>, EvalError>
        ```
        - Valide `base_values` et (si `Some(map)`) la cohérence `AxisMapObjectiveMismatch` / `WrongAxisCount`.
        - Si `self.constraints.is_empty() && self.objectives.is_empty()` : si `axis_map.is_some()`, `axis_out.fill(0.0)` ; retourne `Ok(Some(0.0))`.
        - Appelle **`self.eval_extras_unchecked(base_values, scratch)` UNE SEULE FOIS**.
        - Vérifie toutes les contraintes sur `&scratch.extra_values` avec court-circuit au premier échec (`return Ok(None)`).
        - Si faisable, appelle `eval_objectives_from_scratch` sur le même `&scratch.extra_values` et retourne `Ok(Some(total))`.
        - **Contrat documenté sur `axis_out`** : `axis_out` n'est renseigné (remis à zéro puis accumulé) **que** lorsque la méthode retourne `Ok(Some(_))` ; sur `Ok(None)` (infaisable) ou `Err(_)`, `axis_out` reste non modifié / non spécifié et ne doit pas être lu par l'appelant.
   - Réexporter `ObjectiveAxisMap` dans `generic/model-ir/src/lib.rs`.

4. **Tests & vérification (Étape 8.1)** :
   - Dans `generic/model-ir/src/eval_tests.rs` :
     - Concordance **bit-à-bit** entre `eval_objective`, `eval_objective_with_axes` et `check_and_eval_objective_with_axes` (faisable et infaisable), et accord à `< 1e-12` entre `axis_out` et `eval_objective_by_tag` agrégé par axe.
     - Termes de poids nul (`ObjectiveWeight::ZERO`) n'activant pas leur axe ; termes non mappés (`None`) ou d'indice hors bornes (`ax >= num_axes`) inclus dans `total` sans paniquer (même en debug) et sans corrompre `axis_out` ; axe inactif restant exactement `0.0`.
     - Réutilisation de `axis_out` sale (contenant des valeurs résiduelles ou `NaN`) correctement remis à `0.0` avant accumulation sur solution faisable (`Ok(Some(_))`), et non modifié sur solution infaisable (`Ok(None)`).
     - Validation des erreurs `WrongBaseVarCount`, `ValueOutOfBounds`, `WrongAxisCount`, `AxisMapObjectiveMismatch` (y compris sur modèle sans objectifs/contraintes).
   - Commandes :
     - `cargo test -p collomatique-model-ir --all-features`
     - `cargo clippy -p collomatique-model-ir --all-targets --all-features -- -D warnings`
     - `cargo check -p collomatique-model-ir --target wasm32-unknown-unknown --all-features`

---

### Étape 8.2 — Moteur d'archive de Pareto générique & contrats publics dans `generic/ir-solver`

**Objectif** : implémenter l'intégralité de la logique mathématique et des types publics de l'archive de Pareto générique (`0..K` axes) dans un module autonome et pur Rust `generic/ir-solver/src/pareto.rs`, sans encore toucher aux boucles de recherche, tout en vérifiant la compilation complète du workspace et la rétrocompatibilité `serde`.

#### Fichiers ajoutés / modifiés
- `generic/ir-solver/src/pareto.rs` *(nouveau)*
- `generic/ir-solver/src/types.rs`
- `generic/ir-solver/src/lib.rs`
- Mise à jour mécanique des littéraux `SolveOutcome { .. }` et `match IrSolverEvent` exhaustifs dans :
  - `generic/ir-solver/src/{search.rs, portfolio.rs, tests.rs}`
  - `colloscopes/constraints-colloscopes/src/ir_solve.rs` *(tests)*
  - `colloscopes/constraints-colloscopes/tests/{ir_solver_real.rs, ir_coop_real.rs}`
  - `colloscopes/python/src/solve.rs` *(1 ligne : `| IrSolverEvent::ParetoArchive(_)` dans le bras no-op ligne 502 — 0 changement d'API Python)*
  - `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` *(bras temporaire `IrSolverEvent::ParetoArchive(_) => {}` jusqu'à l'Étape 8.5)*

#### Spécification détaillée

1. **Constantes & types de configuration (`generic/ir-solver/src/pareto.rs` et `types.rs`)** :
   - Constantes publiques :
     - `pub const DEFAULT_PARETO_FRONT_SIZE: usize = 32;`
     - `pub const MAX_PARETO_FRONT_SIZE: usize = 128;`
     - `pub const DEFAULT_PARETO_CURATED_SOLUTIONS: usize = 8;`
     - `pub const MAX_PARETO_CURATED_SOLUTIONS: usize = 32;`
     - `pub const DEFAULT_PARETO_EMIT_INTERVAL_MS: u64 = 500;`
     - `pub const DEFAULT_PARETO_MAX_COMPROMISE_DEGRADATION_RATIO: f64 = 3.0;` *(soit jusqu'à 4× le meilleur score global pour les compromis intermédiaires ; jamais appliqué aux champions d'axes !)*
     - `pub(crate) const PARETO_EPS: f64 = 1e-6;`
     - `pub(crate) const MIN_CURATED_NORM_DIST: f64 = 0.05;` *(séparation RMS normalisée minimale de 5 % pour filtrer les quasi-doublons)*
   - `ParetoConfig` (avec `#[cfg_attr(feature = "serde", serde(default))]`) :
     ```rust
     #[derive(Debug, Clone, PartialEq)]
     #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
     #[cfg_attr(feature = "serde", serde(default))]
     pub struct ParetoConfig {
         pub enabled: bool,
         pub max_front_size: usize,
         pub max_curated_solutions: usize,
         pub emit_interval_ms: u64,
         pub max_compromise_degradation_ratio: Option<f64>,
     }
     ```
     - `Default` : `enabled: true`, `max_front_size: 32`, `max_curated_solutions: 8`, `emit_interval_ms: 500`, `max_compromise_degradation_ratio: Some(3.0)`.
     - `ParetoConfig::validate(&self) -> Result<(), SolveError>` :
       - `max_front_size` dans `2..=MAX_PARETO_FRONT_SIZE`,
       - `max_curated_solutions` dans `1..=MAX_PARETO_CURATED_SOLUTIONS`,
       - `max_compromise_degradation_ratio` si `Some(r)` : `r.is_finite() && r >= 0.0`.
   - `HeuristicConfig` : ajouter `#[cfg_attr(feature = "serde", serde(default))] pub pareto: ParetoConfig;` et appeler `self.pareto.validate()?;` dans `HeuristicConfig::validate()`.

2. **Plan d'axes & résultats publics (`generic/ir-solver/src/pareto.rs`)** :
   - `ParetoPlan` :
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq)]
     pub struct ParetoPlan {
         axis_map: ObjectiveAxisMap,
     }
     ```
     - Constructeurs : `ParetoPlan::new(axis_map: ObjectiveAxisMap) -> Self` et `ParetoPlan::from_model<B, E, C, O>(model: &IrModel<B, E, C, O>, num_axes: usize, tag_to_axis: impl FnMut(&O) -> Option<usize>) -> Self`.
     - Méthodes : `axis_map(&self) -> &ObjectiveAxisMap`, `num_axes(&self) -> usize`, `active_axes(&self) -> &[bool]`, `num_active_axes(&self) -> usize`, `is_meaningful(&self) -> bool` (`num_active_axes() >= 2`).
     - Helper `pub fn is_pareto_active(config: &HeuristicConfig, plan: Option<&ParetoPlan>) -> bool` :
       `config.pareto.enabled && !config.stop_on_first_solution && plan.is_some_and(ParetoPlan::is_meaningful)`.
   - `ParetoRole`, `ParetoSolution`, `ParetoArchive` :
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq)]
     #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
     pub enum ParetoRole {
         GlobalBest,
         AxisChampion { axes: Vec<usize> },
         Compromise,
     }

     #[derive(Debug, Clone, PartialEq)]
     #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
     pub struct ParetoSolution {
         pub id: u64,
         pub role: ParetoRole,
         pub base_values: Vec<i64>,
         pub objective: f64,
         pub axis_scores: Vec<f64>,
         pub found_at_ms: u64,
         #[cfg_attr(feature = "serde", serde(default))]
         pub source: IncumbentSource,
     }

     #[derive(Debug, Clone, Default, PartialEq)]
     #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
     #[cfg_attr(feature = "serde", serde(default))]
     pub struct ParetoArchive {
         pub revision: u64,
         pub front_size: usize,
         pub active_axes: Vec<bool>,
         pub solutions: Vec<ParetoSolution>,
     }
     ```
     - Méthodes utilitaires sur `ParetoArchive` : `is_empty()`, `len()`, `global_best() -> Option<&ParetoSolution>`.
   - Extension rétrocompatible de `SolveOutcome` et `IrSolverEvent` (`types.rs`) :
     - `SolveOutcome` : ajout de `#[cfg_attr(feature = "serde", serde(default))] pub pareto_archive: ParetoArchive`.
     - `IrSolverEvent` : ajout de la variante `ParetoArchive(ParetoArchive)`.

3. **Algorithme interne `ParetoFront` & `ParetoFilter` thread-local (`generic/ir-solver/src/pareto.rs`)** :
   - État interne de `ParetoFront` :
     - `active_axes: Vec<bool>`, `active_indices: Vec<usize>`, `num_axes: usize`, `config: ParetoConfig`.
     - `front: Vec<FrontEntry>` (capacité bornée `<= config.max_front_size`), `global_best: Option<FrontEntry>` (source de vérité unique et épinglée du Slot 0, strictement synchronisée avec `best_solution`).
     - `next_id: u64` (monotone dès `1`), `revision: u64`, tampon réutilisable `sanitized_buf: Vec<f64>` (0 allocation à l'insertion).
   - **Dominance $\varepsilon$-robuste (`PARETO_EPS = 1e-6`)** :
     - Uniquement sur `a ∈ active_indices`.
     - `weakly_dominates(u, v)` : $\forall a \in A,\; u_a \le v_a + \varepsilon$.
     - `strictly_dominates(u, v)` : `weakly_dominates(u, v)` et $\exists a \in A,\; u_a < v_a - \varepsilon$.
     - `same_profile(u, v)` : $\forall a \in A,\; |u_a - v_a| \le \varepsilon$.
   - **Métrique de distance RMS normalisée** :
     - Sur un ensemble d'axes actifs `active_indices` et leurs bornes `[min_a, max_a]`, soit $A_{\text{spread}} = \{a \in A \mid \max_a - \min_a > \varepsilon\}$ (avec `spread_axes_count = A_spread.len().max(1)`).
     - Pour chaque $a \in A_{\text{spread}}$, $\text{norm}(p)_a = (p_a - \min_a) / (\max_a - \min_a)$ (clampé dans $[0, 1]$ lorsque utilisé face à des points hors enveloppe en Stage 3).
     - $$d_{\text{norm}}(u, v) = \sqrt{\frac{1}{\max(|A_{\text{spread}}|, 1)} \sum_{a \in A_{\text{spread}}} (\text{norm}(u)_a - \text{norm}(v)_a)^2} \in [0, 1]$$
     - *Note* : diviser par `spread_axes_count.max(1)` (et **non** `active_indices.len()`) garantit qu'un axe actif constant sur le front courant ne réduit pas artificiellement toutes les distances sous `MIN_CURATED_NORM_DIST`.
   - **Insertion à politique explicite (`insert_global_best` vs `try_insert_candidate`, partageant `try_insert_inner(..., update_global_best: bool)`)** :
     - **`insert_global_best(&mut self, base_values, objective, axis_scores, found_at_ms, source) -> bool`** : appelé **uniquement** lorsqu'une solution devient le nouvel incumbent global faisant autorité (`state.best_solution` ou `engine.best_solution`), garantissant que `outcome.pareto_archive.solutions[0]` est toujours identique à `outcome.best_solution` (`base_values`, `objective`, `source`).
     - **`try_insert_candidate(&mut self, base_values, objective, axis_scores, found_at_ms, source) -> bool`** : appelé pour toute autre solution valide (non-incumbent LNS/constructif/HiGHS) ; ne **modifie jamais** `self.global_best` lorsque `self.global_best` existe déjà (en particulier ne diverge jamais de `state.best_solution` !).
     - **Déroulement strict en 3 passes séquentielles** (corrige toute non-transitivité liée à `PARETO_EPS` et maintient l'invariant strict de non-dominance par paires) :
       1. Validation & sanitisation (`-0.0 -> 0.0` dans `self.sanitized_buf`) ; rejet immédiat si `!objective.is_finite()`, `axis_scores.len() != self.num_axes`, ou axe actif non fini.
       2. Si `update_global_best` : alloue **un unique `shared_id = self.alloc_id()`**, met à jour `self.global_best = Some(FrontEntry { id: shared_id, ... })` et incrémente `self.revision` (le même `shared_id` sera réutilisé si le point entre aussi dans `self.front` !). Sinon, n'alloue `shared_id` que si le point est accepté en Passe 2 ou Passe 3.
       3. **Passe 1 — Rejet rapide zéro-clone** : si **au moins un** `e ∈ self.front` vérifie `strictly_dominates(e, cand)` → retourne immédiatement (`update_global_best`, soit `false` pour un non-incumbent — **zéro clone** de `base_values`).
       4. **Passe 2 — Remplacement `same_profile` avec élagage post-remplacement** : si **au moins un** `e ∈ self.front` vérifie `same_profile(e, cand)` :
          - Si `update_global_best || objective < e.objective - OBJECTIVE_IMPROVEMENT_EPS` : met à jour `e` en place (`e.base_values.copy_from_slice(base_values)` sans allocation, `e.axis_scores`, `e.objective`, `e.found_at_ms`, `e.source`, `e.id = shared_id`), puis **supprime de `self.front` toute autre entrée `other` (`idx != replaced_idx`) strictement dominée par le `e` mis à jour** (préserve la non-dominance par paires même sur chaînes $\varepsilon$), incrémente `self.revision`, retourne `true`.
          - Sinon → retourne `false` (**zéro clone**).
       5. **Passe 3 — Insertion** : `self.front.retain(|e| !strictly_dominates(cand, e))`, puis pousse la nouvelle `FrontEntry` (avec `shared_id`), incrémente `self.revision`.
       6. **Élagage borné (`while self.front.len() > self.config.max_front_size`) — terminaison garantie** :
          - Identifie l'ensemble **protégé** : l'entrée correspondant à `self.global_best` (par `id`, ou à défaut minimum `(objective, id)`), plus pour chaque `a ∈ active_indices` le champion minimisant `(axis_scores[a], objective, id)`.
          - Calcule `[min_a, max_a]` sur `self.front` et la distance RMS normalisée `nn_dist(i)` de chaque entrée `i` à son plus proche voisin dans `self.front`.
          - Choisit la victime parmi les entrées **non protégées** minimisant `nn_dist(i)` (départagée par pire `objective`, puis plus grand `id`).
          - **Repli anti-boucle infinie** : si **toutes** les entrées de `self.front` sont protégées (cas possible dès que `max_front_size < 1 + num_active_axes`, ex. `max_front_size = 2` avec 4 axes actifs), choisit la victime parmi les entrées protégées **à l'exclusion de l'entrée `GlobalBest`** (même critère : plus petit `nn_dist(i)`, puis pire `objective`, puis plus grand `id`), garantissant mathématiquement la terminaison et `self.front.len() <= self.config.max_front_size` !
   - **`ParetoFilter` thread-local léger (`generic/ir-solver/src/pareto.rs`)** :
     - Structure sans `base_values` utilisée par les workers heuristiques en mode portefeuille pour filtrer localement les non-incumbents sans toucher `hub.state` :
       ```rust
       pub(crate) struct ParetoFilter {
           active_indices: Vec<usize>,
           num_axes: usize,
           max_size: usize,
           entries: Vec<(Vec<f64>, f64)>, // (axis_scores, objective), <= max_front_size (~1,2 Ko en L1)
       }
       ```
     - `try_accept(&mut self, axis_scores: &[f64], objective: f64) -> bool` : applique les mêmes 3 passes légères (`strictly_dominates` / `same_profile` / insert + éviction bornée simple si plein) en ~80 ns, **0 verrou**, **0 clone de `base_values`**. Retourne `true` uniquement si le candidat est localement non dominé (les ~1–2 % qui passent interrogent ensuite `hub.record_pareto_candidate(...)`).
     - `observe(&mut self, axis_scores: &[f64], objective: f64)` : met à jour le filtre local lors des incumbents locaux pour maintenir un filtre serré.
   - **Sélection curée `build_curated_archive(&self) -> ParetoArchive`** :
     1. Si `self.global_best.is_none() && self.front.is_empty()` → retourne un `ParetoArchive` vide portant `revision`, `front_size: 0`, `active_axes`.
     2. **Slot 0 — `ParetoRole::GlobalBest` (épinglé, jamais ré-élu par scan brut)** :
        - Prend **directement** `self.global_best` (ou repli défensif sur `min (objective, id)` de `self.front` uniquement si `self.global_best` est `None` dans un test unitaire artificiel).
        - Pose `best_obj = p0.objective`, pousse `p0` en Slot 0 avec `ParetoRole::GlobalBest`.
        - Construit le pool des autres candidats depuis `self.front` en excluant toute entrée ayant `e.id == p0.id` ou `same_profile(e, p0)` (zéro doublon avec Slot 0 !).
     3. **Champions par axe actif — `ParetoRole::AxisChampion { axes }`** :
        - Calcule `[min_a, max_a]` sur `{p0} ∪ pool` pour la distance de déduplication champion (`0.02`).
        - Pour chaque `a ∈ active_indices` en ordre croissant : trouve `champ_a` dans `{p0} ∪ pool` minimisant `(axis_scores[a], objective, id)`.
        - Si `champ_a` est `p0` (`GlobalBest`) → ignoré (pas de doublon).
        - Si `champ_a` est déjà sélectionné en tant que champion d'un axe antérieur → ajoute `a` à son `axes`.
        - Sinon, si `champ_a.axis_scores[a] < p0.axis_scores[a] - PARETO_EPS` et `selected.len() < cap` et `min_dist_norm(champ_a, selected) > 0.02` → ajoute `champ_a` avec `AxisChampion { axes: vec![a] }`.
        - *Note métier critique* : les champions d'axes ne sont **pas** bloqués par `max_compromise_degradation_ratio`, car les poids entre familles diffèrent d'un facteur `10×` à `1000×` (`L1Anchor = 1000`, `BASE_WEIGHT = 100`, `InterrogationCost = 1`) : un champion légitime (ex. meilleures rotations en déplaçant quelques ancres L1) peut naturellement avoir un score scalaire `3×–8×` supérieur tout en étant exactement le profil recherché !
     4. **Compromis espacés — `ParetoRole::Compromise` (normalisation protégée contre la distorsion par nadir extrême)** :
        - Filtre les candidats non sélectionnés par la garde outlier : si `max_compromise_degradation_ratio == Some(r)` et `best_obj > 1e-6`, exige `cand.objective <= best_obj * (1.0 + r) + PARETO_EPS`.
        - **Bornes `[min_a, max_a]` anti-distorsion** : calcule `[min_a, max_a]` exclusivement sur **`{p0} ∪ eligible_compromises`** (et **non** sur des `AxisChampion` extrêmes dont une coordonnée aberrante comprimerait tous les compromis normaux dans `[0.0, 0.01]` !), puis **clampe** les coordonnées normalisées des champions déjà sélectionnés dans `[0.0, 1.0]` lors du calcul de `d_norm(cand, s)`.
        - Tant que `selected.len() < cap` : choisit le candidat éligible maximisant $\min_{s \in \text{selected}} d_{\text{norm}}(\text{cand}, s)$ (divisé par `spread_axes_count.max(1)`, départagé par plus petit `objective`, puis plus petit `id`). Arrête dès que `max_min_dist < MIN_CURATED_NORM_DIST` (`0.05`) afin de ne jamais remplir la liste avec des quasi-doublons.
     5. **Tri stable de présentation** : Slot 0 = `GlobalBest`, suivi des `AxisChampion` (ordre croissant de leur premier axe), suivi des `Compromise` triés par `(objective, id)` croissant.

4. **Tests & vérification (Étape 8.2)** :
   - Tests unitaires dans `generic/ir-solver/src/pareto.rs` :
     - Dominance stricte, faible, profils identiques (remplacement si meilleur scalaire + élagage post-remplacement sur chaîne non transitive $\varepsilon$, rejet sinon), valeurs non finies & `-0.0`.
     - Élagage borné : `max_front_size = 4` avec 20 points convexes ET **cas limite `max_front_size = 2` avec 4 axes actifs** (vérifie la terminaison via le repli protégé sans jamais évincer `GlobalBest`).
     - Invariant `GlobalBest` épinglé : vérifie que `insert_global_best` puis `try_insert_candidate` ne permet jamais à un non-incumbent de déloger Slot 0 ni de diverger sur l'`id` partagé.
     - Sélection curée (`max_curated_solutions = 8`) : déduplication avec `GlobalBest`, fusion multi-axes, axe actif constant (dénominateur `spread_axes_count.max(1)`), champion extrême ne comprimant pas les compromis normaux (clamping `[0, 1]`), filtrage quasi-doublons `< 0.05`, garde outlier appliquée uniquement aux compromis et désactivée si `best_obj <= 0.0` ou `None`, préservation des `id` stables.
     - `ParetoFilter` : rejet des dominés, acceptation des non-dominés et stabilité de capacité.
     - `is_pareto_active` (`false` si `<= 1` axe actif, `stop_on_first_solution == true`, `enabled == false`).
   - Tests `serde` dans `generic/ir-solver/src/types.rs` : round-trip complet de `ParetoConfig`, `ParetoRole`, `ParetoSolution`, `ParetoArchive`, `IrSolverEvent::ParetoArchive`, `SolveOutcome`, et désérialisation rétrocompatible de JSON legacy sans `pareto` ni `pareto_archive`.
   - Commandes :
     - `cargo test -p collomatique-ir-solver --all-features`
     - `cargo check --workspace --all-targets`
     - `cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`

---

### Étape 8.3 — Capture passive dans `SearchEngine`, `SharedEliteHub` / `CooperativeHub` & HiGHS (`ir-coop`)

**Objectif** : brancher la capture passive sur **toutes** les solutions valides produites (recherche constructive, réparations LNS/Large Ruin, et incumbents validés par HiGHS) via une évaluation DAG mono-passe, avec émission bridée (~2 Hz max), zéro contention en boucle chaude et respect strict de la hiérarchie de verrous.

#### Fichiers modifiés
- `generic/ir-solver/src/search.rs`
- `generic/ir-solver/src/portfolio.rs`
- `generic/ir-solver/src/lib.rs`
- `generic/ir-coop/src/exact_common.rs`
- `generic/ir-coop/src/highs_worker.rs`
- `generic/ir-coop/src/lib.rs`

#### Spécification détaillée

1. **Évaluation mono-passe & capture dans `SearchEngine` (`generic/ir-solver/src/search.rs`)** :
   - Ajouter à `SearchEngine<'a, B, E, C, O>` :
     - `pareto_plan: Option<&'a ParetoPlan>`
     - `axis_scratch: Vec<f64>` (alloué une seule fois à la taille `num_axes` si `is_pareto_active(config, pareto_plan)`, sinon `Vec::new()`)
     - `local_pareto: Option<ParetoFront>` (alloué **uniquement** en mode mono-thread quand `is_pareto_active`)
     - `local_pareto_filter: Option<ParetoFilter>` (alloué **uniquement** en mode portefeuille quand `is_pareto_active`, ~1,2 Ko en L1 pour filtrer ~98–99 % des non-incumbents dominés avant tout verrou `hub.state` !)
     - `last_pareto_emit_ms: Option<u64>`, `last_emitted_pareto_rev: u64`, `pareto_ever_emitted: bool`.
   - **Remplacer les deux sites d'évaluation complète** (`search.rs:591-620` constructif et `search.rs:1277-1303` LNS/Large Ruin) par un unique appel à :
     ```rust
     let active_axis_map = self.active_pareto_axis_map();
     let eval_res = self.evaluator.check_and_eval_objective_with_axes(
         &values,
         active_axis_map,
         &mut self.axis_scratch,
         &mut self.eval_scratch,
     )?;
     ```
     - Si `None` → même chemin défensif d'infaisabilité qu'aujourd'hui (`axis_scratch` non lu).
     - Si `Some(obj)` →
       - **En mode portefeuille** :
         - Si la solution passe par `record_incumbent` (`is_strictly_better_local` ou `always_share_in_portfolio`), transmet `axis_scores: active_axis_map.map(|_| self.axis_scratch.as_slice())` directement à `port.publish_incumbent(...)` (mise à jour **atomique** de `state.best_solution` + `pareto_front` sous le même verrou `state`) et observe `(axis_scratch, obj)` dans `local_pareto_filter`.
         - Pour toutes les autres solutions valides (non-incumbents LNS latéraux / Large Ruin / améliorations locales non globales) : vérifie d'abord `local_pareto_filter.try_accept(&self.axis_scratch, obj)` (**0 verrou**, ~80 ns) ; **uniquement si accepté localement**, appelle `port.record_pareto_candidate(&values, obj, &self.axis_scratch, elapsed_ms)` (verrou `state` seul, zéro `emitter`, ne touche jamais `global_best`).
       - **En mode mono-thread (`wasm32` inclus)** :
         - Si `is_strictly_better_local` → `local_pareto.insert_global_best(&values, obj, &self.axis_scratch, elapsed_ms, source)` ;
         - Sinon → `local_pareto.try_insert_candidate(&values, obj, &self.axis_scratch, elapsed_ms, source)`.
   - **Émission bridée mono-thread & préservation de l'ordre de fin de flux** :
     - Garder `maybe_emit_local_pareto(&mut self, force: bool, on_event: &mut F)` **strictement séparé** de `emit_snapshot` (ne jamais l'appeler *depuis l'intérieur* de `emit_snapshot` !) :
       - Pendant la recherche : l'appeler juste après les appels périodiques à `emit_snapshot` (boucles constructive et LNS) et en fin de `record_incumbent` (mono-thread).
       - Respecte `config.pareto.emit_interval_ms` (500 ms par défaut) quand `!force`, et n'émet `IrSolverEvent::ParetoArchive(archive)` que si `rev != self.last_emitted_pareto_rev` et (`archive.solutions.len() >= 2` ou `self.pareto_ever_emitted`).
     - Dans `SearchEngine::finish()` (mono-thread) :
       1. Calcule `let final_archive = self.local_pareto.as_ref().map(ParetoFront::build_curated_archive).unwrap_or_default();` **une seule fois**.
       2. Si `final_archive.revision != self.last_emitted_pareto_rev && (final_archive.solutions.len() >= 2 || self.pareto_ever_emitted)` → émet `IrSolverEvent::ParetoArchive(final_archive.clone())` **strictement avant** `self.emit_snapshot(on_event)` !
       3. Appelle `self.emit_snapshot(on_event)` puis émet `IrSolverEvent::Finished(outcome)` portant `pareto_archive: final_archive` — préservant l'invariant `events[events.len() - 2] == Snapshot` (`generic/ir-solver/src/tests.rs:52`) et `events.last() == Finished` !
   - **Nouvelles façades compagnes rétrocompatibles sur `HeuristicSolver`** (`search.rs`) :
     - `solve_with_pareto_events(model, plan, pareto_plan: Option<&ParetoPlan>, config, cancel, on_event)` (et `solve_with_events` délègue avec `None`).
     - `solve_portfolio_with_pareto_events(model, plan, pareto_plan: Option<&ParetoPlan>, config, cancel, on_event)` (et `solve_portfolio_with_events` délègue avec `None`).

2. **Capture partagée, zéro auto-deadlock & émission bridée dans `SharedEliteHub` / `CooperativeHub` (`generic/ir-solver/src/portfolio.rs`)** :
   - Dans `EventEmitter<'a>` : ajouter `last_pareto_emit_ms: Option<u64>`, `last_emitted_pareto_rev: u64`, `pareto_ever_emitted: bool`.
   - Dans `HubState` : ajouter `pareto_front: Option<ParetoFront>` (initialisé uniquement quand `is_pareto_active(config, pareto_plan)`).
   - Dans `SharedEliteHub<'a>` : ajouter `pareto_dirty: AtomicBool`, `pareto_emit_interval_ms: u64`, `pareto_axis_map: Option<&'a ObjectiveAxisMap>` (emprunté en lecture seule sur le scope, zéro clone par thread !).
   - **Invariant anti-course sur `pareto_dirty`** : **TOUTES** les écritures `self.pareto_dirty.store(true, Ordering::Release)` **et** `self.pareto_dirty.store(false, Ordering::Release)` sont exécutées **strictement à l'intérieur du verrou `state`** (aucune fenêtre de perte de mise à jour entre un worker qui insère et le thread émetteur qui réinitialise le drapeau !).
   - **Zéro auto-deadlock `std::sync::Mutex` (`emitter` non réentrant)** :
     - `publish_incumbent`, `relay_snapshot`, `submit_external_incumbent_with_axes` et `update_dual_bound` (`heuristic_workers == 0`) détiennent déjà `let Ok(mut emitter) = self.emitter.lock()` jusqu'à leur retour. Ils ne doivent **jamais** appeler une méthode qui ré-acquiert `self.emitter.lock()` !
     - Définir la primitive interne prenant `&mut EventEmitter<'a>` déjà verrouillé :
       ```rust
       fn maybe_emit_pareto_archive_locked(&self, emitter: &mut EventEmitter<'a>, force: bool) {
           if !force && !self.pareto_dirty.load(Ordering::Acquire) {
               return;
           }
           let now_ms = self.start_clock.elapsed_ms();
           if !force
               && emitter.last_pareto_emit_ms.is_some_and(|prev| {
                   now_ms.saturating_sub(prev) < self.pareto_emit_interval_ms
               })
           {
               return;
           }
           let maybe_archive = {
               let state = self.lock_state();
               self.pareto_dirty.store(false, Ordering::Release);
               state.pareto_front.as_ref().and_then(|front| {
                   let rev = front.revision();
                   if rev != emitter.last_emitted_pareto_rev {
                       Some((rev, front.build_curated_archive()))
                   } else {
                       None
                   }
               })
           };
           // `state` est relâché strictement AVANT `(emitter.on_event)(...)`.
           if let Some((rev, archive)) = maybe_archive
               && (archive.solutions.len() >= 2 || emitter.pareto_ever_emitted)
           {
               emitter.last_pareto_emit_ms = Some(now_ms);
               emitter.last_emitted_pareto_rev = rev;
               emitter.pareto_ever_emitted = true;
               (emitter.on_event)(IrSolverEvent::ParetoArchive(archive));
           }
       }
       ```
     - Appeler `self.maybe_emit_pareto_archive_locked(&mut emitter, false)` en fin de :
       - `relay_snapshot`,
       - `publish_incumbent`,
       - `submit_external_incumbent_with_axes`,
       - **et** `update_dual_bound` lorsque `self.inner.heuristic_workers == 0` (afin qu'en mode `ExactOnly`, un `ParetoArchive` bridé soit bien vidangé sur les ticks de borne duale même si HiGHS n'émet plus d'incumbent pendant plusieurs secondes !).
   - **Mise à jour atomique de `GlobalBest` + `ParetoFront` dans `publish_incumbent` et `submit_external_incumbent_with_axes`** :
     - Étendre `PortfolioHub::publish_incumbent` pour accepter `axis_scores: Option<&[f64]>`.
     - Dans le même bloc `let mut state = self.lock_state();` :
       - Si `is_global_better == true` et `let (Some(front), Some(axes)) = (&mut state.pareto_front, axis_scores)` : appeler `front.insert_global_best(values, obj, axes, elapsed_ms, source)` et `self.pareto_dirty.store(true, Ordering::Release)` !
       - Si `!is_global_better` et `let (Some(front), Some(axes)) = (&mut state.pareto_front, axis_scores)` : appeler `if front.try_insert_candidate(values, obj, axes, elapsed_ms, source) { self.pareto_dirty.store(true, Ordering::Release); }`.
     - Sur `PortfolioHub`, ajouter `fn record_pareto_candidate(&self, worker_id: usize, values: &[i64], obj: f64, axis_scores: &[f64], found_at_ms: u64)` (appelé pour les non-incumbents ayant passé `ParetoFilter`) : acquiert **strictement `state` seul** (zéro `emitter`), appelle `front.try_insert_candidate(...)` (ne modifie jamais `global_best`), et met `self.pareto_dirty.store(true, Ordering::Release)` sous `state` si accepté.
   - **Chemins de repli mono-moteur & `SharedEliteHub::finalize` (calcul curé unique)** :
     - Transmettre `pareto_plan` dans les deux chemins de repli mono-thread anticipés (`portfolio.rs:1094` dans `run_portfolio` et `portfolio.rs:1282` dans `run_cooperative_portfolio`, utilisés quand `root_infeasible`, `total_free_vars == 0` ou `cancel.is_cancelled()`).
     - Dans `SharedEliteHub::finalize` :
       1. `self.emit_latest_incumbent_if_newer();`
       2. Sous `state`, calcule **une seule fois** `let final_pareto = state.pareto_front.as_ref().map(ParetoFront::build_curated_archive).unwrap_or_default();` ainsi que `final_snaps` et `final_outcome` (portant `pareto_archive: final_pareto.clone()`).
       3. Relâche `state`, puis sous `self.emitter.lock()` :
          - Si `final_pareto.revision != emitter.last_emitted_pareto_rev && (final_pareto.solutions.len() >= 2 || emitter.pareto_ever_emitted)` → émet `IrSolverEvent::ParetoArchive(final_pareto)` **strictement avant** les snapshots finaux ;
          - Émet chaque `snap` de `final_snaps` (leader en dernier) ;
          - Émet `IrSolverEvent::Finished(final_outcome.clone())` en tout dernier !
   - Sur `CooperativeHub<'a>` :
     - `pub fn pareto_axis_map(&self) -> Option<&ObjectiveAxisMap>`
     - `pub fn submit_external_incumbent_with_axes(&self, base_values: &[i64], objective: f64, axis_scores: Option<&[f64]>) -> bool` : applique la même logique atomique `insert_global_best` / `try_insert_candidate` sous `state`, puis `maybe_emit_pareto_archive_locked(&mut emitter, false)` après relâchement de `state` et émission d'`Incumbent`/`Snapshot`.
     - `submit_external_incumbent(&self, base_values, objective)` reste inchangée et délègue avec `None`.
   - Ajouter `pub fn run_cooperative_portfolio_with_pareto(...)` (réexportée dans `generic/ir-solver/src/lib.rs`) ; `run_cooperative_portfolio` délègue avec `None`.

3. **Branchement HiGHS & `HeuristicOnly` dans `generic/ir-coop`** (`exact_common.rs`, `highs_worker.rs`, `lib.rs`) :
   - Dans `PreparedExactProblem` (`exact_common.rs`) : ajouter `pub(crate) axis_scratch: Vec<f64>` initialisé une fois dans `prepare_exact_problem` à `vec![0.0; hub.pareto_axis_map().map_or(0, ObjectiveAxisMap::num_axes)]`, et déstructuré (`mut axis_scratch`) dans `highs_worker.rs:305`.
   - Dans `exact_common.rs` : passer `axis_scratch: &mut [f64]` à `try_accept_exact_solution` (`exact_common.rs:536-569`) et le relayer depuis ses **deux** sites d'appel : **`apply_exact_progress`** (`exact_common.rs:635`) **et `finalize_exact_result`** (`exact_common.rs:721`) !
   - Dans `try_accept_exact_solution` : remplacer les deux appels `is_feasible` + `eval_objective` par un **unique** appel `evaluator.check_and_eval_objective_with_axes(&base_values, hub.pareto_axis_map(), axis_scratch, scratch)` → appelle `hub.submit_external_incumbent_with_axes(&base_values, exact_obj, hub.pareto_axis_map().map(|_| &*axis_scratch))` !
   - Dans `generic/ir-coop/src/lib.rs` : ajouter `pub fn solve_ir_cooperative_with_pareto_telemetry(..., pareto_plan: Option<&ParetoPlan>, ...)` en transmettant `pareto_plan` dans **les deux branches** :
     - chemin rapide `!slots.run_exact` (`HeuristicOnly`, `lib.rs:65`) → `HeuristicSolver::solve_portfolio_with_pareto_events(..., pareto_plan, ...)` ;
     - chemin coopératif (`HybridCooperative` / `ExactOnly`) → `run_cooperative_portfolio_with_pareto(..., pareto_plan, ...)`.
     - `solve_ir_cooperative_with_telemetry` délègue avec `None`.

4. **Tests & vérification (Étape 8.3)** :
   - `generic/ir-solver` (modèle synthétique bi-critère conflictuel où minimiser l'axe 0 pénalise l'axe 1 et réciproquement) :
     - Mono-thread (`solve_with_pareto_events`) : vérifie `outcome.pareto_archive.len() >= 2`, faisabilité exacte de chaque `ParetoSolution`, égalité stricte `outcome.pareto_archive.solutions[0].base_values == outcome.best_solution.base_values`, ordre strict (`ParetoArchive` avant `Snapshot` final avant `Finished`, et `events[events.len() - 2]` toujours `Snapshot`), et inactivité complète (`0` `ParetoArchive` + archive vide) en `stop_on_first_solution: true` ou avec `<= 1` axe actif.
     - Multi-thread (`solve_portfolio_with_pareto_events`, `workers = 3`) : capture depuis plusieurs workers avec `ParetoFilter`, respect du bridage `emit_interval_ms`, aucune course ni deadlock (y compris sous rafale d'incumbents + snapshots).
   - `generic/ir-coop` (`highs_coop.rs` ou test unitaire `lib.rs`) :
     - Modèle bi-critère en `HeuristicOnly`, `HybridCooperative` et `ExactOnly` : vérifie qu'un incumbent HiGHS (`IncumbentSource::ExternalExact`) alimente le front de Pareto (y compris s'il améliore un axe sans battre le scalaire global), que `ExactOnly` émet des `ParetoArchive` bridés via `update_dual_bound` / `finalize`, que `Finished` reste strictement dernier, et que `solve_ir_cooperative_with_telemetry` sans plan garde 0 overhead.
   - Commandes :
     - `cargo test -p collomatique-ir-solver --all-features`
     - `cargo test -p collomatique-ir-coop --all-features`
     - `cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`

---

### Étape 8.4 — 4 macro-axes métier, auto-étiquetage français & branchement domaine (`colloscopes/constraints-colloscopes`)

**Objectif** : définir les 4 macro-axes métier de Collomatique, le constructeur de `ParetoPlan`, l'auto-étiquetage français déterministe des profils, et activer la capture passive automatiquement dans les façades `solve_configured_ir*`.

#### Fichiers ajoutés / modifiés
- `colloscopes/constraints-colloscopes/src/pareto.rs` *(nouveau)*
- `colloscopes/constraints-colloscopes/src/ir_solve.rs`
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`

#### Spécification détaillée

1. **Nouveau module `colloscopes/constraints-colloscopes/src/pareto.rs`** (100 % pur Rust / `wasm32`) :
   - **`ColloscopeParetoAxis`** (`Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord`, `#[repr(usize)]`) :
     - `ProximityContinuity = 0` (`L1Anchor`, `CrossPeriod`)
     - `Rotations = 1` (`TeacherRotation`, `SlotRotation`)
     - `ComfortCosts = 2` (`Incompat`, `Limits`, `AvoidTwiceInARow`, `InterrogationCost`)
     - `Pairings = 3` (`SubjectPairing`, `SlotPairing`)
   - Méthodes `const fn` : `ALL`, `COUNT = 4`, `from_tag(ConfiguredObjectiveTag) -> Self` (match **exhaustif sans wildcard** pour que le compilateur force la mise à jour si un nouveau tag est ajouté plus tard !), `index(self) -> usize`, `from_index(usize) -> Option<Self>`, `label(self) -> &'static str`, `short_label(self) -> &'static str`, `champion_label(self) -> &'static str`.
   - **`pub fn build_colloscope_pareto_plan(ir: &ConfiguredIrModel) -> ParetoPlan`** :
     - Appelle `ParetoPlan::from_model(ir, ColloscopeParetoAxis::COUNT, |tag| Some(ColloscopeParetoAxis::from_tag(*tag).index()))`.
   - **Auto-étiquetage français déterministe `pub fn label_pareto_archive(archive: &ParetoArchive) -> Vec<String>`** :
     - Pour chaque solution `sol` de `archive.solutions` :
       1. `ParetoRole::GlobalBest` : `"Meilleure globale"` si `archive.solutions.len() > 1`, sinon `"Meilleure solution"`.
       2. `ParetoRole::AxisChampion { axes }` :
          - `axes.len() == 1` → `ColloscopeParetoAxis::from_index(axes[0]).champion_label()` (`"Meilleure proximité"`, `"Meilleures rotations"`, `"Meilleur confort"`, `"Meilleurs appariements"`).
          - `axes.len() == 2` → `format!("Priorité {} / {}", a0.short_label(), a1.short_label())`.
          - `axes.len() >= 3` → `"Profil multi-critères"`.
       3. `ParetoRole::Compromise` :
          - Calcule les coordonnées normalisées `norm[a] ∈ [0.0, 1.0]` sur les axes actifs présentant un étalement (`max_a - min_a > 1e-6`) parmi `archive.solutions`.
          - Trie ces axes par `norm[a]` croissant (les meilleurs axes relatifs du compromis en premier, départagés par amélioration relative vs `GlobalBest` puis indice d'axe) :
            - Si tous les axes étalés sont équilibrés (`max_norm - min_norm <= 0.25 && max_norm <= 0.55`) → `"Équilibrée"`.
            - Sinon si le premier axe se détache nettement (`norm[best1] <= 0.35 && (len < 2 || norm[best2] - norm[best1] >= 0.25)`) → `format!("Orientée {}", best1.short_label())` (ex. `"Orientée proximité"`, `"Orientée rotations"`).
            - Sinon (`len >= 2`) → `format!("Compromis {} / {}", best1.short_label(), best2.short_label())` (ex. `"Compromis proximité / rotations"`).
            - Repli défensif → `"Compromis"`.
     - **Passe de désambiguïsation déterministe** : si un même libellé apparaît `>= 2` fois (ex. deux compromis distincts sur le même couple d'axes), suffixe la 2e, 3e… occurrence avec `" (2)"`, `" (3)"` afin que chaque entrée soit immédiatement distinguable.
   - Helper de résumé court d'écarts par macro-axe pour l'UI :
     `pub fn format_pareto_axis_highlights(sol: &ParetoSolution, global_best: &ParetoSolution, active_axes: &[bool], max_axes: usize) -> Vec<(ColloscopeParetoAxis, f64)>` : renvoie les `max_axes` macro-axes (triés par gain d'abord — `delta < -1e-6` le plus fort — puis par amplitude) les plus significativement différents de `global_best`.

2. **Branchement automatique dans `colloscopes/constraints-colloscopes/src/ir_solve.rs` & `lib.rs`** :
   - Dans **toutes** les façades `solve_configured_ir*` :
     - `solve_configured_ir_with_events` (`ir_solve.rs:265`) et `solve_configured_ir` (`ir_solve.rs:280`) → délèguent via `HeuristicSolver::solve_with_pareto_events(..., Some(&pareto_plan), ...)` ;
     - `solve_configured_ir_portfolio_with_events` (`ir_solve.rs:297`) et `solve_configured_ir_portfolio` (`ir_solve.rs:313`) → délèguent via `HeuristicSolver::solve_portfolio_with_pareto_events(..., Some(&pareto_plan), ...)` ;
     - `solve_configured_ir_cooperative_with_telemetry` (`ir_solve.rs:331`), `solve_configured_ir_cooperative_with_events` (`ir_solve.rs:354`) et `solve_configured_ir_cooperative` (`ir_solve.rs:371`) → délèguent toutes via `solve_ir_cooperative_with_pareto_telemetry(..., Some(&pareto_plan), ...)` (aucune façade ne doit contourner le `ParetoPlan` en appelant les anciennes fonctions `solve_ir_cooperative*` à `None`).
     - Coût de `build_colloscope_pareto_plan(ir)` : un parcours linéaire de `ir.objectives()`, `< 50 µs` sur Hogwarts ; dès que `config.stop_on_first_solution == true`, `!config.pareto.enabled`, ou `pareto_plan.num_active_axes() < 2`, le solveur désactive automatiquement la capture (coût zéro).
   - Réexporter dans `colloscopes/constraints-colloscopes/src/lib.rs` :
     - `ColloscopeParetoAxis`, `build_colloscope_pareto_plan`, `format_pareto_axis_highlights`, `label_pareto_archive` ;
     - ainsi que `ParetoArchive`, `ParetoConfig`, `ParetoPlan`, `ParetoRole`, `ParetoSolution` depuis `collomatique_ir_solver`.

3. **Tests & vérification (Étape 8.4)** :
   - Tests unitaires dans `colloscopes/constraints-colloscopes/src/pareto.rs` :
     - Partition exhaustive des 10 `ConfiguredObjectiveTag` sur les 4 `ColloscopeParetoAxis` (bijection d'indice `0..4`, zéro oubli).
     - `build_colloscope_pareto_plan` sur modèle vide, mono-axe et Hogwarts (vérifie `num_active_axes() >= 2`).
     - `label_pareto_archive` sur tous les rôles (`GlobalBest`, champion simple, double champion, compromis équilibré, orienté, binaire, et désambiguïsation `" (2)"`).
   - Tests d'intégration réels dans `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` :
     - Nouveau test `highs_pareto_archive_captures_valid_tradeoffs_and_respects_inactivity` :
       - Sur `soft_4w_2s` (et/ou `hogwarts_fixed` avec budget court ~2–3 s en mode hybride continu) : vérifie que `outcome.pareto_archive` est non vide, que **chaque** `ParetoSolution` décode en `Colloscope` valide (`decode_ir_solution` + `0` violation dure via `ConfiguredColloscopeEvaluator::check`), que son `objective` et ses `axis_scores` concordent avec `CompiledEvaluator::eval_objective_by_tag`, qu'aucune paire n'est strictement dominée sur les axes actifs, et que le slot 0 correspond exactement à `outcome.best_solution`.
       - Sur `tight_coupled_33s` (0 objectif → `0` axe actif) et sur `FirstSolution` (`stop_on_first_solution: true`) : vérifie `0` événement `ParetoArchive` et `outcome.pareto_archive.is_empty()`.
   - Commandes :
     - `cargo test -p collomatique-constraints-colloscopes`
     - `cargo check -p collomatique-constraints-colloscopes --lib --target wasm32-unknown-unknown`

---

### Étape 8.5 — Intégration Tableau de bord GTK4 (`colloscopes/gtk4/src/editor/ir_solver/*`)

**Objectif** : exposer l'archive multi-critères dans le tableau de bord GTK4 de façon sobre, fluide et strictement conforme à `AGENTS.md` : carte **« Solutions retenues (N) »** sous `ConvergenceChart` dans la colonne droite (masquée dès que `<= 1` candidate), préservation de la sélection lors des rafraîchissements en direct, deltas par famille dans `ScoreBreakdown`, mise à jour de la grande miniature et ciblage explicite du bouton **Importer**.

#### Fichiers ajoutés / modifiés
- `colloscopes/gtk4/src/editor/ir_solver/candidates.rs`
- `colloscopes/gtk4/src/editor/ir_solver/score_breakdown.rs`
- `colloscopes/gtk4/src/editor/ir_solver/pareto_list.rs` *(nouveau — helpers de mise en forme purs + widget carte `ParetoCandidatesCard`)*
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`
- `colloscopes/gtk4/src/editor/ir_solver/worker_views.rs` *(CSS léger pour les lignes sélectionnées de la liste)*
- `colloscopes/gtk4/src/editor/ir_solver/mod.rs`

#### Spécification détaillée

1. **Deltas par famille dans `score_breakdown.rs`** (100 % testable headless) :
   - Ajouter `DeltaDirection::{Better, Worse, Equal}` et `ScoreBreakdownDelta { pub delta: f64, pub direction: DeltaDirection }`.
   - Ajouter `ScoreBreakdown::score_for_tag(&self, tag: ConfiguredObjectiveTag) -> f64` et `ScoreBreakdown::delta_for_tag(&self, tag: ConfiguredObjectiveTag, reference: &ScoreBreakdown) -> ScoreBreakdownDelta`.
   - Ajouter `pub fn format_score_delta(delta: ScoreBreakdownDelta) -> Option<String>` :
     - `Equal` (`|delta| <= 1e-9`) → `None` (ne surcharge pas les lignes inchangées) ;
     - `Better` (`delta < -1e-9`) → `Some(format!("−{}", format_objective(Some(delta.delta.abs()))))` (classe CSS `"success"`) ;
     - `Worse` (`delta > 1e-9`) → `Some(format!("+{}", format_objective(Some(delta.delta.abs()))))` (classe CSS `"warning"`).

2. **Préservation stable de la sélection dans `candidates.rs`** (100 % testable headless) :
   - Enrichir `CandidateSolution` avec :
     - `pub pareto_id: Option<u64>`
     - `pub role: ParetoRole`
     - `pub axis_scores: Vec<f64>`
   - Introduire `PreparedCandidate` (payload déjà décodé hors thread UI par `run_worker` : `pareto_id`, `role`, `label`, `solution`, `colloscope`, `breakdown`, `axis_scores`, `found_at_ms`, `origin`).
   - Enrichir `CandidateStore` :
     - Champ `following_global_best: bool` (`true` par défaut ; mis à `true` sur `select(0)`, `false` sur `select(i > 0)`).
     - `global_best(&self) -> Option<&CandidateSolution>` → `self.candidates.first()`.
     - `is_inspecting_alternative(&self) -> bool` → `self.selected_index > 0 && self.selected_index < self.candidates.len()`.
     - `front_size(&self) -> usize` et `active_axes(&self) -> &[bool]`.
     - **`replace_from_pareto(&mut self, incoming: Vec<PreparedCandidate>, front_size: usize, active_axes: Vec<bool>) -> bool`** (renvoie `true` si la candidate sélectionnée / son colloscope a changé) :
       - No-op si `incoming.is_empty()` (n'efface jamais un incumbent déjà affiché).
       - Politique stricte de **préservation de sélection** en 6 niveaux :
         1. Si `self.following_global_best` → `selected_index = 0` (suit naturellement les améliorations de `Meilleure globale`).
         2. Sinon recherche d'abord l'exact `pareto_id` précédent dans `incoming` (`O(8)`).
         3. Sinon recherche l'exact `base_values` précédent dans `incoming`.
         4. Sinon si le rôle précédent était `ParetoRole::AxisChampion { axes }`, recherche un `AxisChampion` partageant au moins un axe (préférence à l'égalité exacte d'`axes`) : si `"Meilleures rotations"` est supplantée par une encore meilleure `"Meilleures rotations"`, la vue suit sans sauter à `GlobalBest` !
         5. Sinon recherche le plus proche voisin en distance RMS normalisée sur `axis_scores` parmi les indices `1..incoming.len()`.
         6. Repli sur `0` (et `following_global_best = true`) si la liste n'a plus qu'une entrée.
     - Dans `upsert_global_best(...)` :
       - Calcule **immédiatement** les 4 `axis_scores` du Slot `0` directement depuis `breakdown.items` via `ColloscopeParetoAxis::from_tag(item.tag).index()` (~20 ns, zéro clignotement d'écarts/highlights lorsque `WorkerMsg::Incumbent` arrive entre deux snapshots `ParetoArchive` bridés !).
       - Met à jour le slot `0` sans perturber `selected_index` quand `selected_index > 0`, et ajuste son libellé (`"Meilleure globale"` si `len > 1`, `"Meilleure solution"` sinon).

3. **Décodage & cache par `ParetoSolution::id` dans `run_worker` (`dialog.rs`)** :
   - Ajouter à `WorkerMsg` :
     - `ParetoArchive { candidates: Vec<PreparedCandidate>, front_size: usize, active_axes: Vec<bool> }`
     - Étendre `WorkerMsg::Finished` avec `final_pareto: Option<(Vec<PreparedCandidate>, usize, Vec<bool>)>` (garantissant par `blocking_send` que l'archive exacte de fin de résolution atteint toujours l'UI même si un `try_send` intermédiaire a été ignoré sous charge).
   - Dans `run_worker`, maintenir un cache local `pareto_decode_cache: HashMap<u64, Arc<(Colloscope, ScoreBreakdown)>>` borné aux IDs présents dans la dernière archive :
     - Lors d'un `IrSolverEvent::ParetoArchive(archive)` (ou sur `outcome.pareto_archive` dans `Finished`) :
       - Calcule `labels = label_pareto_archive(&archive)`.
       - Pour chaque `sol`, réutilise l'entrée cachée si `sol.id` est déjà connu (**0 ms** de décodage et **0 ms** d'`eval_objective_by_tag` !), sinon appelle `decode_ir_solution` + `compute_score_breakdown` et met en cache.
       - Élague `pareto_decode_cache` aux IDs de la nouvelle archive (`len <= 8`).
       - Envoie `WorkerMsg::ParetoArchive { .. }` par `try_send` (zéro blocage des fils solveur), et embarque l'archive finale préparée dans `WorkerMsg::Finished` (envoyé par `blocking_send`).

4. **Widget carte « Solutions retenues (N) » (`pareto_list.rs`) & placement dans `dialog.rs`** :
   - Nouveau module `colloscopes/gtk4/src/editor/ir_solver/pareto_list.rs` :
     - Helpers de formatage 100 % testables headless :
       - `format_pareto_card_title(curated_len: usize) -> String` → `format!("Solutions retenues ({curated_len})")`
       - `format_pareto_front_caption(curated_len: usize, front_size: usize) -> Option<String>` → `Some(format!("{front_size} non-dominées"))` si `front_size > curated_len`
       - `format_candidate_row_summary(cand, global_best, active_axes, is_optimal) -> CandidateRowSummary { title, score_text, delta_text, subtitle }` :
         - Pour Slot 0 (`GlobalBest`) : `delta_text = None`, `subtitle = "Référence globale · {origin}"` (ou `"Optimale prouvée · {origin}"` si optimal).
         - Pour une alternative : calcule `diff = cand.objective() - global_best.objective()` avec garde de signe stricte (`None` si `!diff.is_finite() || diff.abs() <= 1e-9`, `Some("+{abs}")` si `diff > 1e-9`, `Some("−{abs}")` si `diff < -1e-9` — ne jamais produire `"+-0,0"` !), et `subtitle` met en avant jusqu'à 2 macro-axes clés issus de `format_pareto_axis_highlights` (ex. `"Rotations −2 800,0 · Proximité +4 000,0 · Heuristique 2"`).
     - Struct `ParetoCandidatesCard` encapsulant :
       - `root: gtk::Box` (`add_css_class("card")`, `vexpand: false`)
       - En-tête compact (`title_label` + `front_caption_label`)
       - `gtk::ScrolledWindow` (`PolicyType::Never`, `PolicyType::Automatic`, `propagate_natural_height: true`, `min_content_height: 110`, `max_content_height: 205`)
       - `list_box: gtk::ListBox` (`SelectionMode::Single`, classe CSS `"pareto-candidates-list"`)
       - `syncing: Rc<Cell<bool>>` bloquant les signaux `row_selected` durant `sync(&CandidateStore, is_optimal)` pour prévenir toute boucle de sélection récursive, et méthode `clear(&self)` appelée dans `DialogInput::Start` (`dialog.rs:1678`).
   - **Placement dans `dialog.rs` (`dashboard_page`, colonne droite mode continu)** :
     - Directement sous le `gtk::Box` de `ConvergenceChart` (`vexpand: true`, ~55–60 % de la colonne) dans la même colonne verticale : monter `pareto_card.root` avec `#[watch] set_visible: model.show_pareto_list()` où `show_pareto_list(&self) -> bool { self.show_convergence_chart() && self.candidates.len() > 1 }`.
     - Quand `candidates.len() <= 1` (avant la 2e solution distincte, mono-axe ou mode `FirstSolution`), la carte est masquée et `ConvergenceChart` occupe 100 % de la colonne droite comme au Plan 7b.

5. **Corrections & cohérence dans `dialog.rs`** :
   - **Invariant KPI & borne duale** :
     - Corriger `Dialog::best_objective(&self)` (`dialog.rs:554-559`) pour lire `self.candidates.global_best().map(CandidateSolution::objective).or(self.latest_stats.best_objective)` au lieu de `self.candidates.selected()` ! Ainsi, inspecter une alternative ne fausse ni le KPI **Meilleur score**, ni **Borne & Écart**, ni le sous-titre de la carte Tableau de bord, ni l'onglet HiGHS.
   - **Colonne gauche & deltas** :
     - `format_candidate_header` affiche pour une alternative : `"{label} · {score} ({delta}) · {origin}"` (en appliquant la même garde de signe stricte : omet `({delta})` si `|diff| <= 1e-9`, utilise `+{abs}` ou `−{abs}`, jamais `"+-0,0"`), et un badge compact `"Alternative"` (`add_css_class("caption")`, `add_css_class("accent")`) apparaît à droite dans `left_pane_header` quand `model.candidates.is_inspecting_alternative()`.
     - `refresh_breakdown_grid` :
       - Quand `is_inspecting_alternative()` et `global_best()` existe : passe le titre interne à `"Décomposition du score · écart vs Meilleure globale"` et ajoute la 3e colonne droite `Δ` calculée par `item_delta = cand.breakdown.delta_for_tag(item.tag, &best.breakdown)` + `format_score_delta(item_delta)` (`"success"` si `Better`, `"warning"` si `Worse`).
       - Quand sur `GlobalBest` : conserve le titre `"Décomposition du score par famille"` et l'affichage 2 colonnes inchangé.
   - **Bouton Importer / Accepter, cycle de vie `Closed` & synchronisation `import_redundant`** :
     - Libellé du bouton `pack_end` dans `HeaderBar` :
       - Sur `GlobalBest` : `"Importer la solution"` (en cours) / `"Accepter la solution"` (terminé) ;
       - Sur une alternative : `"Importer l'alternative"` (en cours) / `"Accepter l'alternative"` (terminé) ;
       - Infobulle dynamique citant explicitement `cand.label` et son score (ex. `"Importer « Meilleures rotations » (34 120,0) dans le document ; la résolution continue"`).
     - Nouveau message `DialogInput::SelectCandidate(usize)` :
       - **Garde obligatoire post-`Closed`** : commencer par `if self.hidden { return; }` avant toute émission de `DialogOutput::NewIncumbent` (critique : `colloscopes/gtk4/src/editor/colloscope.rs:1155-1161` fait `.expect(...)` sur le fait que `NewIncumbent` n'est jamais émis après `Closed` !).
       - Appelle `self.candidates.select(idx)`.
       - Rafraîchit `refresh_dashboard_minimap()`, `refresh_breakdown_grid()`, et émet `DialogOutput::NewIncumbent(selected.colloscope.clone())` afin que `colloscopes/gtk4/src/editor/colloscope.rs` recalcule immédiatement `import_redundant` pour la candidate nouvellement sélectionnée (**zéro modification nécessaire dans `colloscope.rs`** !).
     - Dans `DialogInput::Start` (`dialog.rs:1678`) : appeler `self.pareto_card.clear()` lors de la réinitialisation du run.
     - Dans `WorkerMsg::Incumbent` :
       - Appelle `self.candidates.upsert_global_best(...)` (qui renseigne aussi les 4 `axis_scores` de Slot 0 depuis `breakdown.items`), puis appelle **toujours** `self.pareto_card.sync(&self.candidates, ...)` et `self.refresh_breakdown_grid()` **même lorsque `self.candidates.is_inspecting_alternative()`** (maintient instantanément à jour la ligne 0, les écarts de toutes les lignes de la carte et la colonne `Δ vs globale` de la colonne gauche sans aucun clignotement !).
       - N'émet `DialogOutput::NewIncumbent(colloscope)` que si `!self.candidates.is_inspecting_alternative()` (évite d'écraser `instance.incumbent` côté `colloscope.rs` par `GlobalBest` alors que l'utilisateur inspecte une alternative !).
     - Dans `WorkerMsg::ParetoArchive` et `WorkerMsg::Finished` (`final_pareto`) : appelle `let selection_changed = self.candidates.replace_from_pareto(...)`, synchronise `pareto_card`, rafraîchit minimap/breakdown, et n'émet `DialogOutput::NewIncumbent` que si `selection_changed && !self.hidden`.
   - **CSS léger** dans `worker_views.rs::ensure_solver_tabs_css()` : ajouter quelques règles discrètes pour `list.pareto-candidates-list row:selected` cohérentes avec `solver-tab-card:checked` (couleurs sémantiques `@accent_bg_color`, thèmes clair et sombre Libadwaita).
   - **Mise à jour des tests existants dans `dialog.rs`** :
     - Mettre à jour les **5 `match msg` exhaustifs sur `WorkerMsg`** dans les tests de `dialog.rs` (`lignes 2603, 2790, 3542, 3648, 3709`) pour gérer `WorkerMsg::ParetoArchive { .. }` et le champ `final_pareto` de `WorkerMsg::Finished`.
     - Mettre à jour `run_worker_two_threads_continuous_drives_full_dashboard_pipeline` (`dialog.rs:2942`, qui asserte aujourd'hui `store.len() == 1`) afin qu'il vérifie le fonctionnement multi-candidates (`store.len() >= 1`, `global_best()` cohérent avec le dernier `Incumbent`).

6. **Tests & vérification (Étape 8.5)** :
   - Tests unitaires headless dans `score_breakdown.rs` : `delta_for_tag`, `format_score_delta` (`Better`, `Worse`, `Equal`, tag absent d'un côté, `-0.0`).
   - Tests unitaires headless dans `candidates.rs` : `replace_from_pareto` sur les 6 cas de préservation de sélection (suivi `GlobalBest`, maintien par `pareto_id` après réordonnancement, maintien par `base_values`, suivi d'un champion supplanté, plus proche voisin pour compromis supplanté, repli `0` quand liste réduite à 1), et calcul immédiat des 4 `axis_scores` dans `upsert_global_best`.
   - Tests unitaires headless dans `pareto_list.rs` : `format_pareto_card_title`, `format_pareto_front_caption`, `format_candidate_row_summary` (`GlobalBest` vs `Optimal` vs `Alternative` avec highlights, garde delta `|diff| <= 1e-9` et `diff < 0` sans jamais produire `"+-0,0"`).
   - Tests unitaires headless dans `dialog.rs` : `format_candidate_header` (globale vs alternative + garde delta), `format_import_button_label` / tooltip, `best_objective()` ancré sur `global_best()` même lorsqu'une alternative est sélectionnée.
   - Commandes :
     - `cargo test -p collomatique-gtk4 --lib`
     - `cargo clippy -p collomatique-gtk4 --no-deps --lib -- -D warnings`

---

### Étape 8.6 — Tests headless `run_worker` bout-en-bout, validation globale & mise à jour de la roadmap

**Objectif** : valider de bout en bout toute la chaîne Plan 8 (de `SolveConfig::build_ir` jusqu'à `WorkerMsg::ParetoArchive` / `Finished` dans `run_worker`), vérifier la non-régression complète du workspace (y compris `colloscopes/python` inchangé et les cibles `wasm32`), et clôturer la feuille de route.

#### Fichiers modifiés
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` *(nouveaux tests headless `run_worker`)*
- `docs/plans/solver_architecture_roadmap.md` *(marquer Plan 8 `✅ Terminé` et résumer l'architecture livrée)*

#### Spécification détaillée

1. **Tests headless `run_worker` dans `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`** :
   - `run_worker_continuous_streams_pareto_archive_and_preserves_selection` :
     - Lance `run_worker` sur Hogwarts (ou fixture multi-critères rapide avec `time_limit_secs: Some(2)`, mode hybride continu) ;
     - Vérifie la réception de `Ready`, `Incumbent`, au moins un `ParetoArchive` ou un `Finished.final_pareto` contenant des candidats valides et non dominés (`GlobalBest` en slot 0, scores concordants avec `breakdown.total`), que la simulation de `CandidateStore::replace_from_pareto` préserve la sélection d'une alternative entre deux mises à jour et produit des `ScoreBreakdownDelta` cohérents ;
     - Vérifie que `Finished` est strictement le dernier message émis.
   - `run_worker_first_solution_emits_zero_pareto_archive` :
     - Lance `run_worker` avec `IrSolveOptions::simple_search()` (`FirstSolution`) ;
     - Vérifie `0` message `WorkerMsg::ParetoArchive` et `final_pareto.is_none()`.

2. **Suite complète de vérification finale** :
   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace --all-features
   cargo test -p collomatique-python
   cargo check -p collomatique-model-ir --target wasm32-unknown-unknown --all-features
   cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features
   cargo check -p collomatique-constraints-colloscopes --lib --target wasm32-unknown-unknown
   ```
   - Vérifier en outre qu'aucun bouton console (`ToggleDebug`, `utilities-terminal-symbolic`) n'existe dans `colloscopes/gtk4/src/editor/ir_solver/*` et qu'aucune modification n'a été apportée à `collomatique-ops`, `Cargo.lock` ou `pkgs/flatpak/cargo-sources.json`.

3. **Synchronisation de `docs/plans/solver_architecture_roadmap.md`** :
   - Passer la ligne **Plan 8** du tableau d'avancement en `✅ Terminé` avec lien vers `docs/plans/plan8_pareto_archive.md`.
   - Renseigner la section **Plan 8** avec le résumé exact des composants livrés (mono-passe `ObjectiveAxisMap`, `ParetoFront` / sélection curée générique, 4 macro-axes métier + auto-étiquetage, et carte « Solutions retenues » avec deltas par famille dans GTK4) tout en conservant les ouvertures futures (diversification active des poids entre workers, exposition Python).

---

## 4. Récapitulatif des risques & garde-fous vérifiés

| Risque identifié | Garde-fou intégré dans le plan |
|---|---|
| **Surcoût & contention en boucle chaude LNS/constructif** | Fusion `is_feasible` + `eval_objective` + axes en **1 seul parcours DAG** (`check_and_eval_objective_with_axes`, plus rapide qu'avant !), `0` `HashMap`, `0` allocation par appel, **`ParetoFilter` thread-local** (~1,2 Ko L1, 0 verrou) rejetant ~98–99 % des non-incumbents dominés avant `hub.state`, rejet zéro-clone sur `ParetoFront`, et désactivation totale en `FirstSolution` ou `<= 1` axe actif. |
| **Auto-deadlock `emitter` & perte de mise à jour `pareto_dirty`** | `maybe_emit_pareto_archive_locked(&mut emitter, false)` réutilise le verrou `emitter` déjà détenu dans `relay_snapshot` / `publish_incumbent` / `submit_external_incumbent_with_axes` / `update_dual_bound` (`ExactOnly`), `pareto_dirty.store(true/false)` s'exécute **strictement sous `state`**, et `state` est toujours relâché avant `(emitter.on_event)(...)`. |
| **Boucle infinie d'élagage crowding ou non-transitivité `PARETO_EPS`** | `ParetoFront::try_insert_inner` suit 3 passes séquentielles strictes (avec élagage post-remplacement sur `same_profile`), et l'éviction possède un repli garanti parmi les points protégés hors `GlobalBest` quand `max_front_size < 1 + num_active_axes`. |
| **Divergence entre `outcome.best_solution` et `pareto_archive.solutions[0]`** | `publish_incumbent` et `submit_external_incumbent_with_axes` mettent à jour `best_solution` et `ParetoFront::global_best` atomiquement sous le même verrou `state` (`insert_global_best` avec `id` partagé), les non-incumbents (`try_insert_candidate`) ne touchent jamais `global_best`, et `build_curated_archive` épingle directement Slot 0 sur `self.global_best`. |
| **Perte de champions ou distorsion nadir sous poids hétérogènes (`1000` vs `100` vs `1`)** | La garde outlier (`max_compromise_degradation_ratio`, défaut `3.0` = `4×`) s'applique **uniquement aux compromis** (Stage 3), jamais aux champions (Stage 2) ; en Stage 3, `[min_a, max_a]` est calculé sur `{GlobalBest} ∪ compromis éligibles` (champions clampés dans `[0, 1]`) et le RMS divise par `spread_axes_count.max(1)`. |
| **Saut visuel, clignotement ou panique post-`Closed` dans GTK4** | Politique à 6 niveaux dans `CandidateStore::replace_from_pareto` + flag `syncing`, calcul immédiat des 4 `axis_scores` dans `upsert_global_best` + `pareto_card.sync` sur `WorkerMsg::Incumbent`, et garde `if self.hidden { return; }` dans `DialogInput::SelectCandidate` avant d'émettre `DialogOutput::NewIncumbent`. |
| **Faux KPI « Meilleur score » / « Borne & Écart » lors de l'inspection d'une alternative** | `Dialog::best_objective()` ancré sur `candidates.global_best()` (et non `candidates.selected()`), dissociant clairement les métriques globales de la solution inspectée. |
| **Bouton « Importer » grisé à tort après changement de candidate sélectionnée** | Émission de `DialogOutput::NewIncumbent(selected.colloscope.clone())` uniquement lorsque la candidate sélectionnée change (et `!self.hidden`), gardant `import_redundant` exact sans toucher `colloscopes/gtk4/src/editor/colloscope.rs`. |
| **Rupture d'assertions de fin de flux (`events[len-2] == Snapshot`, `last == Finished`)** | `maybe_emit_local_pareto` découplé de `emit_snapshot` ; en fin de solve (`SearchEngine::finish` et `SharedEliteHub::finalize`), `ParetoArchive` est calculé **une seule fois** et émis strictement **avant** les `Snapshot`s finaux et `Finished(outcome)`. |
