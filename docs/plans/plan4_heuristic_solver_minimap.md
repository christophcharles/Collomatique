# Plan 4 — Solveur heuristique incrémental (par époques) & Miniature temps réel

*Date : 26 décembre 2026 — Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md) (§5.1, §5.2, §5.4, §5.5, §6 Plan 4). Précédent : [`docs/plans/plan3_solve_config_ir.md`](plan3_solve_config_ir.md) (terminé).*

---

## 1. Résumé exécutif & invariants de périmètre

### Objectif

Construire un **moteur de résolution heuristique incrémental par époques**, 100 % Rust pur (compatible WASM) et opérant **directement sur `IrModel`**, accompagné dès le premier jour d'une **miniature temps réel du colloscope** (`colloscope_minimap`) et d'un bandeau de debug compact dans GTK4, déclenchés par un **petit bouton dédié** placé à côté du bouton existant **« Générer automatiquement »**.

Le Plan 4 répond à deux objectifs conjoints :
1. **Architecture propre sans duplication métier** : le solveur consomme exclusivement les primitives de `collomatique-model-ir` (`BaseVarId`, `VarKind`, `ExtraDef`, `ConstraintExpr`, `ObjectiveTerm`, `CompiledEvaluator`) plus un découpage en époques générique (`EpochPlan`) fourni par l'appelant. Toute nouvelle règle ajoutée dans `ir_builder` (`better_balancing`, nouvelle périodicité, appariements) est automatiquement comprise et respectée.
2. **Observabilité immédiate sur des documents réels** : grâce à la miniature temps réel (~15 Hz, < 1 ms/frame) et aux métriques de recherche (époque courante, nœuds/s, backtracks, rollbacks inter-époques, redémarrages, score), on peut observer concrètement où la recherche progresse ou bloque sur `examples/hogwarts.collomatique` et de vrais colloscopes avant d'enchaîner sur le Plan 5 (CoinCBC direct + warm-start).

### Données de référence mesurées (post-Plan 3)

Relevé réel via `cargo test --release -p collomatique-constraints-colloscopes --test ir_benchmark -- --ignored --nocapture` :

| Scénario | `SolveConfig::build_ir` | Base vars | Extras (contraintes / objectif) | Contraintes brutes | Objectifs | `ConfiguredEvaluator::check` |
|---|---:|---:|---:|---:|---:|---:|
| `examples/hogwarts.collomatique` (groupes fixés) | **104 ms** | 3 498 (`Bool`) | 12 692 (**462** / 12 230) | 27 274 | 12 231 | **2,06 ms** |
| `synthetic_48s_5subj_16g_30w_hard_all_windows` | **1 415 ms** | 19 200 (`Bool`) | 1 200 (**1 200** / 0) | 459 840 | 0 | **24,8 ms** |

Deux constats structurants découlent directement de ces mesures et guident la conception ci-dessous :
- **Séparation contraintes / objectif** : sur Hogwarts, seuls **462 extras sur 12 692** (3,6 %) sont atteignables par une contrainte dure (`constraint_reachable_extras`). Le propagateur ne doit suivre que ces 462 extras (gain ~×25 en mémoire et vitesse de propagation), tandis que les 12 230 extras d'objectif servent uniquement à l'estimation marginale par époque et à l'évaluation finale `CompiledEvaluator`.
- **Déduplication massive au presolve** : après `specialize_for_fixed_group_lists`, chaque élève d'un même groupe génère la même contrainte sur les mêmes variables `GroupInInterrogation` (facteur ~×3 sur les groupes de 3 élèves), et `periodicity.rs` émet simultanément `Eq` et `Leq`. Une normalisation/déduplication des contraintes canoniques au presolve divise immédiatement par **3 à 5** le nombre de propagateurs actifs tout en restant 100 % équivalente.

### Périmètre STRICT (approche *Strangler* & invariants projet)

Le Plan 4 respecte intégralement les invariants du dépôt :
- **HORS PÉRIMÈTRE (intouchés)** :
  - Le bouton existant **« Générer automatiquement »** (`ColloscopeInput::SolveColloscopeClicked`), `colloscopes/gtk4/src/editor/run_solver.rs`, `run_solver/*`, `build_model/loading_dialog.rs`, `build_model/config_dialog.rs`.
  - `generic/strategies`, `generic/ilp-modeler`, `generic/collo-cbc`, `generic/rpc`, `generic/rpc-engine`, `generic/subprocesses`.
  - `SolveConfig::build_model`, `lower_to_modeler_model`, `colloscopes/python/*`, `rooms/*`.
  - Amélioration locale avancée (LNS / recuit simulé) et évaluateur *dirty-DAG* (pistes annexes, hors Plan 4).
  - Preuve d'optimalité / d'infaisabilité globale par ILP (Plan 5 : CoinCBC direct).
- **Zéro dépendance C / ILP dans la nouvelle crate** : `generic/ir-solver` (`collomatique-ir-solver`) dépend uniquement de `collomatique-model-ir` (qui désactive déjà `collo-cbc` via `default-features = false` sur `collomatique-ilp`) et `thiserror` (+ `serde` optionnel). Aucune dépendance à `ilp-modeler`, `strategies`, `collo-cbc`, `tokio`, ni d'API OS bloquante — compilation pure Rust compatible `wasm32`.
- **Zéro nouvelle opération `collomatique-ops`** : l'importation d'une solution trouvée par le nouveau solveur réutilise exactement le flux existant `ColloscopeOutput::NewColloscope(SolveId, Colloscope)` → `EditorInput::InstallSolverColloscope` → `UpdateOp::Colloscope(ColloscopeUpdateOp::InstallColloscope(...))`. La parité `collomatique-ops` / `colloscopes/python` est automatiquement préservée.
- **Conformité stricte `AGENTS.md` (GTK4 Modales vs Panneaux)** :
  - La configuration préalable réutilise `build_model::config_dialog::Dialog` (modale transactionnelle : modifications locales jusqu'à **Valider**, abandonnées sur **Annuler** / `Escape`).
  - La fenêtre d'exécution du nouveau solveur (`ir_solver::Dialog`) est **non-modale** (`set_modal: false`), empilable derrière la fenêtre principale, exactement comme `run_solver::Dialog` ; chaque importation de solution applique une unique opération annulable (`InstallColloscope`), sans `warning_op_dialog` sur des états brouillons.
- **Aucune hypothèse aveugle « époque 0 = groupes » dans `generic/ir-solver`** : l'API générique du solveur ne connaît pas le concept de « groupe de colle ». Le découpage en époques (`EpochPlan`) est une partition ordonnée générique de `BaseVarId` fournie par l'appelant ; le pont `constraints-colloscopes` adapte le plan selon que les listes de groupes sont fixées (0 époque groupes) ou libres (1 époque par liste libre).

---

## 2. Architecture globale & choix structurants

### 2.1 Nommage & organisation des crates

```
generic/
  model-ir/                  # Existant (Plans 1 & 3) — IR immuable, CompiledEvaluator, DependencyGraph
  ir-solver/                 # NOUVEAU (Plan 4) — crate `collomatique-ir-solver`, 100 % Rust / WASM
    Cargo.toml
    src/
      lib.rs                 # Réexports & façade publique
      types.rs               # Epoch, EpochPlan, HeuristicConfig, SolveStatus, SolverStats,
                             # BaseVarVisualState, VisualSnapshot, IncumbentSolution,
                             # IrSolverEvent, SolveOutcome, CancelToken, SolveError
      clock.rs               # Horloge monotone native (Instant) / fallback WASM
      rng.rs                 # PRNG déterministe embarqué (SplitMix64 + Xoshiro256PlusPlus, 0 dep)
      compile.rs             # Compilation IrModel -> CompiledProblem (presolve, déduplication, CSR, atomes objectif)
      trail.rs               # Trail réversible O(1) des bornes [lb, ub] + repères niveaux/époques
      propagator.rs          # Propagateur d'intervalles bidirectionnel (3 ConstraintExpr + 8 ExtraDef)
      objective.rs           # Scoring marginal par époque + pression de demande inter-époques
      search.rs              # Recherche constructive par époques, MRV + dom/wdeg, rollback, Luby restarts,
                             # validation CompiledEvaluator & throttling VisualSnapshot
      tests.rs               # Tests unitaires propagateur, trail, recherche, déterminisme, annulation

colloscopes/
  constraints-colloscopes/
    src/
      ir_solve.rs            # NOUVEAU — build_ir_epoch_plan, decode_ir_solution, solve_configured_ir
    tests/
      ir_heuristic_solve.rs  # NOUVEAU — validation Hogwarts + fixtures + benchmark ignoré
  gtk4/
    src/
      editor.rs              # MODIFIÉ (`mod ir_solver;`)
      editor/
        colloscope.rs        # MODIFIÉ (ajout petit bouton dédié + câblage ir_config_dialog / ir_solves)
        ir_solver/           # NOUVEAU — UI complète du nouveau solveur, 100 % isolée de `run_solver`
          mod.rs
          config_extension.rs  # ConfigExtension branchée dans build_model::config_dialog::Dialog
          minimap.rs           # MinimapLayout + ColloscopeMinimap (gtk::Widget + gtk::Snapshot)
          dialog.rs            # Fenêtre non-modale + thread worker + backpressure + barre debug
```

**Pourquoi `generic/ir-solver` (et non `generic/heuristic-solver`) ?**
- Symétrie directe avec `generic/model-ir`.
- Les types de contrat (`IrSolverEvent`, `VisualSnapshot`, `SolverStats` incluant `best_bound: Option<f64>`, `IncumbentSolution`, `SolveOutcome`, `CancelToken`) sont agnostiques du moteur et seront réutilisés directement au **Plan 5** pour le backend CoinCBC direct (+ warm-start), sans changer le contrat de la fenêtre GTK4 ni de la miniature.

### 2.2 Modèle d'exécution & streaming (Plan 4 vs Plan 5)

Pour le Plan 4, le moteur heuristique s'exécute dans un **thread worker en mémoire (`std::thread::spawn`)** au sein du processus GTK4 — **sans sous-processus IPC** :
- **Justification** : contrairement à CoinCBC (C++ FFI nécessitant historiquement un `SIGKILL` en sous-processus), `collomatique-ir-solver` est 100 % Rust sûr, sans panic, et coopérativement annulable en quelques microsecondes via `CancelToken` (`Arc<AtomicBool>`).
- **Latence quasi nulle** : `SolveConfig::build_ir` (~104 ms sur Hogwarts) + compilation/presolve (< 5 ms) + démarrage immédiat du solveur — la miniature s'anime en **< 150 ms** après clic sur **Valider** (aucune sérialisation JSON ni spawn d'un second binaire GTK4).
- **Transport & backpressure vers Relm4** :
  - Canal borné `tokio::sync::mpsc::channel::<IrSolverEvent>(16)` consommé dans une tâche `sender.command(...)` côté `ir_solver::Dialog`.
  - Les `IrSolverEvent::Snapshot` (émis à ~15 Hz, ~3,5 Ko sur Hogwarts) utilisent `try_send` : si l'UI n'a pas encore consommé la frame précédente, la frame obsolète est ignorée sans jamais bloquer le thread de recherche ni accumuler de latence.
  - Les événements critiques (`IrSolverEvent::Incumbent` et `IrSolverEvent::Finished`) utilisent `blocking_send` : **jamais perdus**, même si le canal est momentanément plein.
