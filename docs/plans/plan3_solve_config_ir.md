# Plan 3 — `SolveConfig::build_ir`, Export MPS direct & frontière propre vers l'ancien solveur

*Date : 26 décembre 2026 — Feuille de route parente : `docs/plans/solver_architecture_roadmap.md` (§3.4, §4, §6 Plan 3). Précédent : `docs/plans/plan2_instant_verification_cleanup.md` (terminé).*

---

## 1. Résumé exécutif & invariants de périmètre

### Objectif

Monter le graphe de dépendances, le filtrage, l'objectification et la sérialisation au niveau de `generic/model-ir`, réécrire `SolveConfig` intégralement sur l'IR (`SolveConfig::build_ir` → `ConfiguredIrModel`), basculer l'export MPS (GTK4 et Python) ainsi que `ColloscopeModel` (Python) et `ConfiguredColloscopeEvaluator` directement sur `ConfiguredIrModel`, et ne conserver qu'un **unique pont transitoire** (`SolveConfig::build_model` = `build_ir` → `lower_to_modeler_model_with_log`) devant l'ancien moteur `Conductor` / `strategies` (approche *Strangler*).

Gains immédiats attendus :
- **`SolveConfig::build_ir`** : **~45 ms** sur `examples/hogwarts.collomatique` au lieu de ~2 400 ms (facteur **×50**), zéro dépendance `ilp-modeler`, réduction drastique des variables d'ancres L1 (1 variable continue + 1 égalité linéaire par semaine/liste ancrée au lieu de $N$ slacks + $2N+1$ lignes).
- **`SolveConfig::build_model` (pont legacy)** : **1 seul build `ilp-modeler`** au lieu de **2** (suppression du premier `Modeler::build` de ~1 370 ms, du filtrage sur matrices aplaties, du `transmute` et de `Modeler::from_model_problem`).
- **Export MPS (GTK4 & Python)** : compilé directement via `SolveConfig::build_ir` → `lower_to_ilp_problem` avec **analyse de polarité complète** (0 binaire sur `MaxZero`/`Abs`/`IntMin`/`IntMax` monotones) et zéro `ilp-modeler`, y compris en mode `checker=True` (`ir.without_objectives()`).
- **Python `ColloscopeModel`** : encapsule directement `ConfiguredIrModel` :
  - `doc.build_colloscope_model(config)` passe de ~2,5 s à **~45 ms** ;
  - `model.blame(...)` compile `ConfiguredColloscopeEvaluator` directement depuis `ConfiguredIrModel` en **< 1 ms** (zéro rebuild `build_ir`, zéro `ilp-modeler`) ;
  - `model.export_mps(...)` n'invoque jamais `ilp-modeler` ;
  - l'abaissement `ilp-modeler` (`lower_to_modeler_model`) est différé paresseusement dans un `OnceLock` et **n'a lieu que si `model.solve(...)` est effectivement appelé** (jusqu'au Plan 5).
- **Préparation du Plan 4** : `IrModelDesc` (sérialisation compacte et validée de `IrModel`, feature `serde`) pose le format de transport prêt pour le futur moteur natif IR en sous-processus.
- **Dette retirée** : suppression des fonctions redondantes `build_model` et `build_model_with_log` de `colloscopes/constraints-colloscopes/src/builder.rs`.

### Périmètre STRICT (hors périmètre explicite)

Le Plan 3 respecte strictement la frontière *Strangler* :
- **HORS PÉRIMÈTRE** : toute modification de `generic/strategies` (`ConductorStrategy`, `Incremental`, `NoObjective`, `FindClosest`, `Fuzzy`, etc.), `colloscopes/gtk4/src/editor/run_solver.rs`, `colloscopes/gtk4/src/editor/build_model/loading_dialog.rs`, `colloscopes/gtk4/src/editor/build_model/config_dialog.rs`, et tous les panneaux/dialogues de stratégies GTK4.
- **HORS PÉRIMÈTRE** : toute modification de `generic/rpc`, `generic/rpc-engine`, `generic/subprocesses`, `generic/ilp-modeler`, `colloscopes/python/src/solve.rs` (le contrat `SolveRun::start` reste inchangé), ou `rooms/*`.
- **HORS PÉRIMÈTRE** : nouveau solveur heuristique/LNS/Pumpkin, évaluateur incrémental (*dirty-DAG*), `evaluate_all`, miniature temps réel (Plan 4), ou retrait de `ilp-modeler` (Plan 5).
- **HORS PÉRIMÈTRE** : ajout ou modification d'opérations `collomatique-ops` (aucune opération n'est modifiée ; parité `ops`/Python préservée).
- **INVARIANT GTK4 (`AGENTS.md`)** : modèle panneaux vs modales inchangé. Dans `advanced_tools/mps.rs`, `config_dialog` reste une modale transactionnelle et le sélecteur de fichier reste natif ; la suppression de l'intermédiaire `loading_dialog` dans `mps::Workflow` remplace un build lent de ~2 s par un export asynchrone off-thread de ~150 ms avec les mêmes signaux de statut (`Writing` / `Successful` / `Failed`). `loading_dialog` reste intact pour la résolution legacy dans `colloscope.rs`.

---

## 2. Découpage en étapes atomiques commitables

Chaque étape compile et passe **`cargo test --workspace`** de façon autonome (aucun commit intermédiaire cassé).

| Étape | Scope | Commit logique |
|---|---|---|
| **3.1** | `generic/model-ir` | Primitives IR (`ObjectiveWeight::from_f64`, `IrBuilder::from_model`, `DependencyGraph`, `map_names`, `filter`, `without_objectives`, `objectify` / `filter_and_objectify`, factorisation `compact_live_extras`) + sérialisation compacte `IrModelDesc` (feature `serde`) + tests unitaires |
| **3.2** | `colloscopes/constraints-colloscopes` | `ConfiguredObjectiveTag`, `ConfiguredIrModel`, `SolveConfig::build_ir` (100 % IR), pont unique `SolveConfig::build_model` = `build_ir` → `lower_to_modeler_model_with_log`, `ConfiguredColloscopeEvaluator::from_ir` (zéro `ilp-modeler`), oracles différentiels stricts |
| **3.3** | `colloscopes/gtk4`, `colloscopes/python`, `docs/python` | Export MPS direct via `SolveConfig::build_ir` → `lower_to_ilp_problem` (GTK4 `advanced_tools/mps.rs` + `diagnostics.rs` ; Python `ColloscopeModel` porté par `ConfiguredIrModel`, `blame` via `from_ir`, `export_mps` direct, `legacy_model` paresseux sur `solve()`) + mise à jour tests Python & e2e |
| **3.4** | `colloscopes/constraints-colloscopes`, `colloscopes/property-tests` | Suppression de `builder.rs::{build_model, build_model_with_log}` et de l'ancien constructeur `ConfiguredColloscopeEvaluator::new(&ConfiguredColloscopeModel)` (promotion `from_ir` → `new`), migration des tests d'intégration & benchmarks, validation complète workspace |

---

## 3. Détail étape par étape

---

### Étape 3.1 — Primitives de transformation & sérialisation `IrModelDesc` dans `generic/model-ir`

