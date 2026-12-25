# Plan 1 : Représentation intermédiaire (IR), évaluateur programmatique et génération ILP (`solver_revamp`)

## 1. Objectif et périmètre

Mettre en place une **Représentation Intermédiaire (IR) déclarative** générique des contraintes, capable de produire **exactement les mêmes contraintes** vers deux cibles dans un premier temps :

1. un **compilateur vers ILP** qui se substitue au chemin de génération actuel dans `colloscopes/constraints-colloscopes`,
2. un **évaluateur programmatique natif** (vérification de contraintes et calcul d'objectif en mémoire, sans solveur).

À l'issue de ce plan, le comportement observable de l'application (GTK4, Python, stratégies, RPC, solveur CoinCBC) est **strictement identique à aujourd'hui**, mais toutes les contraintes de `constraints-colloscopes` reposent sur une source unique de vérité (l'IR) et disposent d'un vérificateur programmatique testé et mesuré, prêt à être branché dans un deuxième plan.

### Dans le périmètre (ce qui est effectivement modifié)

- **Nouvelle crate `generic/model-ir`** :
  - noyau IR compact (stockage plat en arène CSR `u32` / `i64`),
  - transformations nécessaires au Plan 1 (ordre topologique, propagation de bornes `[min, max]`, `specialize`),
  - **évaluateur programmatique** (`CompiledEvaluator`),
  - **compilateur ILP** (`IrModel → collomatique_ilp::Problem` + adaptateur transitoire vers `collomatique_ilp_modeler::Model` pour ne casser aucun consommateur en aval).
- **Refonte interne de `colloscopes/constraints-colloscopes`** :
  - traduction de **toutes** les contraintes actuelles vers `generic/model-ir`,
  - exposition d'un `ColloscopeEvaluator` basé sur la même IR,
  - validation par tests différentiels contre l'ancien générateur ILP, contre l'ancienne implémentation de `group_list_checker.rs` et contre `state-colloscopes::all_incompat_violations`,
  - jalon de benchmark sur documents réels et gros documents synthétiques,
  - substitution de l'ancien chemin de génération ILP (`build_model` / `build_model_with_log`) par le chemin IR → ILP (`SolveConfig::build_model` restant inchangé et bénéficiant déjà de `specialize` via `build_model_with_log`) et retrait des anciens builders ILP dans `constraints-colloscopes`,
  - **unification de `group_list_checker.rs`** : remplacer l'implémentation manuelle dupliquée dans `check_group_list` / `check_group_lists` par l'évaluation de l'IR des groupes via `CompiledEvaluator`, tout en conservant sa signature publique (`GroupListViolation`, `check_group_list`, `check_group_lists`, `merge_minimal_blame`) pour ne rien casser dans GTK4 et Python.

### Hors périmètre (reporté à des plans ultérieurs)

Ce plan ne modifie **pas** :

- `colloscopes/gtk4` (panneau Colloscope, `blame_dialog`, `config_dialog`, `run_solver`),
- `colloscopes/python` (`ColloscopeModel::check`, `solve`),
- `generic/strategies`, `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine`,
- l'ajout de nouveaux solveurs (CP-SAT, HiGHS),
- `rooms/constraints-rooms` et la suppression de `generic/ilp-modeler`.

### Ouvertures à garder en tête dès le design de l'IR

Même si ces chantiers sont hors périmètre d'exécution de ce plan, la conception de `generic/model-ir` est calibrée dès maintenant pour les accueillir sans refonte :