- **Compatibilité Plan 5** : la fenêtre `ir_solver::Dialog` ne consomme que le flux `IrSolverEvent`. Au Plan 5, un worker CoinCBC (en thread ou en sous-processus RPC transportant `IrModelDesc`) émettra exactement les mêmes événements `IrSolverEvent` (avec `best_bound: Some(...)` renseigné dans `SolverStats`). Aucune plomberie `generic/rpc` / `generic/subprocesses` prématurée n'est introduite au Plan 4.

---

## 3. Découpage en étapes atomiques commitables

Chaque étape compile, passe ses tests ciblés et **`cargo test --workspace`** de façon autonome.

| Étape | Scope | Commit logique |
|---|---|---|
| **4.1** | `Cargo.toml`, `generic/ir-solver` | Création de `collomatique-ir-solver`, types publics & `CancelToken`, horloge WASM-safe & PRNG embarqué, compilation/presolve/déduplication, trail réversible $O(1)$ et propagateur d'intervalles bidirectionnel exhaustif (3 `ConstraintExpr` + 8 `ExtraDef`, `Bool` & `Int`) + tests de sûreté |
| **4.2** | `generic/ir-solver` | Moteur de recherche heuristique incrémental par époques (`MRV` + `dom/wdeg`, scoring marginal objectif + pression de demande inter-époques, rollback inter-époques, Luby restarts, mode anytime, vérification exacte `CompiledEvaluator`, snapshots throttlés + `conflict_vars`) + tests synthétiques |
| **4.3** | `colloscopes/constraints-colloscopes` | Pont métier `ir_solve.rs` (`build_ir_epoch_plan`, `decode_ir_solution`, `solve_configured_ir`) + tests d'intégration & benchmark sur `examples/hogwarts.collomatique`, `tests/fixtures/*` et classe synthétique 48 élèves |
| **4.4** | `colloscopes/gtk4` | Widget `ColloscopeMinimap` (`MinimapLayout` précalculé en CSR + rendu GPU `gtk::Snapshot::append_color`, modes `Exploration en direct` / `Meilleure solution`, colonne d'époque, conflits, infobulle) + tests unitaires purs de projection |
| **4.5** | `colloscopes/gtk4` | `ir_solver::config_extension::Extension`, fenêtre non-modale `ir_solver::Dialog` (worker thread + backpressure + barre debug + confirmation `adw::AlertDialog`), petit bouton dédié à côté de « Générer automatiquement » dans `colloscope.rs`, réutilisation `InstallColloscope` + validation globale |

---

## 4. Détail étape par étape

---

### Étape 4.1 — Socle `generic/ir-solver` : compilation, presolve, trail réversible & propagateur bidirectionnel sur `IrModel`

#### Objectifs
1. Créer la crate `generic/ir-solver` (`collomatique-ir-solver`), enregistrée dans le workspace avec `opt-level = 2` en profil `dev`.
2. Définir tous les types publics du contrat de résolution (`EpochPlan`, `HeuristicConfig`, `VisualSnapshot`, `SolverStats`, `IrSolverEvent`, `SolveOutcome`, `CancelToken`, `SolveError`, etc.).
3. Implémenter la compilation et le presolve d'`IrModel` (filtrage des extras atteignables par contraintes via `constraint_reachable_extras`, normalisation en `LinearLeq` / `ImpliesLeq`, déduplication/subsomption, absorption des contraintes unaires et `ImpliesLeq` vides, listes CSR). *(La construction de l'index d'objectifs par époque est rattachée à l'étape 4.2 dans `objective.rs` afin de maintenir zéro avertissement `dead_code` au commit 4.1.)*
4. Implémenter le trail réversible $O(1)$ et le propagateur d'intervalles bidirectionnel **100 % sain** pour les **3 variantes de `ConstraintExpr`** et les **8 variantes de `ExtraDef`**, aussi bien pour `VarKind::Bool` que pour `VarKind::Int { min, max }`.

#### Fichiers créés / modifiés
- **Modifiés** :
  - `Cargo.toml` *(ajout de `"generic/ir-solver"` dans `workspace.members` + `[profile.dev.package.collomatique-ir-solver] opt-level = 2`)*
- **Créés** :
  - `generic/ir-solver/Cargo.toml`
  - `generic/ir-solver/src/lib.rs`
  - `generic/ir-solver/src/types.rs`
  - `generic/ir-solver/src/clock.rs`
  - `generic/ir-solver/src/rng.rs`
  - `generic/ir-solver/src/compile.rs`
  - `generic/ir-solver/src/trail.rs`
  - `generic/ir-solver/src/propagator.rs`

#### Détails techniques précis

##### 4.1.1 `generic/ir-solver/Cargo.toml`
```toml
[package]
name = "collomatique-ir-solver"
version.workspace = true
edition.workspace = true
authors.workspace = true

[features]
default = []
serde = ["dep:serde", "collomatique-model-ir/serde"]

[dependencies]
collomatique-model-ir = { path = "../model-ir" }
serde = { workspace = true, features = ["derive"], optional = true }
thiserror.workspace = true
```
- Zéro dépendance à `collomatique-ilp-modeler`, `collomatique-strategies`, `collo-cbc`, `tokio`, ou `rand`.

##### 4.1.2 Types publics (`src/types.rs`)
```rust
/// One ordered phase of the epoch-based constructive search.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Epoch {
    pub label: String,
    pub vars: Vec<BaseVarId>,
    /// Optional domain-side visual column hint (e.g. global week index for a minimap).
    pub visual_week: Option<usize>,
}

/// Generic ordered partition of base variables into solving epochs.
///
/// Any `BaseVarId` omitted from all epochs is automatically appended in a final
/// catch-all epoch during compilation; duplicate mentions keep their earliest epoch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EpochPlan {
    pub epochs: Vec<Epoch>,
}

impl EpochPlan {
    /// Single-epoch fallback covering all base variables of `model` in declaration order.
    ///
    /// Uses `model.iter_base_vars()` directly because `BaseVarId::new` is `pub(crate)`
    /// inside `collomatique-model-ir`.
    pub fn single<B: std::hash::Hash + Eq, E: std::hash::Hash + Eq, C, O>(
        model: &collomatique_model_ir::IrModel<B, E, C, O>,
    ) -> Self {
        Self {
            epochs: vec![Epoch {
                label: "Variables".to_string(),
                vars: model.iter_base_vars().map(|(id, _, _)| id).collect(),
                visual_week: None,
            }],
        }
    }
}

/// Error returned when compiling or executing the IR heuristic solver.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SolveError {
    #[error("epoch {epoch} references out-of-range base variable {var:?} (model has {num_base_vars} base variables)")]
    InvalidEpochVar {
        epoch: usize,
        var: BaseVarId,
        num_base_vars: usize,
    },
    #[error("invalid heuristic config: {0}")]
    InvalidConfig(&'static str),
    #[error("compiled evaluator rejected candidate assignment: {0}")]
    EvaluatorError(#[from] collomatique_model_ir::EvalError),
}

/// Cooperative cancellation handle shared between caller/UI and the solver thread.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl CancelToken {
    pub fn new() -> Self { Self::default() }
    pub fn cancel(&self) { self.0.store(true, std::sync::atomic::Ordering::Relaxed); }
    #[inline]
    pub fn is_cancelled(&self) -> bool { self.0.load(std::sync::atomic::Ordering::Relaxed) }
}

/// Compact 1-byte visual state per base variable for real-time minimap rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(u8)]
pub enum BaseVarVisualState {
    Unassigned = 0,
    Zero = 1,
    Positive = 2,
    FixedRootZero = 3,
    FixedRootPositive = 4,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SolverStats {
    pub nodes: u64,
    pub backtracks: u64,
    pub propagations: u64,
    pub restarts: u64,
    pub inter_epoch_rollbacks: u64,
    pub solutions_found: u64,
    pub elapsed_ms: u64,
    pub current_objective: Option<f64>,
    pub best_objective: Option<f64>,
    /// Reserved for exact backends (Plan 5: CoinCBC dual bound). Always `None` here.
    pub best_bound: Option<f64>,
    pub max_epoch_reached: usize,
    pub presolved_constraints: usize,
    pub original_constraints: usize,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VisualSnapshot {
    pub base_states: Vec<BaseVarVisualState>,
    pub current_epoch: usize,
    pub num_epochs: usize,
    pub current_visual_week: Option<usize>,
    pub current_epoch_label: String,
    /// Base variables touched by the most recent conflict (capped at 32).
    pub conflict_vars: Vec<BaseVarId>,
    pub stats: SolverStats,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IncumbentSolution {
    pub base_values: Vec<i64>,
    pub objective: f64,
    pub stats: SolverStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SolveStatus {
    /// Root infeasibility detected OR full search tree exhausted with zero incomplete cuts/restarts and 0 solutions.
    Infeasible,
    /// Stopped upon finding the first valid solution (`stop_on_first_solution == true`).
    FirstSolutionFound,
    /// Stopped by time limit, restart/node limit, cooperative `CancelToken`, or after an incomplete search.
    Stopped,
    /// Full search tree exhausted with zero incomplete cuts/restarts and at least one valid solution found.
    Exhausted,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SolveOutcome {
    pub status: SolveStatus,
    pub best_solution: Option<IncumbentSolution>,
    pub stats: SolverStats,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IrSolverEvent {
    Snapshot(VisualSnapshot),
    Incumbent(IncumbentSolution),
    Finished(SolveOutcome),
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HeuristicConfig {
    /// Deterministic PRNG seed.
    pub seed: u64,
    /// Stop immediately after emitting the first verified feasible solution.
    pub stop_on_first_solution: bool,
    /// Optional wall-clock time limit in milliseconds (native).
    pub time_limit_ms: Option<u64>,
    /// Optional maximum number of search nodes.
    pub max_nodes: Option<u64>,
    /// Optional maximum number of global restarts.
    pub max_restarts: Option<u64>,
    /// Base local backtrack budget per epoch before triggering an inter-epoch rollback.
    pub epoch_backtrack_budget: u64,
    /// Base Luby unit (in backtracks) for global restarts.
    pub luby_unit: u64,
    /// Minimum interval between emitted `VisualSnapshot`s (default: 66 ms ≈ 15 Hz).
    pub snapshot_interval_ms: u64,
    /// Initial random tie-break noise magnitude on value scoring (increases on restarts).
    pub initial_noise: f64,
}
```
Avec un `Default` raisonnable (`seed: 0xC011_07A7_1C0E_0001`, `stop_on_first_solution: false`, `time_limit_ms: None`, `epoch_backtrack_budget: 128`, `luby_unit: 512`, `snapshot_interval_ms: 66`, `initial_noise: 0.05`).

##### 4.1.3 Horloge WASM-safe (`src/clock.rs`) & PRNG (`src/rng.rs`)
- `clock.rs` : `#[cfg(not(target_arch = "wasm32"))]` encapsule `std::time::Instant::now()` ; `#[cfg(target_arch = "wasm32")]` utilise un compteur monotone avancé par les opérations (évite le panic de `Instant::now()` sur `wasm32-unknown-unknown`).
- `rng.rs` : `SplitMix64` (expansion de graine 64 bits → 256 bits) + `Xoshiro256PlusPlus` (`next_u64`, `next_f64_unit`, `gen_range_usize`). 100 % déterministe, zéro dépendance.