#### Objectifs
1. Ajouter la conversion rationnelle bornée `ObjectiveWeight::from_f64` et la réouverture `IrBuilder::from_model` (zéro copie d'arène).
2. Implémenter `DependencyGraph` en une seule passe topologique avant, stocké dans un tampon CSR plat (`BaseVarId` triés/dédupliqués).
3. Factoriser la passe de marquage de vivacité + compaction d'arène (`compact_live_extras`) partagée par `specialize`, `filter`, `without_objectives` et `filter_and_objectify`.
4. Implémenter `IrModel::map_names`, `IrModel::filter`, `IrModel::without_objectives`, `IrModel::objectify` et `IrModel::filter_and_objectify` (couvrant les trois variantes `Linear`, `Implies` et `Infeasible`).
5. Implémenter `IrModelDesc` (avec feature optionnelle `serde`), `IrModelDescMaps`, `DescError`, `IrModel::to_desc` et `IrModelDesc::to_model` avec validation intégrale de tous les invariants IR.

#### Fichiers touchés / créés
- **Modifiés** :
  - `generic/model-ir/Cargo.toml`
  - `generic/model-ir/src/lib.rs`
  - `generic/model-ir/src/types.rs`
  - `generic/model-ir/src/errors.rs`
  - `generic/model-ir/src/builder.rs`
  - `generic/model-ir/src/specialize.rs`
- **Créés** :
  - `generic/model-ir/src/dep_graph.rs`
  - `generic/model-ir/src/transform.rs`
  - `generic/model-ir/src/desc.rs`

#### Changements précis

##### 3.1.1 `generic/model-ir/Cargo.toml`
- Ajouter la feature optionnelle `serde` (cohérente avec `generic/ilp` et `generic/ilp-modeler`, aucune nouvelle dépendance externe) :
  ```toml
  [features]
  default = []
  serde = ["dep:serde"]

  [dependencies]
  collomatique-ilp = { path = "../../generic/ilp", default-features = false }
  collomatique-ilp-modeler = { path = "../../generic/ilp-modeler", default-features = false }
  serde = { workspace = true, features = ["derive"], optional = true }
  thiserror.workspace = true

  [dev-dependencies]
  collomatique-ilp = { path = "../../generic/ilp" }
  serde_json.workspace = true
  ```

##### 3.1.2 `generic/model-ir/src/types.rs`
1. **Dérivations `serde` conditionnelles** (`#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]`) sur :
   - `BaseVarId`, `ExtraId`, `ConstraintId`, `NodeId`, `LinExprRef`, `VarKind`, `Bounds`, `BoolLit`, `CmpOp`, `LinPred`, `ExtraDef`, `ConstraintExpr`, `ObjectiveWeight`, `ObjectiveTerm<O>`.
   - Implémentation manuelle `#[cfg(feature = "serde")] impl<T> serde::Serialize for SliceRef<T>` et `serde::Deserialize` sérialisant uniquement le couple `(self.offset, self.len)` (aucune borne `T: Serialize` requise, représentation compacte `[offset, len]` en JSON et 8 octets bruts en binaire).
2. **`ObjectiveWeight::from_f64`** :
   ```rust
   /// Convert a finite `f64` into a reduced rational [`ObjectiveWeight`].
   ///
   /// Exact for integers with `|value| <= 2^53` and common decimals (`0.5`, `0.1`,
   /// `12.34`, `1000.0`, ...). Uses bounded continued fractions (`den <= 10^15`,
   /// relative error `<= 1e-15`) for arbitrary finite floats.
   ///
   /// Returns `Err(InvalidObjectiveWeight)` if `value` is non-finite (`NaN`, `±∞`),
   /// if `|value|` exceeds `i64::MAX`, or if `0 < |value| < 1 / u64::MAX`.
   pub fn from_f64(value: f64) -> Result<Self, InvalidObjectiveWeight>
   ```
   - Algorithme exact :
     - Si `!value.is_finite()` → `Err(InvalidObjectiveWeight)`.
     - Si `value == 0.0` → `Ok(Self::ZERO)`.
     - `let neg = value.is_sign_negative(); let abs = value.abs();`
     - Si `abs >= (i64::MAX as f64)` → `Err(InvalidObjectiveWeight)` (évite tout dépassement de conversion `f64 -> i64`).
     - Chemin rapide entier exact : si `abs.fract() == 0.0`, `let n = abs as i64; Ok(Self::integer(if neg { -n } else { n }))`.
     - Fraction continue bornée avec `MAX_DEN: u64 = 1_000_000_000_000_000` ($10^{15}$) et `MAX_NUM: u64 = i64::MAX as u64` :
       - Convergentes $(p_{-2}, p_{-1}) = (0, 1)$, $(q_{-2}, q_{-1}) = (1, 0)$, itération sur $a_k = \lfloor x_k \rfloor$ avec arithmétique `u128` contrôlée.
       - Gardes de sûreté flottante dans la boucle : avant tout cast `x.floor() as u128`, vérifier `!x.is_finite() || x >= (MAX_DEN as f64)` (sortie propre) ; calculer `rem = x - x.floor()` et arrêter si `rem <= 0.0` (évite toute division par zéro ou `NaN`).
       - Arrêt dès que `((p as f64) / (q as f64) - abs).abs() <= abs * 1e-15` (précision relative ≤ 4 ULP `f64`, ≤ 30 itérations), ou quand la convergente suivante dépasserait `MAX_DEN` ou `MAX_NUM` (avec semi-convergente optimale si nécessaire).
       - Cas très petit ($0 < \text{abs} < 10^{-15}$) : calculer `let inv = 1.0 / abs;` ; si `inv.is_finite() && inv < (u64::MAX as f64)` (avec `round()` borné dans `1..=u64::MAX`), retourner `±1 / (inv.round().clamp(1.0, u64::MAX as f64) as u64)` ; sinon `Err(InvalidObjectiveWeight)`.
       - Retourner `Self { num, den }.reduced()`.
   - Garanties : `from_f64(0.0) == Ok(0/1)`, `from_f64(1000.0) == Ok(1000/1)`, `from_f64(0.1) == Ok(1/10)`, `from_f64(12.34) == Ok(617/50)`, `from_f64(w).unwrap().to_f64()` dans `1e-14` relatif de `w` pour tout $w \in [10^{-15}, 10^{15}]$.

##### 3.1.3 `generic/model-ir/src/errors.rs`
- Mettre à jour le texte d'affichage de `InvalidObjectiveWeight` (ligne 24) de `"objective weight denominator must be non-zero"` vers `"invalid objective weight"` (puisqu'il couvre désormais aussi `ObjectiveWeight::from_f64` sur `NaN`/`±∞`/hors bornes).
- Ajouter deux nouveaux types d'erreur propres (réexportés depuis `lib.rs`) :
```rust
/// Error returned by [`crate::IrModel::objectify`] or [`crate::IrModel::filter_and_objectify`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ObjectifyError<E: UsableData> {
    #[error("invalid objective weight (denominator 0 or negative) for constraint {constraint:?}")]
    InvalidObjectiveWeight { constraint: ConstraintId },
    #[error("duplicate extra name `{0:?}` produced during objectification")]
    DuplicateExtra(E),
    #[error("arithmetic overflow while objectifying constraint {constraint:?}")]
    ArithmeticOverflow { constraint: ConstraintId },
    #[error("propagated bounds overflow i64 for objectified penalty extra `{extra:?}`")]
    BoundOverflow { extra: E },
}

/// Error returned by [`crate::IrModelDesc::to_model`] when deserialized IR data violates
/// an [`crate::IrModel`] invariant.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DescError {
    #[error("extra_defs length ({defs}) does not match extra_bounds length ({bounds})")]
    ExtraBoundsLenMismatch { defs: usize, bounds: usize },
    #[error("invalid bounds [{min}, {max}] for base variable {index}")]
    InvalidBaseBounds { index: usize, min: i64, max: i64 },
    #[error("arena slice out of bounds: {kind} offset={offset} len={len} exceeds {arena_len}")]
    SliceOutOfBounds {
        kind: &'static str,
        offset: u32,
        len: u32,
        arena_len: usize,
    },
    #[error("invalid base variable id {id:?}")]
    InvalidBaseVarId { id: BaseVarId },
    #[error("invalid or non-topological extra id {id:?} (limit {limit})")]
    InvalidExtraId { id: ExtraId, limit: usize },
    #[error("non-canonical linear terms slice (unsorted, duplicate, or zero coefficient)")]
    NonCanonicalLinTerms,
    #[error("empty integer aggregate for extra {index}")]
    EmptyIntAggregate { index: usize },
    #[error("non-boolean node {node:?} used as boolean literal")]
    NonBooleanLiteral { node: NodeId },
    #[error("propagated bounds mismatch for extra {index}: declared {declared:?}, expected {expected:?}")]
    ExtraBoundsMismatch {
        index: usize,
        declared: Bounds,
        expected: Bounds,
    },
    #[error("objective term at index {index} has invalid weight (denominator 0)")]
    InvalidObjectiveWeight { index: usize },
    #[error("arithmetic or bound overflow while validating IR model description")]
    ArithmeticOverflow,
}
```

##### 3.1.4 `generic/model-ir/src/builder.rs`
- Ajouter `IrBuilder::from_model` :
  ```rust
  /// Convert an existing [`IrModel`] back into an [`IrBuilder`] so additional
  /// constraints, extras, and objective terms can be appended without rebuilding
  /// the model from scratch.
  ///
  /// The returned builder is in [`BuildMode::Full`] and preserves all base-variable
  /// IDs, existing extras (marked as already defined), constraints, objectives, and
  /// arena payloads without cloning the arena.
  ///
  /// Note: `forced_extras` is initialized empty, so any extra that was previously
  /// kept solely via [`IrBuilder::force_extra`] (with no constraint or objective
  /// reference) will be pruned on the next [`IrBuilder::build`] unless re-forced.
  pub fn from_model(model: IrModel<B, E, C, O>) -> Self
  ```
  - Transfère `base_vars`, `base_var_index`, `extras = model.extra_names`, `extra_index`, `extra_defs = model.extra_defs.into_iter().map(Some).collect()`, `forced_extras = Vec::new()`, `constraints`, `objectives`, `arena`.
  - Rendre `pub(crate)` les fonctions de validation/propagation déjà présentes dans `builder.rs` (`propagate_extra_bounds`, `checked_lin_expr_bounds_i128`, `validate_bool_lit`) afin que `desc.rs` et `transform.rs` réutilisent **exactement la même logique de bornes** sans aucune duplication.

##### 3.1.5 `generic/model-ir/src/dep_graph.rs`
```rust
/// Transitive base-variable dependency graph of an [`IrModel`].
///
/// Computed in a single forward topological pass over `model.extra_defs()`.
/// Every extra's transitive base-variable footprint is stored as a sorted,
/// deduplicated slice of [`BaseVarId`] in a flat CSR buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyGraph {
    /// Identity slice `[BaseVarId(0), ..., BaseVarId(N-1)]` enabling zero-allocation
    /// `&[BaseVarId]` slices in [`Self::node_footprint`] for base nodes as well as extras.
    base_ids: Vec<BaseVarId>,
    /// CSR offsets of length `num_extras + 1` into `extra_footprints`.
    extra_offsets: Vec<u32>,
    /// Flat sorted, deduplicated base-variable footprints for every extra.
    extra_footprints: Vec<BaseVarId>,
}
```
API publique complète :
- `pub fn build<B: Hash + Eq, E: Hash + Eq, C, O>(model: &IrModel<B, E, C, O>) -> Self`
  - **Passe unique** `for idx in 0..model.num_extras()` : collecte dans un `scratch: Vec<BaseVarId>` les `BaseVarId` directs et étend avec `extra_footprints[extra_offsets[dep]..extra_offsets[dep+1]]` pour chaque dépendance directe `NodeId::Extra(dep)` (garantie `dep.index() < idx` par l'invariant topologique d'`IrModel`). Trie (`sort_unstable`) + `dedup`, pousse dans `extra_footprints`, enregistre `extra_offsets.push(...)`.
  - Visite exhaustive de tous les variants d'`ExtraDef` :
    - `BoolAnd(s) | BoolOr(s)` → `lit.node()` pour chaque littéral ;
    - `BoolDot(s)` → `a.node()`, `b.node()` pour chaque paire ;
    - `Reify(pred)` → `node` pour chaque terme de `pred.expr` ;
    - `IntMin(s) | IntMax(s)` → `node` pour chaque terme de chaque expression ;
    - `MaxZero(e) | Abs(e)` → `node` pour chaque terme de `e`.
