# Plan 4c — Optimisation *anytime* par LNS (*Ruin & Recreate*) post-incumbent dans `generic/ir-solver`

*Date : 28 décembre 2026 — Suite directe de [`docs/plans/plan4b_ir_solver_heuristics.md`](plan4b_ir_solver_heuristics.md) (terminé). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md) (§5.1, §5.2, §5.5, §6 Plan 4c).*

---

## 1. Résumé exécutif, diagnostic & invariants de périmètre

### Objectif

Transformer le mode *anytime* (`stop_on_first_solution == false`) de **`collomatique-ir-solver`** (`generic/ir-solver`) afin qu'une fois la première solution faisable vérifiée trouvée, le solveur ne se contente plus de jeter toute la grille pour relancer des recherches constructives complètes bruitées depuis l'époque 0, mais exécute une boucle **LNS adaptative (*Adaptive Large Neighborhood Search — Ruin & Recreate*)** 100 % générique sur `IrModel` :
1. **Scoring exact des points chauds d'objectif** (*Hotspot Scoring*, zéro allocation) à partir de la solution de travail et d'une évaluation explicite `CompiledEvaluator::eval_extras` sur `EvalScratch` réutilisé dès que `working_values` change (regret réductible exact par atome, agrégé par époque, par couplage inter-époques et par variable de base) ;
2. **Portefeuille d'opérateurs de destruction génériques adaptés aux CSP serrés (marge 0 %)** :
   - **Fenêtre d'époques chaude** (`EpochWindow`) : libérer $k$ époques consécutives ($k$ adaptatif, démarrant à 2 pour permettre les échanges au sein d'un bloc bi-hebdomadaire et à travers ses frontières), tirées proportionnellement au coût des points chauds ;
   - **Cluster point chaud + couplage 1–2 sauts dans le graphe de contraintes** (`HotspotCluster`) : partir des atomes d'objectif les plus pénalisés et étendre par contraintes courtes serrées (demandes `coeff < 0` + capacités/mutexes `coeff > 0` actifs dans l'incumbent) pour découvrir automatiquement des chaînes d'éjection / échanges faisables même à 0 % de marge ;
   - **Paire d'époques distantes** (`DistantEpochPair`) : libérer deux époques non adjacentes $(e_1, e_2)$ ($|e_2 - e_1| \ge 2$) issues d'atomes d'objectif longue portée pénalisés (ex. rotations annuelles / équilibrages pluri-périodes), atteignant des échanges inaccessibles aux fenêtres contiguës ;
   - **Échappement constructif périodique** (*Diversified Escape*) : après stagnation LNS, effectuer un `global_restart` constructif pour explorer un nouveau bassin d'attraction ;
3. **Moteur de réparation réversible sur `Propagator` + `BoundTrail` + `SearchEngine`** :
   - Épinglage (*pinning*) en lot au niveau dédié `LNS_PIN_LEVEL = 1`, une seule passe `propagate`, réparation multi-solutions bornée sur les seules époques actives avec **visibilité complète de l'objectif sur les époques futures épinglées** (`eval_var_all_atoms`), perturbation ciblée des points chauds, et restauration bit-exacte au niveau 0 (`undo_to_level_rewinding(0)`) après chaque tentative ;
   - Distinction **solution de travail (`working_values`) vs meilleure solution (`best_solution`)** autorisant les mouvements neutres sur plateaux (*sideways moves*) tout en maintenant la stricte monotonie des `IrSolverEvent::Incumbent` ;
4. **Télémétrie légère (`SolverPhase`, `lns_iterations`, `lns_improvements`)** remontée proprement dans `VisualSnapshot` / `SolverStats` et affichée sobrement dans `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`.

### Diagnostic des limites du mode *anytime* post-Plan 4b

Le Plan 4b a résolu le verrou de la **faisabilité** (première solution rapide sur les modèles serrés à blocs couplés, goulots journaliers, quotas annuels et pauses décalées). En revanche, l'inspection de `generic/ir-solver/src/search.rs:360-402` montre pourquoi l'optimisation *anytime* plafonne rapidement après la première solution :

1. **Redémarrage complet destructif** (`search.rs:399-401`) :
   - Dès qu'une solution complète est atteinte en mode *anytime*, `SearchEngine` appelle immédiatement `self.global_restart(...)`, qui détruit 100 % des 15–30 époques valides et repart de l'époque 0 avec du bruit aléatoire.
   - Or améliorer un coût localisé sur 2 semaines (ou un déséquilibre de rotation entre deux semaines distantes) en reconstruisant aléatoirement 30 semaines de zéro a une probabilité exponentiellement faible de conserver les 28 autres bonnes semaines tout en corrigeant le défaut ciblé.
2. **Cécité constructive envers l'objectif aval** (`objective.rs:98-109`) :
   - Pendant la construction époque par époque, `ObjectiveIndex::var_atoms` filtre sur `atom.max_epoch <= var_epoch[b]`. Lorsqu'on décide l'époque `e`, le solveur ignore les pénalités qui ferment en `e + 1` (ex. `AvoidTwiceInARow` avec la semaine suivante) ou sur l'année (`TeacherRotation`, `SlotRotation`).
   - En LNS, les époques futures non détruites sont **déjà épinglées** (`lb == ub`) au niveau `LNS_PIN_LEVEL = 1` : la réparation peut donc évaluer le **coût exact** des atomes couplés aux époques futures déjà fixées !
3. **Absence de ciblage des zones pénalisées** :
   - Sans décomposition du regret par atome d'objectif et par époque, la recherche dépense autant d'effort sur les 80 % du planning déjà sans pénalité que sur les quelques époques/variables responsables de l'essentiel du score.

### Invariants de périmètre (STRICT)

- **100 % générique & agnostique du domaine dans `generic/ir-solver`** : aucune notion de « matière », « créneau », « groupe », « professeur » ou « semaine » dans `collomatique-ir-solver`. Tous les opérateurs de destruction, de scoring de points chauds et de réparation s'expriment uniquement sur `IrModel`, `CompiledProblem`, `ObjectiveIndex`, `BoundTrail` et `CompiledEvaluator`.
- **100 % Rust pur, WASM-compatible, zéro nouvelle dépendance** : `generic/ir-solver/Cargo.toml` reste strictement inchangé (`collomatique-model-ir`, `thiserror`, `serde` optionnel).
- **Zéro surcoût sur le temps à la 1re solution (`stop_on_first_solution == true`)** :
  - `LnsState` est initialisé **paresseusement** (`Option<LnsState>`) uniquement lorsqu'un premier incumbent est atteint en mode *anytime* avec `lns_enabled == true` et un objectif non vide (`!obj_index.atoms.is_empty()`).
  - En mode `stop_on_first_solution: true`, LNS n'est jamais alloué ni exécuté (0 itération LNS, 0 octet alloué).
- **Zéro allocation tas dans la boucle chaude LNS** :
  - Toutes les tables de travail (`working_values`, `cand_values`, `best_cand_values`, `free_mask`, `atom_regret`, `hot_atoms`, `cross_hot_atoms`, `epoch_score`, `cross_epoch_score`, `var_score`, `active_epochs`, `free_epochs`, files BFS/générations) sont préallouées une seule fois à l'initialisation de `LnsState` et réutilisées en place.
- **Sûreté absolue des statuts terminaux et des solutions** :
  - `self.search_incomplete = true` est posé **inconditionnellement** avant la moindre itération LNS : `SolveStatus::Infeasible` et `SolveStatus::Exhausted` ne peuvent **JAMAIS** être retournés après LNS (`debug_assert!` existant dans `SearchEngine::finish`).
  - En mode chronologique exact (`choice_stack.is_empty() && !search_incomplete`), `SolveStatus::Exhausted` est retourné **avant** l'entrée en LNS (zéro régression sur les preuves exactes).
  - Lorsque `max_restarts == Some(0)`, le solveur s'arrête immédiatement après le premier incumbent (0 restart, 0 itération LNS).
  - Lorsque seul `max_restarts: Some(m)` borne la recherche (sans `time_limit_ms` ni `max_nodes`), chaque manche LNS est bornée en itérations avant de rendre la main à `global_restart` (qui incrémente `stats.restarts`), garantissant la terminaison stricte.
  - Tout candidat réparé par LNS est vérifié exactement par `CompiledEvaluator::{is_feasible, eval_objective}` avant toute acceptation ou émission d'`IrSolverEvent::Incumbent`.
- **Rétrocompatibilité publique & `serde` + conformité `AGENTS.md`** :
  - Tous les nouveaux champs de `HeuristicConfig`, `SolverStats` et `VisualSnapshot` portent `#[cfg_attr(feature = "serde", serde(default ...))]` afin de préserver la désérialisation d'anciens flux JSON.
  - Tous les champs existants conservent leurs noms, types et valeurs par défaut.
  - Côté GTK4 (`colloscopes/gtk4/src/editor/ir_solver/dialog.rs`), seule l'affichage de télémétrie en lecture seule (sous-titre de phase + compteur LNS dans le bandeau debug) est enrichi ; zéro nouvelle modale, zéro nouveau bouton, zéro opération `collomatique-ops` (parité Python automatiquement préservée).
- **Hors périmètre** : évaluateur incrémental *dirty-DAG*, recuit simulé à très haute fréquence, backend CoinCBC direct (Plan 5), suppression de l'ancien moteur `strategies` (Plan 6).

---

## 2. Séquence d'étapes atomiques commitables

Chaque étape est autonome, testable, revoyable et passe `cargo test --workspace` + `cargo clippy --workspace --all-targets` sans avertissement.