##### 4.1.4 Compilation & Presolve (`src/compile.rs`)
Étant donné `model: &IrModel<B, E, C, O>` et `plan: &EpochPlan` :
1. **Détection d'infaisabilité triviale & identifiants de base** :
   - Si une contrainte est `ConstraintExpr::Infeasible`, poser `root_infeasible = true`.
   - Mémoriser `base_ids: Vec<BaseVarId>` via `model.iter_base_vars().map(|(id, _, _)| id).collect()` : `CompiledProblem` n'appelle **jamais** `BaseVarId::new` (`pub(crate)` dans `model-ir`) pour construire l'époque catch-all ou `VisualSnapshot::conflict_vars`.
2. **Partition en époques normalisée** :
   - Valider chaque `BaseVarId` (retourner `Err(SolveError::InvalidEpochVar { .. })` si `id.index() >= model.num_base_vars()` ; ignorer les doublons en conservant l'époque la plus précoce), assigner `var_epoch[b]` ainsi que `pos_in_epoch[b] = Some((epoch_idx, pos))`, et ajouter une époque finale `"Autres variables"` uniquement si certaines variables de `base_ids` n'apparaissaient dans aucune époque.
3. **Espace de nœuds propagés `PropNodeId(u32)`** :
   - Appeler `collomatique_model_ir::constraint_reachable_extras(model)` :
     - `0..num_base_vars` → variables de base `base_ids[i]`.
     - `num_base_vars..num_prop_nodes` → extras atteignables par contraintes uniquement, dans leur ordre topologique d'origine.
     - Table `extra_to_prop: Vec<Option<PropNodeId>>` (taille `model.num_extras()`).
   - Initialiser `init_lb: Vec<i64>` et `init_ub: Vec<i64>` depuis `model.base_var_bounds` et `model.extra_bounds`.
4. **Normalisation, simplification & déduplication des contraintes** :
   - Convertir chaque `LinPred { expr, op, rhs }` en un ou deux `CanonicalLeq { terms: Vec<(PropNodeId, i128)>, rhs: i128 }` (`sum_i a_i * x_i <= rhs`, où `rhs = (pred.rhs as i128) - (expr.constant as i128)` ; les coefficients `i128` évitent tout overflow sur `-i64::MIN` lors de la négation `Geq`/`Eq`) :
     - `Leq` → 1 `CanonicalLeq`
     - `Geq` → 1 `CanonicalLeq` (coefficients et `rhs` niés en `i128`)
     - `Eq` → 2 `CanonicalLeq` (`<=` et `>=`)
   - Pour chaque `CanonicalLeq` issu d'une `ConstraintExpr::Linear` :
     - **0 terme** : si `rhs < 0` → `root_infeasible = true` ; sinon trivialement vraie (ignorée).
     - **1 terme** `a * x <= b` : resserrer directement `init_lb[x]` / `init_ub[x]` via `tighten_root_bound_i128` (absorbe d'un coup tous les `Fixed` pins et tous les `IncompatSaturated` ! Si `init_lb[x] > init_ub[x]` → `root_infeasible = true`).
     - **≥ 2 termes** : dédupliquer par clé `terms` (trié par `PropNodeId`) dans une `HashMap<Vec<(PropNodeId, i128)>, i128>` en ne conservant que le **`rhs` minimal** (subsomption : `sum <= 1` subsume `sum <= 2` et déduplique les doublons multi-élèves et `Eq`/`Leq` !).
   - Pour chaque `ConstraintExpr::Implies { cond, target }` :
     - Normaliser `cond` en `PropBoolLit { node: PropNodeId, negated: bool }`, et `target` en 1 ou 2 `ImpliesLeq { cond, terms, rhs }`.
     - **Cas limite `terms.is_empty()` (0 terme)** :
       - si `rhs >= 0` → `target` est trivialement vrai, ignorer l'implication ;
       - si `rhs < 0` → `target` est toujours faux, donc `cond` doit être faux : resserrer directement la borne racine de `cond.node` (`0` si `Pos`, `1` si `Neg` ; si contradiction → `root_infeasible = true`) et ignorer la contrainte !
     - Pour `terms.len() >= 1` : dédupliquer par `(cond, terms)` en gardant le `rhs` minimal.
   - Stocker les termes de toutes les contraintes survivantes dans une arène CSR plate `c_terms: Vec<(PropNodeId, i128)>` et construire les listes d'adjacence CSR :
     - `node_constraints_offsets` / `node_constraints: Vec<(ConstraintIdx, i128 /* coeff, 0 si watcher cond */)>`.
       - **Cas limite `cond.node` présent aussi dans `target.terms`** : conserver **les deux entrées distinctes** `(c, 0)` (réveil de la condition) ET `(c, a)` (mise à jour incrémentale de `min_act`/`max_act`) — ne jamais les fusionner ni les écraser !
     - `node_fwd_extras_offsets` / `node_fwd_extras: Vec<PropExtraIdx>` (extras dont la définition lit ce nœud).

##### 4.1.5 Trail réversible (`src/trail.rs`) & Propagateur exhaustif (`src/propagator.rs`)

**Structure d'état :**
- `lb: Vec<i64>`, `ub: Vec<i64>` (indexés par `PropNodeId`).
- Pour chaque contrainte linéaire ou implication compilée `c` :
  - `min_act: i128`, `max_act: i128` maintenus **incrémentalement** en exact `i128` à chaque resserrement accepté et inversés exactement au `undo` sans stocker d'activité sur le trail !
  - `max_term_span: i128` (précalculé à la compilation : `max_i |a_i| * ((init_ub_i as i128) - (init_lb_i as i128))`).
    - **Filtre rapide $O(1)$** : pour `sum a_i x_i <= rhs`, si `min_act > rhs` → conflit immédiat en $O(1)$ ; si `max_act <= rhs` → satisfaite en $O(1)$ ; si `rhs - min_act >= max_term_span` → **aucun terme ne peut être resserré** (saut en $O(1)$ sans parcourir les termes ! Pour les contraintes binaires unitaires, cela saute > 95 % des réveils).
- `trail: Vec<BoundChange { node: PropNodeId, old_lb: i64, old_ub: i64 }>`
- `level_marks: Vec<usize>` (index dans `trail` au début de chaque niveau de décision)
- `epoch_level_start: Vec<usize>` (niveau de décision au début de chaque époque, pour rollback inter-époques en $O(1)$)
- Files de propagation dédupliquées (`constraint_queue`, `extra_queue` + tableaux booléens `in_c_queue`, `in_e_queue`).

**Invariants critiques de sûreté & d'atomicité du propagateur :**
1. **Resserrement atomique et sans overflow `i128 → i64`** (`tighten_lb_i128` / `tighten_ub_i128`) :
   ```rust
   fn tighten_lb_i128(&mut self, node: PropNodeId, new_lb: i128, src: ConflictSource) -> Result<bool, ConflictSource> {
       let idx = node.index();
       if new_lb <= self.lb[idx] as i128 {
           return Ok(false); // pas de changement
       }
       if new_lb > self.ub[idx] as i128 {
           return Err(src); // conflit AVANT toute mutation de lb/ub/trail/activities !
       }
       // Ici lb[idx] < new_lb <= ub[idx] : le cast en i64 est 100 % exact et sans troncature.
       let new_lb_i64 = new_lb as i64;
       // Enregistrer sur le trail, mettre à jour lb[idx] et min_act/max_act, puis réveiller.
   }
   ```
   *(Symétrique pour `tighten_ub_i128` : test `new_ub >= ub[idx] as i128` → no-op, test `new_ub < lb[idx] as i128` → `Err(src)` avant toute mutation.)*
2. **Réveil bidirectionnel complet des nœuds extras** : dès que `tighten_lb_i128` ou `tighten_ub_i128` modifie effectivement `[lb[n], ub[n]]` :
   - enfiler toutes les contraintes dans `node_constraints[n]` sur `constraint_queue` ;
   - enfiler tous les extras consommateurs dans `node_fwd_extras[n]` sur `extra_queue` (propagation avant) ;
   - **si `n.index() >= num_base_vars`** (c'est-à-dire que `n` est lui-même un nœud extra propagé), **enfiler aussi son propre extra définissant `PropExtraIdx(n.index() - num_base_vars)` sur `extra_queue`** afin que sa propagation arrière vers ses opérandes s'exécute !
3. **Propagation initiale au niveau racine (niveau 0)** : avant toute décision, enfiler **toutes** les contraintes survivantes sur `constraint_queue` ET **tous** les extras propagés sur `extra_queue` (y compris les `BoolAnd`/`BoolOr`/`BoolDot` vides afin de fixer leurs constantes `1`/`0` au niveau 0), puis vider jusqu'au point fixe.

**Règles de propagation bidirectionnelles exhaustives (exactes en `i128` / `i64`) :**

On note `div_floor(a, b)` pour $b > 0$ (`a.div_euclid(b)` en Rust, exact pour tout $a \in \mathbb{Z}$) et `lit_bounds(lit)` : si `Pos(n)` → `[lb[n], ub[n]]` ; si `Neg(n)` → `[1 - ub[n], 1 - lb[n]]`.

| Primitive IR | Propagation Avant (opérandes → cible / test) | Propagation Arrière (cible → opérandes) |
|---|---|---|
| **`ConstraintExpr::Infeasible`** | Conflit immédiat au niveau racine | — |
| **`ConstraintExpr::Linear(pred)`** (normalisé en `LinearLeq` : $\sum a_i x_i \le R$) | `min_act > R` → **conflit** ; `max_act <= R` → satisfaite | Slack $s = R - \text{min\_act} \ge 0$. Si $s < \text{max\_term\_span}$ : pour chaque $(x_i, a_i)$, si $a_i > 0$ : `tighten_ub_i128` avec $(lb_i \text{ as i128}) + \lfloor s / a_i \rfloor$ ; si $a_i < 0$ : `tighten_lb_i128` avec $(ub_i \text{ as i128}) - \lfloor s / (-a_i) \rfloor$ |
| **`ConstraintExpr::Implies { cond, target }`** | Si `cond == 1` → appliquer `propagate_lin_leq(target)`. Si `cond == 0` → satisfaite. Si `cond` libre et `target.min_act > R` (**contraposée**) → forcer `cond = 0` ! | Idem (contraposée déclenchée dès que `target` devient infaisable ; `target` propagé dès que `cond` passe à `1`) |
| **`ExtraDef::BoolAnd(lits)`** ($z \iff \bigwedge l_i$, vide $\implies 1$) | Si $\exists l_i = 0 \implies z = 0$ ; si $\forall l_i = 1 \implies z = 1$ | Si $z = 1 \implies \forall l_i, l_i = 1$. Si $z = 0$ : compter les $l_i \ne 1$ ; si 0 → conflit ; si 1 seul ($l_k$) → forcer $l_k = 0$ |
| **`ExtraDef::BoolOr(lits)`** ($z \iff \bigvee l_i$, vide $\implies 0$) | Si $\exists l_i = 1 \implies z = 1$ ; si $\forall l_i = 0 \implies z = 0$ | Si $z = 0 \implies \forall l_i, l_i = 0$. Si $z = 1$ : compter les $l_i \ne 0$ ; si 0 → conflit ; si 1 seul ($l_k$) → forcer $l_k = 1$ |
| **`ExtraDef::BoolDot(pairs)`** ($z \iff \bigvee (a_i \land b_i)$, vide $\implies 0$) | Si $\exists i, a_i = 1 \land b_i = 1 \implies z = 1$ ; si $\forall i, a_i = 0 \lor b_i = 0 \implies z = 0$ | Si $z = 0$ : $\forall i$, si $a_i = 1 \implies b_i = 0$, si $b_i = 1 \implies a_i = 0$. Si $z = 1$ : compter les paires vivantes ($a_i \ne 0 \land b_i \ne 0$) ; si 0 → conflit ; si 1 seule $(a_k, b_k)$ → forcer $a_k = 1$ et $b_k = 1$ |
| **`ExtraDef::Reify(pred)`** ($z \iff \text{pred}$) | Si `pred` entailed sous bornes courantes $\implies z = 1$ ; si `pred` violé sous bornes courantes $\implies z = 0$ | Si $z = 1 \implies$ propager `pred`. Si $z = 0 \implies$ propager négation stricte entière : $\neg(L \le R) \equiv L \ge R+1$, $\neg(L \ge R) \equiv L \le R-1$, $\neg(L = R)$ → conflit si $L_{\min} = L_{\max} = R$, et si $L$ ne contient plus qu'un unique terme non fixé $a x_k + C$ (quel que soit son domaine $lb_k < ub_k$) avec $(R - C)$ divisible par $a$ et $v = (R - C) / a$ égal à $lb_k$ → $lb_k \leftarrow lb_k + 1$, ou égal à $ub_k$ → $ub_k \leftarrow ub_k - 1$ |
| **`ExtraDef::MaxZero(L)`** ($z = \max(0, L)$) | `tighten_lb_i128(z, max(0, L_min))` ; `tighten_ub_i128(z, max(0, L_max))` | Toujours $L \le ub_z$. Si $lb_z > 0 \implies L \ge lb_z$ |
| **`ExtraDef::Abs(L)`** ($z = |L|$) | `tighten_ub_i128(z, max(|L_min|, |L_max|))` ; `tighten_lb_i128(z, si L_min > 0 { L_min } sinon si L_max < 0 { -L_max } sinon { 0 })` | Toujours $-ub_z \le L \le ub_z$. Si $lb_z > 0$ : si $L_{\max} < lb_z \implies L \le -lb_z$ ; si $L_{\min} > -lb_z \implies L \ge lb_z$ |
| **`ExtraDef::IntMin(L_1..L_m)`** ($z = \min_k L_k$) | `tighten_lb_i128(z, min_k L_{k,min})` ; `tighten_ub_i128(z, min_k L_{k,max})` | $\forall k, L_k \ge lb_z$. Support pour $ub_z$ : compter $k$ avec $L_{k,\min} \le ub_z$ ; si 0 → conflit ; si 1 seul $k^*$ → $L_{k^*} \le ub_z$ |
| **`ExtraDef::IntMax(L_1..L_m)`** ($z = \max_k L_k$) | `tighten_lb_i128(z, max_k L_{k,min})` ; `tighten_ub_i128(z, max_k L_{k,max})` | $\forall k, L_k \le ub_z$. Support pour $lb_z$ : compter $k$ avec $L_{k,\max} \ge lb_z$ ; si 0 → conflit ; si 1 seul $k^*$ → $L_{k^*} \ge lb_z$ |

**Invariant de sûreté** : aucune règle ne supprime jamais une affectation entière valide ; tout resserrement produisant un intervalle vide retourne `Err(ConflictSource)` avant toute mutation, puis le moteur annule jusqu'au dernier marqueur de niveau.

#### Tests unitaires de l'étape 4.1
- **Oracle de sûreté par force brute** : pour chacune des 8 `ExtraDef` et des 3 `ConstraintExpr` (avec variables `Bool` et `Int` dans `[-3, 4]`, coefficients positifs et négatifs), vérifier que la propagation depuis des affectations partielles aléatoires ne rejette **aucune** solution valide détectée par `CompiledEvaluator::is_feasible`, et qu'elle détecte les propagations unitaires attendues (ex. contraposée `Implies`, `BoolDot`, négation `Reify`, supports uniques `IntMin`/`IntMax`, `Abs` à borne basse positive).
- **Réversibilité exacte du trail** : après une séquence de décisions, propagations, conflits et `undo_to_level`, vérifier que `lb`, `ub`, `min_act` et `max_act` de toutes les contraintes sont bit-à-bit identiques à l'état précédent.
- **Presolve & déduplication** : vérifier l'absorption des `Fixed` pins, la subsomption `x + y <= 1` vs `x + y <= 2`, la réduction des doublons et le filtrage des extras d'objectif.

#### Validation Étape 4.1
```bash
cargo test -p collomatique-ir-solver
cargo test -p collomatique-ir-solver --features serde
cargo clippy -p collomatique-ir-solver --no-deps --all-targets
```

---

### Étape 4.2 — Moteur de recherche heuristique incrémental par époques & streaming throttlable dans `generic/ir-solver`

#### Objectifs
1. Implémenter l'estimateur de coût marginal objectif par époque + pression de demande inter-époques (`objective.rs`).
2. Implémenter la boucle de recherche constructive par époques (`search.rs`) : `MRV` + `dom/wdeg`, branchement `Bool` & `Int`, rollback inter-époques à profondeur progressive, redémarrages de Luby, mode *anytime*, validation systématique par `CompiledEvaluator`, annulation coopérative (`CancelToken`) et émission de `VisualSnapshot` throttlés (~15 Hz).
3. Valider la robustesse et le déterminisme sur un panel de problèmes synthétiques variés.

#### Fichiers créés / modifiés
- **Modifiés** :
  - `generic/ir-solver/src/lib.rs`
- **Créés** :
  - `generic/ir-solver/src/objective.rs`
  - `generic/ir-solver/src/search.rs`
  - `generic/ir-solver/src/tests.rs`

#### Détails techniques précis

##### 4.2.1 Scoring objectif marginal & pression de demande inter-époques (`src/objective.rs`)
Un écueil critique identifié lors de l'analyse d'`ir_builder` est le suivant :
- Sur des contraintes inter-époques de type `OnceForEveryBlockOfWeeks(B)` ou `AmountInYear`, le coût objectif immédiat (`InterrogationCost`, `Incompat`, `LimitsMaxPerWeek`, `TeacherRotation`) favorise presque systématiquement `x = 0` plutôt que `x = 1`.
- De plus, les ordres de grandeur réels des poids dans Collomatique sont `BASE_WEIGHT = 100`, `L1_ANCHOR_WEIGHT = 1000`, `CROSS_PERIOD_WEIGHT = 1000` (contre `1` pour `InterrogationCost`) : une urgence brute dans `[0.1, 1.0]` ou un bruit brut de `0.05` seraient totalement noyés s'ils n'étaient pas normalisés à l'échelle de l'objectif !
- Enfin, lorsque des listes de groupes sont libres, les contraintes de périodicité portent sur l'extra `StudentAtInterrogation` (`BoolDot`) plutôt que directement sur la variable de base `GroupInInterrogation` ou `StudentInGroup`.

Pour résoudre ces trois points de façon **100 % générique sur `IrModel`** (zéro règle métier codée en dur) :
1. **Indexation des atomes d'objectif par époque & échelle automatique `obj_scale`** :
   - Construire `DependencyGraph::build(model)`.
   - Pour chaque `ObjectiveTerm { weight, expr, .. }` de poids non nul et chaque `(node, coeff)` de `model.lin_terms(expr.terms)` :
     - Ignorer les atomes dont `dep_graph.node_footprint(node)` est vide (termes constants).
     - Créer `ObjectiveAtom { node, eff_weight: weight.to_f64() * (coeff as f64), max_epoch }` où `max_epoch` est le maximum de `var_epoch[b]` sur le footprint. *(Décompose notamment `InterrogationCost` en un atome par `(slot, week)` avec `max_epoch = week` !)*
   - Indexer en CSR, pour chaque variable de base `b`, les atomes d'objectif contenant `b` et vérifiant `max_epoch <= var_epoch[b]`.
   - Calculer une **échelle de référence `obj_scale: f64`** : médiane (ou 90e percentile si plus robuste) des `|atom.eff_weight|` non nuls (avec plancher `1.0` si le modèle n'a pas d'objectif). Sur Hogwarts, `obj_scale ≈ 100.0` ; avec ancres L1 ou cross-period actifs, `obj_scale` s'adapte automatiquement.
2. **Évaluation marginale sur profondeur DAG complète (sans troncature)** :
   - `HeuristicSolver` emprunte `&IrModel` (disposant ainsi de tous les `extra_defs` et de l'arène, y compris pour les extras d'objectif non atteignables par contraintes).
   - Pour une variable candidate `b` (d'époque `e`) et une valeur testée `v`, évaluer les atomes indexés sur `b` à l'aide d'une **table de mémoïsation estampillée par génération** (`memo_gen: Vec<u32>`, `memo_val: Vec<i64>`, `current_gen: u32`) parcourant le DAG acyclique **sans aucune troncature de profondeur** (indispensable par exemple pour les chaînes `IsLastTeacherSeen` d'`AvoidTwiceInARowPenalty` de profondeur ~30 semaines !). Chaque extra n'est évalué au plus qu'une fois par sonde, en substituant `b = v` et en prenant `lb[n]` (ou la médiane pour `Int`) sur les autres nœuds non fixés.
   - Obtenir `delta_obj(b, v) = eval_atoms(b = v) - eval_atoms(b = baseline)`.
3. **Pression de faisabilité normalisée (incluant extras à 1 saut)** :
   - Lors de la normalisation `LinearLeq`, toute contrainte de borne inférieure `sum c_i x_i >= R` devient `sum (-c_i) x_i <= -R` (coefficients **négatifs**).
   - Pour une variable de base `b`, collecter l'urgence `urgency(c) = |a| / max(1, rhs - min_act + 1)` sur :
     - les contraintes actives (`max_act > rhs`) mentionnant directement `b` avec coefficient `a < 0`, **ET**
     - **à 1 saut** via `node_fwd_extras[b]` : si `b` apparaît positivement dans un extra monotone (`BoolOr`, `BoolDot`, `BoolAnd`, ex. `StudentAtInterrogation` ou `InterrogationHasGroups`) qui n'est pas encore fixé à `1` et qui lui-même apparaît avec un coefficient `a < 0` dans une contrainte active (`max_act > rhs`), ajouter sa contribution d'urgence pondérée ! *(Garantit le guidage par demande même lorsque les listes de groupes sont libres !)*
   - Mettre à l'échelle par `obj_scale` : `demand_bonus = demand_pressure(b) * (2.0 * obj_scale)`. Ainsi, satisfaire une contrainte dure urgente prime sur une pénalité soft unitaire (`BASE_WEIGHT`), tout en laissant `delta_obj` départager finement **quel** créneau / groupe satisfait cette demande au moindre coût !
4. **Bruit normalisé sur redémarrages** :
   - Bruit déterministe `rng.next_f64_unit() * (obj_scale * noise_factor)` (où `noise_factor` démarre à `config.initial_noise` = `0.05`, soit 5 % de `obj_scale`, et croît doucement avec le numéro de restart / rollback local).

##### 4.2.2 Sélection de variable (`MRV` + `dom/wdeg` dans l'époque courante)
Dans l'époque active `e` (`epoch.vars`) :
- Maintenir un pointeur `first_unfixed[e]` pour sauter les préfixes déjà fixés de `epoch.vars`.
  - **Invariant de restauration exacte au backtrack** : lors de chaque `trail.pop()` dans `undo_to_level`, si le nœud dépilé est une variable de base dont `pos_in_epoch[n] == Some((ep, pos))`, exécuter `first_unfixed[ep] = first_unfixed[ep].min(pos)` en $O(1)$. Il est ainsi **impossible** de sauter une variable redevenue libre après un retour arrière !
- Pour chaque variable libre `v` (`lb[v] < ub[v]`) de `epoch.vars[first_unfixed[e]..]` :
  - Taille du domaine `dom_size = (ub[v] - lb[v] + 1) as f64`.
  - Poids pondéré `wdeg(v)` = somme de `constraint_weight[c]` sur les contraintes actives (non encore entailed) mentionnant `v` (directement ou via `node_fwd_extras[v]` à 1 saut ; initialisé à `1.0` par contrainte, incrémenté de `+1.0` à chaque conflit sur `c`, avec vieillissement `* 0.99` si dépassement de seuil pour éviter toute saturation).
  - Bonus d'urgence si `v` participe à une contrainte presque serrée (`slack == 1`).
  - Choisir la variable minimisant `dom_size / (wdeg(v) + 1e-6)` (`dom/wdeg`).
- **Branchement sur `VarKind::Bool` vs `VarKind::Int`** :
  - Si `ub - lb == 1` (`Bool` ou `Int` réduit à 2 valeurs) : ordre des 2 branches `[v_best, v_other]` selon le score combiné `(delta_obj - demand_bonus + noise)` (ou phase inversée sur conflit local en cas de rollback non chronologique).
  - Si `ub - lb > 1` (`Int`) : bissection saine `[lb, mid]` vs `[mid + 1, ub]` (avec `mid = lb + (ub - lb) / 2`), en choisissant la demi-plage la mieux scorée en premier.

##### 4.2.3 API publique `HeuristicSolver`, boucle par époques, rollback & redémarrages (`src/search.rs`)

**Façade publique explicite (`src/search.rs`, réexportée dans `src/lib.rs`) :**
```rust
pub struct HeuristicSolver;

impl HeuristicSolver {
    /// Solve `model` using `plan` and `config`, streaming throttled `VisualSnapshot`s,
    /// verified `Incumbent`s, and the terminal `Finished` event to `on_event`.
    pub fn solve_with_events<B, E, C, O, F>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
        on_event: F,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: std::hash::Hash + Eq + Clone,
        E: std::hash::Hash + Eq,
        C: Clone,
        O: Clone,
        F: FnMut(IrSolverEvent);

    /// Convenience wrapper ignoring intermediate events.
    pub fn solve<B, E, C, O>(
        model: &IrModel<B, E, C, O>,
        plan: &EpochPlan,
        config: &HeuristicConfig,
        cancel: &CancelToken,
    ) -> Result<SolveOutcome, SolveError>
    where
        B: std::hash::Hash + Eq + Clone,
        E: std::hash::Hash + Eq,
        C: Clone,
        O: Clone;
}
```
*(Les bornes de traits `B: Hash + Eq + Clone, E: Hash + Eq, C: Clone, O: Clone` reflètent exactement ce qu'exige `CompiledEvaluator::from_model(model)`.)*

**Déroulement exact de la boucle de recherche :**
1. **Validation & Initialisation** :
   - Valider `config` (`epoch_backtrack_budget > 0`, `luby_unit > 0`, `initial_noise.is_finite() && initial_noise >= 0.0` → sinon `Err(SolveError::InvalidConfig(_))`).
   - Compiler `CompiledProblem::compile(model, plan)?`, `ObjectiveIndex::build(model, &compiled)`, et `CompiledEvaluator::from_model(model)`.
   - Exécuter la propagation racine au niveau 0 (toutes les contraintes + tous les extras propagés enfilés). Si `root_infeasible` ou conflit racine → émettre un snapshot final + `IrSolverEvent::Finished` et retourner `Ok(SolveOutcome { status: SolveStatus::Infeasible, .. })` immédiatement.
   - Mémoriser `root_fixed_mask` (pour `FixedRootZero` / `FixedRootPositive` dans les `VisualSnapshot`) et initialiser `search_incomplete = false`.
   - Émettre un premier `VisualSnapshot` (montre immédiatement les périodes figées dans la miniature).
2. **Progression par époques `e = 0..num_epochs`** :
   - Enregistrer `epoch_level_start[e] = current_level`.
   - Si toutes les variables de l'époque `e` sont déjà fixées par propagation → avancer directement à `e + 1` (0 nœud !).
   - Sinon, lancer une recherche DFS itérative (pile explicite `Vec<ChoiceFrame>` portant `epoch_idx`, `level`, `var`, `alt_branch`, **aucune récursion Rust**) limitée au budget local `epoch_bt_budget` de l'époque `e`.
   - **En cas de conflit** :
     - Incrémenter `stats.backtracks`, augmenter `constraint_weight[conflict_c] += 1.0`.
     - Capturer jusqu'à 32 `BaseVarId` (via `compiled.base_ids[..]`) du footprint de la contrainte en conflit dans `last_conflict_vars`.
     - Dépiler un `ChoiceFrame` appartenant à l'époque `e`, restaurer `trail.undo_to_level(frame.level)` (ce qui rembobine aussi `first_unfixed`) et tenter la branche alternative.
   - **Si l'époque `e` échoue localement (épuisement de ses choix propres OU dépassement de `epoch_bt_budget`)** :
     - Si le budget `epoch_bt_budget` a été dépassé, poser `search_incomplete = true`.
     - **Cas `e == 0`** :
       - Si l'arbre de l'époque 0 est entièrement épuisé ET `!search_incomplete` : retourner `SolveStatus::Infeasible` si `solutions_found == 0`, ou `SolveStatus::Exhausted` si `solutions_found > 0` (**garantie absolue de sûreté** : jamais de faux `Infeasible`/`Exhausted` après coupure de budget, rollback non chronologique ou restart !).
       - Sinon (`search_incomplete == true`) : déclencher un redémarrage global diversifié (ou retourner `SolveStatus::Stopped` si `max_restarts` / `max_nodes` / `time_limit_ms` est atteint).
     - **Cas `e > 0` — Rollback inter-époques anti-livelock** :
       - Incrémenter `stats.inter_epoch_rollbacks` et `consecutive_epoch_failures[e]`.
       - Calculer `rollback_depth = (1 << (consecutive_epoch_failures[e].min(4) - 1)).min(e)` (recule de 1, 2, 4, 8 époques).
       - **Si `rollback_depth == 1` et que la pile `choice_stack` contient encore au moins un `ChoiceFrame` de `target_e = e - 1`** : dépiler le dernier `ChoiceFrame` de `target_e`, restaurer `trail.undo_to_level(frame.level)`, et **basculer sur sa branche alternative** (véritable backtrack chronologique inter-époques, sans rien perdre !).
       - **Sinon (`rollback_depth > 1`, ou `choice_stack` vide pour `target_e`)** : poser `search_incomplete = true`, tronquer `choice_stack` aux frames `< target_e`, restaurer `trail.undo_to_level(epoch_level_start[target_e])`, ET **appliquer une diversification locale** (avancer le PRNG, augmenter `local_noise_boost[target_e]` et inverser la phase préférée sur les variables présentes dans `last_conflict_vars`) afin que `target_e` explore une branche **strictement différente** au lieu de rejouer le même échec en boucle !
     - **Redémarrage global de Luby** : si les backtracks totaux depuis le dernier restart dépassent `luby(restart_idx) * config.luby_unit` :
       - Poser `search_incomplete = true`, vider `choice_stack`, appeler `trail.undo_to_level(0)`, `stats.restarts += 1`, augmenter progressivement le bruit global de diversification, reprendre à l'époque `0` en conservant les poids `wdeg` appris.
3. **Solution complète trouvée (`e == num_epochs`)** :
   - Extraire `base_values: Vec<i64>` (`lb[0..num_base_vars]`, en vérifiant `lb[i] == ub[i]` pour tous).
   - **Validation exacte obligatoire via `CompiledEvaluator`** :
     - `let feasible = evaluator.is_feasible(&base_values, &mut eval_scratch)?;`
     - `debug_assert!(feasible, "propagator produced an infeasible complete assignment!");`
     - Si `feasible` : calculer `obj = evaluator.eval_objective(&base_values, &mut eval_scratch)?`.
     - Mettre à jour `stats.solutions_found += 1`, `stats.current_objective = Some(obj)`.
     - Si c'est la première solution OU `obj < best_obj - 1e-9` :
       - Mettre à jour `best_solution`, émettre immédiatement `IrSolverEvent::Incumbent(...)` (jamais throttlé) + un `VisualSnapshot` immédiat.
     - Si `config.stop_on_first_solution` → émettre `IrSolverEvent::Finished` et retourner `SolveStatus::FirstSolutionFound`.
     - Sinon (mode *anytime*) → poser `search_incomplete = true` et déclencher un redémarrage diversifié (avec bruit légèrement renforcé) pour chercher une meilleure solution jusqu'à limite de temps / nœuds / restarts / `CancelToken`.
4. **Throttling des `VisualSnapshot` & vérification `CancelToken`** :
   - Tous les 256 événements (`(ops & 0xFF) == 0`) :
     - Vérifier `cancel.is_cancelled()`, `config.max_nodes` et `config.time_limit_ms`.
     - Si `clock.elapsed_ms() - last_snapshot_ms >= config.snapshot_interval_ms` → construire `VisualSnapshot` (simple copie `Vec<BaseVarVisualState>` de 1 octet/variable) et invoquer `on_event(IrSolverEvent::Snapshot(snap))`.
   - Juste avant de retourner `Ok(outcome)`, toujours émettre un dernier `VisualSnapshot` (reflétant l'état final) suivi de `IrSolverEvent::Finished(outcome.clone())`.

#### Tests unitaires & d'intégration de l'étape 4.2 (`src/tests.rs`)
- **Problème Exact Cover / N-Reines (N=8)** : résolu en < 5 ms, validé par `CompiledEvaluator`, 0 violation.
- **Mini-colloscope synthétique multi-époques** (6 groupes, 2 matières, 6 semaines, `ExactlyPeriodic(2)`, `OneInterrogationAtOnce`, `GroupCountPerInterrogationMin/Max`, `AvoidTwiceInARow` dur, `TeacherRotation` soft `Abs`) : vérifie que le solveur trouve une solution valide rapidement et améliore le score en mode *anytime*.
- **Variables entières bornées (`VarKind::Int { min: -2, max: 5 }`)** + `IntMin`/`IntMax`/`Abs`/`MaxZero`/`Reify` : vérifie que le branchement par bissection résout correctement des modèles généraux non binaires.
- **Infaisabilité prouvée** : modèle avec `Infeasible` explicite et modèle avec conflit arithmétique pur → `SolveStatus::Infeasible`.
- **Déterminisme** : deux exécutions avec la même graine `seed` et `max_nodes` produisent exactement la même solution et les mêmes compteurs `nodes` / `backtracks`.
- **Annulation coopérative** : un `CancelToken` activé depuis le callback après le 1er snapshot arrête la recherche proprement (`SolveStatus::Stopped`).
- **Throttling** : vérifier que sur une recherche de plusieurs milliers de nœuds, le nombre de `Snapshot` émis respecte `snapshot_interval_ms`.

#### Validation Étape 4.2
```bash
cargo test -p collomatique-ir-solver
cargo test -p collomatique-ir-solver --features serde
cargo clippy -p collomatique-ir-solver --no-deps --all-targets
```

---

### Étape 4.3 — Pont métier `colloscopes/constraints-colloscopes` & validation sur `hogwarts.collomatique` + fixtures

#### Objectifs
1. Exposer dans `colloscopes/constraints-colloscopes` la construction d'un `EpochPlan` adapté à `ConfiguredIrModel` + `Parameters` (sans imposer d'époque 0 aveugle quand les groupes sont fixés).
2. Exposer le décodage direct `&[i64] → Option<Colloscope>` sans transiter par `collomatique_ilp::ConfigData<Var>`.
3. Valider en conditions réelles que le solveur heuristique résout `examples/hogwarts.collomatique` et les fixtures du dépôt avec **0 violation dure** vérifiée par `ConfiguredColloscopeEvaluator`, et mesurer les performances.

#### Fichiers créés / modifiés
- **Modifiés** :
  - `colloscopes/constraints-colloscopes/Cargo.toml` *(ajout `collomatique-ir-solver = { path = "../../generic/ir-solver" }`)*
  - `colloscopes/constraints-colloscopes/src/lib.rs` *(ajout `pub mod ir_solve;` et réexports `build_ir_epoch_plan`, `decode_ir_solution`, `solve_configured_ir`)*
  - `colloscopes/constraints-colloscopes/src/convert.rs` *(factorisation légère si souhaitée pour partager la validation des coordonnées avec `decode_ir_solution`)*
- **Créés** :
  - `colloscopes/constraints-colloscopes/src/ir_solve.rs`
  - `colloscopes/constraints-colloscopes/tests/ir_heuristic_solve.rs`

#### Détails techniques précis

##### 4.3.1 `build_ir_epoch_plan` (`src/ir_solve.rs`)
```rust
/// Derive a clean epoch partition for a [`ConfiguredIrModel`]:
/// - If any group list has free `StudentInGroup` base variables (i.e. `recompute: Some(_)`),
///   emits one epoch per such group list first (ordered by group-list name then ID,
///   `visual_week: None`). When all group lists are fixed (the common specialized case),
///   zero group-list epochs are emitted.
/// - Emits one epoch per global week that owns at least one `GroupInInterrogation` base
///   variable, in ascending week order, with `visual_week: Some(week.0)` and label
///   `"Semaine {}"` (1-based). Weeks whose variables are all pinned at root are skipped
///   in 0 decisions by the solver.
pub fn build_ir_epoch_plan(ir: &ConfiguredIrModel, params: &Parameters) -> EpochPlan
```
- **Gestion élégante des listes de groupes** :
  - Quand les groupes sont déjà fixés (`specialize_for_fixed_group_lists`), aucune variable `StudentInGroup` n'existe dans `ir` → le plan commence directement à la première semaine active.
  - Quand une liste de groupes est libre, son époque porte le nom métier de la liste (`format!("Groupes : {}", gl.params().name)`) ; l'architecture reste 100 % prête pour la future unification d'un objectif de qualité des groupes dans `IrModel` (§5.4 de la roadmap).

##### 4.3.2 `decode_ir_solution` (`src/ir_solve.rs`)
```rust
/// Decode a dense IR base-variable assignment (`base_values[id.index()]`) directly into a
/// [`Colloscope`], merging `fixed_group_lists` and validating all coordinates against `params`.
pub fn decode_ir_solution(
    params: &Parameters,
    ir: &ConfiguredIrModel,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    base_values: &[i64],
) -> Option<Colloscope>
```
- Vérifie `base_values.len() == ir.num_base_vars()`.
- Reconstruit `interrogations` et `group_lists` exactement comme `convert::build_colloscope`, mais en lisant `base_values[id.index()] > 0` directement en entiers (zéro `ConfigData`, zéro `f64`, zéro clone de `Var`).

##### 4.3.3 `solve_configured_ir` (`src/ir_solve.rs`)
Façade pratique prenant `(&ConfiguredIrModel, &Parameters, &HeuristicConfig, &CancelToken, impl FnMut(IrSolverEvent)) -> Result<SolveOutcome, SolveError>`, construisant `build_ir_epoch_plan` puis appelant `HeuristicSolver::solve_with_events`.

##### 4.3.4 Tests d'intégration & benchmark (`tests/ir_heuristic_solve.rs`)
1. **`hogwarts_default_fixed_groups_finds_valid_solution`** :
   - Charge `examples/hogwarts.collomatique`, construit `SolveConfig::default().sanitize(&params)` (toutes périodes recomputées, listes de groupes fixées), appelle `build_ir`, puis `solve_configured_ir` avec `stop_on_first_solution: true` et un `time_limit_ms: Some(15_000)`.
   - Vérifie :
     - `outcome.best_solution.is_some()`
     - `decode_ir_solution(...)` retourne `Some(colloscope)`
     - `ConfiguredColloscopeEvaluator::new(&params, &ir, &fixed).check(&colloscope).is_empty()` (**0 violation dure !**)
     - Le score `best_solution.objective` concorde à `1e-6` près avec `ir.compile_evaluator().eval_objective(&base_values, &mut scratch)`.
2. **`hogwarts_partial_period_with_anchors_and_cross_period`** :
   - Période 1 figée (`recompute: false, use_current_values: true`), périodes suivantes recomputées avec `objectify_cross_fixed_period: Some(1000.0)`.
   - Vérifie que la période 1 est strictement préservée dans le colloscope décodé et que `ConfiguredColloscopeEvaluator::check` retourne 0 violation.
3. **`hogwarts_anytime_improves_or_keeps_objective`** :
   - Lance en mode *anytime* (budget court, ex. 1 s ou `max_restarts: Some(5)`), vérifie que les `Incumbent` émis ont une suite d'objectifs strictement décroissante et tous valides.
4. **`fixtures_suite_heuristic_validity`** :
   - Exécute le solveur sur plusieurs fixtures (`single_teacher_single_slot.collomatique`, `consecutive_teachers_recursive.collomatique`, `consecutive_teachers_off.collomatique`, un cas avec liste de groupes libre `recompute: Some(...)`, et un cas volontairement infaisable) et vérifie systématiquement la validité via `ConfiguredColloscopeEvaluator`.
5. **`#[ignore]` benchmark détaillé** :
   - Affiche sur `examples/hogwarts.collomatique` et `synthetic_48s_5subj_16g_30w_hard_all_windows` : temps de presolve, ratio de déduplication (`original_constraints → presolved_constraints`), temps à la 1re solution, nœuds, backtracks, rollbacks, nœuds/s, meilleur score à 1 s / 3 s.
   - *Note pragmatique* : si le benchmark réel sur Hogwarts révèle un point de blocage précis sur l'heuristique (poids de demande, budget `epoch_backtrack_budget`, ordre de variables), c'est à **cette étape 4.3** (avant même de toucher à GTK4) que le réglage fin de l'heuristique dans `generic/ir-solver` est mesuré et validé !

#### Validation Étape 4.3
```bash
cargo test -p collomatique-constraints-colloscopes --test ir_heuristic_solve -- --nocapture
cargo test --release -p collomatique-constraints-colloscopes --test ir_heuristic_solve -- --ignored --nocapture
cargo clippy -p collomatique-ir-solver -p collomatique-constraints-colloscopes --no-deps --all-targets
```

---

### Étape 4.4 — Widget GTK4 `colloscope_minimap` (rendu vectoriel ultra-léger `gtk::Snapshot`)

#### Objectifs
1. Précalculer une fois par lancement une projection compacte `MinimapLayout` liant `(Parameters, ConfiguredIrModel)` aux coordonnées visuelles `(row = slot groupé par matière, col = semaine globale)`.
2. Construire un widget GTK4 dédié `ColloscopeMinimap` (sous-classe `gtk::Widget` avec `WidgetImpl::snapshot` utilisant exclusivement `gtk::Snapshot::append_color` — **jamais** `ColloscopeGridCanvas`, zéro Cairo, zéro Pango) garantissant **< 1 ms par frame**.
3. Supporter les deux modes d'affichage (`Exploration en direct` / `Meilleure solution`), le surlignage de l'époque courante, l'indication des conflits récents et une infobulle légère au survol.

#### Fichiers créés / modifiés
- **Modifiés** :
  - `colloscopes/gtk4/Cargo.toml` *(ajout `collomatique-model-ir = { path = "../../generic/model-ir" }`, `collomatique-ir-solver = { path = "../../generic/ir-solver" }`, et ajout de la feature `"sync"` à `tokio` pour `tokio::sync::mpsc` utilisé en 4.5)*
  - `colloscopes/gtk4/src/editor.rs` *(ajout `mod ir_solver;`)*
- **Créés** :
  - `colloscopes/gtk4/src/editor/ir_solver/mod.rs` *(squelette exposant `#[allow(dead_code)] pub mod minimap;` pour hygiène clippy intermédiaire, attribut retiré dès l'étape 4.5)*
  - `colloscopes/gtk4/src/editor/ir_solver/minimap.rs`

#### Détails techniques précis

##### 4.4.1 `MinimapLayout` (données pures, testables hors boucle GTK)
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinimapCellKind {
    /// Whole week has `interrogations == false`.
    NoInterrogationWeek,
    /// Subject excluded on this period, week pattern inactive, or no group list.
    Unavailable,
    /// Active interrogation cell with 1+ `GroupInInterrogation` base vars in the IR.
    Active {
        var_offset: u32,
        var_len: u16,
        max_groups: u16,
    },
}

#[derive(Debug, Clone)]
pub struct MinimapSubjectBand {
    pub subject_name: String,
    pub first_row: usize,
    pub row_count: usize,
    pub color_index: usize,
}

#[derive(Debug, Clone)]
pub struct MinimapRowInfo {
    pub subject_band: usize,
    pub slot_label: String, // ex. "M. Rogue — Lun 14h" (pour tooltip uniquement)
}

#[derive(Debug, Clone)]
pub struct MinimapColInfo {
    pub global_week: usize,
    pub period_index: usize,
    pub has_interrogations: bool,
    pub week_label: String, // ex. "S7"
}

#[derive(Debug, Clone)]
pub struct MinimapLayout {
    pub num_rows: usize,
    pub num_cols: usize,
    pub subjects: Vec<MinimapSubjectBand>,
    pub rows: Vec<MinimapRowInfo>,
    pub cols: Vec<MinimapColInfo>,
    /// Indices de colonnes où commence une nouvelle période (pour séparateur vertical).
    pub period_breaks: Vec<usize>,
    /// Matrice dense `row * num_cols + col`.
    pub cells: Vec<MinimapCellKind>,
    /// Table CSR plate des `BaseVarId` référencés par les cellules `Active`.
    pub cell_vars: Vec<BaseVarId>,
}
```
- **Construction `MinimapLayout::build(params: &Parameters, ir: &ConfiguredIrModel)`** :
  - Parcourt `params.subjects.ordered_subject_list` dans l'ordre exact d'affichage du colloscope (uniquement les matières ayant des créneaux), puis leurs créneaux dans l'ordre `params.slots.slots_for_subject(subject_id)`.
  - Parcourt `params.walk_weeks()` pour les colonnes et enregistre `period_breaks` à chaque transition de `PeriodId`.
  - Construit une table temporaire `(SlotId, GlobalWeek) → Vec<BaseVarId>` en un seul passage sur `ir.iter_base_vars()`, puis remplit la table CSR `cell_vars` et `cells`.
  - **Coût** : < 1 ms sur Hogwarts, calculé **une seule fois** au démarrage de la résolution.

##### 4.4.2 Palette catégorielle & rendu `gtk::Snapshot` (`ColloscopeMinimap`)
- `DisplayConfig` ne définit pas de couleur par matière ; `minimap.rs` fournit une palette catégorielle harmonieuse de 10 couleurs distinctes (deux variantes : thème clair et thème sombre via `adw::StyleManager::default().is_dark()`, vérifiées accessibles en contraste).
  - Dans `ColloscopeMinimap::new()`, connecter `adw::StyleManager::default().connect_dark_notify(...)` via une référence faible (`self.downgrade()`) pour appeler `widget.queue_draw()` instantanément lors d'un basculement clair/sombre en direct.
- **Widget `ColloscopeMinimap`** (sous-classe `gtk::Widget` via `glib::subclass::object::ObjectImpl` + `WidgetImpl`) :
  - Méthodes publiques :
    - `new() -> Self`
    - `set_layout(&self, layout: MinimapLayout)`
    - `set_live_snapshot(&self, snapshot: VisualSnapshot)`
    - `set_best_solution(&self, base_states: Vec<BaseVarVisualState>)` *(les états `FixedRootZero`/`FixedRootPositive` sont préservés en combinant `base_values` avec le masque `root_fixed_mask` capturé sur le 1er snapshot racine)*
    - `set_view_mode(&self, mode: MinimapViewMode)` (`LiveExploration` | `BestSolution`)
  - **Rendu dans `WidgetImpl::snapshot(&self, snapshot: &gtk::Snapshot)`** :
    1. Calcul géométrique simple dans l'allocation `(width, height)` :
       - Marges fines (6 px), bande colorée matière à gauche (6 px), petits espaces entre blocs matières (3 px) et entre périodes (4 px).
       - Taille de cellule adaptative (`cell_w`, `cell_h`) pour que l'intégralité du colloscope tienne dans le widget sans scrollbar, avec un plancher lisible (`set_size_request(420, 220)`).
    2. **Marquage $O(1)$ des conflits** : tampon réutilisable `conflict_marks: Vec<u32>` + compteur `mark_gen: u32` : on marque `conflict_marks[var.index()] = mark_gen` pour les ≤ 32 variables de `conflict_vars` (aucune allocation, $O(1)$ par test).
    3. **Dessin par `snapshot.append_color(&rgba, &graphene::Rect)`** :
       - Fond de carte neutre + bandes de couleur matière à gauche.
       - Si mode `LiveExploration` et `current_visual_week == Some(col)` : bande verticale translucide accent (`rgba(53, 132, 228, 0.16)`) + barre d'accent en haut de la colonne (3 px).
       - Pour chaque cellule `(r, c)` :
         - `NoInterrogationWeek` : rectangle gris neutre discret (colonne sans colles).
         - `Unavailable` : rectangle très pâle / légèrement creusé.
         - `Active` : inspecter `cell_vars[offset..offset + len]` dans `active_states` :
           - Si `assigned_count > 0` : couleur de la matière, opacité modulée selon `assigned_count / max_groups` (entre `0.62` et `0.95`), légèrement désaturée si uniquement `FixedRootPositive` (période figée visible d'un coup d'œil !).
           - Si `assigned_count == 0` et au moins une variable `Unassigned` : fond neutre très discret (cellule pas encore décidée).
           - Si toutes les variables sont `Zero` / `FixedRootZero` : fond clair/sombre de cellule vide décidée.
           - Si `has_conflict` (en mode `LiveExploration`) : fin contour ou coin rouge (`rgb(224, 27, 36)`).
       - Séparateurs verticaux fins aux `period_breaks`.
  - **Infobulle au survol** (`set_has_tooltip(true)` + `connect_query_tooltip`) : hit-test $O(1)$ `(x, y) → (r, c)` affichant `Matière · Créneau · Semaine N · k groupe(s) affecté(s)` (aucun rendu texte dans `snapshot()`).

#### Tests unitaires de l'étape 4.4
- Tests purs (sans serveur d'affichage) sur `MinimapLayout::build` et une fonction pure `summarize_cell_state(&MinimapLayout, states, conflict_vars)` :
  - Document vide (`Parameters::default()`) → `0 × 0`, aucun panic.
  - `examples/hogwarts.collomatique` → nombre exact de colonnes = `params.count_weeks()`, nombre de lignes = nombre total de créneaux actifs, `period_breaks` cohérents, chaque cellule `Active` mappe ses `BaseVarId`, comptage `assigned_count` / `has_conflict` exact.

#### Validation Étape 4.4
```bash
cargo test -p collomatique-gtk4 --lib minimap
cargo check -p collomatique-gtk4 --all-targets
cargo clippy -p collomatique-gtk4 --no-deps --all-targets
```

---

### Étape 4.5 — Fenêtre du nouveau solveur (`ir_solver::Dialog`), extension de configuration & petit bouton dédié dans GTK4

#### Objectifs
1. Implémenter `ir_solver::config_extension::Extension` (plug-in pour `build_model::config_dialog::Dialog`) afin de réutiliser la modale transactionnelle de sélection des périodes / listes de groupes / paramètres avancés sans rien dupliquer ni modifier `config_dialog.rs`.
2. Implémenter la fenêtre non-modale `ir_solver::Dialog` intégrant `ColloscopeMinimap`, la bascule `Exploration en direct` / `Meilleure solution`, la barre de debug compacte, le bouton `Arrêter`, la confirmation de fermeture `adw::AlertDialog` si en cours, et le bouton `Importer la solution` / `Accepter la solution`.
3. Ajouter le **petit bouton dédié** juste à côté de **« Générer automatiquement »** dans `colloscopes/gtk4/src/editor/colloscope.rs`, et câbler l'importation sur le chemin existant `ColloscopeOutput::NewColloscope` → `ColloscopeUpdateOp::InstallColloscope`.

#### Fichiers créés / modifiés
- **Créés** :
  - `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`
  - `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`
- **Modifiés** :
  - `colloscopes/gtk4/src/editor/ir_solver/mod.rs` *(retrait du `#[allow(dead_code)]` temporaire de 4.4 et exposition de `config_extension`, `dialog`, `minimap`)*
  - `colloscopes/gtk4/src/editor/colloscope.rs`

#### Détails techniques précis

##### 4.5.1 `ir_solver::config_extension::Extension` (modale transactionnelle)
- Structure d'options légère `IrSolveOptions`:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum IrSolveStopMode {
      FirstSolution,
      Continuous,
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct IrSolveOptions {
      pub stop_mode: IrSolveStopMode,
      /// `None` = sans limite (arrêt manuel), sinon limite en secondes (ex. 10, 30, 60).
      pub time_limit_secs: Option<u64>,
  }
  ```
  *(Défaut : `Continuous`, `time_limit_secs: None` — l'utilisateur observe la miniature, voit la 1re solution apparaître, peut l'importer immédiatement ou laisser optimiser et cliquer sur Arrêter.)*
- Implémente `crate::editor::build_model::ConfigExtension` avec `WINDOW_TITLE = "Configuration du solveur heuristique (IR)"` :
  - Deux boutons liés (`linked`) : **« Optimisation continue »** / **« Première solution »**.
  - Un sélecteur compact de limite de temps (`Sans limite` / `10 s` / `30 s` / `60 s`, sensible uniquement en mode continu).
- Instancié dans `colloscope.rs` sous l'alias `type IrConfigDialog = config_dialog::Dialog<ir_solver::config_extension::Extension>;` — **zéro modification de `config_dialog.rs`**.

##### 4.5.2 Fenêtre non-modale `ir_solver::Dialog` (`dialog.rs`)
- **Cycle de vie & état** :
  - `adw::Window` avec `set_modal: false`, `set_default_size: (760, 520)`, `set_resizable: true`.
  - État de la résolution :
    - `BuildingIr` : spinner + message « Construction du modèle IR… » (~100 ms sur Hogwarts) dans le thread worker.
    - `Running` : worker en cours sur `HeuristicSolver::solve_with_events`.
    - `Finished(SolveStatus)` : terminé (`FirstSolutionFound`, `Stopped`, `Exhausted`, `Infeasible`).
    - `Failed(String)` : erreur lors de `build_ir` ou du décodage.
  - **Thread worker + backpressure** :
    - Au message `DialogInput::Start { config, options, params, colloscope }` :
      1. Crée un `CancelToken::new()` et un canal `tokio::sync::mpsc::channel::<WorkerMsg>(16)` (requiert feature `"sync"` de `tokio` ajoutée en 4.4).
      2. Lance `std::thread::spawn` qui :
         - Appelle `config.build_ir(&inner_data, &mut |_| {})`.
         - **Vérifie immédiatement `if cancel.is_cancelled() { return; }`** juste après `build_ir` (évite de lancer la recherche si l'utilisateur a fermé la fenêtre pendant les ~100 ms de build).
         - En cas de succès, construit `MinimapLayout::build(&params, &ir)` et envoie `WorkerMsg::Ready { layout, ir_stats }` (via `blocking_send`).
         - Convertit `options` en `HeuristicConfig` (avec graine tirée via `rand::random::<u64>()`).
         - Appelle `solve_configured_ir(&ir, &params, &heuristic_cfg, &cancel, |ev| ...)`:
           - `IrSolverEvent::Snapshot(s)` → conserve le dernier snapshot en local dans le worker (`last_snapshot = Some(s.clone())`) et l'envoie via `let _ = tx.try_send(WorkerMsg::Snapshot(s));` (**jamais bloquant** !).
           - `IrSolverEvent::Incumbent(sol)` → décode immédiatement le `Colloscope` dans le worker via `decode_ir_solution(&params, &ir, &fixed_group_lists, &sol.base_values)` et envoie `WorkerMsg::Incumbent { solution: sol, colloscope }` via `blocking_send` (**jamais perdu** !).
           - `IrSolverEvent::Finished(outcome)` → envoie `WorkerMsg::Finished { outcome, final_snapshot: last_snapshot.take() }` via `blocking_send` (**jamais perdu**, garantissant que l'état visuel final de la miniature est toujours à jour même si un `try_send` précédent a été droppé !).
      3. Côté Relm4 (`sender.command`), une boucle `while let Some(msg) = rx.recv().await` relaie les messages vers `DialogCommandOutput`, s'arrêtant proprement à la fermeture du canal.
  - **Parité UX avec `run_solver::Dialog` & `adw::AlertDialog`** :
    - Suivre `pending_close: bool` (posé à `true` lorsque l'utilisateur clique sur **« Accepter la solution »** une fois la recherche terminée : la fenêtre ne se ferme qu'à réception d'`ImportOutcome(Ok(()))`, et reste ouverte en affichant une alerte `adw::AlertDialog` si `ImportOutcome(Err(msg))` survient).
    - Conserver un garde `close_confirm_open: bool` empêchant d'ouvrir deux boîtes `adw::AlertDialog` de confirmation de fermeture simultanées (ex. clic rapide sur Fermer + `Escape` / croix WM).
    - Mémoriser `root_fixed_mask: Vec<bool>` depuis le premier snapshot reçu (`FixedRootZero` / `FixedRootPositive`) afin que la construction de `best_states` pour le mode **« Meilleure solution »** préserve fidèlement l'aspect visuel des périodes figées.
    - Émettre `IrSolverDialogOutput::PresentParent` à la fermeture (et relayer `PresentParent` depuis `ir_config_dialog` également) vers `ColloscopeInput::PresentParent` (important sous Windows pour ramener la fenêtre principale au premier plan).
  - **HeaderBar** :
    - `pack_start`: bouton **« Fermer »** (`connect_clicked => CloseRequest`). Si `is_running`, affiche une confirmation `adw::AlertDialog` (« La résolution heuristique en cours sera interrompue… » / Annuler / Interrompre et fermer) ; sinon annule le token et ferme immédiatement.
    - `title_widget`: `adw::WindowTitle` affichant le titre (`"Solveur heuristique"` / `"Solveur heuristique N"`) et en sous-titre le statut + durée écoulée.
    - `pack_end`:
      - Bouton **« Arrêter »** (visible uniquement quand `is_running`, appelle `cancel.cancel()` sans fermer la fenêtre pour permettre d'inspecter et d'accepter la meilleure solution trouvée).
      - Bouton **« Importer la solution »** (si en cours) / **« Accepter la solution »** (si terminé), classe `suggested-action`, sensible ssi `best_colloscope.is_some() && !import_redundant`.
  - **Barre de contrôle (au-dessus de la miniature)** :
    - À gauche : indicateur de statut (spinner si actif, coche verte si solution trouvée, icône erreur si infaisable/échec) + meilleur score (`Score : 14 200.0` ou `Aucune solution pour l'instant`).
    - À droite : paire de `gtk::ToggleButton` liés (`linked`) : **« Exploration en direct »** | **« Meilleure solution »** (ce dernier sensible dès qu'une solution existe).
  - **Zone centrale** : carte (`add_css_class: "card"`, `hexpand: true`, `vexpand: true`) contenant `ColloscopeMinimap`.
  - **Bandeau de debug compact (pied de fenêtre)** :
    - Police `caption` + `numeric` (chiffres tabulaires), sur une bande discrète (ou repliable via bouton bascule `"Debug"`, affiché par défaut pour l'expérimentation Plan 4) :
      - `Époque : Semaine 12 / 30` (ou `Groupes : Classe`)
      - `Nœuds : 18 420 (46 k/s)` · `Backtracks : 412` · `Rollbacks : 3` · `Restarts : 2`
      - `Solutions : 4` · `Contraintes : 6 840 / 27 274`
  - **Nettoyage garanti sur `Drop` / `Close`** : appeler `cancel.cancel()` dès la fermeture (ou destruction de la fenêtre) pour que le thread worker termine en quelques microsecondes sans jamais survivre à la fenêtre.

##### 4.5.3 Petit bouton dédié & câblage dans `colloscopes/gtk4/src/editor/colloscope.rs`
1. **Placement exact du bouton** (ligne ~784, juste après le bouton `suggested-action` « Générer automatiquement » qui reste **100 % inchangé**) :
   ```rust
   gtk::Button {
       set_icon_name: "applications-engineering-symbolic",
       set_valign: gtk::Align::Center,
       set_tooltip_text: Some(
           "Nouveau solveur heuristique (IR) avec miniature temps réel",
       ),
       connect_clicked => ColloscopeInput::IrSolveColloscopeClicked,
   },
   ```
   - Petit bouton icône discret, cohérent visuellement avec les contrôles d'en-tête, visible dans la même boîte (`model.has_colloscope_grid() || model.has_group_lists()`).
2. **État & messages ajoutés dans `Colloscope`** :
   - Champs :
     - `ir_config_dialog: Controller<IrConfigDialog>` (réutilise `self.solve_config`, ou copie propre synchronisée)
     - `ir_solve_options: ir_solver::IrSolveOptions`
     - `ir_solves: BTreeMap<SolveId, IrSolveInstance>` (contenant `dialog: Controller<ir_solver::Dialog>` et `incumbent: Option<Colloscope>`)
   - Messages `ColloscopeInput` :
     - `IrSolveColloscopeClicked` → ouvre `self.ir_config_dialog` avec `(self.solve_config.clone(), self.ir_solve_options, self.params.clone(), self.colloscope.clone())`
     - `IrConfigAccepted(SolveConfig, ir_solver::IrSolveOptions, Parameters)` → mémorise `solve_config` + `ir_solve_options`, alloue un `SolveId` sur `self.next_solve_id`, ouvre `ir_solver::Dialog` (sans parent transient, non modal) et envoie `Start`
     - `IrConfigCancelled` → no-op
     - `IrSolveIncumbent(SolveId, Colloscope)` → met à jour `instance.incumbent` et pousse `SetImportRedundant`
     - `IrSolveResult(SolveId, Colloscope)` → émet directement **`ColloscopeOutput::NewColloscope(id, colloscope)`** (exactement le même chemin que le solveur legacy !)
     - `IrSolverClosed(SolveId)` → retire de `self.ir_solves` et appelle `instance.dialog.widget().destroy()`
     - Relai de `PresentParent` depuis `ir_config_dialog` et chaque `ir_solver::Dialog` vers `ColloscopeInput::PresentParent` (cohérent avec `config_dialog` et `run_solver::Dialog`).
   - Routage de `ColloscopeInput::SolverInstallOutcome(id, outcome)` : cherche dans `self.solves.get(&id)` puis `self.ir_solves.get(&id)` et transfère `ImportOutcome`.
   - Dans `ColloscopeInput::Update(...)` : recalcule aussi `SetImportRedundant` pour chaque fenêtre ouverte dans `self.ir_solves`.
   - Dans `ColloscopeInput::ResetSolveConfig` : réinitialise également `self.ir_solve_options = Default::default()`.

#### Validation Étape 4.5 (et validation finale du Plan 4)
```bash
cargo test --workspace
cargo test -p collomatique-ir-solver --features serde
cargo clippy -p collomatique-ir-solver -p collomatique-constraints-colloscopes -p collomatique-gtk4 --no-deps --all-targets
```
*(Note : cibler explicitement les crates touchées avec `--no-deps --all-targets` afin de ne pas être bruité par les avertissements clippy préexistants dans `state-colloscopes/src/non_empty_range.rs` et `rooms/rooms/src/parsing.rs`.)*

Vérification manuelle interactive (`cargo run -p collomatique-gtk4 -- examples/hogwarts.collomatique` ou `cargo rr`) :
1. Vérifier que le bouton **« Générer automatiquement »** fonctionne exactement comme avant (legacy 100 % intact).
2. Cliquer sur le **petit bouton dédié** juste à côté :
   - La modale de configuration s'ouvre avec périodes, listes de groupes, paramètres avancés et options heuristiques ; `Annuler` / `Escape` ne modifie rien.
   - Cliquer sur **Valider** : la fenêtre non-modale « Solveur heuristique » s'ouvre, la miniature se remplit semaine par semaine en temps réel (~15 Hz), la colonne d'époque avance, les compteurs debug se mettent à jour sans figer l'UI.
   - Basculer entre **« Exploration en direct »** et **« Meilleure solution »** dès la 1re solution trouvée.
   - Cliquer sur **« Arrêter »** : la recherche s'arrête instantanément en conservant la meilleure solution.
   - Cliquer sur **« Accepter la solution »** : le colloscope s'installe en une unique opération annulable (`Ctrl+Z` / `Ctrl+Y` restaure l'état précédent), et le bandeau de vérification en mémoire affiche **« Colloscope valide »** (0 problème) !
   - Tester la fermeture pendant une recherche active → confirmation `adw::AlertDialog` → arrêt propre sans fuite de thread.

---

## 5. Risques, cas limites & leviers d'ajustement

| Risque / Cas limite | Stratégie de mitigation intégrée au Plan 4 |
|---|---|
| **Famine de capacité en début de bloc** (`OnceForEveryBlockOfWeeks` / `ExactlyPeriodic` : mettre `0` en semaine 0 et bloquer en semaine 1) | Pression de demande inter-époques dans `objective.rs` (priorise `1` quand la variable couvre une contrainte `>=` / `==` non satisfaite) + rollback inter-époques à profondeur croissante + apprentissage `dom/wdeg`. |
| **Listes de groupes libres (`StudentInGroup` non spécialisées)** | Époques dédiées par liste libre (générées côté `constraints-colloscopes`, jamais codées en dur dans `ir-solver`) ; propagation bidirectionnelle complète sur `BoolDot` (`StudentAtInterrogation`), `BoolOr` (`GroupHasStudents`), `Implies` (`StudentsPerGroupMin`), et rollback possible vers l'époque groupes si une semaine bloque. |
| **Modèle infaisable (racine ou profond)** | `ConstraintExpr::Infeasible` et conflits au niveau 0 renvoient `SolveStatus::Infeasible` instantanément ; une infaisabilité profonde sans solution retourne `Stopped` sur limite de temps / arrêt manuel (la preuve globale d'infaisabilité reste le rôle de CoinCBC au Plan 5). |
| **Variables entières à grand domaine (`VarKind::Int`)** | Propagation d'intervalles en `i128` (sans overflow) et branchement par bissection `[lb, mid]` / `[mid + 1, ub]` (jamais d'énumération linéaire naïve sur un grand domaine). |
| **Surcharge de la boucle UI GTK4 pendant la recherche** | Throttling côté solveur (15 Hz, test d'horloge tous les 256 nœuds) + canal borné (capacité 16) avec `try_send` sur `Snapshot` (drop silencieux des frames en retard) et `blocking_send` sur `Incumbent`/`Finished` + rendu pur `gtk::Snapshot::append_color` (< 1 ms/frame). |
| **Compatibilité WASM (`wasm32-unknown-unknown`)** | Zéro dépendance C / OS / `tokio` dans `generic/ir-solver` ; horloge abstraite dans `clock.rs` (`#[cfg(target_arch = "wasm32")]`) ; PRNG pur Rust embarqué dans `rng.rs`. |
| **Portabilité icônes / thèmes (Linux & Windows, clair & sombre)** | Icône `"applications-engineering-symbolic"` déjà utilisée dans `editor.rs` ; palette catégorielle de la miniature adaptée dynamiquement à `adw::StyleManager::default().is_dark()`. |

---

## 6. Critères d'acceptation globaux du Plan 4

1. **`generic/ir-solver` (`collomatique-ir-solver`)** est une crate 100 % Rust pur (compatible WASM, zéro dépendance à `ilp-modeler`, `strategies`, `collo-cbc` ou `tokio`), couvrant de façon saine et testée **les 3 variantes de `ConstraintExpr`** et **les 8 variantes de `ExtraDef`**, sur `VarKind::Bool` et `VarKind::Int`.
2. **Zéro règle métier dupliquée** : le solveur opère exclusivement sur `IrModel` + `EpochPlan` générique ; l'hypothèse « époque 0 = groupes » n'existe pas dans `generic/ir-solver`.
3. **Exactitude garantie** : toute solution émise comme `Incumbent` est validée par `CompiledEvaluator::is_feasible` (0 violation dure) et porte son score exact `CompiledEvaluator::eval_objective`.
4. **Validation sur données réelles** : `examples/hogwarts.collomatique` (toutes périodes et période partielle avec ancres/cross-period) et la suite de fixtures sont résolus avec 0 violation vérifiée par `ConfiguredColloscopeEvaluator`.
5. **Miniature temps réel & ergonomie GTK4** : un petit bouton dédié à côté de **« Générer automatiquement »** ouvre la configuration transactionnelle (`config_dialog`) puis la fenêtre non-modale `ir_solver::Dialog` affichant `ColloscopeMinimap` fluide à ~15 Hz (< 1 ms/frame), la bascule `Exploration en direct` / `Meilleure solution`, la barre de debug compacte, l'arrêt instantané et l'importation en une seule opération annulable (`InstallColloscope`, 0 nouvelle op).
6. **Frontière *Strangler* intacte** : le bouton legacy **« Générer automatiquement »**, `run_solver.rs`, `loading_dialog.rs`, `config_dialog.rs`, `generic/strategies`, `generic/rpc*`, `generic/subprocesses`, `colloscopes/ops`, `colloscopes/python` et `rooms/*` ne subissent aucune régression.
7. **Vérifications propres** : `cargo test --workspace` et `cargo clippy -p collomatique-ir-solver -p collomatique-constraints-colloscopes -p collomatique-gtk4 --no-deps --all-targets` passent sans erreur ni avertissement.