- `pub fn num_base_vars(&self) -> usize`
- `pub fn num_extras(&self) -> usize`
- `pub fn extra_footprint(&self, id: ExtraId) -> &[BaseVarId]`
- `pub fn node_footprint(&self, node: NodeId) -> &[BaseVarId]`
- `pub fn node_any_base_var(&self, node: NodeId, pred: impl FnMut(BaseVarId) -> bool) -> bool`
- `pub fn node_all_base_vars(&self, node: NodeId, pred: impl FnMut(BaseVarId) -> bool) -> bool`
- `pub fn for_each_lin_expr_base_var<B: Hash + Eq, E: Hash + Eq, C, O>(&self, model: &IrModel<B, E, C, O>, expr: LinExprRef, f: impl FnMut(BaseVarId))` *(zéro allocation ; un même `BaseVarId` peut être visité plusieurs fois s'il apparaît dans plusieurs termes de `expr`)*
- `pub fn lin_expr_footprint<B: Hash + Eq, E: Hash + Eq, C, O>(&self, model: &IrModel<B, E, C, O>, expr: LinExprRef) -> Vec<BaseVarId>` *(trié & dédupliqué)*
- `pub fn for_each_constraint_base_var<B: Hash + Eq, E: Hash + Eq, C, O>(&self, model: &IrModel<B, E, C, O>, id: ConstraintId, f: impl FnMut(BaseVarId))` *(zéro allocation ; visite `pred.expr` pour `Linear`, `cond.node()` + `target.expr` pour `Implies`, rien pour `Infeasible`)*
- `pub fn constraint_footprint<B: Hash + Eq, E: Hash + Eq, C, O>(&self, model: &IrModel<B, E, C, O>, id: ConstraintId) -> Vec<BaseVarId>` *(trié & dédupliqué)*
- Méthode de commodité sur `IrModel` : `pub fn dependency_graph(&self) -> DependencyGraph`.

##### 3.1.6 `generic/model-ir/src/transform.rs` & factorisation avec `specialize.rs`
1. **Factorisation de la compaction (`pub(crate) fn compact_live_extras`)** :
   - Extraire Pass 3 de `specialize.rs` (lignes 268–363) dans une fonction `pub(crate)` réutilisée par `specialize_filtered`, `filter`, `without_objectives` et `filter_and_objectify`.
   - Entrées : `base_vars`, `base_var_index`, `extras: Vec<(E, ExtraDef, Bounds)>`, `constraints: Vec<(ConstraintExpr, C)>`, `objectives: Vec<ObjectiveTerm<O>>`, `src_arena: &IrArena`.
   - Effet : marquage topologique inverse de tous les extras atteignables depuis `constraints` et `objectives` ; les `ObjectiveTerm` de poids nul (`obj.weight.is_zero()`) sont **à la fois ignorés lors du marquage de vivacité et supprimés de `final_objectives`** (garantissant que `remap_lin_expr` ne rencontre jamais un `ExtraId` mort non remappé). Compaction des `ExtraId` dans l'ordre topologique relatif, remappage vers une `IrArena` fraîche sans termes morts, retour `Result<IrModel<B, E, C, O>, ()>` (erreur uniquement si `final_arena.has_overflow`).
2. **`IrModel::map_names`** :
   ```rust
   pub fn map_names<E2, C2, O2>(
       self,
       mut map_extra: impl FnMut(E) -> E2,
       mut map_constraint: impl FnMut(C) -> C2,
       mut map_objective_tag: impl FnMut(O) -> O2,
   ) -> Result<IrModel<B, E2, C2, O2>, DuplicateExtra<E2>>
   where
       B: Hash + Eq,
       E: Hash + Eq,
       E2: UsableData,
   ```
   - Préserve `base_vars`, `base_var_index`, `extra_defs`, `extra_bounds` et `arena` **sans copie ni réallocation d'arène**. Reconstruit `extra_names` et `extra_index` en vérifiant l'absence de collision (`DuplicateExtra`).
3. **`IrModel::filter`** :
   ```rust
   pub fn filter(
       &self,
       keep_constraint: impl FnMut(ConstraintId, ConstraintExpr, &C) -> bool,
       keep_objective_node: impl FnMut(NodeId, &O) -> bool,
   ) -> IrModel<B, E, C, O>
   where
       B: UsableData,
       E: UsableData,
       C: Clone,
       O: Clone,
   ```
   - Conserve toutes les variables de base (préserve tous les `BaseVarId`).
   - Conserve les contraintes retenues par `keep_constraint(cid, expr, desc)`.
   - Filtre **terme par terme** (`(NodeId, i64)`) chaque `ObjectiveTerm` avec `keep_objective_node(node, &term.tag)` *(indispensable pour `InterrogationCost`, qui est une somme unique sur toutes les semaines de toutes les périodes dans `ir_builder/misc.rs:411–446`)* :
     - Ignore les termes d'objectif avec `weight.is_zero()`.
     - Si `term.expr.terms` était non vide et que **tous** ses termes variables ont été filtrés → supprime l'`ObjectiveTerm` complet (ne laisse pas de constante orpheline).
     - Si `term.expr.terms` était déjà vide (terme purement constant avec `constant != 0`) → le conserve.
   - Élague tous les extras morts et compacte l'arène via `compact_live_extras`.
4. **`IrModel::without_objectives`** :
   ```rust
   pub fn without_objectives(&self) -> IrModel<B, E, C, O>
   where
       B: UsableData,
       E: UsableData,
       C: Clone,
       O: Clone,
   ```
   - Conserve toutes les variables de base et toutes les contraintes, supprime **tous** les `ObjectiveTerm` (y compris purement constants), élague tous les extras uniquement utilisés par l'objectif et compacte l'arène.
   - Sert directement à la fois au mode `checker=True` (faisabilité pure) de l'export MPS et à la compilation légère de `ConfiguredColloscopeEvaluator`.
5. **`IrModel::filter_and_objectify` et `IrModel::objectify`** :
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub enum ConstraintAction<O> {
       Keep,
       Drop,
       Objectify { weight: ObjectiveWeight, tag: O },
   }

   pub fn filter_and_objectify(
       &self,
       mut classify_constraint: impl FnMut(ConstraintId, ConstraintExpr, &C) -> ConstraintAction<O>,
       mut keep_objective_node: impl FnMut(NodeId, &O) -> bool,
       mut make_penalty_extra: impl FnMut(ConstraintId, usize) -> E,
   ) -> Result<IrModel<B, E, C, O>, ObjectifyError<E>>
   where
       B: UsableData,
       E: UsableData,
       C: Clone,
       O: Clone,

   pub fn objectify(
       &self,
       mut should_objectify: impl FnMut(ConstraintId, ConstraintExpr, &C) -> Option<(ObjectiveWeight, O)>,
       make_penalty_extra: impl FnMut(ConstraintId, usize) -> E,
   ) -> Result<IrModel<B, E, C, O>, ObjectifyError<E>>
   where
       B: UsableData,
       E: UsableData,
       C: Clone,
       O: Clone,
   ```
   - **Ordre critique** :
     1. Filtrer d'abord les **objectifs préexistants** (`self.objectives`) avec `keep_objective_node` (les nouveaux termes d'objectif issus de l'objectification ne sont **jamais** filtrés par `keep_objective_node`, reproduisant fidèlement l'ordre de `SolveConfig`).
     2. Parcourir `self.constraints` avec `classify_constraint(cid, expr, desc)` :
        - `Keep` → conservée comme contrainte dure.
        - `Drop` → ignorée.
        - `Objectify { weight, tag }` :
          - Si `weight.den == 0 || weight.is_negative()` → `Err(ObjectifyError::InvalidObjectiveWeight { constraint: cid })` *(un poids négatif briserait la monotonie `Polarity::PosOnly` des pénalités convexes `MaxZero`/`Abs` et récompenserait la violation)*.
          - Si `weight.is_zero()` → contrainte retirée sans émettre d'extra ni de terme d'objectif.
          - Sinon (`weight.is_positive()`), abaissement sémantique exact selon le variant de `ConstraintExpr` (voir §3.1.7 pour la preuve d'équivalence).
     3. Les nouveaux extras de pénalité sont ajoutés **après** les extras existants (`0..old_num_extras`), donc l'ordre topologique est garanti par construction (ils ne référencent que des variables de base et des extras `< old_num_extras`). Chaque nouveau nom est vérifié contre les noms existants et déjà créés (`DuplicateExtra`).
     4. Appel à `compact_live_extras` : élague tous les extras devenus morts (ceux uniquement utilisés par des contraintes `Drop` ou des objectifs filtrés) et compacte les `ExtraId` et l'arène.

##### 3.1.7 Preuve d'équivalence mathématique de l'objectification IR

Soit $v = \text{eval}(\text{expr})$, bornes propagées $[lo, hi] = \text{lin\_expr\_bounds}(\text{expr})$ en `i128`, et $r = \text{rhs}$.

| `ConstraintExpr` | Violation exacte $V(x) \ge 0$ | Forme IR émise (poids $w > 0$) | Forme ILP sous `Polarity::PosOnly` (`lower_to_ilp_problem`) | Équivalence avec `ilp-modeler::objectify_single` |
|---|---|---|---|---|
| `Linear(expr <= r)` | $\max(0, v - r)$ | Si $hi \le r$ : rien. Si $lo \ge r$ : terme direct $w \cdot (v - r)$. Sinon : `z = MaxZero(expr - r)`, obj $w \cdot z$. | $z \ge v - r, z \ge 0$ (0 binaire) | Identique ($v - r \le z$, min $w \cdot z$) |
| `Linear(expr >= r)` | $\max(0, r - v)$ | Si $lo \ge r$ : rien. Si $hi \le r$ : terme direct $w \cdot (r - v)$. Sinon : `z = MaxZero(r - expr)`, obj $w \cdot z$. | $z \ge r - v, z \ge 0$ (0 binaire) | Identique ($r - v \le z$, min $w \cdot z$) |
| `Linear(expr == r)` | $|v - r|$ | Si $lo = hi = r$ : rien. Si $lo \ge r$ : direct $w(v - r)$. Si $hi \le r$ : direct $w(r - v)$. Sinon : `z = Abs(expr - r)`, obj $w \cdot z$. | $z \ge v - r, z \ge r - v, z \ge 0$ (0 binaire) | Identique ($v - r \le z, v - r \ge -z$, min $w \cdot z$) |
| `Implies { cond, expr <= r }` | $0$ si $c=0$, $\max(0, v-r)$ si $c=1$ *(ou $1$ si $lo > r$, voir note)* | Si $hi \le r$ : rien. Si $lo > r$ : direct $w \cdot c$. Sinon : `z = MaxZero(expr + (hi-r)*c - hi)`, obj $w \cdot z$. | $z \ge v + (hi - r)c - hi, z \ge 0$ (0 binaire) | Identique à l'abaissement `emit_leq_half` / `force_cond_false` + `objectify_single` |
| `Implies { cond, expr >= r }` | $0$ si $c=0$, $\max(0, r-v)$ si $c=1$ *(ou $1$ si $hi < r$, voir note)* | Si $lo \ge r$ : rien. Si $hi < r$ : direct $w \cdot c$. Sinon : `z = MaxZero(lo + (r-lo)*c - expr)`, obj $w \cdot z$. | $z \ge lo + (r - lo)c - v, z \ge 0$ (0 binaire) | Identique à `emit_geq_half` / `force_cond_false` + `objectify_single` *(couvre notamment `GroupCountPerInterrogationMin` sur une période fixée avec `use_current_values = true` !)* |
| `Implies { cond, expr == r }` | $0$ si $c=0$, $|v-r|$ si $c=1$ *(ou $1$ si $r \notin [lo, hi]$, voir note)* | Si $lo = hi = r$ : rien. Si $r < lo \lor r > hi$ : direct $w \cdot c$. Sinon : demi-inégalité `Leq` (si $hi > r$, `half_idx = 0`) + demi-inégalité `Geq` (si $lo < r$, `half_idx = 1`), chacune en `MaxZero`. | Somme des 2 demi-pénalités $= 0$ si $c=0$, $= |v-r|$ si $c=1$ (0 binaire) | Identique aux 2 lignes émises par `lower_constraint_expr` + `objectify_single` |
| `Infeasible` | $1$ | Terme constant direct $w \cdot 1$ | Constante $w$ | Identique ($1 \le 0$ objectifié) |

*Notes critiques d'implémentation* :
1. **Branches `Implies` inconditionnellement infaisables** ($lo > r$, $hi < r$, $r < lo \lor r > hi$) : `lower_constraint_expr` dans `ilp.rs` abaisse ces branches en `force_cond_false` ($c \le 0$), dont la violation objectifiée est exactement $c \in \{0, 1\}$ (pénalité $w \cdot c$, soit $1$ quand $c = 1$). Pour `BoolLit::Pos(node)`, l'expression directe est `terms: [(node, 1)], constant: 0` ; pour `BoolLit::Neg(node)`, l'expression directe est `1 - node`, soit `terms: [(node, -1)], constant: 1`.
2. **Convention fixe de `half_idx`** : `half_idx = 0` désigne toujours l'extra principal (ou la demi-inégalité `Leq` pour `Implies { Eq }`) et `half_idx = 1` désigne toujours la demi-inégalité `Geq` pour `Implies { Eq }`, afin que le nom d'extra soit non ambigu même si seule une des deux demi-inégalités est non triviale.
3. **Arithmétique intermédiaire `i128`** : tous les déplacements de constante et big-M (`expr.constant - r`, `r - expr.constant`, `M = hi - r`, `M = r - lo`, `expr.constant - hi`, `lo - expr.constant`) sont calculés en `i128` puis convertis via `i64::try_from` avant injection dans `LinExprBuilder` (qui fusionne proprement les coefficients si `cond.node()` apparaît également dans `expr`). Tout débordement lève `ObjectifyError::ArithmeticOverflow { constraint }` ou `ObjectifyError::BoundOverflow { extra }`.

##### 3.1.8 `generic/model-ir/src/desc.rs`
```rust
/// Compact, domain-erased serializable representation of an [`IrModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IrModelDesc {
    pub base_vars: Vec<VarKind>,
    pub extra_defs: Vec<ExtraDef>,
    pub extra_bounds: Vec<Bounds>,
    pub constraints: Vec<ConstraintExpr>,
    pub objectives: Vec<ObjectiveTerm<u32>>,
    pub arena_lin_terms: Vec<(NodeId, i64)>,
    pub arena_bool_lits: Vec<BoolLit>,
    pub arena_bool_pairs: Vec<(BoolLit, BoolLit)>,
    pub arena_lin_exprs: Vec<LinExprRef>,
}