1. **Priorité réactivité éditeur (Plan 2)** : l'IR canonique ne doit dépendre que de `Parameters` (jamais de `Colloscope`, ni de ses placements de groupes), afin que toute édition du colloscope ou des groupes de colle s'évalue avec **0 ms de reconstruction d'IR**, et que la reconstruction sur changement de `Parameters` soit suffisamment rapide.
2. **Design `better_balancing` (`docs/plans/balancing_unification_design.md`)** : l'IR doit pouvoir exprimer nativement la primitive de déviation entière $D(g, s, W) = A(W) \cdot U_g - A_g(W) \cdot U$, les poids de créneaux entiers (y compris `0`), les bornes dures bidirectionnelles (`HardDeviation` et `HardAbsolute`), les pénalités soft L1 $|D|$ à poids rationnels, et surtout l'**équité dure (`TeachersOverStudents`) en formulation min/max** (`min ≤ count(s, t) ≤ max`, `max − min ≤ tol`).
3. **Future refonte de la périodicité** : comptages sur fenêtres/blocs et séparations minimales (déjà couverts par `Linear` + `Infeasible`).
4. **Futurs solveurs discrets, notamment CP-SAT (OR-Tools)** : l'IR conserve la sémantique structurée (opérateurs booléens, implications, réifications, min/max/abs, poids rationnels/entiers) au lieu de l'abaisser prématurément en big-M + `epsilon` + variables continues, ce qui permettra plus tard un compilateur CP-SAT natif (`AddBoolAnd`, `AddBoolOr`, `OnlyEnforceIf`, `AddMinEquality`, `AddMaxEquality`, `AddAbsEquality` — ou simples inégalités linéaires pour `Abs`/`MaxZero` en polarité `PosOnly` — et mise à l'échelle entière de l'objectif par facteur global borné `S` + `scaling_factor = 1.0 / S`, sans PPCM global qui exploserait `i64`).
5. **Poids personnalisés et suivi fin des objectifs (`todo_soft_constraint_weights.md`)** : chaque terme d'objectif porte un tag générique `O` (par défaut `()`), permettant sans surcoût solveur d'évaluer l'objectif décomposé par famille/règle dans l'évaluateur et, plus tard, de repondérer les objectifs sans reconstruire l'IR.
6. **Réutilisabilité `generic/`** : garder `generic/model-ir` agnostique du domaine (comme `generic/ilp-modeler`), compatible avec une migration ultérieure de `rooms/constraints-rooms` et de `generic/strategies`.

---

## 2. Diagnostic rapide et inventaire des contraintes

### 2.1 Pourquoi l'existant ne suffit pas

Dans `generic/ilp-modeler`, les extras (`ExtraVarName`) sont définis par des closures opaques (`DefineFn`) qui abaissent immédiatement les expressions en inégalités linéaires big-M (`and_reified`, `epsilon = 0.1`) et en variables continues (`objectify_*`). Conséquences :

- Impossible d'évaluer un colloscope ou de reconstruire les extras sans appeler un solveur ILP.
- Impossible de cibler proprement un solveur comme CP-SAT sans repasser par des big-M.
- Chaque `LinExpr` (`generic/ilp/src/linexpr.rs`) alloue une `HashMap<V, OrderedFloat<f64>>`, et `Modeler::build` enchaîne `reduce`, `transmute`, expansion DFS, clonage quadruple (`problem`, `checker_problem`, `reconstruction`, `checker_reconstruction`) et double matrice creuse `sprs` — tout en construisant les objectifs soft même lorsqu'on veut seulement vérifier les contraintes dures.
- Le passage de `fixed_all_group_lists` dans le build impose deux chemins de code distincts (`if is_group_list_fixed { ... } else { ... }`) dans `vars.rs`, `extras.rs`, `groups/*.rs`, `convert.rs` et a contribué à la duplication de logique dans `group_list_checker.rs`.

Pourtant, dans 100 % des contraintes actuelles (et celles de `better_balancing` et `rooms`), **tous les extras sont des fonctions déterministes formant un DAG acyclique** des variables de base.

### 2.2 Couverture exhaustive des contraintes