| Étape | Fichiers modifiés | Commit logique |
|---|---|---|
| **4c.1** | `generic/ir-solver/src/types.rs`, `generic/ir-solver/src/lib.rs`, `generic/ir-solver/src/objective.rs`, `generic/ir-solver/src/search.rs`, `colloscopes/gtk4/src/editor/ir_solver/{dialog.rs, minimap.rs}` | Contrats publics LNS (`SolverPhase`, champs `lns_*` dans `HeuristicConfig`/`SolverStats`/`VisualSnapshot` avec `serde(default)`), enrichissement `ObjectiveIndex` (`min_epoch`, `best_contrib`, CSR `all_var_atoms` / `atom_vars` / `atom_epochs`, `eval_var_all_atoms`), et télémétrie LNS légère dans `ir_solver::Dialog` |
| **4c.2** | `generic/ir-solver/src/lns.rs` *(nouveau)*, `generic/ir-solver/src/lib.rs` | Module `lns` pur Rust zéro-alloc : scoring exact des points chauds (`recompute_hotspots`), 3 opérateurs génériques de destruction (`EpochWindow`, `HotspotCluster` à couplage 1–2 sauts, `DistantEpochPair`), sélection adaptative ALNS, sélection de perturbation ciblée, et politique d'acceptation `working_values` / plateaux |
| **4c.3** | `generic/ir-solver/src/search.rs`, `generic/ir-solver/src/lns.rs` | Moteur de réparation réversible (`LNS_PIN_LEVEL = 1`, `base_level` dans CBJ/backtrack, réparation multi-solutions bornée avec `eval_var_all_atoms` et frontières d'époques épinglées, restauration bit-exacte niveau 0) + boucle anytime LNS avec échappements constructifs périodiques |
| **4c.4** | `generic/ir-solver/src/tests.rs` | Tests unitaires et d'intégration LNS : réversibilité bit-exacte du trail, sûreté (`Exhausted`/`Infeasible`/`stop_on_first_solution`/`max_restarts: Some(0)`/`CancelToken`/objectif vide), et benchmarks synthétiques `IrBuilder` prouvant le gain objectif net de LNS face aux redémarrages aléatoires purs à budget égal |
| **4c.5** | `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` | Validation d'intégration & comparatif *anytime* (`lns_enabled: true` vs `false`, score `1st / 1s / 3s`) sur `examples/hogwarts.collomatique` (groupes fixés & libres), `synthetic_48s` et `tight_coupled_synthetic_33s` + non-régression complète du workspace |

---

## 3. Détail étape par étape

---

### Étape 4c.1 — Contrats de télémétrie, index objectif complet (`ObjectiveIndex`) & affichage GTK4 léger

#### Objectifs
1. Ajouter les contrats publics nécessaires au LNS (`SolverPhase`, options LNS dans `HeuristicConfig`, compteurs `lns_iterations`/`lns_improvements` dans `SolverStats`, champ `phase` dans `VisualSnapshot`) en garantissant la rétrocompatibilité `serde`.
2. Étendre `ObjectiveIndex` et `ObjEvalScratch` (`objective.rs`) en réutilisant le `DependencyGraph` **déjà calculé** dans `ObjectiveIndex::build` pour exposer en CSR plat :
   - `atom_vars(atom_idx)` (empreinte complète de variables de base d'un atome),
   - `atom_epochs(atom_idx)` (époques distinctes triées touchées par un atome),
   - `all_var_atoms(node)` (tous les atomes d'objectif dépendant de `node`, **sans** filtre `atom.max_epoch <= var_epoch[b]`),
   - `ObjectiveAtom::{min_epoch, best_contrib}` (borne inférieure exacte statique de contribution pour calculer un regret non négatif),
   - `ObjEvalScratch::eval_var_all_atoms(...)` (sonde marginale complète pour la phase de réparation LNS).
3. Mettre à jour les 4 constructeurs littéraux de `VisualSnapshot` dans `colloscopes/gtk4` et enrichir sobrement le sous-titre / bandeau debug de `ir_solver::Dialog` afin que le workspace compile et passe tous les tests dès ce premier commit.

#### Fichiers modifiés
- `generic/ir-solver/src/types.rs`
- `generic/ir-solver/src/lib.rs`
- `generic/ir-solver/src/objective.rs`
- `generic/ir-solver/src/search.rs` *(initialisation de `phase: SolverPhase::Constructive` dans `SearchEngine` et `build_snapshot`)*
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`
- `colloscopes/gtk4/src/editor/ir_solver/minimap.rs`

#### Spécification technique précise

##### 4c.1.1 Contrats publics (`types.rs` & `lib.rs`)
1. Nouvel enum `SolverPhase` (réexporté dans `lib.rs`) :
   ```rust
   /// High-level search phase reported in [`VisualSnapshot`].
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
   #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
   pub enum SolverPhase {
       /// Constructive epoch-by-epoch search (finding initial solution or diversified escape).
       #[default]
       Constructive,
       /// Post-incumbent Large Neighborhood Search (Ruin & Recreate) polishing the incumbent.
       Lns,
   }
   ```
2. Enrichissement de `SolverStats` (`types.rs`) :
   ```rust
   #[cfg_attr(feature = "serde", serde(default))]
   pub lns_iterations: u64,
   #[cfg_attr(feature = "serde", serde(default))]
   pub lns_improvements: u64,
   ```
   *(Initialisés à `0` par `Default`.)*
3. Enrichissement de `VisualSnapshot` (`types.rs`) :
   ```rust
   #[cfg_attr(feature = "serde", serde(default))]
   pub phase: SolverPhase,
   ```
4. Enrichissement de `HeuristicConfig` (`types.rs`) :
   ```rust
   const DEFAULT_LNS_ENABLED: bool = true;
   const DEFAULT_LNS_REPAIR_BACKTRACK_BUDGET: u64 = 256;

   #[cfg(feature = "serde")]
   fn default_lns_enabled() -> bool {
       DEFAULT_LNS_ENABLED
   }
   #[cfg(feature = "serde")]
   fn default_lns_repair_backtrack_budget() -> u64 {
       DEFAULT_LNS_REPAIR_BACKTRACK_BUDGET
   }
   ```
   Ajouter à `HeuristicConfig` :
   ```rust
   /// Enable post-incumbent Large Neighborhood Search (Ruin & Recreate) in anytime mode.
   /// Ignored when `stop_on_first_solution == true`.
   #[cfg_attr(feature = "serde", serde(default = "default_lns_enabled"))]
   pub lns_enabled: bool,
   /// Base backtrack budget per LNS repair attempt (must be >= 1).
   #[cfg_attr(feature = "serde", serde(default = "default_lns_repair_backtrack_budget"))]
   pub lns_repair_backtrack_budget: u64,
   ```
   Dans `HeuristicConfig::validate(&self)` :
   ```rust
   if self.lns_repair_backtrack_budget == 0 {
       return Err(SolveError::InvalidConfig(
           "lns_repair_backtrack_budget must be >= 1",
       ));
   }
   ```
   *Vérification d'impact workspace* : tous les 45+ appels existants à `HeuristicConfig { .. }` dans `ir-solver`, `constraints-colloscopes` et `gtk4` utilisent déjà `..Default::default()`, donc zéro appel existant n'est cassé.

##### 4c.1.2 Enrichissement CSR de `ObjectiveIndex` & `ObjEvalScratch` (`objective.rs`)
1. Étendre `ObjectiveAtom` :
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq)]
   pub struct ObjectiveAtom {
       pub node: NodeId,
       pub eff_weight: f64,
       pub min_epoch: usize,
       pub max_epoch: usize,
       /// Static minimum achievable contribution `eff_weight * bound` derived from
       /// `model.node_bounds(node)`, used to compute non-negative reducible regret
       /// `(eff_weight * val - best_contrib).max(0.0)` regardless of sign/offset.
       pub best_contrib: f64,
   }
   ```
   Calcul de `best_contrib`, `min_epoch` et `max_epoch` dans `ObjectiveIndex::build` :
   - Utiliser les bornes présolues `compiled.init_lb`/`compiled.init_ub` (plus serrées après absorption des contraintes unaires) pour les variables de base et les extras propagés (`compiled.extra_to_prop[e.index()]`), et `model.node_bounds(node)` (`generic/model-ir/src/model.rs:139`) pour les extras purement objectif :
     ```rust
     let (lo, hi) = match node {
         NodeId::Base(b) => (compiled.init_lb[b.index()], compiled.init_ub[b.index()]),
         NodeId::Extra(e) => match compiled.extra_to_prop[e.index()] {
             Some(pn) => (compiled.init_lb[pn.index()], compiled.init_ub[pn.index()]),
             None => {
                 let bounds = model.node_bounds(node);
                 (bounds.min, bounds.max)
             }
         },
     };
     let best_val = if eff_weight >= 0.0 { lo } else { hi };
     let raw_best = eff_weight * (best_val as f64);
     let best_contrib = if raw_best.is_finite() { raw_best } else { 0.0 };
     ```
   - Initialiser `min_epoch = usize::MAX` et `max_epoch = 0`, puis mettre à jour `min_epoch = min_epoch.min(ep); max_epoch = max_epoch.max(ep);` sur l'empreinte `dep_graph.node_footprint(node)` (garantie non vide par l'étape 1 de `ObjectiveIndex::build`).

2. Ajouter trois CSR plats à `ObjectiveIndex` (tous construits en une passe à partir du `dep_graph` déjà présent dans `ObjectiveIndex::build`) :
   ```rust
   /// Unfiltered CSR mapping each base variable to ALL objective atoms whose transitive
   /// footprint includes it (used during LNS repair when future epochs are already pinned).
   pub all_var_atoms_offsets: Vec<u32>,
   pub all_var_atoms: Vec<u32>,
   /// Per-atom CSR of base variables (`PropNodeId`) in the atom's transitive footprint.
   pub atom_vars_offsets: Vec<u32>,
   pub atom_vars: Vec<PropNodeId>,
   /// Per-atom CSR of sorted, deduplicated epoch indices touched by the atom's footprint.
   pub atom_epochs_offsets: Vec<u32>,
   pub atom_epochs: Vec<u32>,
   ```
   Avec accesseurs `#[inline]` en $O(1)$ :
   - `pub fn all_var_atoms(&self, node: PropNodeId) -> &[u32]`
   - `pub fn atom_vars(&self, atom_idx: usize) -> &[PropNodeId]`
   - `pub fn atom_epochs(&self, atom_idx: usize) -> &[u32]`

   *Note mémoire/temps* : sur `examples/hogwarts.collomatique` (12 231 atomes), la taille totale de `atom_vars` + `all_var_atoms` + `atom_epochs` reste inférieure à ~600 Ko et se construit en < 1 ms ; sur un modèle sans objectif (`synthetic_48s`), ces buffers sont vides (0 octet).

3. Factoriser `ObjEvalScratch::eval_atom_slice` (privé) et exposer :
   ```rust
   /// Evaluate the sum of ALL objective atoms touching `probe_var` (including atoms
   /// closing in later epochs, whose pinned variables already have singleton bounds).
   pub fn eval_var_all_atoms<B: Hash + Eq, E: Hash + Eq, C, O>(
       &mut self,
       model: &IrModel<B, E, C, O>,
       compiled: &CompiledProblem,
       state: &BoundTrail,
       obj_index: &ObjectiveIndex,
       probe_var: PropNodeId,
       probe_val: i64,
   ) -> f64
   ```
   qui appelle le même noyau `eval_node_with_gen` sur `obj_index.all_var_atoms(probe_var)`.
   *(Point clé : `base_node_val` dans `objective.rs:518-519` retourne déjà `lo` dès que `lo == hi`, donc toute variable épinglée dans une époque future est évaluée à sa valeur exacte !)*

##### 4c.1.3 Télémétrie légère dans GTK4 (`dialog.rs` & `minimap.rs`)
- Dans `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` :
  - `header_subtitle()` : dans le bras `DialogPhase::Running`, si `self.latest_snapshot.as_ref().is_some_and(|s| s.phase == SolverPhase::Lns)` afficher `"Amélioration locale (LNS)"`, sinon conserver `"Optimisation en cours"` / `"Recherche d'une solution…"`.
  - `debug_line_primary()` : si `phase == SolverPhase::Lns`, préfixer `"LNS · "` devant la chaîne d'époque (`"Époque : LNS · Semaine 4 (4/30)"`).
  - `debug_line_secondary()` : si `s.lns_iterations > 0`, ajouter en fin de ligne `format!("  ·  LNS : {} / {}", format_count(s.lns_improvements), format_count(s.lns_iterations))` (avec l'invariant strict `lns_improvements <= lns_iterations` garanti à chaque événement par l'étape 4c.3).
  - Mettre à jour le littéral `VisualSnapshot` du test `select_minimap_frame_handles_live_best_root_fixed_and_fast_finish` (`dialog.rs:1250`).
- Dans `colloscopes/gtk4/src/editor/ir_solver/minimap.rs` :
  - Mettre à jour les 3 littéraux `VisualSnapshot` de tests (`minimap.rs:1233, 1426, 1595`) avec `phase: SolverPhase::Constructive`.
  - **Aucune modification de rendu GPU nécessaire** : en mode LNS, les variables épinglées apparaissent déjà `Assigned`/`Empty`, les variables détruites `Unassigned`, et `current_visual_week` surligne la semaine en cours de réparation !

#### Tests unitaires & validation de l'étape 4c.1
- `types.rs` : mettre à jour `default_config_is_valid`, `config_validation_rejects_invalid_values` (`lns_repair_backtrack_budget: 0`), `serde_json_roundtrip_for_public_types` + ajouter `serde_backward_compat_deserializes_legacy_payload_without_lns_fields` (désérialisation d'un JSON pré-4c sans champs `lns_*` ni `phase`).
- `objective.rs` :
  - `objective_index_builds_atom_vars_epochs_all_var_atoms_and_best_contrib` (vérifie poids positifs, poids négatifs type sac à dos, bornes `Int` signées, atomes mono-époque et multi-époques).
  - `eval_var_all_atoms_sees_pinned_future_epoch_penalties` (vérifie qu'à l'époque 0, `eval_var_atoms` ignore un atome fermant en époque 2, alors que `eval_var_all_atoms` renvoie son coût exact lorsque l'époque 2 est épinglée sur `BoundTrail`).
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-ir-solver --features serde
  cargo test -p collomatique-gtk4 --lib editor::ir_solver
  cargo clippy --workspace --all-targets
  ```

---

### Étape 4c.2 — Module `lns.rs` : Scoring de points chauds, 3 opérateurs génériques de destruction & adaptation ALNS

#### Objectifs
1. Implémenter un module autonome `generic/ir-solver/src/lns.rs` 100 % pur Rust, générique et **zéro allocation en boucle chaude**.
2. Implémenter le **scoring exact des points chauds** (`recompute_hotspots`) à partir des `working_values` et de `eval_scratch.extra_values()` (regret non négatif par atome, agrégé par époque, par couplage longue portée et par variable de base).
3. Implémenter les **3 opérateurs de destruction complémentaires** (`EpochWindow`, `HotspotCluster` avec expansion couplée 1–2 sauts dans le graphe de contraintes, `DistantEpochPair`), la sélection adaptative ALNS (`op_weights`), la sélection des variables de perturbation ciblée (`phase_flip`), et la politique d'acceptation (`working_values` vs `best_solution` + plateaux).

#### Fichiers modifiés
- `generic/ir-solver/src/lns.rs` *(nouveau)*
- `generic/ir-solver/src/lib.rs` *(déclaration `pub mod lns;`)*

#### Spécification technique précise

##### 4c.2.1 Constantes & types de `lns.rs`
```rust
/// Dedicated BoundTrail decision level holding pinned incumbent variables during an LNS repair.
pub(crate) const LNS_PIN_LEVEL: usize = 1;

/// Maximum constraint arity traversed during coupled cluster expansion so global
/// annual aggregates (e.g. 200+ terms) do not explode the local cluster.
const MAX_COUPLED_CONSTRAINT_ARITY: usize = 48;

/// Maximum number of free variables targeted by a single HotspotCluster destroy.
const MAX_CLUSTER_VARS: usize = 480;
/// Minimum number of free variables targeted by a HotspotCluster destroy (clamped to total_free_vars).
const MIN_CLUSTER_VARS: usize = 16;

/// Consecutive LNS iterations without strictly improving `best_solution` before
/// snapping a drifted `working_values` back to `best_solution`.
pub(crate) const LNS_STAGNANT_HALF_RESET: u64 = 12;
/// Consecutive LNS iterations without strictly improving `best_solution` before
/// escaping to a full diversified constructive restart.
pub(crate) const LNS_STAGNANT_ESCAPE_THRESHOLD: u64 = 24;
/// Hard per-round cap applied ONLY when `config.max_restarts.is_some()` so restart-bounded
/// runs always make forward progress on `stats.restarts` and terminate strictly.
pub(crate) const LNS_MAX_ITERS_PER_BOUNDED_ROUND: u64 = 64;

/// Maximum feasible solutions explored inside a single LNS repair attempt before rewinding.
pub(crate) const MAX_SOLUTIONS_PER_REPAIR: usize = 4;
/// Gentle cyclic repair noise schedule (index = `lns_iterations % 4`):
/// phase 0 = pure greedy exploiting pinned-future visibility; phases 1..3 = escalating tie-break noise.
pub(crate) const LNS_NOISE_CYCLE: [f64; 4] = [0.0, 0.08, 0.18, 0.32];

/// ALNS operator weight bounds and reward increments.
const ALNS_INIT_WEIGHTS: [f64; 3] = [1.0, 1.0, 0.8];
const ALNS_MIN_WEIGHT: f64 = 0.20;
const ALNS_MAX_WEIGHT: f64 = 5.0;
const ALNS_DECAY: f64 = 0.96;
const ALNS_REWARD_BEST: f64 = 0.50;
const ALNS_REWARD_WORKING: f64 = 0.20;
const ALNS_REWARD_SIDEWAYS: f64 = 0.10;
```

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DestroyKind {
    /// Contiguous window of `k` epochs (adaptive `k >= 2`, single-epoch subset fallback).
    EpochWindow = 0,
    /// Penalized objective atom(s) + 1–2 hop constraint-coupled cluster (ejection-chain discovery).
    HotspotCluster = 1,
    /// Two non-adjacent epochs `(e1, e2)` (`|e1 - e2| >= 2`) biased by cross-epoch objective hotspots.
    DistantEpochPair = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepairOutcome {
    /// Stopped early due to `CancelToken`, `time_limit_ms`, or `max_nodes` (trail cleanly rewound to level 0).
    Stopped,
    /// Strictly improved global `best_solution`.
    ImprovedBest,
    /// Strictly improved `working_objective` (when working had drifted above best).
    ImprovedWorking,
    /// Neutral/plateau move (`obj <= working_obj + eps`) with a genuinely different assignment.
    AcceptedSideways,
    /// Found only the exact same assignment or strictly worse assignments, or locally exhausted without gain.
    NoImprovement { locally_exhausted: bool },
    /// Repair hit backtrack or node budget without finding any improving/acceptable move.
    BudgetExhausted,
}
```

##### 4c.2.2 Structure `LnsState` (zéro allocation en boucle chaude)
Tous les tampons sont alloués **une seule fois** dans `LnsState::new(compiled, obj_index, root_fixed_mask, initial_values, initial_obj)` :
- `working_values: Vec<i64>` & `working_objective: f64` ;
- `cand_values: Vec<i64>` (tampon d'évaluation d'un candidat complet) ;
- `best_cand_values: Vec<i64>` (meilleur candidat distinct trouvé pendant la tentative de réparation en cours) ;
- `free_mask: Vec<bool>` (len = `num_base_vars`, `true` = détruit/libre, `false` = épinglé si `!root_fixed_mask[i]`) ;
- `free_epochs: Vec<usize>` (liste statique précalculée des indices d'époques possédant au moins une variable non root-fixée) ;
- `total_free_vars: usize` (nombre total de variables de base non root-fixées) ;
- `active_epochs: Vec<usize>` (époques possédant au moins une variable encore libre après propagation au niveau 1) ;
- **Buffers de points chauds** :
  - `hotspots_dirty: bool` ;
  - `atom_regret: Vec<f64>` (len = `obj_index.atoms.len()`) ;
  - `hot_atoms: Vec<u32>` (indices d'atomes avec `regret > 1e-9` touchant au moins une variable libre) ;
  - `cross_hot_atoms: Vec<u32>` (sous-ensemble de `hot_atoms` avec `max_epoch - min_epoch >= 2`) ;
  - `epoch_score: Vec<f64>` (len = `num_epochs`) ;
  - `cross_epoch_score: Vec<f64>` (len = `num_epochs`) ;
  - `var_score: Vec<f64>` (len = `num_base_vars`) ;
- **Buffers de cluster & perturbation** :
  - `cluster_queue: VecDeque<PropNodeId>` ;
  - `cluster_seen_gen: Vec<u32>` & `cluster_gen: u32` ;
  - `perturb_vars: Vec<PropNodeId>` ;
- **État adaptatif ALNS** :
  - `op_weights: [f64; 3]` ;
  - `window_len: usize` (initialisé à `2.min(free_epochs.len().max(1))`) ;
  - `max_window_len: usize` (`(free_epochs.len() / 3).clamp(4, 6).min(free_epochs.len().max(1))`) ;
  - `cluster_target_vars: usize` (initialisé à `(total_free_vars / 10).clamp(24, 160).min(total_free_vars.max(1))`) ;
  - `pair_half_width: usize` (`1` = 1 époque autour de `e1` et `e2`, peut monter à `2` si échecs rapides et total modéré) ;
  - `best_stagnant_iters: u64` (remis à `0` uniquement sur `ImprovedBest` ; pilote l'échappement à `LNS_STAGNANT_ESCAPE_THRESHOLD = 24`), `working_stagnant_iters: u64` (remis à `0` sur `ImprovedBest | ImprovedWorking` ; pilote le recentrage `LNS_STAGNANT_HALF_RESET = 12` pour ne pas interrompre prématurément un nouveau bassin constructif encore en descente active), `round_iters: u64`, `last_was_same_solution: bool`.

##### 4c.2.3 Scoring exact des points chauds (`recompute_hotspots`)
Appelé au début de chaque itération LNS **uniquement lorsque `self.hotspots_dirty == true`**, **toujours précédé** par l'appel explicite :
```rust
let extra_values = self.evaluator.eval_extras(&lns.working_values, &mut self.eval_scratch)?;
```
*(Zéro allocation tas sur `EvalScratch` réutilisé ; garantit que `extra_values` correspond exactement à `lns.working_values` même après un rejet multi-solutions, un recentrage à mi-stagnation vers `best_solution`, ou un modèle à contraintes vides — jamais de lecture d'un `eval_scratch` périmé !)*

Algorithme de `recompute_hotspots` :
1. Réinitialiser : `hot_atoms.clear()`, `cross_hot_atoms.clear()`, `epoch_score.fill(0.0)`, `cross_epoch_score.fill(0.0)`, `var_score.fill(0.0)`.
2. Pour chaque `(a_idx, atom)` dans `obj_index.atoms.iter().enumerate()` :
   - Lire `val` en $O(1)$ :
     ```rust
     let val = match atom.node {
         NodeId::Base(b) => base_values[b.index()],
         NodeId::Extra(e) => extra_values[e.index()],
     };
     let raw_cost = atom.eff_weight * (val as f64);
     let regret = (raw_cost - atom.best_contrib).max(0.0);
     self.atom_regret[a_idx] = regret;
     ```
   - Si `!regret.is_finite() || regret <= 1e-9`, continuer.
   - Parcourir `vars = obj_index.atom_vars(a_idx)` : compter `free_v_count` (variables avec `!root_fixed_mask[v.index()]`). Si `free_v_count == 0`, continuer (atome entièrement figé à la racine, non améliorable).
   - Pousser `a_idx as u32` dans `hot_atoms`.
   - Répartir `regret / (free_v_count as f64)` sur `var_score[v.index()]` pour chaque variable libre `v ∈ vars`.
   - Parcourir `epochs = obj_index.atom_epochs(a_idx)` : répartir `regret / (epochs.len() as f64)` sur `epoch_score[e]`.
   - Si `atom.max_epoch.saturating_sub(atom.min_epoch) >= 2` :
     - Pousser `a_idx as u32` dans `cross_hot_atoms`.
     - Répartir `regret / (epochs.len() as f64)` sur `cross_epoch_score[e]` pour chaque `e ∈ epochs`.
3. Poser `self.hotspots_dirty = false`.

*Complexité* : $O(|A| + \sum |\text{footprint}|)$, zéro allocation, < 0,2 ms sur Hogwarts.

##### 4c.2.4 Les 3 opérateurs génériques de destruction

*Garde défensive globale* : tous les opérateurs (et l'entrée de `run_lns_round`) vérifient d'abord `if self.free_epochs.is_empty() || self.total_free_vars == 0 { return 0; }` afin d'exclure structurellement tout appel `rng.gen_range_usize(0)` (ex. modèle entièrement fixé à la racine).
Par ailleurs, le prédicat générique « variable active au-dessus de son plancher dans la solution de travail » s'écrit `working_values[idx] > compiled.init_lb[idx]` (équivalent exact à `!= 0` sur booléen `{0, 1}` et sain sur les variables `Int` signées ou décalées).

1. **Opérateur 1 — `destroy_epoch_window`** :
   - **Cas multi-époques (`free_epochs.len() >= 2`)** :
     - `k = self.window_len.clamp(1, self.free_epochs.len())`.
     - Nombre de fenêtres contiguës dans `free_epochs` : `num_windows = free_epochs.len() - k + 1`.
     - Score de chaque fenêtre `w_idx ∈ 0..num_windows` : somme de `epoch_score[free_epochs[w_idx + j]]` pour `j ∈ 0..k`.
     - Ajouter un plancher uniforme `floor = (mean_window_score * 0.10).max(1e-6)` afin qu'une fenêtre voisine de coût nul pouvant débloquer un voisin garde une chance non nulle d'être tirée.
     - Tirer `w_idx` par roulette pondérée déterministe via `rng.next_f64_unit()`.
     - Marquer `free_mask[v.index()] = true` pour toute variable non root-fixée des `k` époques de la fenêtre choisie.
   - **Cas mono-époque (`free_epochs.len() == 1`)** :
     - Ne pas libérer 100 % des variables (ce serait un restart complet) ; déléguer à `destroy_weighted_var_subset`, qui libère `target = (total_free_vars / 3).clamp(2, total_free_vars.saturating_sub(1).max(1))` variables (adapté selon `cluster_target_vars`), tirées par tournoi pondéré sur `var_score[v]` + plancher uniforme.

2. **Opérateur 2 — `destroy_hotspot_cluster` (découverte générique de chaînes d'éjection à 0 % de marge)** :
   - Objectif : libérer `target = self.cluster_target_vars.clamp(MIN_CLUSTER_VARS.min(total_free_vars), MAX_CLUSTER_VARS.min(total_free_vars))` variables couplées autour des pires points chauds, afin qu'un échange reste faisable même sans aucune marge.
   - Helper interne `for_each_constraint_base_var(compiled, c, mut f)` (zéro allocation) :
     - Parcourt chaque `(u, _)` de `compiled.constraint_terms(c)` :
       - si `u.index() < compiled.num_base_vars` : appelle `f(u)` ;
       - sinon (`let Some(e) = compiled.node_as_extra(u)`) : résolution arrière à 1 saut sur `PropExtraDef::BoolOr` / `BoolAnd` (tous les `lit.node` avec `lit.node.index() < compiled.num_base_vars`) et `PropExtraDef::BoolDot` (`a.node` et `b.node` avec `index() < compiled.num_base_vars`), en ignorant les extras de profondeur supérieure ou non-booléens.
     - *Garantie d'indexation sûre* : aucun `PropNodeId` extra (`>= num_base_vars`) n'est jamais indexé dans `free_mask`, `working_values` ou `root_fixed_mask`.
   - Algorithme (zéro allocation via `cluster_queue` + `cluster_seen_gen`) :
     1. Choisir une graine : si `!hot_atoms.is_empty()`, tirer un atome `a` de `hot_atoms` par roulette/tournoi pondéré par `atom_regret[a]` ; sinon tirer une variable libre aléatoire.
     2. Libérer et enfiler dans `cluster_queue` (via `cluster_seen_gen`) les variables libres de `obj_index.atom_vars(a)` (si l'empreinte dépasse `target / 2`, échantillonner prioritairement celles vérifiant `working_values[idx] > compiled.init_lb[idx]` jusqu'à `target / 2`).
     3. **Expansion couplée 2 phases par variable libérée `v` dépilée de `cluster_queue`** (tant que `freed < target`) :
        - Collecter les contraintes incidentes `(c, coeff)` depuis `compiled.node_constraints(v)` **et** à 1 saut via `compiled.node_fwd_extras(v)` (`BoolOr`/`BoolAnd`/`BoolDot` → `z` → `compiled.node_constraints(z)`).
        - **Ignorer explicitement** toute entrée avec `coeff == 0` (*watcher* de condition `Implies`, non-terme) et toute contrainte de grande arité `compiled.constraints[c.index()].terms_len > MAX_COUPLED_CONSTRAINT_ARITY`.
        - **Règle de couplage demande / capacité (100 % générique)** :
          - Si `coeff < 0` (**contrainte de demande**, ex. « ce groupe doit avoir sa colle dans l'un de ces créneaux ») : libérer via `for_each_constraint_base_var` les autres variables de base libres `b` **et les enfiler dans `cluster_queue`** (marquées `cluster_seen_gen`) afin que le saut suivant inspecte les contraintes de capacité/mutex qui bloquent ces alternatives !
          - Si `coeff > 0` (**contrainte de capacité / mutex**, ex. « au plus 1 groupe sur ce créneau / jour ») : libérer et enfiler dans `cluster_queue` en priorité les variables de base `b` **actuellement actives** (`working_values[b.index()] > compiled.init_lb[b.index()]`, i.e. l'affectation qui bloque l'alternative !) afin que l'itération suivante libère à son tour la contrainte de demande de `b` (chaîne d'éjection complète `v -> demande -> alt -> capacité -> bloqueur b -> demande de b` !).
          - Contraintes mixtes / générales courtes : libérer et enfiler les variables voisines (priorité `working_values[b.index()] > compiled.init_lb[b.index()]`) jusqu'au plafond `target`.
     4. Si la composante locale est saturée avant d'atteindre `target / 2` et qu'il reste d'autres atomes dans `hot_atoms`, ajouter une deuxième graine chaude et répéter (au plus 3 graines).
     5. Retourner le nombre de variables libérées `freed`.

3. **Opérateur 3 — `destroy_distant_epoch_pair`** :
   - Éligible uniquement si `free_epochs.len() >= 3` (et `free_epochs.first().unwrap().abs_diff(*free_epochs.last().unwrap()) >= 2`, toujours vrai pour `len >= 3` puisque `free_epochs` est strictement croissant).
   - **Voie A (75 % si `!cross_hot_atoms.is_empty()`)** :
     - Tirer un atome longue portée `a` de `cross_hot_atoms` pondéré par `atom_regret[a]`.
     - Parmi ses époques `ep_list = obj_index.atom_epochs(a)` filtrées sur `free_epochs` :
       - Ne considérer comme candidates pour `e1` que les époques possédant au moins un partenaire `e2 ∈ ep_list ∩ free_epochs` avec `e1.abs_diff(e2) >= 2`, biaisées vers celles où `a` a au moins une variable active (`working_values[idx] > compiled.init_lb[idx]`) ; puis tirer `e2` parmi ses partenaires valides (`|e1 - e2| >= 2`). Si aucune paire valide n'existe dans `ep_list ∩ free_epochs`, basculer sur la Voie B.
   - **Voie B (25 % ou repli)** :
     - Restreindre les candidats `e1 ∈ free_epochs` à ceux possédant **au moins un partenaire** `e2 ∈ free_epochs` avec `e1.abs_diff(e2) >= 2` (critique quand `free_epochs.len() == 3`, ex. `[0, 1, 2]` où l'époque centrale `1` n'a aucun partenaire à distance `>= 2` !), pondérés par `cross_epoch_score[e] + 0.25 * epoch_score[e] + floor`.
     - Tirer `e2 ∈ free_epochs` vérifiant `e1.abs_diff(e2) >= 2`, pondéré de même (avec repli déterministe `(free_epochs[0], *free_epochs.last().unwrap())` si jamais aucun tirage ne correspond).
   - **Expansion en espace d'indices `free_epochs` (sans débordement)** :
     - Soient `pos1`, `pos2` les positions de `e1`, `e2` dans `free_epochs` et `w = self.pair_half_width.clamp(1, 2).min(free_epochs.len())`.
     - Calculer les fenêtres bornées `start1 = pos1.min(free_epochs.len() - w)` et `start2 = pos2.min(free_epochs.len() - w)` (décalées à gauche si près de la fin), et libérer toutes les variables non root-fixées de `free_epochs[start1..start1 + w]` et `free_epochs[start2..start2 + w]` (en ramenant `w = 1` si `w == 2` dépasserait `max(MAX_CLUSTER_VARS, total_free_vars / 3)`).

##### 4c.2.5 Perturbation ciblée (`select_hotspot_perturb_vars`) & adaptation ALNS (`record_outcome`)
- **Perturbation ciblée** (`select_hotspot_perturb_vars`) :
  - Sur les itérations impaires (`lns_iter & 1 == 1`) ou immédiatement après un `last_was_same_solution`, sélectionner jusqu'à `2` variables `v` dans `free_mask` maximisant `var_score[v]` (avec départage léger aléatoire) et vérifier qu'elles sont libres. `SearchEngine` positionnera `self.phase_flip[v.index()] = true` (one-shot : force la réparation à tester d'abord la valeur alternative sur le point chaud tout en gardant la valeur originale sur `alt_branch` !).
- **Mise à jour ALNS & tailles adaptatives (`record_outcome`)** :
  - Décroissance légère de tous les poids : `w = (w * ALNS_DECAY).max(ALNS_MIN_WEIGHT)`.
  - Selon `outcome` :
    - `Stopped` : sortie immédiate sans modifier les poids ALNS ni `working_values`.
    - `ImprovedBest` : `op_weights[op] = (w + ALNS_REWARD_BEST).min(ALNS_MAX_WEIGHT)` ; `best_stagnant_iters = 0` ; `working_stagnant_iters = 0` ; `last_was_same_solution = false` ; garder la taille courante (ou contracter doucement vers la taille de base si très grande).
    - `ImprovedWorking` : `op_weights[op] = (w + ALNS_REWARD_WORKING).min(ALNS_MAX_WEIGHT)` ; `best_stagnant_iters += 1` (car `best` n'a pas baissé) ; `working_stagnant_iters = 0` (le bassin courant descend encore activement !) ; `last_was_same_solution = false`.
    - `AcceptedSideways` : `op_weights[op] = (w + ALNS_REWARD_SIDEWAYS).min(ALNS_MAX_WEIGHT)` ; `best_stagnant_iters += 1` ; `working_stagnant_iters += 1` ; `last_was_same_solution = false`.
    - `NoImprovement { locally_exhausted }` : `best_stagnant_iters += 1` ; `working_stagnant_iters += 1` ; `last_was_same_solution = true` ; si `locally_exhausted` (voisinage trop étroit / 0 degré de liberté) → **élargir** la taille de l'opérateur (`window_len = (window_len + 1).min(max_window_len)`, `cluster_target_vars = (cluster_target_vars * 3 / 2).min(max_cluster)`, `pair_half_width = 2`).
    - `BudgetExhausted` : `best_stagnant_iters += 1` ; `working_stagnant_iters += 1` ; `last_was_same_solution = false` ; **réduire** la taille de l'opérateur (`window_len = (window_len - 1).max(2.min(free_epochs.len()))`, `cluster_target_vars = (cluster_target_vars * 2 / 3).max(MIN_CLUSTER_VARS.min(total_free_vars))`, `pair_half_width = 1`) afin de rester dans le budget de réparation.
  - **Rappel au meilleur à mi-stagnation** : si `working_stagnant_iters >= LNS_STAGNANT_HALF_RESET` et `working_objective > best_objective + OBJECTIVE_IMPROVEMENT_EPS`, recopier `best_values` dans `working_values`, `working_objective = best_objective`, `working_stagnant_iters = 0`, `hotspots_dirty = true` (recentrage autour du meilleur incumbent uniquement lorsque le bassin courant stagne vraiment, avant l'échappement global à `best_stagnant_iters >= LNS_STAGNANT_ESCAPE_THRESHOLD`).

#### Tests unitaires & validation de l'étape 4c.2
Tests unitaires directement dans `generic/ir-solver/src/lns.rs` :
- `hotspot_scoring_computes_exact_regret_for_positive_negative_and_cross_epoch_atoms` : vérifie les regrets positifs (pénalités soft), négatifs (profit sac à dos non choisi), cross-epoch (`cross_hot_atoms` & `cross_epoch_score`), et l'exclusion des atomes entièrement root-fixés.
- `destroy_epoch_window_biases_toward_hot_epochs_and_handles_single_epoch` : vérifie que les époques chaudes sont tirées majoritairement et que le cas 1 époque libère un sous-ensemble strict.
- `destroy_hotspot_cluster_discovers_ejection_chain_at_zero_slack` : modèle 0 % marge (3 groupes, 3 créneaux, capacité 1, demande 1, pénalité sur `x_{0,0}`) → vérifie que la destruction autour de `x_{0,0}` libère automatiquement les alternatives de `g0` ET les groupes bloqueurs `g1`/`g2` + leurs alternatives (permettant un échange complet !).
- `destroy_distant_epoch_pair_picks_non_adjacent_epochs_from_cross_epoch_hotspot` : modèle 10 époques avec atome de rotation couplant époques 1 et 8 → vérifie `|e1 - e2| >= 2` et concentration sur `(1, 8)`.
- `alns_adapts_sizes_on_exhaustion_vs_timeout_and_resets_working_at_half_stagnation` : vérifie la croissance sur `locally_exhausted`, la contraction sur `BudgetExhausted`, les bornes `ALNS_MIN_WEIGHT..=ALNS_MAX_WEIGHT`, et le recentrage `working_values` à `LNS_STAGNANT_HALF_RESET`.
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo clippy -p collomatique-ir-solver --no-deps --all-targets
  ```

---

### Étape 4c.3 — Moteur de réparation réversible & boucle *anytime* LNS dans `SearchEngine`

#### Objectifs
1. Rendre `SearchEngine` paramétré proprement sur `base_level: usize` (`0` en mode constructif, `LNS_PIN_LEVEL = 1` en mode réparation LNS) afin de réutiliser `Propagator`, `BoundTrail`, `select_branch`, `compute_wdeg`, `demand_pressure`, `scarcity_penalty`, `analyze_conflict_causality` et `CBJ` sans aucune duplication.
2. Implémenter `run_single_lns_repair` (épinglage en lot au niveau 1 + propagation unique + exploration multi-solutions bornée sur `active_epochs` + vérification exacte `CompiledEvaluator` + restauration bit-exacte au niveau 0).
3. Brancher `run_lns_round` dans `SearchEngine::run` en mode *anytime*, en préservant strictement tous les invariants d'exactitude, d'arrêt, de snapshots throttlés et d'échappement constructif périodique.

#### Fichiers modifiés
- `generic/ir-solver/src/search.rs`
- `generic/ir-solver/src/lns.rs` *(helpers mineurs si nécessaire)*

#### Spécification technique précise

##### 4c.3.1 Paramétrage propre de `SearchEngine` pour les deux phases
Ajouter à `SearchEngine` :
```rust
phase: SolverPhase,
/// Floor decision level that local backtrack / CBJ must never undo below
/// (`0` in constructive search, `LNS_PIN_LEVEL = 1` during LNS repair).
base_level: usize,
/// Lazily initialized on the first incumbent in anytime mode when `lns_enabled`
/// and `!obj_index.atoms.is_empty()`. Zero allocation when `stop_on_first_solution == true`.
lns_state: Option<LnsState>,
```

Adaptations chirurgicales des méthodes existantes (aucun changement de comportement quand `self.phase == SolverPhase::Constructive` et `self.base_level == 0`) :
1. **`inspect_bound_cause` (`search.rs:1324`)** :
   ```rust
   if (lvl as usize) <= self.base_level {
       return;
   }
   ```
   *Garantie* : les bornes épinglées au niveau `LNS_PIN_LEVEL = 1` (et leurs propagations) ne sont **jamais** prises pour des décisions coupables de l'époque 0 par le CBJ !
2. **`effective_noise_amp` & `epoch_jitter_scale`** :
   - Lorsque `self.phase == SolverPhase::Lns` :
     - Utiliser `LNS_NOISE_CYCLE[(self.stats.lns_iterations % 4) as usize]` (+ `local_noise_boost[current_epoch]` borné à `0.25`, plafonné à `0.45`), **en conservant intégralement la protection monotone de la demande critique** (`if demand >= 0.5 { raw_amp.min(0.30 * demand_bonus) }`).
     - Jitter variable léger : `[0.0, 0.03, 0.06, 0.10][(self.stats.lns_iterations % 4) as usize]`.
3. **Évaluation marginale complète en réparation (`eval_mrv_candidate_score` & `choose_branches`)** :
   - Passer `use_all_atoms: bool` (`self.phase == SolverPhase::Lns`).
   - Quand `use_all_atoms == false` (constructif) : `obj_scratch.eval_var_atoms(...)` (inchangé !).
   - Quand `use_all_atoms == true` (réparation LNS) : `obj_scratch.eval_var_all_atoms(...)` — voit instantanément toutes les interactions objectif avec les époques futures épinglées !
4. **Visibilité des demandes fermant sur une époque suivante épinglée (`select_demand_mrv_branch` & `visit_demand_candidates`)** :
   - Dans `select_demand_mrv_branch` (`search.rs:793-796`) : mettre à jour le retour anticipé afin qu'en mode `SolverPhase::Lns`, on ne retourne `None` que si **à la fois** `demand_constraints = compiled.epoch_demand_constraints(epoch)` **et** `next_demands = if epoch + 1 < compiled.epochs.len() { compiled.epoch_demand_constraints(epoch + 1) } else { &[] }` sont vides (scanner `demand_constraints` puis `next_demands` en $O(1)$ zéro-alloc via le même filtre `has_free_demand_candidate(..., c, epoch)`).
   - Dans `visit_demand_candidates` (`search.rs:1686`) : assouplir `compiled.node_max_epoch[n_idx] == epoch` en `compiled.node_max_epoch[n_idx] >= epoch` afin que les extras 1-hop (`BoolOr`/`BoolAnd`/`BoolDot`) couvrant `(epoch, epoch + 1)` exposent bien leurs variables de base libres dans `epoch` lors d'une réparation LNS.
   - *Sûreté* : `is_free_base_in_epoch(compiled, state, lit.node, epoch)` filtre déjà strictement sur `var_epoch == epoch && !state.is_fixed(node)`, donc aucune variable d'une autre époque ne peut jamais être sélectionnée (en mode constructif comme en mode LNS).

##### 4c.3.2 Exécution d'une manche (`run_lns_round`) et d'une tentative de réparation (`run_single_lns_repair`)

**Boucle externe `run_lns_round`** :
- Pose `self.phase = SolverPhase::Lns;` et vérifie `if lns.free_epochs.is_empty() || lns.total_free_vars == 0 { return Ok(None); }`.
- À **chaque début d'itération** (avant tout `destroy` / `repair`, crucial sur `wasm32` lorsque les réparations rapides font `< 256` opérations !) :
  1. Appeler `self.clock.tick()`.
  2. Vérifier `cancel.is_cancelled() || self.clock.is_expired(self.config.time_limit_ms) || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)` → retourner `Ok(Some(SolveStatus::Stopped))`.
  3. Si `self.clock.elapsed_ms().saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms`, émettre `self.emit_snapshot(&mut on_event)` (avec `phase: SolverPhase::Lns`).
  4. Vérifier les critères de sortie de manche (`lns.best_stagnant_iters >= LNS_STAGNANT_ESCAPE_THRESHOLD` OU `self.config.max_restarts.is_some() && lns.round_iters >= LNS_MAX_ITERS_PER_BOUNDED_ROUND`) → retourner `Ok(None)` (rend la main à l'échappement constructif).
  5. Si `lns.hotspots_dirty` : exécuter explicitement `let extra_values = self.evaluator.eval_extras(&lns.working_values, &mut self.eval_scratch)?;` puis `lns.recompute_hotspots(..., extra_values)`.
  6. Tirer `op = lns.select_destroy_operator(&mut self.rng)` et détruire dans `lns.free_mask`.
  7. Incrémenter `self.stats.lns_iterations += 1;` et `lns.round_iters += 1;` **avant** `run_single_lns_repair` (garantit `lns_improvements <= lns_iterations` dès le tout premier événement émis pendant la réparation !).
  8. Appeler `outcome = self.run_single_lns_repair(cancel, &mut on_event)?`.
  9. Si `matches!(outcome, RepairOutcome::Stopped)` → retourner `Ok(Some(SolveStatus::Stopped))`.
  10. Sinon appeler `lns.record_outcome(op, outcome, best_ref)` (met à jour poids ALNS, tailles adaptatives, compteurs de stagnation et recentrage éventuel à mi-stagnation).

**Séquence exacte de `run_single_lns_repair` (réversibilité bit-exacte)** :

1. **Précondition & épinglage au niveau `LNS_PIN_LEVEL = 1`** :
   ```rust
   self.choice_stack.clear();
   self.undo_to_level_rewinding(0);
   self.last_conflict_vars.clear();
   debug_assert_eq!(self.prop.current_level(), 0);
   self.prop.push_level_for_epoch(0); // level == LNS_PIN_LEVEL == 1
   debug_assert_eq!(self.prop.current_level(), LNS_PIN_LEVEL);
   self.base_level = LNS_PIN_LEVEL;
   self.prop.state.epoch_level_start.fill(LNS_PIN_LEVEL);
   ```
   Pour chaque `i in 0..num_base_vars` où `!free_mask[i] && !self.root_fixed_mask[i]` :
   - `let v = working_values[i] as i128;`
   - `self.prop.tighten_lb_i128(self.compiled, node, v, ConflictSource::Decision(node))`
   - `self.prop.tighten_ub_i128(self.compiled, node, v, ConflictSource::Decision(node))`
   Puis **une seule** passe `self.prop.propagate(self.compiled)`.
   - `debug_assert!(pin_res.is_ok(), "pinning a subset of a verified feasible incumbent must never conflict");`
   - Si (défensivement en release) `pin_res.is_err()` : exécuter l'étape 5 (restauration niveau 0 + `epoch_level_start.fill(0)`) et retourner `RepairOutcome::NoImprovement { locally_exhausted: true }`.

2. **Collecte des époques actives (`active_epochs`)** :
   - Remplir `active_epochs.clear()`, et pour chaque `&ep` dans `free_epochs`, si `compiled.epochs[ep].vars.iter().any(|&n| !self.prop.state.is_fixed(n))`, pousser `ep` dans `active_epochs` et poser `self.first_unfixed[ep] = 0`.
   - Si `active_epochs.is_empty()` : la propagation des variables épinglées a entièrement forcé le voisinage (0 degré de liberté → identique à `working_values`). Exécuter l'étape 5 et retourner `RepairOutcome::NoImprovement { locally_exhausted: true }`.

3. **Perturbation ciblée (`phase_flip`)** :
   - Remettre `self.phase_flip.fill(false)`, `self.consecutive_epoch_failures.fill(0)`, `self.epoch_cbj_tries.fill(0)`, `self.local_noise_boost.fill(0.0)`.
   - Pour chaque `&node` dans `perturb_vars` (si `!self.prop.state.is_fixed(node)`), poser `self.phase_flip[node.index()] = true`.

4. **Boucle DFS itérative strictement chronologique au-dessus de `LNS_PIN_LEVEL` sur `active_epochs[0..active_epochs.len()]`** :
   - Budgets et accumulateurs locaux :
     - `bt_budget = self.config.lns_repair_backtrack_budget` ;
     - `node_budget = bt_budget.saturating_mul(16).max(512)` ;
     - `repair_bt = 0u64`, `repair_nodes = 0u64`, `repair_solutions = 0usize` ;
     - `best_cand_obj = f64::INFINITY`, `has_distinct_cand = false` ;
     - `improved_best_this_iter = false` (garantit que `self.stats.lns_improvements` n'est incrémenté **qu'une seule fois au plus par itération LNS**, même si plusieurs solutions dans `MAX_SOLUTIONS_PER_REPAIR` battent `best_solution` !) ;
     - `stopped = false`, `budget_hit = false`, `locally_exhausted = false`.
   - Poser `active_pos = 0usize`, `self.current_epoch = active_epochs[0]`, `pending_alt = None`.
   - À chaque tour de boucle :
     - Toutes les 256 ops : `self.clock.tick()` ; si `cancel.is_cancelled() || self.clock.is_expired(self.config.time_limit_ms) || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)` → `stopped = true; break;` ; émission `VisualSnapshot` throttlée (`phase: SolverPhase::Lns`).
     - **Avant tout incrément de `self.stats.nodes`** (aussi bien pour `pending_alt` que pour un nouveau branchement `select_branch`) :
       - Si `self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)` → `stopped = true; break;`.
       - Si `repair_nodes >= node_budget` → `budget_hit = true; break;`.
       - Incrémenter `self.stats.nodes += 1; repair_nodes += 1;`.
     - **Exécution de `pending_alt`** : ouvre un niveau via `self.prop.push_level_for_epoch(self.current_epoch)` (où `self.current_epoch` a déjà été mis à jour sur `frame.epoch_idx` au moment du `pop` !).
     - **Si `active_pos == active_epochs.len()`** (affectation complète atteinte) :
       - Copier `self.prop.state.lb[..num_base]` dans `cand_values` (zéro alloc).
       - Vérifier `self.evaluator.is_feasible(&cand_values, &mut self.eval_scratch)?` (`debug_assert!(feasible)` ; fallback conflit si jamais faux).
       - Calculer `obj = self.evaluator.eval_objective(&cand_values, &mut self.eval_scratch)?`.
       - Incrémenter `self.stats.solutions_found += 1`, `self.stats.current_objective = Some(obj)`, `repair_solutions += 1`, `self.sync_stats()`.
       - Vérifier `is_distinct = cand_values != working_values`.
       - **Mise à jour immédiate de `best_solution`** si `obj < best_obj - OBJECTIVE_IMPROVEMENT_EPS` :
         - Si `!improved_best_this_iter` : `self.stats.lns_improvements += 1; improved_best_this_iter = true;` (`debug_assert!(self.stats.lns_improvements <= self.stats.lns_iterations)`).
         - Mettre à jour `self.best_solution`, `self.stats.best_objective = Some(obj)`, émettre `IrSolverEvent::Incumbent` + `VisualSnapshot` !
       - Si `is_distinct && obj < best_cand_obj` : copier `cand_values` dans `best_cand_values`, `best_cand_obj = obj`, `has_distinct_cand = true`.
       - **Continuation multi-solutions dans la même tentative** :
         - Si `repair_solutions < MAX_SOLUTIONS_PER_REPAIR` ET `repair_bt < bt_budget` ET `repair_nodes < node_budget` ET `let Some(frame) = self.choice_stack.pop()` :
           - `debug_assert!(frame.level_before >= LNS_PIN_LEVEL);`
           - `self.undo_to_level_rewinding(frame.level_before);`
           - Mettre à jour **`self.current_epoch = frame.epoch_idx;`** et `active_pos = active_epochs.binary_search(&frame.epoch_idx).expect("frame epoch in active_epochs")` ;
           - Poser `pending_alt = Some((frame.node, frame.alt_branch))` et continuer !
         - Sinon : `locally_exhausted = self.choice_stack.is_empty(); break;`.
     - **Avancement d'époque active** : `self.current_epoch = active_epochs[active_pos];` ; si `select_branch(self.current_epoch)` retourne `None`, incrémenter `active_pos += 1` (et si `active_pos < active_epochs.len()`, mettre `self.current_epoch = active_epochs[active_pos]` et `mark_epoch_start`).
     - **Sur conflit (`Err(conflict)`)** (backtrack **strictement chronologique** au-dessus de `LNS_PIN_LEVEL`, sans saut non-chronologique dans le petit voisinage afin que `locally_exhausted = self.choice_stack.is_empty()` soit exact à 100 % et que `epoch_level_start` ne dérive jamais) :
       - `self.stats.backtracks += 1`, `repair_bt += 1`, `self.bump_conflict_weights(conflict)`, `self.capture_conflict_vars(conflict)`.
       - Si `repair_bt >= bt_budget` → `budget_hit = true; break;`.
       - Dépiler `frame = self.choice_stack.pop()`. Si `None` → `locally_exhausted = true; break;` (voisinage prouvé localement optimal !).
       - Sinon `debug_assert!(frame.level_before >= LNS_PIN_LEVEL);`, `self.undo_to_level_rewinding(frame.level_before);`, mettre à jour **`self.current_epoch = frame.epoch_idx;`** et `active_pos = active_epochs.binary_search(&frame.epoch_idx).expect(...)`, poser `pending_alt = Some((frame.node, frame.alt_branch))`.

5. **Restauration bit-exacte inconditionnelle (TOUJOURS exécutée en sortie, y compris sur `stopped` ou retour anticipé)** :
   ```rust
   self.choice_stack.clear();
   self.undo_to_level_rewinding(0);
   self.base_level = 0;
   self.prop.state.epoch_level_start.fill(0);
   debug_assert_eq!(self.prop.current_level(), 0);
   debug_assert!(self.prop.state.trail.is_empty());
   ```
   *Invariant vérifié* : après toute tentative LNS (succès, échec, timeout, annulation ou `max_nodes`), `BoundTrail` (`lb`, `ub`, `min_act`, `max_act`, `lb_act`, `epoch_level_start`) et `Propagator` sont revenus **bit pour bit** à l'état post-`propagate_root` du niveau 0.

6. **Précédence stricte de `RepairOutcome` & politique d'acceptation sur `working_values` (exécutée juste après l'étape 5)** :
   1. `if stopped` → retourner `RepairOutcome::Stopped` *(toute meilleure solution globale déjà trouvée avant l'arrêt a déjà été enregistrée dans `self.best_solution` et émise via `IrSolverEvent::Incumbent` à l'étape 4)*.
   2. `else if improved_best_this_iter` → copier `best_cand_values` dans `working_values`, `working_objective = best_cand_obj`, `hotspots_dirty = true`, retourner `RepairOutcome::ImprovedBest`.
   3. `else if has_distinct_cand && best_cand_obj < working_objective - OBJECTIVE_IMPROVEMENT_EPS` → copier `best_cand_values` dans `working_values`, `working_objective = best_cand_obj`, `hotspots_dirty = true`, retourner `RepairOutcome::ImprovedWorking`.
   4. `else if has_distinct_cand && best_cand_obj <= working_objective + OBJECTIVE_IMPROVEMENT_EPS` → copier `best_cand_values` dans `working_values`, `working_objective = best_cand_obj`, `hotspots_dirty = true`, retourner `RepairOutcome::AcceptedSideways`.
   5. `else if budget_hit` → laisser `working_values` **inchangé**, retourner `RepairOutcome::BudgetExhausted`.
   6. `else` (`best_cand_obj > working_objective + eps` ou aucune solution distincte trouvée) → laisser `working_values` **inchangé**, retourner `RepairOutcome::NoImprovement { locally_exhausted }`.

##### 4c.3.3 Intégration dans `SearchEngine::run` (cycle Constructif ↔ LNS)
Dans le bloc `if self.current_epoch == num_epochs` (`search.rs:318-402`) :
- *Note d'ownership Rust (`search.rs:367`)* : si `is_strictly_better` est vrai, cloner `base_values.clone()` lors de la construction d'`IncumbentSolution` (rare : uniquement sur nouvel incumbent strictement meilleur) afin de conserver `&base_values` empruntable directement pour `self.enter_or_reseed_lns(&base_values, obj)` sans conflit de déplacement.
- Après les 3 gardes pré-existantes **strictement inchangées** :
  1. `if self.config.stop_on_first_solution { break SolveStatus::FirstSolutionFound; }`
  2. `if self.choice_stack.is_empty() && !self.search_incomplete { break SolveStatus::Exhausted; }`
  3. `if cancel || time_limit || max_nodes || max_restarts_reached { break SolveStatus::Stopped; }`

Puis :
```rust
self.search_incomplete = true;
if self.config.lns_enabled && !self.obj_index.atoms.is_empty() {
    // Initialiser LnsState paresseusement la première fois, ou ré-ensemencer
    // `working_values` avec la nouvelle solution diversifiée post-échappement
    // (en posant `hotspots_dirty = true`, `round_iters = 0`, `best_stagnant_iters = 0`,
    //  `working_stagnant_iters = 0`).
    self.enter_or_reseed_lns(&base_values, obj);
    if let Some(stop_status) = self.run_lns_round(cancel, &mut on_event)? {
        break stop_status;
    }
    // Échappement constructif après stagnation / fin de manche LNS :
    // revérifier toutes les limites AVANT d'incrémenter `stats.restarts`.
    if cancel.is_cancelled()
        || self.clock.is_expired(self.config.time_limit_ms)
        || self.config.max_nodes.is_some_and(|m| self.stats.nodes >= m)
        || self
            .config
            .max_restarts
            .is_some_and(|m| self.stats.restarts >= m)
    {
        break SolveStatus::Stopped;
    }
}
self.phase = SolverPhase::Constructive;
// `global_restart` réinitialise l'état constructif et applique déjà `decay_conflict_weights(...)`.
self.global_restart(&mut entering_epoch, &mut pending_alt);
continue;
```

**Vérification des cas limites critiques** :
- `stop_on_first_solution == true` → sort avant `search_incomplete = true`, `lns_state` reste `None`, `lns_iterations == 0`.
- `max_restarts == Some(0)` → sort avant `search_incomplete = true`, `restarts == 0`, `lns_iterations == 0`.
- `max_restarts == Some(15)` sans `time_limit_ms` (`weighted_knapsack_optimizes_objective`) → chaque manche LNS fait au plus `LNS_STAGNANT_ESCAPE_THRESHOLD` (24) itérations stagnantes ou `LNS_MAX_ITERS_PER_BOUNDED_ROUND` (64) itérations, puis rend la main à `global_restart` (`restarts += 1`), s'arrêtant proprement dès `restarts == 15`.
- `time_limit_ms == Some(3_000)` avec `max_restarts == None` → LNS polit l'incumbent en continu tant qu'il trouve des améliorations dans une fenêtre de 24 itérations, effectue des échappements constructifs en cas de stagnation profonde, et s'arrête proprement à 3 000 ms.
- `CancelToken` déclenché au milieu d'une réparation LNS → sort en < 1 ms, restaure niveau 0, retourne `SolveStatus::Stopped` avec le meilleur `best_solution`.

#### Tests unitaires & validation de l'étape 4c.3
- Lancer toute la suite existante pour vérifier zéro régression :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-constraints-colloscopes --test ir_solver_real
  cargo test -p collomatique-gtk4 --lib editor::ir_solver
  cargo clippy --workspace --all-targets
  ```

---

### Étape 4c.4 — Tests de sûreté, réversibilité & benchmarks synthétiques `IrBuilder` (LNS vs Redémarrages purs)

#### Objectifs
1. Couvrir par des tests unitaires et d'intégration dédiés dans `generic/ir-solver/src/tests.rs` **toutes** les propriétés critiques de LNS : réversibilité bit-exacte, sûreté des statuts terminaux, contournement total en `stop_on_first_solution`, arrêt propre sous `CancelToken` / `max_nodes` / `max_restarts: Some(0)`, modèles sans objectif.
2. Ajouter **2 benchmarks synthétiques `IrBuilder`** (100 % abstraits, zéro fichier externe) prouvant de façon déterministe que `lns_enabled: true` obtient un objectif **strictement meilleur** que `lns_enabled: false` (redémarrages constructifs purs) sous exactement la même graine et le même budget de nœuds / temps.

#### Fichiers modifiés
- `generic/ir-solver/src/tests.rs`

#### Spécification précise des tests à ajouter

1. **`lns_bypassed_on_first_solution_exact_exhausted_zero_restarts_and_no_objective`** :
   - Vérifie `lns_iterations == 0 && lns_improvements == 0` lorsque :
     - `stop_on_first_solution: true` ;
     - modèle à solution unique / arbre épuisé exactement (`SolveStatus::Exhausted`) ;
     - `max_restarts: Some(0)` (`SolveStatus::Stopped`, `restarts == 0`) ;
     - modèle de faisabilité pure (0 objectif) en mode anytime.
2. **`lns_preserves_soundness_and_stream_invariants_under_cancel_and_node_limits`** :
   - Exécute LNS sur un modèle multi-époques avec `max_nodes`, `time_limit_ms` et `CancelToken` déclenché depuis le callback d'événement dès qu'un `VisualSnapshot` de phase `SolverPhase::Lns` est observé.
   - Vérifie `verify_event_stream_invariants`, présence effective de snapshots `SolverPhase::Lns`, invariant `stats.lns_improvements <= stats.lns_iterations` sur **chaque** événement (`Snapshot`, `Incumbent`, `Finished`), respect strict `stats.nodes <= max_nodes`, stricte décroissance des `Incumbent`, et statut `SolveStatus::Stopped` (jamais `Exhausted`/`Infeasible`).
3. **`lns_repair_restores_bound_trail_bit_exact_to_level_zero`** :
   - Vérifie qu'après une série d'itérations LNS (succès, échecs, coupure budget et `Stopped`), `prop.current_level() == 0`, `prop.state.trail.is_empty()`, `prop.state.epoch_level_start.iter().all(|&l| l == 0)` et `(lb, ub, min_act, max_act, lb_act)` sont bit-à-bit égaux à l'état post-`propagate_root`.
4. **Benchmark synthétique 1 — `lns_strictly_improves_tight_multi_epoch_schedule_over_pure_restarts`** (stresse `EpochWindow` + `HotspotCluster` + `eval_var_all_atoms`) :
   - 8 groupes, 4 créneaux/semaine, 12 semaines (= 6 blocs bi-hebdomadaires), marge serrée (`ExactlyPeriodic(2)` = 8 groupes pour 8 places par bloc, **0 % de marge** !).
   - Coûts soft piégeux pour la construction myope :
     - Coût de créneau local léger favorisant les créneaux `0, 1` en semaine paire (`+1` vs `+3`),
     - Forte pénalité inter-semaines (`+40`) sur `AvoidTwiceInARow` (même créneau dans deux blocs consécutifs) et pénalité d'incompatibilité sur certaines paires `(groupe, créneau)` (`+60`),
     - Pénalité de couplage sur certaines paires `(g, w)` qui ne se révèlent qu'à la semaine suivante.
   - Exécuter deux runs à **graine identique** et **budget identique** (`max_nodes: Some(60_000)`, `time_limit_ms: Some(2_000)`) :
     - Run A : `lns_enabled: false` (redémarrages aléatoires purs) ;
     - Run B : `lns_enabled: true` (LNS).
   - **Assertions** :
     - Les deux solutions passent `verify_solution_exact` ;
     - Run B effectue `lns_iterations > 0` et `lns_improvements > 0` ;
     - `best_obj(LNS) < best_obj(pure_restarts) - 1e-6` (amélioration stricte démontrée de manière 100 % déterministe !).
5. **Benchmark synthétique 2 — `lns_distant_epoch_pair_optimizes_annual_rotation_balance`** (stresse `DistantEpochPair` + `cross_hot_atoms` + `working_values` plateaux) :
   - 6 groupes, 3 professeurs/créneaux, 12 semaines (1 passage par semaine, capacité 2 groupes/créneau, marge 0 %), objectif : minimiser `sum_{g, t} MaxZero(count(g, t) - 4)` (`weight = +100`, équilibrage annuel parfait = 4 passages par prof) + coût local de créneau trompeur qui biaise la construction vers le prof 0 en semaines 0..5 et vers le prof 1 en semaines 6..11.
   - Vérifie que `lns_enabled: true` réduit significativement l'objectif par rapport à la 1re solution et bat strictement `lns_enabled: false` au même budget de nœuds (`max_nodes: Some(50_000)`).

#### Commandes de validation de l'étape 4c.4
```bash
cargo test -p collomatique-ir-solver -- --nocapture
cargo test -p collomatique-ir-solver --features serde
cargo clippy -p collomatique-ir-solver --no-deps --all-targets
```

---

### Étape 4c.5 — Validation d'intégration & comparatif *anytime* sur `ir_solver_real.rs`

#### Objectifs
1. Ajouter dans `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` un test d'intégration vérifiant l'amélioration LNS sur `examples/hogwarts.collomatique` (groupes fixés) et la stricte validité de tous les incumbents LNS décodés (`decode_ir_solution`, `ConfiguredColloscopeEvaluator`, `ColloscopeEvaluator`).
2. Enrichir le benchmark ignoré `bench_hogwarts_and_synthetic_48s_release` (`ir_solver_real.rs:1630-1802`) pour mesurer et afficher côte à côte en `--release` sur les 4 scénarios :
   - `examples/hogwarts.collomatique` (groupes fixés) ;
   - `examples/hogwarts.collomatique` (groupes libres ancrés L1 / `BoolDot` non spécialisé) ;
   - `synthetic_48s_5subj_16g_30w_hard_all_windows` (faisabilité pure : vérifie 0 surcoût LNS) ;
   - `tight_coupled_synthetic_33s_4subj_11g_20w` (couplage serré + pause décalée + objectifs) ;
   les courbes d'objectif `1st / 1s / 3s` pour **`lns_enabled: false` (baseline 4b)** vs **`lns_enabled: true` (Plan 4c)** ainsi que `lns_iterations` et `lns_improvements`.

#### Fichiers modifiés
- `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs`

#### Spécification précise
1. **Test d'intégration `hogwarts_lns_improves_objective_and_preserves_validity`** :
   - Sur `examples/hogwarts.collomatique` (groupes fixés), `stop_on_first_solution: false`, `time_limit_ms: Some(2_000)`, `lns_enabled: true`.
   - Vérifie :
     - Au moins 1 incumbent amélioré via LNS (`outcome.stats.lns_iterations > 0`, `outcome.stats.lns_improvements > 0`) ;
     - Stricte décroissance des objectifs des incumbents émis ;
     - Dernier incumbent strictement meilleur que le premier (`last_obj < first_obj - 1e-6`) ;
     - 0 violation sur `ConfiguredColloscopeEvaluator` et `ColloscopeEvaluator` et concordance exacte du score (`< 1e-6`).
2. **Enrichissement de `bench_scenario` (`ir_solver_real.rs:1630`)** :
   - Exécuter :
     1. Run 1re solution (`stop_on_first_solution: true`, vérifie `lns_iterations == 0`) ;
     2. Run *anytime* 3 s sans LNS (`lns_enabled: false`) → `1st / 1s / 3s` ;
     3. Run *anytime* 3 s avec LNS (`lns_enabled: true`) → `1st / 1s / 3s` + `lns_improvements / lns_iterations`.
   - Afficher le gain relatif `delta_3s` entre baseline 4b et Plan 4c.

#### Validation globale finale du Plan 4c
```bash
cargo test -p collomatique-ir-solver
cargo test -p collomatique-ir-solver --features serde
cargo test -p collomatique-constraints-colloscopes --test ir_solver_real -- --nocapture
cargo test --release -p collomatique-constraints-colloscopes --test ir_solver_real -- --ignored --nocapture
cargo test -p collomatique-gtk4 --lib editor::ir_solver
cargo clippy --workspace --all-targets
cargo test --workspace
```

---

## 4. Matrice de synthèse des risques & garde-fous

| Risque | Probabilité | Garde-fou intégré au plan |
|---|---|---|
| Faux `Exhausted` ou faux `Infeasible` après une réparation LNS | Critique si non maîtrisé | `self.search_incomplete = true` posé **inconditionnellement** avant toute entrée en LNS ; `Exhausted` en mode exact vérifié **avant** LNS ; `debug_assert!` absolu dans `SearchEngine::finish` ; test dédié 4c.4. |
| Corruption du `BoundTrail` ou fuite de bornes épinglées au niveau `LNS_PIN_LEVEL = 1` | Critique si non maîtrisé | Niveau d'épinglage dédié `LNS_PIN_LEVEL = 1` ; `self.base_level = LNS_PIN_LEVEL` et réparation strictement chronologique au-dessus du niveau 1 ; `undo_to_level_rewinding(0)` + `epoch_level_start.fill(0)` inconditionnels en sortie (y compris sur `Stopped`) + `debug_assert!(current_level() == 0 && trail.is_empty())` ; test de restauration bit-exacte 4c.4. |
| Lecture d'`EvalScratch` périmé pour le scoring des points chauds | Élevée si implicite | Recalcul explicite `self.evaluator.eval_extras(&lns.working_values, &mut self.eval_scratch)?` avant `recompute_hotspots` dès que `hotspots_dirty == true` (zéro allocation sur scratch réutilisé). |
| Incohérence `lns_improvements > lns_iterations` ou gel sur `wasm32` | Moyenne si non borné | `clock.tick()`, vérifications d'arrêt et snapshots throttlés en tête de chaque itération LNS ; `lns_iterations += 1` avant la réparation et `lns_improvements += 1` au plus une fois par itération améliorante. |
| Non-terminaison sur les tests existants bornés uniquement par `max_restarts: Some(m)` (sans `time_limit_ms` ni `max_nodes`) | Élevée si oublié | Chaque manche LNS s'interrompt après `LNS_STAGNANT_ESCAPE_THRESHOLD` (24) itérations stagnantes OU `LNS_MAX_ITERS_PER_BOUNDED_ROUND` (64) itérations dès que `max_restarts.is_some()`, puis contrôle les limites et déclenche `global_restart` (`restarts += 1`). `max_restarts: Some(0)` court-circuite totalement LNS. |
| Réparation re-dérivant trivialement l'incumbent identique à chaque tentative | Élevée sans contre-mesure | Quadruple rempart : (1) visibilité exacte des époques futures épinglées via `eval_var_all_atoms`, (2) perturbation ciblée one-shot (`phase_flip`) sur 1–2 variables de points chauds, (3) cycle de bruit doux `LNS_NOISE_CYCLE`, (4) exploration multi-solutions bornée (`MAX_SOLUTIONS_PER_REPAIR = 4`) dans le même voisinage. |
| Voisinages paralysés à 0 % de marge (aucun échange faisable) | Élevée avec destruction naïve | `EpochWindow` démarre à `k = 2` époques consécutives ; `HotspotCluster` suit les couples `(demande, capacité active)` pour construire de vraies chaînes d'éjection ; `DistantEpochPair` ouvre les échanges longue portée ; croissance adaptative automatique dès qu'un voisinage est épuisé localement sans amélioration. |
| Surcoût sur le temps à la 1re solution ou sur les modèles sans objectif | Faible | Initialisation paresseuse de `Option<LnsState>` uniquement après le 1er incumbent en mode *anytime* avec `!obj_index.atoms.is_empty()` ; zéro coût en `stop_on_first_solution: true` et sur les modèles de faisabilité pure. |
| Explosion mémoire/CPU sur `HotspotCluster` via contraintes globales (200+ termes) | Moyenne | Filtre strict `terms_len <= MAX_COUPLED_CONSTRAINT_ARITY` (48) + plafond `MAX_CLUSTER_VARS` (480) + tampon zéro-alloc à générations (`cluster_seen_gen`). |
| Régression `serde` ou rupture GTK4 | Faible | `#[cfg_attr(feature = "serde", serde(default ...))]` sur tous les nouveaux champs ; mise à jour synchrone des 4 littéraux de tests GTK4 dès l'étape 4c.1 ; test de désérialisation rétrocompatible. |

---

## 5. Articulation avec la suite de la feuille de route

- **Plan 5 (Backend CoinCBC direct sur `IrModel` + warm-start)** : les incumbents déjà fortement polis par `ir-solver` + LNS (Plan 4c) en 1–3 secondes fourniront à CoinCBC une borne primale initiale nettement plus serrée, accélérant le *branch-and-cut* et la preuve d'optimalité globale.
- **Piste annexe (*dirty-DAG* incrémental)** : si le profilage terrain montre que les appels `CompiledEvaluator::eval_extras` lors de l'évaluation des candidats LNS (~2 ms sur Hogwarts, soit ~500 évaluations complètes/s) deviennent un goulot limitant le débit LNS, un évaluateur incrémental *dirty-DAG* pourra ultérieurement être branché de façon transparente derrière `CompiledEvaluator` sans modifier l'architecture de `lns.rs`.