/// Domain reverse-mapping tables retained on the caller side to decode solutions,
/// blame, and tagged objectives produced from an [`IrModelDesc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrModelDescMaps<B, E, C, O> {
    pub base_vars: Vec<B>,
    pub extras: Vec<E>,
    pub constraints: Vec<C>,
    pub objective_tags: Vec<O>,
}
```
- `IrModel::to_desc(&self) -> (IrModelDesc, IrModelDescMaps<B, E, C, O>)` (avec `B: Clone, E: Clone, C: Clone, O: Hash + Eq + Clone`) :
  - Déduplique `objective_tags` via `HashMap<O, u32>` en préservant l'ordre d'apparition, afin qu'`eval_objective_by_tag` sur le modèle reconstruit produise exactement les mêmes groupes de tags.
  - Copie directement les 4 tampons plats CSR de `self.arena` et les vecteurs denses.
- `IrModelDesc::to_model(&self) -> Result<IrModel<u32, u32, u32, u32>, DescError>` :
  - Valide **exhaustivement** tous les invariants sans jamais faire confiance au payload désérialisé :
    1. `extra_defs.len() == extra_bounds.len()`, et toutes les longueurs indexées en `u32` vérifient `<= u32::MAX as usize` (`base_vars`, `extra_defs`, `constraints`, `arena_lin_terms`, `arena_bool_lits`, `arena_bool_pairs`, `arena_lin_exprs`).
    2. Chaque `VarKind::Int { min, max }` vérifie `min <= max`.
    3. Chaque `SliceRef` vérifie `offset.checked_add(len).is_some_and(|end| (end as usize) <= arena_len)` ; pour `IntMin`/`IntMax`, la validation vérifie **à la fois** la `SliceRef<LinExprRef>` externe **et** la `SliceRef<(NodeId, i64)>` interne (`expr.terms`) de chaque `LinExprRef`.
    4. Chaque `NodeId::Base(b)` vérifie `b.index() < base_vars.len()`.
    5. Chaque `NodeId::Extra(e)` dans `extra_defs[i]` vérifie `e.index() < i` (ordre topologique strict !) et dans `constraints`/`objectives` vérifie `e.index() < extra_defs.len()`.
    6. Chaque `LinExprRef` a des termes strictement triés par `NodeId` sans doublon ni coefficient `0`, et ses bornes `i128` ne débordent pas.
    7. Chaque `IntMin`/`IntMax` est non vide.
    8. Chaque `BoolLit` référence un nœud de bornes dans `[0, 1]`.
    9. Chaque `extra_bounds[i]` coïncide exactement avec `propagate_extra_bounds(...)` (garantit la validité des big-M de `lower_to_ilp_problem`).
    10. Chaque `ObjectiveTerm` vérifie `weight.den > 0`.
  - Construit `base_var_index` (`0..N`) et `extra_index` (`0..M`) en $O(N + M)$.

#### Validation Étape 3.1
Tests unitaires exhaustifs dans `generic/model-ir` :
- `ObjectiveWeight::from_f64` : `0.0`, entiers positifs/négatifs, décimaux exacts (`0.5`, `0.1`, `12.34`), irrationnels (`PI`), très petits (`1e-12`), rejets (`NaN`, `±∞`, `1e20`).
- `DependencyGraph` : chaîne d'extras, diamant, `BoolAnd`/`BoolOr`/`BoolDot`/`Reify`/`IntMin`/`IntMax`/`MaxZero`/`Abs`, `Implies`, `Infeasible`, empreinte vide, cohérence `for_each_*` vs `*_footprint`.
- `IrModel::filter` & `without_objectives` : conservation des `BaseVarId`, filtrage terme-à-terme d'un `ObjectiveTerm` multi-termes (cas `InterrogationCost`), suppression d'un terme d'objectif quand tous ses termes variables sont retirés, élagage et compaction des extras morts, identité sémantique via `CompiledEvaluator`.
- `IrModel::objectify` & `filter_and_objectify` : tous les 7 cas du tableau §3.1.7 (`Linear` `Leq`/`Geq`/`Eq`, `Implies` `Leq`/`Geq`/`Eq`, `Infeasible`), poids `0` (drop sans extra), `DuplicateExtra`, `InvalidObjectiveWeight`, comparaison exacte de la valeur optimale CoinCBC (`lower_to_ilp_problem`) vs `CompiledEvaluator::eval_objective` sur chaque cas !
- `IrBuilder::from_model` : ajout de contraintes + extras + objectifs à un modèle existant, égalité d'évaluation et de solution ILP.
- `IrModelDesc` : round-trip `to_desc` → `serde_json::to_string` → `serde_json::from_str` → `to_model` sur des modèles couvrant tous les opérateurs IR, égalité exacte `CompiledEvaluator` (`check`, `eval_objective`, `eval_objective_by_tag`) et `lower_to_ilp_problem` ; tests négatifs pour chacun des 11 variants de `DescError` (slice hors bornes, cycle / extra non topologique, bornes fausses, coefficient nul, `IntMin` vide, `BoolLit` non booléen, `den == 0`, etc.).

Commandes :
```bash
cargo test -p collomatique-model-ir
cargo test -p collomatique-model-ir --features serde
cargo clippy -p collomatique-model-ir --all-targets --features serde
```

---

### Étape 3.2 — `SolveConfig::build_ir`, `ConfiguredIrModel` & `ConfiguredColloscopeEvaluator::from_ir` dans `colloscopes/constraints-colloscopes`

#### Objectifs
1. Introduire `ConfiguredObjectiveTag` et `ConfiguredIrModel` dans `colloscopes/constraints-colloscopes`.
2. Réécrire la logique métier de `SolveConfig` intégralement en IR (`SolveConfig::build_ir`) :
   `build_ir(Full)` → `specialize_for_fixed_group_lists` → `map_names` → `dependency_graph` → `filter_and_objectify` → `IrBuilder::from_model` (+ pins `Fixed` + ancres L1 `AnchorWeek`/`AnchorGroupList`) → `build()`.
3. Réduire `SolveConfig::build_model` au seul pont transitoire `self.build_ir(data, log)` → `lower_to_modeler_model_with_log(&ir, log)` (**1 seul build `ilp-modeler` au lieu de 2**).
4. Ajouter `ConfiguredColloscopeEvaluator::from_ir` (zéro `ilp-modeler`, zéro rebuild `build_ir(CheckerOnly)`) tout en conservant temporairement `ConfiguredColloscopeEvaluator::new(&ConfiguredColloscopeModel)` jusqu'à l'Étape 3.4 pour que `colloscopes/python` compile sans interruption.
5. Prouver l'équivalence mathématique et sémantique stricte via une batterie d'oracles différentiels (contraintes actives, blâme, pins `Fixed`, valeur optimale ILP, score évalué par `CompiledEvaluator` sur toutes les configurations `SolveConfig`).

#### Fichiers touchés / créés
- **Modifiés** :
  - `colloscopes/constraints-colloscopes/src/config.rs`
  - `colloscopes/constraints-colloscopes/src/evaluator.rs`
  - `colloscopes/constraints-colloscopes/src/lib.rs`
  - `colloscopes/constraints-colloscopes/tests/configured_evaluator.rs`
- **Créés** :
  - `colloscopes/constraints-colloscopes/tests/solve_config_ir.rs` *(oracles différentiels dédiés `SolveConfig::build_ir`)*

#### Changements précis

##### 3.2.1 Nouveaux types dans `colloscopes/constraints-colloscopes/src/config.rs` & `lib.rs`
- Ajouter `ConfiguredObjectiveTag` :
  ```rust
  /// Objective-term family tag for a [`ConfiguredIrModel`].
  #[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
  pub enum ConfiguredObjectiveTag {
      /// An objective term originating from the canonical colloscope IR.
      Inner(crate::ObjectiveTag),
      /// Soft L1 "keep current value" anchor penalty (`AnchorWeek` / `AnchorGroupList`).
      L1Anchor,
      /// Softened cross-fixed-period constraint penalty (`CrossPeriod`).
      CrossPeriod,
  }
  ```
- Dans `src/lib.rs`, définir et réexporter :
  ```rust
  /// Configured IR model produced by [`SolveConfig::build_ir`].
  pub type ConfiguredIrModel =
      IrModel<Var, ConfiguredExtra, ConfiguredConstraintDesc, ConfiguredObjectiveTag>;
  ```
  Réexporter `ConfiguredObjectiveTag`, `ConfiguredIrModel` et `IrStats` (utile pour Python et les tests) depuis `lib.rs`.

##### 3.2.2 Décision d'architecture clé : conservation des variables de périodes non recomputées via pins `Linear(var == val)`

**Pourquoi ne PAS supprimer les `GroupInInterrogation` des périodes non recomputées via `IrModel::specialize` dans `SolveConfig::build_ir` ?**
1. **Décodage legacy `convert::build_colloscope`** (`gtk4/src/editor/colloscope.rs:242`, `python/src/solve.rs:646`) : `build_colloscope(params, &solution_config_data, &fixed_group_lists)` ne réinjecte que `fixed_group_lists` (`StudentInGroup`) ; il lit **toutes** les `GroupInInterrogation` (y compris celles des périodes non recomputées) directement depuis la solution du solveur. Supprimer ces variables via `specialize` effacerait silencieusement les périodes figées à la fin d'une résolution !
2. **Vérification `ConfiguredColloscopeEvaluator`** : `model.blame(colloscope)` doit pouvoir détecter et rapporter individuellement chaque pin `ConfiguredConstraintDesc::Fixed { var, value }` violé par un `colloscope` arbitraire passé en argument. Conserver ces pins comme contraintes `ConstraintExpr::Linear(LinPred::eq(var, val))` annotées `ConfiguredConstraintDesc::Fixed { var, value }` permet à `CompiledEvaluator` de les évaluer nativement dans la même passe DAG que les contraintes `Inner`.
3. **Coût ILP nul** : le présolveur de CoinCBC (et HiGHS/Gurobi sur export MPS) élimine les égalités unitaires `x == 0` / `x == 1` en quelques microsecondes.
4. **Compatibilité Plan 4** : si le futur moteur natif IR du Plan 4 souhaite éliminer également les variables de périodes figées avant recherche locale/CP, il lui suffira d'extraire les pins `Fixed` de `ConfiguredIrModel`, d'appeler `ir.specialize(&pins)` et de réinjecter ces valeurs lors du décodage — sans casser ni `blame()` ni le pont legacy.

En revanche, les **listes de groupes figées** (`recompute: None`) **continuent d'être spécialisées** via `specialize_for_fixed_group_lists` (exactement comme avant), éliminant leurs `StudentInGroup`, leurs 7 familles pures et les helpers `BoolDot` de `StudentAtInterrogation`.

##### 3.2.3 Pipeline exact de `SolveConfig::build_ir` (`src/config.rs`)

```rust
pub fn build_ir(
    &self,
    data: &InnerData,
    log: &mut (dyn FnMut(&str) + Send),
) -> Result<ConfiguredIrModel, String>
```

Détail des 3 phases (préservant les 3 marqueurs `--- ... (1/3) ---`, `(2/3)`, `(3/3)` attendus par `colloscopes/python/tests/scripts/build_model.py` et lisibles dans `loading_dialog`) :

1. **Validation des poids** (avant tout travail lourd) :
   - Vérifier que `self.l1_anchor_weight.is_finite() && self.l1_anchor_weight >= 0.0`, convertir en `anchor_weight = ObjectiveWeight::from_f64(self.l1_anchor_weight)` (sinon `Err(...)`).
   - Si `Some(w) = self.objectify_cross_fixed_period`, vérifier `w.is_finite() && w >= 0.0`, convertir en `cross_weight = ObjectiveWeight::from_f64(w)` (sinon `Err(...)`).
2. **Phase 1 — `--- Building canonical IR (1/3) ---`** :
   - `let params = &data.params; let colloscope = &data.colloscope;`
   - `let fixed = self.fixed_group_lists(params, colloscope);`
   - `let fixed_ids: BTreeSet<GroupListId> = fixed.keys().copied().collect();`
   - `let canonical = crate::ir_builder::build_ir(params, BuildMode::Full);` (log stats & durée).
   - `let base_ir = if fixed.is_empty() { canonical } else { crate::ir_builder::specialize_for_fixed_group_lists(&canonical, params, &fixed) };` (log stats & durée).
   - Envelopper les espaces de noms sans copier l'arène :
     ```rust
     let wrapped_ir = base_ir
         .map_names(
             ConfiguredExtra::Inner,
             ConfiguredConstraintDesc::Inner,
             ConfiguredObjectiveTag::Inner,
         )
         .expect("bijective wrapping cannot produce duplicate extras");
     ```
3. **Phase 2 — `--- Filtering and objectifying IR (2/3) ---`** :
   - Construire le graphe de dépendances en une passe : `let graph = wrapped_ir.dependency_graph();`.
   - Précalculer deux tables denses indexées par `BaseVarId::index()` (évite tout appel répété à `week_to_period_id` dans les boucles internes) :
     ```rust
     #[derive(Clone, Copy, PartialEq, Eq)]
     enum BaseVarClass {
         GiiRecompute,
         GiiFixedUseCurrent,
         GiiFixedDrop,
         SigRecompute,
         SigFixed,
     }
     ```
     - `base_class: Vec<BaseVarClass>` de longueur `wrapped_ir.num_base_vars()`.
     - Helper `is_recompute(c) = matches!(c, GiiRecompute | SigRecompute)`.
   - Appeler `wrapped_ir.filter_and_objectify(...)` :
     - **Classification de chaque contrainte `(cid, _expr, desc)`** (en utilisant `graph.for_each_constraint_base_var(&wrapped_ir, cid, ...)` — zéro allocation !) :
       - Balayer le footprint de `cid` : calculer `touches_gii`, `has_fixed_gii`, `has_drop_gii`, `has_fixed_sig`, `footprint_empty`.
       - Si `touches_gii` :
         - `!has_fixed_gii` → `ConstraintAction::Keep`
         - `has_drop_gii` → `ConstraintAction::Drop`
         - `Some(w) = cross_weight` → `ConstraintAction::Objectify { weight: w, tag: ConfiguredObjectiveTag::CrossPeriod }`
         - `None` → `ConstraintAction::Keep`
       - Sinon (contrainte pure `StudentInGroup` ou empreinte vide) :
         - `let drop = has_fixed_sig || (footprint_empty && matches!(desc, ConfiguredConstraintDesc::Inner(ConstraintDesc::Level1(StructuralConstraint::StudentHasGroup { group_list, .. })) if self.group_list_data(group_list).recompute.is_none()));`
         - `drop` → `Drop`, sinon `Keep`.
     - **Filtrage des objectifs préexistants** :
       - `|node, _tag| graph.node_any_base_var(node, |b| is_recompute(base_class[b.index()]))`
     - **Nommage des extras cross-period** :
       - Compteur monotone `next_cross_idx: usize` → `ConfiguredExtra::CrossPeriod(idx)`.
     - Loguer `Constraints: {kept} kept, {dropped} dropped, {stored} objectified`.
4. **Phase 3 — `--- Finalizing configured IR (3/3) ---`** :
   - Calculer les valeurs courantes des variables de base depuis `colloscope` :
     - Appeler `let complete = crate::convert::build_complete_config(params, colloscope, &fixed_ids).expect("colloscope from the document is compatible with its parameters");` (ou encoder directement les valeurs `0|1` sur les `base_vars()` de `filtered_ir` — utiliser `complete` garantit d'emblée 100 % d'identité sur le sous-ensemble exact de variables).
   - **Déterminisme strict (pins `Fixed` et ancres L1)** : parcourir les variables de base de `filtered_ir` dans l'ordre canonique `BaseVarId` (`for (var, _) in filtered_ir.base_vars()`, avec `let id = filtered_ir.base_var_id(var).expect("base_var from base_vars exists");` — ou via un accesseur `IrModel::iter_base_vars()` miroir de `iter_extras`/`iter_constraints`) plutôt que l'ordre aléatoire de la `HashMap` de `complete.get_values()`, en consultant `let value = complete.get(var.clone()).unwrap_or(0.0);` et `let int_val = i64::from(value > 0.5);`.
   - Ouvrir `let mut builder = IrBuilder::from_model(filtered_ir);` (après avoir collecté les listes ordonnées `pins: Vec<(BaseVarId, Var, i64)>`, `anchor_weeks: BTreeMap<GlobalWeek, Vec<(BaseVarId, i64)>>` et `anchor_group_lists: BTreeMap<GroupListId, Vec<(BaseVarId, i64)>>`).
   - **Pins durs (`Fixed`)** : pour chaque `(id, var, int_val)` où `!self.var_is_recompute(params, &var)` :
     - `let expr = builder.var_expr(id);`
     - `builder.add_linear_constraint(LinPred::eq(expr, int_val), ConfiguredConstraintDesc::Fixed { var, value: OrderedFloat(int_val as f64) });`
   - **Ancres L1 douces (`AnchorWeek` / `AnchorGroupList`)** :
     - Regroupées par `(week, Vec<(BaseVarId, i64)>)` (`GroupInInterrogation` avec `data.recompute && data.use_current_values`) et `(group_list, Vec<(BaseVarId, i64)>)` (`StudentInGroup` avec `recompute.as_ref().is_some_and(|r| r.previous_values_as_objective)`), en ordre canonique déterministe.
     - Si `!anchor_weight.is_zero()` :
       - Pour chaque `(week, vars)` non vide de `anchor_weeks` (et symétriquement `(gl_id, vars)` de `anchor_group_lists`) :
         - Construire la distance L1 exacte pour variables binaires $x \in \{0, 1\}$ :
           $$S = \sum_{v(x)=0} x + \sum_{v(x)=1} (1 - x) = \sum_{x} |x - v(x)| \ge 0$$
           via `LinExprBuilder` : `val == 0` → `lin.add_var(id)` ; `val == 1` → `lin.add_const(1); lin.sub_var(id)`.
         - Définir l'extra `let extra = builder.define_extra(ConfiguredExtra::AnchorWeek(week), ExtraDef::MaxZero(s_expr))` (resp. `AnchorGroupList(gl_id)`).
         - Ajouter le terme d'objectif : `builder.add_objective_tagged(anchor_weight, builder.var_expr(extra), ConfiguredObjectiveTag::L1Anchor)`.
         - **Vérification mathématique & structurelle** :
           1. Comme $S \ge 0$ toujours (`lo(S) == 0`), `lower_to_ilp_problem` et `lower_to_modeler_model` abaissent `MaxZero(S)` en **une unique égalité linéaire** `z == S` (0 binaire, 0 slack par variable !).
           2. Pour toute affectation binaire, $w \cdot z = w \cdot \sum |x - v(x)|$, **strictement identique** à l'ancien `objectify_with_balance_and_coef(penalty, 0.0, l1_anchor_weight * count)`.
           3. L'empreinte de `AnchorWeek(w)` ne contient que les variables de la semaine `w`, et celle de `AnchorGroupList(gl)` que celles de `gl` → compatibilité totale avec l'ordonnancement par époques d'`IncrementalStrategy` !
           4. L'extra `AnchorGroupList(gl)` existe bien dans le modèle (exigé par `tests/group_lists_unification.rs:939`, `colloscopes/python/tests/scripts/build_model.py:107`, et `export_mps.py:72`) et est proprement élagué par `without_objectives()` en mode `checker=True`.
   - Finaliser : `builder.build().map_err(|e| format!("failed to build configured IR: {e:?}"))` + log stats finales et temps total.

##### 3.2.4 Pont unique transitoire `SolveConfig::build_model`
Remplacer intégralement l'ancien corps de `SolveConfig::build_model` (lignes 322–510 de `config.rs`, ainsi que `apply_anchor`, `wrap_var`, `wrap_source`) par :
```rust
pub fn build_model(
    &self,
    data: &InnerData,
    log: &mut (dyn FnMut(&str) + Send),
) -> Result<ConfiguredColloscopeModel, String> {
    let ir = self.build_ir(data, log)?;
    log("");
    // Ne PAS préfixer par "---" : `colloscopes/python/tests/scripts/build_model.py:52`
    // vérifie exactement 3 marqueurs "---" ((1/3), (2/3), (3/3)), émis par `build_ir`.
    log("[build_model] Lowering configured IR to legacy ILP model...");
    collomatique_model_ir::lower_to_modeler_model_with_log(&ir, &mut |line| log(line))
        .map_err(|e| format!("failed to lower configured IR to ILP model: {e}"))
}
```
- **Suppression complète** dans `config.rs` des imports `collomatique_ilp::Constraint`, `collomatique_ilp_modeler::{ConstraintBundle, ConstraintSource, InternalVar, Modeler, Var as ModelerVar}`, `std::convert::Infallible`, et des fonctions `apply_anchor`, `wrap_var`, `wrap_source`.
- **1 seul build `ilp-modeler`** au lieu de 2 pour l'ancien solveur `Conductor`, sans aucune modification de `generic/strategies` ni de `run_solver.rs`.

##### 3.2.5 `ConfiguredColloscopeEvaluator::from_ir` dans `src/evaluator.rs`
Factoriser dans `src/evaluator.rs` l'encodage et la validation des variables de base dans une structure privée `BaseVarEncoder` (dotée d'un type léger dédié `EncodedGroupList` sans le champ `constraint_ids` propre à `GroupListMeta`) partagée entre `ColloscopeEvaluator` et `ConfiguredColloscopeEvaluator` :
```rust
#[derive(Debug, Clone)]
struct EncodedGroupList {
    group_count: usize,
    student_offsets: HashMap<StudentId, usize>,
}