| Famille | Source | Primitives IR requises |
|---|---|---|
| Variables de base | `vars.rs` (`GroupInInterrogation`, `StudentInGroup`) | `VarKind::Bool` (plus `VarKind::Int { min, max }` pour généricité) |
| Présence sur créneau / groupe / matière | `extras.rs` (`InterrogationHasGroups`, `GroupHasStudents*`, `StudentHasInterrogationIn`) | `ExtraDef::BoolOr` |
| Présence d'un élève à une colle | `extras.rs` (`StudentAtInterrogation` = $\bigvee_g (\text{StudentInGroup} \land \text{GroupInInterrogation})$) | `ExtraDef::BoolDot` |
| Créneau d'incompatibilité libre | `extras.rs` (`StudentNotAtIncompatSlot` = $\bigwedge \neg \text{StudentAtInterrogation}$) | `ExtraDef::BoolAnd` |
| Groupes (appartenance, tailles min/max, ordre croissant, groupes interdits) | `groups/*.rs` | `Linear`, `Implies` |
| Structure (unicité temporelle, nb de groupes min/max) | `schedule_structure/*.rs` | `Linear`, `Implies` |
| Appariements (créneaux et matières, hard et soft) | `pairings/*.rs` | `Implies` / `Linear`, `ExtraDef::MaxZero` (soft) |
| Incompatibilités (saturées / non saturées, hard et soft) | `misc/incompats.rs` | `Linear`, objectif linéaire ou `ExtraDef::MaxZero` (`IncompatExcess`) |
| Limites jour / semaine (hard et soft) | `misc/limits.rs` | `Linear`, `ExtraDef::MaxZero` (soft) |
| Coût des colles | `misc/interrogation_cost.rs` | Terme linéaire d'objectif |
| Périodicité (actuelle + refonte future) | `periodicity/*.rs` | `Linear` (`==`, `>=`, `<=`), `ConstraintExpr::Infeasible` (`Level0`) |
| Pas deux fois de suite (fenêtres + récurrence `IsLastTeacherSeen`, hard et soft) | `balancing/avoid_twice_in_a_row*.rs` | `Linear`, `ExtraDef::Reify` (ou `BoolOr`/`BoolAnd`), `Implies`, `ExtraDef::MaxZero`, `Infeasible` |
| Rotations actuelles (hard et soft) | `balancing/*rotation*.rs` | `Linear`, `ExtraDef::Abs` + poids rationnels `BASE / (n · A)` |
| **Ouverture `better_balancing`** | `balancing_unification_design.md` | `Linear` (`HardDeviation` / `HardAbsolute` en `Min`/`Max`/`MinMax`), `ExtraDef::Abs` + poids rationnels (soft L1), **`ExtraDef::IntMin` et `ExtraDef::IntMax`** (équité dure `max − min ≤ tol`) |
| `SolveConfig` (pins, anchors L1, cross-period soft) | `config.rs` | `specialize`, `filter`, `Linear`, `ExtraDef::Abs`, `ExtraDef::MaxZero` |
| **Ouverture `rooms`** | `rooms/constraints-rooms` | `VarKind::Bool`, `Linear`, `Reify`, `Abs` (`proximity`), `MaxZero` / `IntMax` |

---

## 3. Architecture de `generic/model-ir` et des deux backends

### 3.1 Découplage `Parameters` / `Colloscope` via `BoolDot` + `specialize`

- `StudentAtInterrogation(s, slot, week)` est représenté par **un seul extra** :
  ```
  ExtraDef::BoolDot([ (StudentInGroup(s, L, g), GroupInInterrogation(slot, week, g)) for g in L ])
  ```