#[derive(Debug, Clone)]
struct BaseVarEncoder {
    num_base_vars: usize,
    /// Maps free group lists present in `base_vars` to their contiguous offsets.
    group_lists: HashMap<GroupListId, EncodedGroupList>,
    slot_index: HashMap<SlotId, usize>,
    week_index: HashMap<WeekId, usize>,
    num_weeks: usize,
    cell_offsets: Vec<Option<(usize, usize)>>,
}
```
- `BaseVarEncoder::from_base_vars(params: &Parameters, base_vars: &[(Var, VarKind)]) -> Self` :
  - Enregistre `num_base_vars = base_vars.len()` et parcourt `base_vars` une fois ; enregistre les tranches contiguës `StudentInGroup` dans `EncodedGroupList` pour les listes effectivement présentes dans `base_vars` (toutes pour `ColloscopeEvaluator`, uniquement les listes libres pour `ConfiguredIrModel`) et toutes les tranches `GroupInInterrogation` dans `cell_offsets`.
- `BaseVarEncoder::encode(&self, colloscope: &Colloscope, buf: &mut Vec<i64>)` : redimensionne `buf` à `self.num_base_vars` et le zéro-remplit (`buf.clear(); buf.resize(self.num_base_vars, 0);`), puis écrit les bits `StudentInGroup` présents dans `self.group_lists` et les bits `GroupInInterrogation` via `cell_offsets`.
- `BaseVarEncoder::validate_compatible(&self, params, colloscope, fixed_group_lists) -> Result<(), ConvertError>` : exacte même logique en 3 étapes déjà validée au Plan 2.

Implémentation native IR de `ConfiguredColloscopeEvaluator` :
- Pendant l'étape transitoire 3.2–3.3, deux constructeurs coexistent proprement (en 3.4 l'ancien constructeur disparaît) :
  - `pub fn from_ir(params: &Parameters, ir: &ConfiguredIrModel, fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>) -> Self` :
    1. `let checker_ir = ir.without_objectives();` *(élague les extras purement objectif en < 1 ms ; conserve toutes les contraintes `Inner` actives et tous les pins `Fixed`)*
    2. `let eval = CompiledEvaluator::from_owned_model(checker_ir);`
    3. `let encoder = BaseVarEncoder::from_base_vars(params, eval.base_vars());`
    4. `let gl_core = GroupListsCore::new(params, None);`
    5. `let fixed_group_list_ids: Vec<GroupListId> = fixed_group_lists.keys().copied().collect();`
  - `check_with_scratch(&self, colloscope, scratch)` sur le mode natif IR :
    1. `self.encoder.encode(colloscope, &mut scratch.full_base_values);`
    2. `let ir_blame = self.eval.minimal_blame(&scratch.full_base_values, &mut scratch.full_eval_scratch).expect(...);` *(évalue en une seule passe DAG toutes les contraintes `Inner` spécialisées ET tous les pins `Fixed` !)*
    3. Pousse chaque `desc` de `ir_blame` dans `blame: MinimalBlame<ConfiguredConstraintDesc>`.
    4. Pour chaque `&gl_id` dans `&self.fixed_group_list_ids` : appelle `self.gl_core.check_single_minimal_blame(colloscope, gl_id, &mut scratch.gl_base_values, &mut scratch.gl_eval_scratch)` et pousse chaque `ConfiguredConstraintDesc::Inner(desc)` dans `blame`.
    5. Appelle `self.gl_core.collect_all_not_concerned_descs(colloscope, |desc| blame.push(ConfiguredConstraintDesc::Inner(desc)))` *(les éventuels doublons pour les listes fixées sont dédupliqués par `MinimalBlame`)*.
    6. Retourne `blame`.
  - Conserver l'assertion compile-time `Send + Sync` sur `ConfiguredColloscopeEvaluator`.

#### Preuve d'équivalence & cas limites (Étape 3.2)
1. **Contraintes actives & blâme** : sur tout `colloscope` passant `validate_compatible` (accord exact avec `fixed_group_lists`), l'évaluation d'une contrainte spécialisée par `specialize_for_fixed_group_lists` dans `ConfiguredIrModel` coïncide exactement avec l'évaluation de la contrainte canonique dans `ColloscopeEvaluator`. Les pins `Fixed` sont des contraintes `Linear(var == val)` évaluées directement par `CompiledEvaluator`. Les 7 contraintes pures des listes fixées sont vérifiées par `gl_core.check_single_minimal_blame`.
2. **Poids `0.0`** : `objectify_cross_fixed_period: Some(0.0)` retire les contraintes cross-period sans émettre de pénalité ni d'extra (identique à un objectif de coefficient `0.0`). `l1_anchor_weight: 0.0` n'émet pas d'extra d'ancre (identique à un objectif nul).
3. **`Implies` dans une période fixée (`recompute: false, use_current_values: true`)** : `GroupCountPerInterrogationMin` est proprement objectifié en `MaxZero(min_groups * has_groups - sum)` au lieu de paniquer ou d'être rejeté.
4. **Objectifs multi-termes (`InterrogationCost`)** : le filtrage par nœud de `filter_and_objectify` supprime les termes `InterrogationHasGroups { slot, week }` des périodes non recomputées tout en conservant ceux des périodes recomputées.

#### Validation Étape 3.2
- Écrire `colloscopes/constraints-colloscopes/tests/solve_config_ir.rs` contenant :
  1. **Oracle d'équivalence d'optimisation (CoinCBC)** : résoudre avec CoinCBC à la fois :
     - `lower_to_ilp_problem(&config.build_ir(&data, &mut |_| {}).unwrap())` (polarité complète, zéro `ilp-modeler`),
     - `config.build_model(&data, &mut |_| {}).unwrap().problem()` (pont transitoire),
     et vérifier que :
     - le statut de faisabilité coïncide,
     - la valeur optimale de l'objectif coïncide à `1e-6` près,
     - `CompiledEvaluator::from_model(&ir).eval_objective(&base_vals)` coïncide avec la valeur optimale CoinCBC à `1e-6` près,
     - `CompiledEvaluator::from_model(&ir).is_feasible(&base_vals)` est `true`,
     sur tous les scénarios suivants :
     - `SolveConfig::default()`,
     - période 0 fixée (`recompute: false, use_current_values: false`),
     - période 0 fixée (`recompute: false, use_current_values: true`) avec `objectify_cross_fixed_period: Some(1000.0)` (y compris avec `GroupCountPerInterrogationMin` actif en période 0 et contrainte inter-périodes violée !),
     - même scénario avec `objectify_cross_fixed_period: None` (contraintes inter-périodes dures),
     - période 1 recomputée avec `use_current_values: true` (ancres `AnchorWeek`) + `l1_anchor_weight` entier (`1000.0`) et fractionnaire (`12.5`),
     - liste de groupes recomputée libre (`previous_values_as_objective: false`) et ancrée (`previous_values_as_objective: true`, `AnchorGroupList`),
     - poids nuls (`objectify_cross_fixed_period: Some(0.0)`, `l1_anchor_weight: 0.0`),
     - poids invalides (`-1.0`, `NaN`, `INFINITY`) → retour `Err(_)`,
     - document avec `InterrogationCost` non nul sur 2 périodes (vérification que seule la période recomputée reste dans l'objectif).
  2. **Oracle `without_objectives()` (mode `checker=True`)** : vérifier que `lower_to_ilp_problem(&ir.without_objectives())` a un objectif nul, strictement moins de variables/contraintes quand des objectifs ou ancres sont présents, et exactement le même ensemble de solutions faisables.
  3. **Oracle `ConfiguredColloscopeEvaluator::from_ir`** : dans `tests/configured_evaluator.rs`, étendre tous les 6 scénarios existants (y compris Hogwarts) pour asserter l'égalité au bit près entre `ConfiguredColloscopeEvaluator::from_ir`, l'ancien `ConfiguredColloscopeEvaluator::new`, et l'oracle ILP CoinCBC.
- Commandes :
  ```bash
  cargo test -p collomatique-constraints-colloscopes
  cargo test --workspace
  ```

---

### Étape 3.3 — Export MPS direct (GTK4 & Python) & Python `ColloscopeModel` sur `ConfiguredIrModel`

#### Objectifs
1. Basculer l'export MPS GTK4 (`colloscopes/gtk4/src/editor/advanced_tools/mps.rs` et `diagnostics.rs`) directement sur `SolveConfig::build_ir` → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`, zéro `loading_dialog`).
2. Basculer `ColloscopeModel` dans `colloscopes/python` sur `ConfiguredIrModel` :
   - `doc.build_colloscope_model(config)` appelle `SolveConfig::build_ir` (zéro `ilp-modeler`),
   - `model.__repr__()` lit `self.ir.stats()` (`num_base_vars + num_extras` variables, `num_constraints` contraintes),
   - `model.blame(colloscope)` utilise `ConfiguredColloscopeEvaluator::from_ir` (zéro `ilp-modeler`),
   - `model.export_mps(path, *, checker=False)` abaisse `self.ir` (ou `self.ir.without_objectives()`) via `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`),
   - `model.solve(...)` initialise paresseusement un `OnceLock<Result<ConfiguredColloscopeModel, String>>` via `lower_to_modeler_model(&self.ir)` et passe la référence à `SolveRun::start` inchangé.
3. Mettre à jour les tests Python (`colloscopes/python/tests/module.rs`, scripts) et la documentation (`docs/python/new_api_design.md`).

#### Fichiers touchés
- `colloscopes/gtk4/src/editor/diagnostics.rs`
- `colloscopes/gtk4/src/editor/advanced_tools/mps.rs`
- `colloscopes/python/src/document.rs`
- `colloscopes/python/src/model.rs`
- `colloscopes/python/tests/module.rs`
- `colloscopes/python/tests/scripts/build_model.py` *(commentaires uniquement si besoin ; les assertions passent telles quelles)*
- `docs/python/new_api_design.md`

*(Aucun changement dans `colloscopes/gtk4/Cargo.toml` ni `colloscopes/python/Cargo.toml` : `collomatique-constraints-colloscopes` réexporte déjà `lower_to_ilp_problem` et `lower_to_modeler_model`.)*

#### Changements précis

##### 3.3.1 `colloscopes/gtk4/src/editor/diagnostics.rs`
- Ajouter une fonction synchrone (appelée depuis `spawn_oneshot_command`, fil bloquant Tokio) ou garder `export_to_mps` en la faisant exécuter la génération CPU-bound dans `tokio::task::spawn_blocking` / ajouter `export_ir_to_mps` :
  ```rust
  use collomatique_constraints_colloscopes::{ConfiguredIrModel, lower_to_ilp_problem};

  pub fn export_to_mps_sync<V, C, P>(
      problem: &collomatique_ilp::Problem<V, C, P>,
      path: &std::path::Path,
  ) -> Result<(), anyhow::Error>
  where
      V: collomatique_ilp::UsableData,
      C: collomatique_ilp::UsableData,
      P: collomatique_ilp::mat_repr::ProblemRepr<V>,
  {
      let names = collomatique_mps::generate_names(problem);
      let mps_content = collomatique_mps::generate_mps(problem, &names);
      std::fs::write(path, mps_content)?;
      Ok(())
  }

  pub fn export_ir_to_mps(
      ir: &ConfiguredIrModel,
      checker: bool,
      path: &std::path::Path,
  ) -> Result<(), anyhow::Error> {
      let stripped;
      let target = if checker {
          stripped = ir.without_objectives();
          &stripped
      } else {
          ir
      };
      let problem = lower_to_ilp_problem(target)?;
      export_to_mps_sync(&problem, path)
  }
  ```
  *(Note : vérifier par `git grep export_to_mps` s'il reste un autre appelant de `diagnostics::export_to_mps` ; `advanced_tools/mps.rs` est l'unique appelant, on peut donc supprimer la version `async fn export_to_mps` qui faisait du CPU synchrone sur le thread async.)*