- Conséquences :
  - **Plus d'extra `StudentAtInterrogationInGroup` dans l'IR** (facteur ×G d'économie).
  - **L'IR canonique ne dépend que de `Parameters`** — plus de `fixed_group_lists` dans le builder canonique, plus de branches `if is_group_list_fixed` dispersées dans `vars.rs`, `extras.rs` et `groups/*.rs`.
  - Pour l'évaluateur programmatique : modifier un groupe ou une colle dans `Colloscope` ne reconstruit **rien** dans l'IR (0 ms).
  - Pour le solveur ILP (`build_model(params, fixed_group_lists)` et `SolveConfig::build_model`) : une passe générique `ir.specialize(pins)` propage les constantes `0`/`1` des listes fixées dans le DAG, réduisant automatiquement chaque `BoolDot` à un seul littéral `GroupInInterrogation` (ou `false`), éliminant les contraintes constantes et élaguant les extras morts.

### 3.2 Représentation mémoire compacte (arène CSR)

Pour que la génération de l'IR reste rapide même quand `Parameters` change :

- Identifiants denses `u32` : `BaseVarId(u32)`, `ExtraId(u32)`, `NodeId` (`Base` / `Extra`), `ConstraintId(u32)`.
- Stockage plat CSR (zéro `HashMap` par expression) :
  - un unique `Vec<(NodeId, i64)>` pour tous les termes linéaires (`LinExprRef = (offset, len, constant)` `Copy`),
  - un unique `Vec<BoolLit>` pour `BoolAnd` / `BoolOr`,
  - un unique `Vec<(BoolLit, BoolLit)>` pour `BoolDot`,
  - un unique `Vec<LinExprRef>` pour `IntMin` / `IntMax`.
- Mode `BuildMode::CheckerOnly` vs `BuildMode::Full` : en mode `CheckerOnly`, les builders n'émettent ni objectifs soft ni extras purement liés à l'objectif.
- Expansion paresseuse par DFS au `build()` : détection de cycles, élagage des extras non référencés, calcul en une passe de l'ordre topologique et des bornes `[min, max]` par propagation d'intervalles sur le DAG. (`DependencyGraph`, `filter` et `objectify` viendront au Plan 3 avec la migration de `SolveConfig` et `strategies`.)

### 3.3 Primitives de l'IR

```rust
pub enum VarKind {
    Bool,
    Int { min: i64, max: i64 },
}

pub enum BoolLit { Pos(NodeId), Neg(NodeId) }
pub enum CmpOp { Leq, Geq, Eq }

pub struct LinPred {
    pub expr: LinExprRef,
    pub op: CmpOp,
    pub rhs: i64,
}

pub enum ExtraDef {
    BoolAnd(SliceRef<BoolLit>),              // z ⇔ ∧_i l_i
    BoolOr(SliceRef<BoolLit>),               // z ⇔ ∨_i l_i
    BoolDot(SliceRef<(BoolLit, BoolLit)>),   // z ⇔ ∨_i (a_i ∧ b_i)
    Reify(LinPred),                          // z ⇔ pred
    IntMin(SliceRef<LinExprRef>),            // z = min_i expr_i
    IntMax(SliceRef<LinExprRef>),            // z = max_i expr_i
    MaxZero(LinExprRef),                     // z = max(0, expr)
    Abs(LinExprRef),                         // z = |expr|
}

pub enum ConstraintExpr {
    Linear(LinPred),
    Implies { cond: BoolLit, target: LinPred }, // cond ⇒ target
    Infeasible,
}

pub struct ObjectiveWeight {
    pub num: i64,
    pub den: u64, // > 0
}

pub struct ObjectiveTerm<O = ()> {
    pub weight: ObjectiveWeight,
    pub expr: LinExprRef,
    pub tag: O,
}
```

### 3.4 Backend 1 : Évaluateur programmatique (`CompiledEvaluator`)

- Compilé en une passe depuis `IrModel` (ordre topologique du DAG, tableaux contigus).
- Utilise un buffer réutilisable `EvalScratch { values: Vec<i64> }` (zéro allocation par évaluation).
- Évalue chaque extra en `i64` exact (aucune tolérance flottante `TOLERANCE`, aucun big-M).
- Expose :
  - `check(&self, base_values: &[i64], scratch: &mut EvalScratch) -> Vec<ConstraintId>` + construction de `MinimalBlame<&C>` (en réutilisant `ViolationImplication` / `MinimalBlame`),
  - `check_subset(&self, base_values: &[i64], ids: &[ConstraintId], ...)` (permettra au Plan 2 de remplacer `check_group_list` sans duplication),
  - `reconstruct_extras(&self, base_values: &[i64]) -> Vec<i64>`,
  - `eval_objective(&self, base_values: &[i64], scratch: &mut EvalScratch) -> f64` et `eval_objective_by_tag(...)` (décomposition du score par tag `O`, sans coût pour les solveurs qui aplatissent simplement les termes).
- Côté `constraints-colloscopes`, `ColloscopeEvaluator::new(params: &Parameters)` encapsule `CompiledEvaluator` (construit en `BuildMode::CheckerOnly`) et ajoute la lecture directe `Colloscope → Vec<i64>` sans `HashMap` intermédiaire, ainsi que :
  - la détection des élèves placés hors `concerned_students` (`PreferenceConstraint::StudentNotConcernedByGroupList`, unique vérification de domaine absente des variables libres du solveur),
  - une construction/évaluation ciblée sur les seules contraintes de groupes (`build_group_lists_ir` / `check_group_list(&self, colloscope, gl_id)`) qui **remplace directement l'implémentation manuelle de `group_list_checker.rs`** (les 6 règles métier — appartenance, tailles min/max globales et par matière, ordre croissant — viennent alors à 100 % de l'IR, et `StudentNotConcerned` du pont de lecture `Colloscope.group_lists` ; un numéro de groupe hors bornes laisse tous les bits `StudentInGroup` à 0 et déclenche automatiquement `StudentHasGroup` dans l'IR).

### 3.5 Backend 2 : Compilateur ILP + adaptateur transitoire `ilp_modeler::Model`

1. **Traduction pure `IrModel → collomatique_ilp::Problem`** (indépendante d'`ilp-modeler`, pérenne) :
   - `BoolAnd` / `BoolOr` → linéarisations exactes sans big-M ($z \le l_i, z \ge \sum l_i - (k - 1)$ et symétrique).
   - `BoolDot` → déjà réduit à 1 littéral après `specialize` sur les listes fixées ; sinon linéarisation `h_i = a_i ∧ b_i`, `z = ⋁ h_i`.
   - `Implies(c, pred)` → forme sans big-M `expr >= k · c` quand `expr >= 0` et `op == Geq` ; sinon indicateur unidirectionnel `expr <= rhs + M · (1 - c)` avec `M` serré issu de la propagation de bornes.
   - `Reify(pred)` → big-M avec bornes serrées + $\varepsilon = 0.1$ (identique à `reify_single`).
   - `IntMin`, `IntMax`, `MaxZero`, `Abs` → **analyse de polarité** sur le DAG :
     - si monotone convexe (cas de 100 % des usages actuels et de `better_balancing` : `max − min ≤ tol`, minimisation de `MaxZero` / `Abs` / `IntMax`) → inégalités linéaires pures (**zéro variable binaire**) ;
     - si polarité mixte → linéarisation exacte avec indicateurs.
   - *(Note d'ouverture CP-SAT)* : chacune de ces primitives a un équivalent 1-pour-1 natif en CP-SAT (`AddBoolAnd`, `AddBoolOr`, `OnlyEnforceIf`, `AddMinEquality`, `AddMaxEquality`, `AddAbsEquality`), sans aucune modification de l'IR. En outre, l'analyse de polarité sert aussi à CP-SAT (pour `Abs`/`MaxZero` en `PosOnly`, deux inégalités linéaires simples sont plus légères que `AddAbsEquality`/`AddMaxEquality`), et le scaling des `ObjectiveWeight` vers `i64` se fera par facteur d'échelle global borné `S` (calculé depuis les bornes propagées sur le DAG pour éviter tout overflow `i64`, avec `scaling_factor = 1.0 / S` dans `CpObjectiveProto`), jamais par PPCM global des dénominateurs.

2. **Adaptateur transitoire `IrModel → collomatique_ilp_modeler::Model<B, E, C>`** :
   - C'est le **point de couture** qui permet de limiter strictement le périmètre de ce plan.
   - Le compilateur ILP sait émettre directement dans un `collomatique_ilp_modeler::Modeler<B, E, C, (), Infallible>` (chaque extra IR devient une `declare_extra` dont les variables internes de linéarisation utilisent `HelperFactory`).
   - Résultat : `constraints-colloscopes::build_model` et `SolveConfig::build_model` continuent de renvoyer **exactement** `ColloscopeModel` et `ConfiguredColloscopeModel` (`collomatique_ilp_modeler::Model`) → **zéro changement dans `strategies`, `rpc`, `subprocesses`, `gtk4` et `python`**.

---

## 4. Performance et jalon benchmark

À l'étape 4, avant de basculer le chemin de production, on mesure sur :
- `examples/hogwarts.collomatique`,
- un scénario synthétique « grosse classe » (48 élèves, 5 matières, 16 groupes, 30 semaines, rotation dure `AllWindows` active).

Mesures relevées :
1. `ColloscopeEvaluator::new(params)` (`build_ir(CheckerOnly)` + compilation évaluateur),
2. `evaluator.check(&colloscope)` (édition de colle ou de groupe : 0 ms de build IR),
3. `build_ir(Full)` + `specialize` + lowering ILP (comparé à l'ancien `build_model`).

**Soupapes de sécurité** (implémentées uniquement si les mesures dépassent les seuils) :
- Si `evaluator.check()` > ~15 ms sur la grosse classe → activer la propagation *dirty DAG* incrémentale dans `CompiledEvaluator` (**< 0,5 ms** par édition).
- Si `build_ir(CheckerOnly)` > ~50 ms à cause des $O(W^2)$ fenêtres d'`AllWindows` → introduire une primitive macro `WindowedBound` évaluée par sommes préfixes côté évaluateur et déroulée uniquement au lowering solveur (avec oracle de test prouvant l'équivalence).

---

## 5. Décisions tranchées (pour ce Plan 1)

1. **[Tranché] Poids d'objectif dans `model-ir`** : `ObjectiveWeight { num: i64, den: u64 }` (rationnel exact, `den > 0`). Couvre exactement tous les poids actuels et de `better_balancing`, se convertit directement en `f64` pour l'ILP et proprement par facteur d'échelle global borné pour CP-SAT.
2. **[Tranché] Suppression de `ExtraVarName::StudentAtInterrogationInGroup`** : aucun crate externe n'en dépend (uniquement `types.rs`, `extras.rs` et un test dans `tests/group_lists_unification.rs`). Retiré à l'étape 5, remplacé par `BoolDot` sur `StudentAtInterrogation` (dont les variables de linéarisation ILP deviennent des `HelperId` internes en mode libre, et disparaissent totalement en mode fixé via `specialize`).
3. **[Tranché] `SolveConfig::build_model` (Option B dans le Plan 1, Option A au Plan 3)** : `SolveConfig::build_model` reste inchangé dans le Plan 1. Comme il appelle déjà `build_model_with_log(params, &fixed, log)`, il bénéficie automatiquement de `specialize(fixed)` sur les `BoolDot`. Cela évite d'implémenter `DependencyGraph`, `filter`, `objectify` et une réécriture transitoire de `config.rs` dans le Plan 1 ; l'Option A (`SolveConfig::build_ir`) sera réalisée au Plan 3 en même temps que la migration de `strategies`.

---

## 6. Étapes de réalisation

### Étape 1 — Noyau `generic/model-ir`

- Ajouter la crate `generic/model-ir` au workspace (et à `[profile.dev.package]` en `opt-level = 2` dans `Cargo.toml`).
- Implémenter les types denses (`BaseVarId`, `ExtraId`, `NodeId`, `ConstraintId`, `SliceRef`), l'arène CSR, `IrBuilder<B, E, C, O = ()>` et `IrModel<B, E, C, O = ()>` (avec `ObjectiveTerm<O>` tagué).
- Implémenter au `build()` : expansion paresseuse par DFS, détection de cycles, ordre topologique et propagation de bornes `[min, max]`.
- Implémenter `specialize(pins)` (propagation de constantes, réduction de `BoolDot`, élagage des contraintes trivialement vraies et des extras morts).
- Partager `ViolationImplication` / `MinimalBlame` (soit déplacés dans `generic/model-ir` et réexportés par `generic/ilp-modeler`, soit via un petit module commun) et `DescribeVar`.
- **Tests** : tests unitaires complets sur toutes les primitives, cycles, pruning, bornes et `specialize` (notamment `BoolDot` partiel/total).

### Étape 2 — Évaluateur programmatique (`CompiledEvaluator`)

- Implémenter `CompiledEvaluator<B, C>` et `EvalScratch` dans `generic/model-ir`.
- Évaluation topologique en `i64` exact de toutes les `ExtraDef` (`BoolAnd`, `BoolOr`, `BoolDot`, `Reify`, `IntMin`, `IntMax`, `MaxZero`, `Abs`) et `ConstraintExpr` (`Linear`, `Implies`, `Infeasible`).
- Méthodes : `check`, `minimal_blame`, `check_subset`, `reconstruct_extras`, `eval_objective`, `eval_objective_by_tag`.
- **Tests** : tests unitaires sur chaque primitive et cas limites (slices vides, valeurs négatives dans `IntMin`/`IntMax`, `Implies` à antécédent faux, `Infeasible`, `BoolDot`).

### Étape 3 — Compilateur ILP + adaptateur `ilp_modeler::Model`

- Implémenter l'analyse de polarité (`PosOnly`, `NegOnly`, `Both`) sur les extras.
- Implémenter `lower_to_ilp_problem(&IrModel) -> collomatique_ilp::Problem<...>` selon la table du §3.5 (linéarisations serrées sans big-M pour `BoolAnd`/`BoolOr` et `Implies` positifs, convexe sans binaire pour `IntMin`/`IntMax`/`MaxZero`/`Abs` monotones, big-M serré pour `Reify`).
- Implémenter l'adaptateur transitoire `lower_to_modeler_model(&IrModel) -> collomatique_ilp_modeler::Model<B, E, C>`.
- **Tests** :
  - vérification des matrices générées (en particulier zéro binaire sur `IntMin`/`IntMax` d'équité et `MaxZero`/`Abs` en minimisation),
  - tests d'équivalence avec `ColloCbcSolver` : faisabilité, valeur optimale et violations identiques entre solution ILP et `CompiledEvaluator`.

### Étape 4 — Traduction des contraintes de `constraints-colloscopes` vers l'IR (en coexistence) + Oracles & Benchmarks

- Écrire les builders IR de toutes les familles (`extras` avec `BoolDot`, `groups`, `schedule_structure`, `pairings`, `misc`, `periodicity`, `balancing`) et `build_ir(params: &Parameters, mode: BuildMode)` **à côté** des anciens builders (rien n'est encore remplacé).
- Implémenter `ColloscopeEvaluator::new(params)` (mode `CheckerOnly`, lecture directe `Colloscope → Vec<i64>`, détection de `StudentNotConcernedByGroupList`, `check(&colloscope)` et `check_group_list(&colloscope, gl_id)`).
- **Tests différentiels / oracles** (dans `constraints-colloscopes/tests/` et `colloscopes/property-tests/`) :
  - `ColloscopeEvaluator::check` vs ancien `checker_solution_from_data + check_group_lists` (exactement le même `MinimalBlame` sur `examples/`, toutes les fixtures et des documents/colloscopes générés aléatoirement),
  - `ColloscopeEvaluator::check_group_list` vs `group_list_checker::check_group_list`,
  - `ColloscopeEvaluator` vs `state-colloscopes::all_incompat_violations` sur les incompatibilités `Hard`,
  - `lower_to_modeler_model(build_ir)` vs ancien `build_model` sur la faisabilité et la valeur optimale d'objectif.
- **Jalon Benchmark** (§4) : mesurer `ColloscopeEvaluator::new`, `evaluator.check`, et `build_ir + lower_to_modeler_model` ; décider sur chiffres d'activer ou non une soupape de sécurité.

### Étape 5 — Substitution de l'ancien chemin de génération et unification de `group_list_checker.rs`

- Basculer `build_model` / `build_model_with_log` pour qu'ils passent par `build_ir` → `specialize(fixed_group_lists)` → `lower_to_modeler_model` (`SolveConfig::build_model` reste inchangé et bénéficie automatiquement de `specialize` via `build_model_with_log`).
- Retirer `ExtraVarName::StudentAtInterrogationInGroup` et mettre à jour le test correspondant dans `tests/group_lists_unification.rs`.
- **Unifier `group_list_checker.rs`** : remplacer le corps manuel de `check_group_list` et `check_group_lists` par l'évaluation de l'IR des listes de groupes (via `CompiledEvaluator` + détection de `StudentNotConcerned` au pont `Colloscope.group_lists`), en convertissant les `ConstraintDesc` violés vers `GroupListViolation` afin de conserver intacte la surface publique utilisée par GTK4 (`config_dialog.rs`, `colloscope.rs`), Python (`model.rs`) et les tests (`group_lists_unification.rs`). Toute logique dupliquée entre `groups/*.rs` et `group_list_checker.rs` disparaît dès la fin de ce Plan 1.
- Exposer publiquement `build_ir` et `ColloscopeEvaluator` depuis `colloscopes/constraints-colloscopes` (prêts pour le Plan 2).
- Supprimer les anciens builders basés sur `ilp-modeler` à l'intérieur de `colloscopes/constraints-colloscopes`.
- **Ne pas toucher** à `strategies`, `rpc`, `subprocesses`, `rpc-engine`, `gtk4`, `python`, `rooms`.
- **Validation finale** : `cargo test` complet sur tout le workspace (y compris `group_lists_unification.rs` et `property-tests`) au vert.

---

## 7. Aperçu des plans suivants (hors périmètre ici)

Une fois ce Plan 1 terminé et stabilisé, la suite se découpe naturellement en plans indépendants :

- **Plan 2 — Vérification instantanée dans GTK4 & Python** :
  - remplacer `IlpProblem` / `IlpRepr` / `SolverSubprocess` / debounce 500 ms dans `colloscopes/gtk4/src/editor/colloscope.rs` par un cache `(Parameters, Arc<ColloscopeEvaluator>)`,
  - basculer `ColloscopeModel::check` (et éventuellement `Document::check`) côté Python sur `ColloscopeEvaluator` en mémoire,
  - simplifier/retirer `merge_minimal_blame` (et éventuellement `GroupListViolation` si `config_dialog.rs` consomme directement `ColloscopeEvaluator::check_group_list` / `ConstraintDesc`).
- **Plan 3 (ultérieur) — Refonte du pipeline de résolution (`SolveConfig`, `strategies`, `rpc`, `subprocesses`, `rpc-engine`) et multi-solveurs** :
  - ajouter `DependencyGraph`, `filter` et `objectify` dans `generic/model-ir` et basculer `SolveConfig` sur `IrModel` (Option A),
  - faire transiter `IrModelDesc` + choix de solveur à travers l'IPC,
  - remplacer les reconstructions d'extras par solveur dans les stratégies par `reconstruct_extras()`,
  - brancher CP-SAT (OR-Tools) et éventuellement HiGHS, avec presets de stratégies adaptés,
  - migrer `rooms/constraints-rooms` et retirer `generic/ilp-modeler`.