##### 3.3.2 `colloscopes/gtk4/src/editor/advanced_tools/mps.rs`
- **Supprimer** :
  - la dépendance à `loading_dialog` (`loading_dialog: Controller<loading_dialog::Dialog>`),
  - `Pending::Building { path }`,
  - `WorkflowInput::ModelBuilt(ConfiguredColloscopeModel)` et `WorkflowInput::BuildCancelled`,
  - l'import `ConfiguredColloscopeModel`.
- **Conserver** :
  - `config_dialog: Controller<ConfigDialog>` (modale transactionnelle avec `checker_extension::Extension`),
  - `open_save::save_mps_dialog` (sélecteur de fichier natif),
  - `WorkflowOutput::{Writing, Successful, Failed, PresentParent}` (interface vers `advanced_tools.rs` 100 % inchangée !).
- **Flux dans `update_cmd` sur `WorkflowCommandOutput::FileChosen(Some(path))`** :
  ```rust
  let Some(Pending::ChoosingFile { colloscope, params }) = self.pending.take() else {
      return;
  };
  let config = self.config.clone();
  let checker = self.options.checker;
  sender.output(WorkflowOutput::Writing(path.clone())).unwrap();
  sender.spawn_oneshot_command(move || {
      let inner = collomatique_state_colloscopes::InnerData {
          params,
          colloscope,
          ..Default::default()
      };
      let result = config
          .build_ir(&inner, &mut |_| {})
          .and_then(|ir| {
              diagnostics::export_ir_to_mps(&ir, checker, &path).map_err(|e| e.to_string())
          });
      WorkflowCommandOutput::Written(path, result)
  });
  ```
- **Gains** : zéro `ilp-modeler`, polarité complète dans le fichier `.mps`, export en ~150 ms sans bloquer le thread principal GTK4 ni ouvrir une deuxième fenêtre modale de chargement.

##### 3.3.3 `colloscopes/python/src/document.rs`
- Dans `Document::build_colloscope_model` (ligne 1283) :
  - Remplacer `config.build_model(&inner, &mut log)` par `config.build_ir(&inner, &mut log)` !
  - Construire `ColloscopeModel::new(ir, inner.params, fixed_group_lists)`.
  - Toute la gestion du callback `on_log` (exception capturée, arrêt des appels suivants, propagation après fin de build) et de détachement reste strictement identique.

##### 3.3.4 `colloscopes/python/src/model.rs`
- Nouvelle structure interne de `ColloscopeModel` :
  ```rust
  #[pyclass(module = "collomatique", frozen)]
  pub struct ColloscopeModel {
      /// Configured IR model built by `SolveConfig::build_ir`.
      ir: ConfiguredIrModel,
      /// Parameters snapshot captured at build time.
      params: Parameters,
      /// Fixed group-list placements pinned at build time.
      fixed_group_lists: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
      /// Lazily compiled in-process IR evaluator for `blame()` (< 1 ms compile).
      evaluator: OnceLock<ConfiguredColloscopeEvaluator>,
      /// Lazily lowered legacy `ilp-modeler` model, built only if `solve()` is
      /// called (transitional Strangler bridge until Plan 5).
      legacy_model: OnceLock<Result<ConfiguredColloscopeModel, String>>,
  }
  ```
- **`ColloscopeModel::__repr__`** :
  ```rust
  fn __repr__(&self) -> String {
      let stats = self.ir.stats();
      let variables = stats.num_base_vars + stats.num_extras;
      let constraints = stats.num_constraints;
      format!("<ColloscopeModel: {variables} variables, {constraints} constraints>")
  }
  ```
  - Vérification sur `build_model.py` :
    - `model` (recompute=True) vs `reduced` (recompute=False) : `num_base_vars` diminue → `repr(reduced) != shown` ✓
    - `model` vs `anchored` (`previous_values_as_objective=True`) : `AnchorGroupList` ajoute +1 extra → `variables` augmente → `repr(anchored) != shown` ✓
    - `model` vs `after` (ajout d'élève) : `num_base_vars` augmente → `repr(after) != shown` ✓
- **`ColloscopeModel::export_mps(path, *, checker=false)`** :
  ```rust
  #[pyo3(signature = (path, *, checker=false))]
  fn export_mps(&self, py: Python<'_>, path: PathBuf, checker: bool) -> PyResult<()> {
      py.detach(|| -> Result<(), String> {
          let stripped;
          let target = if checker {
              stripped = self.ir.without_objectives();
              &stripped
          } else {
              &self.ir
          };
          let problem = collomatique_constraints_colloscopes::lower_to_ilp_problem(target)
              .map_err(|e| format!("failed to lower model to ILP: {e}"))?;
          let names = collomatique_mps::generate_names(&problem);
          let contents = collomatique_mps::generate_mps(&problem, &names);
          std::fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))
      })
      .map_err(ExportError::new_err)
  }
  ```
  - Préserve exactement le format d'erreur `ExportError` commençant par le chemin (`export_mps.py:111`), la sémantique `checker=True` (zéro objectif, extras d'objectif et ancres élagués → `checker_rows < full_rows` et `len(checker_text) < len(anchored_text)`), et libère le GIL pendant toute la durée.
- **`ColloscopeModel::blame(colloscope)`** :
  - Appelle `ConfiguredColloscopeEvaluator::from_ir(&self.params, &self.ir, &self.fixed_group_lists)` dans `self.evaluator.get_or_init(...)`. Zéro `ilp-modeler`, zéro reconstruction `build_ir`.
- **`ColloscopeModel::solve(strategy, *, engine=None, on_progress=None, on_log=None)`** :
  1. Conserve l'ordre de refus exact au bord Python :
     - `let strategy = crate::data::ConductorStrategy::from_py(strategy)?;`
     - `let engine = crate::engine::resolve(engine)?;`
  2. Abaissement paresseux hors GIL :
     ```rust
     let legacy_model = py
         .detach(|| {
             self.legacy_model.get_or_init(|| {
                 collomatique_constraints_colloscopes::lower_to_modeler_model(&self.ir)
                     .map_err(|e| format!("failed to lower model for solver: {e}"))
             })
         })
         .as_ref()
         .map_err(|e| crate::errors::SolveError::new_err(e.clone()))?;
     ```
  3. Appelle `crate::solve::SolveRun::start(py, legacy_model, self.params(), self.fixed_group_lists(), &strategy, &engine, on_progress, on_log)` (**`src/solve.rs` 100 % inchangé**).

##### 3.3.5 Tests Python & documentation
- Dans `colloscopes/python/tests/module.rs` :
  - **`a_model_builds_from_a_config`** (lignes ~15800–15875) : mettre à jour la référence Rust pour comparer `shown` et `anchored_shown` aux compteurs `ConfiguredIrModel::stats()` (`num_base_vars + num_extras`, `num_constraints`), asserter `anchored_stats.num_extras > stats.num_extras` et `anchored_stats.num_objectives > stats.num_objectives`, et comparer `lines.first()` à la première ligne de `free_config.build_ir(...)`.
  - **`a_model_exports_to_mps`** (lignes ~15890–16008) : mettre à jour la référence Rust pour utiliser `config.build_ir(...)` → `lower_to_ilp_problem(&ir)` (et `&ir.without_objectives()` pour `checker=True`), en vérifiant l'égalité exacte du nombre de lignes `ROWS` de chaque fichier `.mps` exporté (`full`, `again`, `anchored`, `checker`, `pinned`).
- Dans `docs/python/new_api_design.md` : mettre à jour la description de `build_colloscope_model`, `ColloscopeModel.__repr__`, `export_mps` et `blame` (construit directement sur l'IR, abaissement ILP direct pour MPS, abaissement legacy paresseux uniquement sur `solve`).

#### Validation Étape 3.3
```bash
cargo check -p collomatique-gtk4 --all-targets
cargo clippy -p collomatique-gtk4 --all-targets
cargo test -p collomatique-python
cargo test -p collomatique-gtk4 --features e2e blame
cargo test -p collomatique-gtk4 --features e2e open_and_solve
```
Vérification manuelle rapide (`cargo rr` sur `examples/hogwarts.collomatique`) :
1. *Outils avancés* → *Exporter le problème ILP (MPS)* en mode **Complet** et en mode **Vérification seule** → export quasi instantané (~150 ms), fichiers `.mps` valides et plus petits en mode *Vérification seule* (et avec moins de variables binaires grâce à la polarité complète).
2. *Colloscope* → *Résoudre le colloscope* → la résolution legacy via `loading_dialog` + `Conductor` fonctionne à l'identique (et le build préalable est ~2× plus rapide).

---

### Étape 3.4 — Nettoyage du code mort (`builder.rs`, ancien constructeur `ConfiguredColloscopeEvaluator`) & validation globale

#### Objectifs
1. Supprimer les fonctions redondantes `build_model` et `build_model_with_log` de `colloscopes/constraints-colloscopes/src/builder.rs` et de l'API publique `src/lib.rs`.
2. Supprimer l'ancien constructeur transitoire `ConfiguredColloscopeEvaluator::new(&ConfiguredColloscopeModel)` dans `src/evaluator.rs` et promouvoir `from_ir` en `ConfiguredColloscopeEvaluator::new(params, ir: &ConfiguredIrModel, fixed_group_lists)` (mettant à jour l'appel dans `colloscopes/python/src/model.rs`).
3. Adapter les tests d'intégration de `colloscopes/constraints-colloscopes/tests/` et `colloscopes/property-tests/` qui appelaient encore `build_model`, et enrichir `ir_benchmark.rs` + `property_build_colloscopes.rs` pour mesurer/fuzzer `SolveConfig::build_ir` + `lower_to_ilp_problem`.
4. Valider l'intégralité du workspace (`cargo test --workspace`, `cargo clippy --workspace --all-targets`).

#### Fichiers touchés / créés
- **Modifiés** :
  - `colloscopes/constraints-colloscopes/src/builder.rs` *(ne conserve que `fixed_all_group_lists` et `fixed_group_lists_subset`)*
  - `colloscopes/constraints-colloscopes/src/lib.rs` *(retire `build_model` et `build_model_with_log` des réexports)*
  - `colloscopes/constraints-colloscopes/src/evaluator.rs` *(retire le constructeur `ConfiguredColloscopeModel` et l'accesseur inutilisé `ConfiguredColloscopeEvaluator::evaluator(&self)` — aucun appelant dans tout le workspace — en exposant `compiled_evaluator(&self) -> &CompiledEvaluator<Var, ConfiguredConstraintDesc, ConfiguredObjectiveTag>`, promotion `from_ir` → `new`, suppression des imports `ConfiguredColloscopeModel` et `ConstraintSource` devenus inutilisés)*
  - `colloscopes/python/src/model.rs` *(`ConfiguredColloscopeEvaluator::from_ir` → `ConfiguredColloscopeEvaluator::new`)*
  - `colloscopes/constraints-colloscopes/tests/build_model_regression.rs` *(basculé sur `build_ir` + `specialize_for_fixed_group_lists` + `lower_to_ilp_problem` + `SolveConfig::default().build_ir`)*
  - `colloscopes/constraints-colloscopes/tests/examples_build.rs` *(idem : teste le pipeline IR + `lower_to_ilp_problem` + `SolveConfig::build_ir` sur tous les `examples/*.collomatique`)*
  - Tests d'intégration hérités testant l'ancien `ColloscopeModel` (`consecutive_teachers_objective.rs`, `group_lists_unification.rs`, `incompats_levels.rs`, `ir_equivalence.rs`, `no_slots_for_week_span.rs`, `override_disable_regression.rs`, `pairing_build_regression.rs`, `rotation_fast_track.rs`, `subject_week_pattern.rs`) → importent le helper partagé `common::build_legacy_model` (6 lignes : `build_ir` → `specialize_for_fixed_group_lists` → `lower_to_modeler_model`).
  - `colloscopes/constraints-colloscopes/tests/configured_evaluator.rs` *(appel à `ConfiguredColloscopeEvaluator::new(params, &ir, &fixed)`)*
  - `colloscopes/constraints-colloscopes/tests/ir_benchmark.rs` *(ajout de la métrique `SolveConfig::default().build_ir` + `lower_to_ilp_problem` à côté de `build_legacy_model`)*
  - `colloscopes/property-tests/tests/property_ir_equivalence.rs` *(helper local 4 lignes `build_legacy_model`)*
  - `colloscopes/property-tests/tests/property_build_colloscopes.rs` *(sonde également `config.build_ir`, `lower_to_ilp_problem(&ir)`, `lower_to_ilp_problem(&ir.without_objectives())`, et `ConfiguredColloscopeEvaluator::new(&inner.params, &ir, &fixed).check(&inner.colloscope)` sur chaque état fuzzé !)*
- **Créés** :
  - `colloscopes/constraints-colloscopes/tests/common/mod.rs` *(helper partagé `build_legacy_model` uniquement pour les tests de non-régression `Model` jusqu'au Plan 5)*

#### Inventaire explicite de ce qui RESTE volontairement (Plans 4–5)
Pour éviter toute suppression prématurée :
- **Conservé jusqu'au Plan 5 (pont *Strangler* vers l'ancien solveur)** :
  - `SolveConfig::build_model` (désormais simple `build_ir` → `lower_to_modeler_model_with_log`),
  - `ColloscopeModel`, `ConfiguredColloscopeModel`, `build_incremental_epochs`,
  - `lower_to_modeler_model`, `lower_to_modeler_model_with_log` et la dépendance `generic/model-ir → collomatique-ilp-modeler`,
  - `ColloscopeModel::legacy_model` (`OnceLock`) dans `colloscopes/python/src/model.rs`,
  - `loading_dialog.rs` dans `colloscopes/gtk4` (utilisé uniquement par `colloscope.rs` pour l'ancien solveur),
  - `generic/strategies`, `generic/rpc*`, `generic/subprocesses`, `colloscopes/gtk4/src/editor/run_solver.rs`, `colloscopes/python/src/solve.rs`, `rooms/*`.
- **Conservé (pérenne)** :
  - `fixed_all_group_lists`, `fixed_group_lists_subset`,
  - `GroupListViolation`, `check_group_list`, `check_group_lists` (utilisés par `config_dialog.rs`).

#### Validation finale (Étape 3.4)
```bash
cargo test --workspace
cargo test -p collomatique-model-ir --features serde
cargo clippy --workspace --all-targets
cargo test -p collomatique-constraints-colloscopes --test ir_benchmark -- --nocapture --ignored
cargo test -p collomatique-gtk4 --features e2e blame
cargo test -p collomatique-gtk4 --features e2e open_and_solve
```

---

## 4. Critères d'acceptation globaux du Plan 3

1. **`generic/model-ir`** expose `DependencyGraph`, `IrModel::map_names`, `IrModel::filter`, `IrModel::without_objectives`, `IrModel::objectify`, `IrModel::filter_and_objectify`, `IrBuilder::from_model`, `ObjectiveWeight::from_f64`, et `IrModelDesc` (sous feature `serde`) avec validation stricte de tous les invariants IR.
2. **`SolveConfig::build_ir`** produit `ConfiguredIrModel` en 100 % IR (zéro appel à `ilp-modeler`), en **< 100 ms** sur `examples/hogwarts.collomatique`.
3. **`SolveConfig::build_model`** n'effectue plus qu'**un seul** abaissement `ilp-modeler` (`build_ir` → `lower_to_modeler_model_with_log`).
4. **Équivalence prouvée** : tous les oracles différentiels (`solve_config_ir.rs`, `configured_evaluator.rs`, `ir_equivalence.rs`, `property_build_colloscopes.rs`) passent avec égalité exacte du blâme et égalité à `1e-6` des valeurs optimales CoinCBC et scores `CompiledEvaluator`.
5. **Export MPS (GTK4 & Python)** passe exclusivement par `SolveConfig::build_ir` → `lower_to_ilp_problem` (polarité complète, mode `checker=True` via `without_objectives()`, zéro `ilp-modeler`).
6. **Python `ColloscopeModel`** ne construit plus aucun modèle `ilp-modeler` lors de `doc.build_colloscope_model`, `model.blame`, ou `model.export_mps` ; l'abaissement legacy reste paresseux sur `model.solve`.
7. **`builder.rs::{build_model, build_model_with_log}`** sont supprimés de l'API publique.
8. **Aucune régression hors périmètre** : `generic/strategies`, `run_solver.rs`, `loading_dialog.rs`, panneaux de stratégies GTK4, `colloscopes/ops` et `colloscopes/python/src/solve.rs` sont intacts ; `cargo test --workspace` et `cargo clippy --workspace --all-targets` passent sans avertissement ni échec.
