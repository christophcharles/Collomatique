# Plan de transition : refonte du moteur de contraintes et de résolution (`solver_revamp`)

Document de conception et de transition pour unifier la représentation des contraintes de Collomatique autour d'une **Représentation Intermédiaire (IR) déclarative**, permettant de dériver **exactement les mêmes contraintes** vers :

1. un **évaluateur / vérificateur programmatique quasi-instantané** (priorité n° 1 pour la réactivité de l'éditeur),
2. le **compilateur ILP** existant (CoinCBC / `collo-cbc`, et potentiellement HiGHS),
3. de nouveaux **solveurs alternatifs**, en particulier **CP-SAT** (OR-Tools) — et tout autre solveur discret à l'avenir.

Marqueurs utilisés dans ce document : les points marqués **[Ouvert]** comportent une recommandation et doivent être arbitrés avant de démarrer l'étape qui en dépend.

---

## 1. Contexte et diagnostic de l'existant

### 1.1 Pourquoi l'architecture actuelle freine à la fois la réactivité et le multi-solveur

Aujourd'hui, toute la modélisation passe par `generic/ilp-modeler` au-dessus de `generic/ilp` :

- **Abaissement prématuré vers l'ILP** : les variables auxiliaires (`ExtraVarName`) sont déclarées via des closures opaques (`DefineFn`) qui génèrent directement des inégalités linéaires big-M (`and_reified`, `reify_single` avec `epsilon = 0.1`), des variables continues `non_negative` (`objectify_*`) et des `HelperId`.
- **Vérification lourde par solveur en sous-processus** : parce que la sémantique déterministe des extras est perdue dès le build, vérifier un colloscope dans `colloscopes/gtk4/src/editor/colloscope.rs` (`launch_ilp_repr`) ou dans `colloscopes/python/src/model.rs` oblige à construire un `checker_reconstruction_problem`, le sérialiser, **lancer un sous-processus CoinCBC** pour reconstruire les extras, puis calculer `sol.minimal_blame()`. Même chose pour la phase de reconstruction finale dans `generic/strategies` (`NoObjective`, `FindClosest`, `Incremental`).
- **Couplage aux listes de groupes fixées** : dans `colloscope.rs`, le modèle de vérification passe `fixed_all_group_lists(&params, &colloscope)` pour éviter l'explosion bilinéaire `StudentAtInterrogationInGroup`. Conséquence : **même si `Colloscope.group_lists` ne fait pas partie de `Parameters`, déplacer un élève de groupe invalide et reconstruit tout le modèle ILP**.
- **Coût de construction élevé** :
  - chaque `LinExpr` (`generic/ilp/src/linexpr.rs`) alloue une `HashMap<V, OrderedFloat<f64>>` avec des clés enum composites ;
  - `Modeler::build` enchaîne `reduce`, `transmute` (`Var` → `InternalVar`), expansion DFS + big-M, clonage en 4 sous-modèles (`problem`, `checker_problem`, `reconstruction`, `checker_reconstruction`) et construction de deux matrices creuses `sprs` ;
  - le modèle de vérification construit inutilement tous les objectifs et extras *soft* avant de les écarter pour `checker_problem`.
- **Multiplication de vérificateurs parallèles** :
  - `colloscopes/constraints-colloscopes/src/group_list_checker.rs` duplique les contraintes de groupes (initialement introduit parce que les listes fixées étaient exclues du modèle ILP et que `config_dialog.rs` doit inspecter chaque liste individuellement, avec `merge_minimal_blame` côté vérificateur) ;
  - `colloscopes/state-colloscopes/src/colloscopes.rs` (`incompat_violations`, `all_incompat_violations`) ré-implémente le calcul d'incompatibilités par cellule (y compris `Soft` et `NotEnforced`, utilisé par la coloration de la grille, les tooltips et `xlsx`).
- **Frein pour CP-SAT** : une fois les réifications abaissées en big-M + `epsilon = 0.1` + variables continues, on perd les primitives natives de CP-SAT (`AddBoolAnd`, `AddBoolOr`, `OnlyEnforceIf`, `AddMinEquality`, `AddMaxEquality`, `AddAbsEquality`) et on se heurte aux coefficients `f64` dans l'objectif.

### 1.2 Constat structurel fondamental

En inspectant l'intégralité de :
- `colloscopes/constraints-colloscopes/src/` (groupes, structure, pairings, incompats, limits, coût, périodicité, équilibrage),
- la conception en cours sur la branche `better_balancing` (`docs/plans/balancing_unification_design.md`),
- la refonte prévue de la périodicité (comptages sur blocs/fenêtres et séparations minimales),
- `colloscopes/constraints-colloscopes/src/config.rs` (`SolveConfig`),
- `rooms/constraints-rooms/src/` (salles, priorités, proximité, continuité),

**100 % des variables auxiliaires (`ExtraVarName`) sont des fonctions déterministes formant un DAG acyclique** des variables de base. Aucun solveur n'est jamais nécessaire pour évaluer les contraintes ou reconstruire les extras à partir d'une affectation de base.

---

## 2. Inventaire exhaustif des contraintes à couvrir

Pour garantir que l'IR ne laisse aucun angle mort, voici la couverture complète des besoins actuels et futurs :

### 2.1 Contraintes existantes dans `constraints-colloscopes`

| Module | Variables / Extras utilisés | Forme mathématique |
|---|---|---|
| `vars.rs` | `GroupInInterrogation`, `StudentInGroup` | Toutes binaires `{0, 1}` |
| `extras.rs` | `InterrogationHasGroups`, `GroupHasStudents`, `GroupHasStudentsForSubject`, `StudentHasInterrogationIn` | `BoolOr` sur un ensemble de littéraux booléens |
| `extras.rs` | `StudentAtInterrogationInGroup` + `StudentAtInterrogation` | Produit scalaire booléen : $\bigvee_g (\text{StudentInGroup}(s, L, g) \land \text{GroupInInterrogation}(\text{slot}, w, g))$ |
| `extras.rs` | `StudentNotAtIncompatSlot` | `BoolAnd` de littéraux négatifs `¬StudentAtInterrogation` |
| `groups/students_have_groups.rs` | `StudentInGroup` | Sommes linéaires `<= 1` (`StudentInAtMostOneGroup`) et `>= 1` (`StudentHasGroup`) |
| `groups/students_per_group*.rs` | `StudentInGroup`, `GroupHasStudents*` | `Implies(group_has, count >= min)` et `count <= max` |
| `groups/groups_filled_by_ascending_order.rs` | `GroupHasStudents` | `has(g) >= has(g+1)` (linéaire ou `Implies(has(g+1), has(g))`) |
| `groups/forbidden_groups.rs` | `GroupInInterrogation`, `StudentInGroup` | `Implies(GroupInInterrogation, sum(enrolled in g) >= 1)` (ou `gi <= sum`) |
| `schedule_structure/*` | `GroupInInterrogation`, `InterrogationHasGroups`, `StudentAtInterrogation` | `a + b <= 1`, `Implies(has_groups, sum >= min)`, `sum <= max` |
| `pairings/slot.rs` & `subject.rs` | `GroupInInterrogation`, `InterrogationHasGroups`, `StudentAtInterrogation`, `StudentHasInterrogationIn` | Implications booléennes / linéaires (4 formes `T/F → T/F`) ; mode soft = pénalité L1 `MaxZero` |
| `misc/incompats.rs` | `StudentAtInterrogation`, `StudentNotAtIncompatSlot`, `IncompatExcess` | Hard : `x <= 0` ou `sum >= min_free` ; Soft : terme linéaire `x` ou `MaxZero(min_free - sum)` |
| `misc/limits.rs` | `StudentAtInterrogation` | `sum <= max`, `sum >= min` ; mode soft = `MaxZero` |
| `misc/interrogation_cost.rs` | `InterrogationHasGroups` | Objectif linéaire pondéré par `slot.cost` (entier) |
| `periodicity/*` (actuel + futur) | `StudentAtInterrogation` | `count == k`, `count >= min`, `count <= max`, séparation `count <= 1`, et `Infeasible` (`Level0`) |
| `balancing/avoid_twice_in_a_row*.rs` | `StudentAtInterrogation`, `IsLastTeacherSeen` | Fenêtres `count <= 1` (hard ou soft `MaxZero`) ; récurrence `IsLastTeacherSeen(w_i) ⇔ (seen_t(w_i) + prev - others >= 1)` + `Implies(prev, seen_t == 0)` (hard ou soft `MaxZero`) ; `Infeasible` si non supporté |
| `balancing/*rotation*.rs` | `StudentAtInterrogation` | Hard : `count <= max` ; Soft : `Abs(A · U_g - A_g · U)` pondéré par `BASE / (n · A)` |
| `config.rs` (`SolveConfig`) | Pins durs, anchors L1, cross-period soft | `var == val` (pin), `Abs(var - val)` ou terme linéaire sur binaire (anchor L1), `MaxZero` / `Abs` sur contraintes cross-period |

### 2.2 Exigences spécifiques de `better_balancing` (`balancing_unification_design.md`)

L'IR **doit** exprimer nativement tout ce qui est décrit dans `docs/plans/balancing_unification_design.md` :

1. **Primitive de déviation entière** :
   $$D(g, s, W) = A(W) \cdot U_g(s, W) - A_g(W) \cdot U(s, W)$$
   où $A(W), A_g(W) \in \mathbb{Z}_{\ge 0}$ (poids entiers par créneau, `0` autorisé — le garde-fou de trivialité teste l'absence structurelle de créneaux, jamais `A_g == 0`). $D$ est purement linéaire entier.
2. **Modes durs bidirectionnels** (`HardDeviation` et `HardAbsolute`, chacun `Min(u32) | Max(u32) | MinMax`) :
   - `HardDeviation` : $D \le \text{tol} \cdot A(W)$ et/ou $D \ge -\text{tol} \cdot A(W)$ → simples contraintes linéaires entières `Linear`.
   - `HardAbsolute` : $U_g \le \text{max}$ et/ou $U_g \ge \text{min}$ → simples `Linear`.
3. **Mode soft L1** : pénalité pondérée sur $|D(g, s, W)|$ avec poids rationnel exact `BASE / (|W_set| · A(W))` → `Abs(D)` + poids rationnel dans l'objectif.
4. **Équité dure (`TeachersOverStudents`, mode dur)** :
   - Encodage explicite en **min/max** (pas quadratique $O(|S|^2)$) : deux extras entiers par `(règle, matière, prof, fenêtre)`, `min_var = min_s count(s, t)` et `max_var = max_s count(s, t)`, avec contrainte `max_var - min_var <= tolerance`.
   - **Impératif IR** : l'IR doit fournir les primitives d'extras entiers **`IntMin(Vec<LinExpr>)`** et **`IntMax(Vec<LinExpr>)`**.
5. **Équité soft (`TeachersOverStudents`, mode soft)** : primitive de déviation transposée (parts uniformes), pénalité L1 → `Abs(D)` comme les autres règles soft.
6. **Ensembles de fenêtres** (`Year`, `EachPeriod`, `Prefixes`, `AllWindows`, `AllWindowsInPeriod`) et **scopes** (`slice` / `universe`) : pure logique de génération dans `constraints-colloscopes`, sans aucun besoin spécial dans `model-ir` — mais `AllWindows` confirme qu'il faut que la génération et l'évaluation de $O(W^2)$ contraintes restent rapides (voir §4 et §6).
7. **Clés d'extras portant `RuleId`** : le type `E` (`ExtraVarName`) reste générique dans `model-ir`, donc compatible par construction.

### 2.3 Compatibilité avec `rooms/constraints-rooms`

Vérifié sur `rooms/constraints-rooms/src/builder/*.rs` :
- Variables de base binaires (`RoomForInterrogation`, `RoomForPrep`).
- Contraintes linéaires entières + réifications (`PriorityExhausted`, `GlobalPriorityExhausted`).
- Proximité (`proximity.rs`) : `|interr_coord - prep_coord|` pondéré → devient directement un extra `Abs(interr_coord - prep_coord)` (plus propre que la paire `DeltaPos` / `DeltaNeg` manuelle actuelle !).
- Pénalités `PriorityPenalty` / `FixPenalty` → `MaxZero` / `IntMax`.

---

## 3. Architecture cible

### 3.1 Vue d'ensemble des couches

```
               Parameters (seul !)                    Colloscope (groupes + colles)
                       │                                           │
                       ▼                                           │
        constraints-colloscopes::build_ir                          │
                       │                                           │
                       ▼                                           ▼
        ┌───────────────────────────────────┐          ┌────────────────────────┐
        │   generic/model-ir : IrModel      │─────────▶│   CompiledEvaluator    │
        │   • Arène plate CSR (u32 / i64)   │          │   (DAG topologique,    │
        │   • Variables de base (Bool/Int)  │          │    zéro alloc, ~1-5ms) │
        │   • Extras déclaratifs (DAG)      │          └───────────┬────────────┘
        │   • Contraintes taguées par C     │                      │
        │   • Objectifs (poids rationnels)  │                      ▼
        │   • DependencyGraph / specialize  │          MinimalBlame<ConstraintDesc>
        │   • filter / objectify / Desc     │          + score objectif (optionnel)
        └────────────────┬──────────────────┘
                         │  (+ SolveConfig : specialize, filter, pins, anchors)
                         ▼
               IrModelDesc (sérialisable IPC)
                         │
            ┌────────────┴────────────┐
            ▼                         ▼
   ┌──────────────────┐      ┌──────────────────┐
   │ Lowering ILP     │      │ Lowering CP-SAT  │
   │ (generic/ilp)    │      │ (collo-cpsat /   │
   │ • ColloCbc       │      │  worker CP-SAT)  │
   │ • HiGHS (opt.)   │      │ • AddBoolAnd/Or  │
   │ • Export MPS     │      │ • OnlyEnforceIf  │
   └──────────────────┘      │ • AddMin/Max/Abs │
                             └──────────────────┘
```

### 3.2 Décisions d'architecture clés

#### A. Découplage complet entre `Parameters` et `Colloscope` grâce à `BoolDot` et `specialize`

C'est la décision qui résout d'un coup la réactivité sur les groupes de colle **et** la duplication de code :

- On introduit dans l'IR la primitive **`ExtraDef::BoolDot(Slice<(BoolLit, BoolLit)>)`**, dont la sémantique est :
  $$z \iff \bigvee_{i} (a_i \land b_i)$$
- Dans `constraints-colloscopes`, `StudentAtInterrogation(s, slot, week)` est défini **une seule fois**, sans aucune branche `if is_group_list_fixed`:
  ```
  StudentAtInterrogation(s, slot, week) =
      BoolDot([ (StudentInGroup(s, L, g), GroupInInterrogation(slot, week, g)) for g in L ])
  ```
- Conséquences immédiates :
  1. **Zéro extra `StudentAtInterrogationInGroup` dans l'IR** (facteur ×G de réduction mémoire et temps de build).
  2. **L'IR canonique d'un document ne dépend QUE de `Parameters`**, jamais de `Colloscope` (ni de ses colles, ni de ses placements de groupes !).
  3. **Éditer une cellule du colloscope OU déplacer un élève de groupe dans la fenêtre Groupes de colle = 0 ms de rebuild IR** : on réévalue simplement le `CompiledEvaluator` en cache !
  4. **Au moment de résoudre avec `SolveConfig`** : on applique une passe générique `ir.specialize(&pinned_base_vars)` qui propage les constantes `0`/`1` dans le DAG. Sur une liste de groupes fixée, chaque `BoolDot` se réduit automatiquement à un seul littéral `GroupInInterrogation(slot, week, g_fixed)` (ou à la constante `false` si l'élève n'a pas de groupe) — **exactement la même réduction de taille que `fixed_group_lists` aujourd'hui, mais générique et sans duplication dans 6 modules**.

#### B. Représentation mémoire compacte (arène plate CSR, zéro `HashMap` par expression)

Pour que la génération de l'IR elle-même soit rapide (y compris lors d'un changement de `Parameters`), `IrModel` abandonne le modèle « une `HashMap<Enum, OrderedFloat<f64>>` par expression » :

- **Identifiants denses `u32`** : `BaseVarId(u32)`, `ExtraId(u32)`, `NodeId` (union compacte `Base(u32)` / `Extra(u32)` sur 32 bits ou struct compacte), `ConstraintId(u32)`.
- **Stockage CSR (Compressed Sparse Row) en arène** :
  - Tous les termes linéaires de toutes les contraintes et de tous les extras vivent dans un **unique `Vec<(NodeId, i64)>`** ; chaque `LinExprRef` est un simple `(offset: u32, len: u32, constant: i64)` (`Copy`, 16 octets, zéro allocation heap).
  - Tous les littéraux booléens de `BoolAnd` / `BoolOr` vivent dans un unique `Vec<BoolLit>`.
  - Toutes les paires de `BoolDot` vivent dans un unique `Vec<(BoolLit, BoolLit)>`.
  - Toutes les sous-expressions de `IntMin` / `IntMax` vivent dans un unique `Vec<LinExprRef>`.
- **Mode de construction `BuildMode`** :
  - `BuildMode::CheckerOnly` (vérification dans l'éditeur / `check`) : n'émet ni les objectifs soft, ni les extras exclusivement liés aux objectifs.
  - `BuildMode::Full` (résolution, export MPS, ou évaluation de score) : émet tout.
- **Élagage paresseux intégré** : comme `Modeler` aujourd'hui, un extra déclaré mais non référencé (directement ou transitivement) par une contrainte active ou l'objectif est automatiquement élagué au `build()` du DAG, avec détection de cycles et calcul de l'ordre topologique en une seule passe DFS.

#### C. Jeu de primitives de `generic/model-ir`

```rust
pub enum VarKind {
    Bool,
    Int { min: i64, max: i64 },
}

pub enum BoolLit {
    Pos(NodeId),
    Neg(NodeId),
}

pub enum CmpOp {
    Leq,
    Geq,
    Eq,
}

pub struct LinPred {
    pub expr: LinExprRef,
    pub op: CmpOp,
    pub rhs: i64,
}

pub enum ExtraDef {
    /// z ⇔ ∧_i l_i  (Bool)
    BoolAnd(SliceRef<BoolLit>),
    /// z ⇔ ∨_i l_i  (Bool)
    BoolOr(SliceRef<BoolLit>),
    /// z ⇔ ∨_i (a_i ∧ b_i)  (Bool)
    BoolDot(SliceRef<(BoolLit, BoolLit)>),
    /// z ⇔ pred  (Bool)
    Reify(LinPred),
    /// z = min_i expr_i  (Int)
    IntMin(SliceRef<LinExprRef>),
    /// z = max_i expr_i  (Int)
    IntMax(SliceRef<LinExprRef>),
    /// z = max(0, expr)  (Int >= 0)
    MaxZero(LinExprRef),
    /// z = |expr|  (Int >= 0)
    Abs(LinExprRef),
}

pub enum ConstraintExpr {
    Linear(LinPred),
    /// cond ⇒ target
    Implies { cond: BoolLit, target: LinPred },
    /// Toujours faux (Level0 : erreurs structurelles de paramètres)
    Infeasible,
}
```

**Objectif** :
```rust
/// Poids rationnel exact (num / den, den > 0) pour préserver la précision
/// entre ILP (f64) et CP-SAT (mise à l'échelle entière i64 contrôlée).
pub struct ObjectiveWeight {
    pub num: i64,
    pub den: u64,
}

pub struct ObjectiveTerm {
    pub weight: ObjectiveWeight,
    pub expr: LinExprRef,
}
```

#### D. Traduction de chaque primitive par backend

| Primitive IR | Évaluateur (`i64` exact) | Compilateur ILP (`collomatique-ilp`) | Compilateur CP-SAT |
|---|---|---|---|
| `BoolAnd(l_1..l_k)` | `lits.all(eval_lit)` | $z \le l_i$, $z \ge \sum l_i - (k-1)$ *(sans big-M)* | `AddBoolAnd` (réifié : `OnlyEnforceIf(z)` + `AddBoolOr([!l_i, z])`) |
| `BoolOr(l_1..l_k)` | `lits.any(eval_lit)` | $z \ge l_i$, $z \le \sum l_i$ *(sans big-M)* | `AddBoolOr` (réifié : `OnlyEnforceIf(!z)` + `AddBoolOr([l_i, !z])`) |
| `BoolDot((a_i, b_i))` | `pairs.any(a && b)` | Si spécialisé : 1 littéral. Sinon `h_i = a_i ∧ b_i`, `z = ⋁ h_i` | Si spécialisé : 1 littéral. Sinon `AddBoolAnd` + `AddBoolOr` |
| `Reify(pred)` | `eval_pred(pred)` | Big-M avec bornes `[min, max]` propagées sur le DAG + $\varepsilon = 0.1$ | `OnlyEnforceIf(z)` + négation `OnlyEnforceIf(!z)` *(zéro big-M, zéro $\varepsilon$)* |
| `IntMin(e_1..e_k)` | `exprs.map(eval).min()` | **Analyse de polarité** : si polarité négative seule (ex. `max - min <= tol`), $z \le e_i$ *(zéro binaire)* ; sinon linéarisation exacte | `AddMinEquality(z, exprs)` *(natif)* |
| `IntMax(e_1..e_k)` | `exprs.map(eval).max()` | **Analyse de polarité** : si polarité positive seule (ex. `max - min <= tol`, $L_\infty$), $z \ge e_i$ *(zéro binaire)* ; sinon linéarisation exacte | `AddMaxEquality(z, exprs)` *(natif)* |
| `MaxZero(e)` | `eval(e).max(0)` | Si polarité positive seule (minimisation) : $z \ge 0, z \ge e$ *(continu, zéro binaire)* ; sinon exact | `AddMaxEquality(z, [0, e])` *(natif)* |
| `Abs(e)` | `eval(e).abs()` | Si polarité positive seule (minimisation) : $z \ge e, z \ge -e$ *(continu, zéro binaire)* ; sinon exact | `AddAbsEquality(z, e)` *(natif)* |
| `Implies(c, pred)` | `!eval(c) \|\| eval(pred)` | Si `e >= k` et `min(e) >= 0` : `e >= k · c` *(sans big-M)* ; sinon `e <= rhs + M · (1 - c)` | `pred.OnlyEnforceIf(c)` *(zéro big-M)* |
| `Linear(pred)` | `eval_pred(pred)` | Contrainte linéaire directe | `AddLinearConstraint` |
| `Infeasible` | toujours violée | `0 >= 1` (ou contrainte infaisable) | Contrainte infaisable directe (ou détection immédiate) |

> **Note sur l'analyse de polarité en ILP** : chaque `ExtraId` reçoit une polarité (`PosOnly`, `NegOnly`, `Both`) calculée en une passe linéaire sur les contraintes utilisateur, les autres extras et l'objectif. Pour 100 % des cas actuels et de `better_balancing` (`IntMax` dans `max - min <= tol`, `IntMin` dans `max - min <= tol`, `MaxZero` et `Abs` minimisés dans l'objectif), la polarité est monotone → **le lowering ILP n'introduit aucune variable binaire superflue** et produit des formulations au moins aussi serrées (et souvent plus serrées) que `ilp-modeler` actuel.

#### E. Intégration du code « Oracle » existant (`group_list_checker.rs`) et de `incompat_violations`

1. **`colloscopes/constraints-colloscopes/src/group_list_checker.rs`** :
   - **Rôle pendant la transition (étapes 4–5)** : sert d'**oracle de non-régression** pour prouver que `ColloscopeEvaluator` produit exactement les mêmes violations de groupes sur tous les cas.
   - **Cas particulier `StudentNotConcernedByGroupList`** (`Level4`) : un élève non inscrit dans les matières associées à la liste `L` n'a pas de variable `StudentInGroup` dans le modèle solveur (le solveur ne le place jamais), mais peut être présent dans `Colloscope.group_lists` suite à une édition manuelle ou une désinscription.
     - **Solution propre** : `ColloscopeEvaluator::check(colloscope)` encapsule la conversion `Colloscope → base_values` et émet directement `PreferenceConstraint::StudentNotConcernedByGroupList` lorsqu'il rencontre dans `colloscope.group_list(gl_id)` un élève hors `concerned_students(gl_id)` (et `StudentHasGroup` si un élève concerné a un numéro de groupe hors bornes). Aucune duplication des règles de taille min/max ni d'ordre croissant !
   - **Besoin de `config_dialog.rs` (`check_group_list` + `recommends_recompute`)** :
     - `ColloscopeEvaluator` expose une requête ciblée `check_group_list(&self, colloscope, group_list_id) -> Vec<ConstraintDesc>` qui n'évalue que le sous-ensemble des contraintes indexées sur `group_list_id` (pré-indexé lors de la compilation de l'évaluateur → quelques microsecondes !).
     - `recommends_recompute()` devient une simple méthode sur `ConstraintDesc` (vrai pour `StudentHasGroup`, `StudentsPerGroup{Min,Max}`, `StudentsPerGroupForSubject{Min,Max}`).
   - **Résultat final** : `group_list_checker.rs` et `merge_minimal_blame` sont **entièrement supprimés** à l'étape 5. Il ne reste qu'une seule source de vérité pour toutes les contraintes de groupes et de colles.

2. **`colloscopes/state-colloscopes/src/colloscopes.rs` (`incompat_violations` / `all_incompat_violations`)** :
   - Ce code vit dans `state-colloscopes` (crate plus bas niveau, utilisée par `xlsx` qui ne doit pas dépendre de `constraints-colloscopes`) et répond à un besoin légèrement différent : rapporter les violations **par cellule `(slot, week)`**, y compris aux niveaux `Soft` et `NotEnforced`.
   - **Décision** : on le **conserve** dans `state-colloscopes` pour `xlsx` / coloration de cellules / API Python, et on ajoute à l'étape 4 un **test différentiel** dans `colloscopes/property-tests` vérifiant que, sur les incompatibilités `Hard`, l'ensemble des `(student, incompat, week)` violés par `all_incompat_violations` coïncide exactement avec les `StructuralConstraint::Incompat*` produits par `ColloscopeEvaluator`.

---

## 4. Performance, réactivité et plan de mesure

La réactivité dans l'éditeur est la **priorité n° 1**. Analysons les deux cas d'édition :

1. **Édition du colloscope** (modifier une colle, déplacer un élève de groupe, vider une liste ou le colloscope) :
   - `Parameters` ne change pas → **0 ms de génération d'IR**.
   - `CompiledEvaluator::check(colloscope)` parcourt les tableaux contigus (`Vec<i64>` pré-alloué dans un `EvalScratch` réutilisé) : ordre de grandeur attendu **1 à 10 ms** même sur une grosse classe (48 élèves, 30 semaines, ~100k contraintes).
   - **Suppression du debounce 500 ms** et du sous-processus CBC lors des éditions de colloscope : retour visuel quasi-instantané.
2. **Édition des `Parameters`** (créneaux, élèves, incompatibilités, règles, périodicité) :
   - On reconstruit `build_ir(params, BuildMode::CheckerOnly)` puis `CompiledEvaluator::compile(&ir)`.
   - Sans `HashMap` par expression, sans `transmute`, sans big-M, sans `sprs` et sans objectifs soft, ordre de grandeur attendu **5 à 30 ms** (10× à 50× plus rapide que `build_model` actuel).

### Jalon de benchmark obligatoire (fin d'Étape 4) et soupapes de sécurité

Avant de valider la fin de l'étape 4, on mesure systématiquement sur :
- `examples/hogwarts.collomatique`,
- un scénario synthétique « grosse classe » (48 élèves, 5 matières, 16 groupes, 30 semaines, rotation dure `AllWindows` activée, toutes familles actives).

Seuils cibles et **plan B prévu par l'architecture** si les mesures dépassent les objectifs :
- **Si `evaluator.check()` > 15 ms** sur la grosse classe → activer l'**évaluation incrémentale (dirty DAG)** dans `CompiledEvaluator` : on maintient le graphe inverse `BaseVarId → ExtraId → ConstraintId` et le dernier état évalué ; une édition de cellule ou d'un élève ne recalcule que le cône dépendant (**< 0,5 ms**).
- **Si `build_ir(CheckerOnly)` > 50 ms** sur la grosse classe (principalement à cause des $O(W^2)$ fenêtres d'`AllWindows` dans les rotations dures) → ajouter une **macro/contrainte de haut niveau** dans `model-ir` (ex. `WindowedBound` sur une séquence de semaines, évaluée en $O(W)$ par sommes préfixes dans `CompiledEvaluator`, et déroulée uniquement lors du lowering ILP/CP-SAT, avec oracle de test vérifiant l'équivalence exacte entre évaluation directe et déroulement).

---

## 5. Points ouverts à arbitrer avant les étapes concernées

1. **[Ouvert — avant Étape 1] Poids d'objectif dans `model-ir` : rationnels exacts `(i64, u64)` vs `f64`** :
   - *Recommandation* : `RationalWeight { num: i64, den: u64 }` (avec constructeur `from_int` et helper `from_ratio`). Tous les poids existants (`slot.cost`, `BASE`, `BASE / p`, `BASE / (n * a)`, `L1_ANCHOR_WEIGHT`) et tous ceux de `better_balancing` sont des rationnels exacts. En ILP on convertit en `num as f64 / den as f64`; en CP-SAT on choisit un facteur d'échelle entier propre (PPCM borné ou facteur fixe `S`, ex. $10^4$, avec vérification d'overflow `i64`).
2. **[Ouvert — avant Étape 5] Signature Python de `ColloscopeModel.check(...)`** :
   - Aujourd'hui `model.check(colloscope, engine=..., on_log=...)` prend un moteur et un callback de log parce qu'il lançait CBC en sous-processus.
   - *Recommandation* : garder `engine` et `on_log` optionnels (ignorés ou dépréciés proprement si on ne veut pas casser de scripts existants) et ajouter `document.check()` qui vérifie directement le colloscope du document en mémoire sans même devoir construire un `ColloscopeModel` complet.
3. **[Ouvert — avant Étape 8] Mode d'intégration de CP-SAT (OR-Tools) vis-à-vis du packaging Nix / Flatpak / Windows** :
   - *Option A (FFI C++ directe, crate `generic/collo-cpsat` façon `collo-cbc`)* : un petit wrapper C++ recevant un `CpModelProto` sérialisé en bytes et renvoyant les callbacks d'incumbent + `CpSolverResponse`. Binaire autonome, performances optimales, mais packaging C++ d'OR-Tools (Abseil, Protobuf, Eigen) plus lourd sur Nix, Flatpak et Windows `vcpkg`.
   - *Option B (Worker externe / moteur dédié via `EngineExe` + `generic/rpc`)* : le protocole IPC existant reste identique ; le worker CP-SAT peut être un petit binaire séparé (ou même un worker Python utilisant le package `ortools` dans l'environnement Python embarqué). Découple complètement le build principal d'OR-Tools.
   - *Recommandation* : concevoir le compilateur `IrModelDesc → CpModelProto` en **pur Rust** (ex. via `prost` sur les 2 fichiers `.proto` d'OR-Tools `cp_model.proto`), ce qui rend **Options A et B interchangeables** : on peut prototyper et valider immédiatement via Option B (worker Python `ortools` ou petit binaire C++), puis basculer sur Option A (FFI C++) si le packaging passe bien sur les 3 plateformes !
4. **[Ouvert — avant Étape 7] Inclure HiGHS dans `generic/ilp` ?**
   - *Recommandation* : oui, derrière une feature Cargo `highs` (optionnelle ou par défaut après test). HiGHS est très léger à intégrer comparé à OR-Tools, se branche directement sur la branche ILP existante, et offre un excellent terrain d'essai pour la plomberie multi-solveurs (GUI + Python + RPC) dès l'étape 7.

---

## 6. Plan de transition étape par étape

Chaque étape correspond à une unité cohérente, compilable et testée de bout en bout. **L'ancien code (`ilp-modeler`, anciens builders) n'est supprimé qu'aux étapes 5, 6 et 10**, une fois l'équivalence prouvée par tests automatisés.

### Étape 1 — Créer `generic/model-ir` : noyau IR, arène plate et transformations

- **Nouvelle crate** : `generic/model-ir` (membre du workspace, ajoutée au profil `opt-level = 2` en `dev` dans `Cargo.toml`).
- **Contenu** :
  - Types d'identifiants denses (`BaseVarId`, `ExtraId`, `NodeId`, `ConstraintId`, `SliceRef<T>`).
  - `IrBuilder<B, E, C>` avec déclaration des variables de base (`VarKind`), déclaration paresseuse d'extras (`ExtraDef`), ajout de contraintes (`ConstraintExpr`, `C`), ajout de termes d'objectif (`ObjectiveTerm`), et support d'un `DescribeVar`-like (ou réutilisation directe du trait `DescribeVar` déplacé/réexporté).
  - `IrModel<B, E, C>` produit par `IrBuilder::build()` :
    - stockage plat CSR (`Vec<(NodeId, i64)>`, `Vec<BoolLit>`, `Vec<(BoolLit, BoolLit)>`, `Vec<LinExprRef>`),
    - DFS d'expansion paresseuse + détection de cycles + élagage des extras non référencés,
    - ordre topologique des extras calculé une fois,
    - `DependencyGraph` (empreintes transitives sur `BaseVarId`, stockées en listes triées / bitsets),
    - propagation d'intervalles `[min, max]` sur chaque nœud du DAG (utilisée ensuite pour les big-M serrés en ILP et les domaines de variables en CP-SAT).
  - Transformations génériques sur `IrModel` :
    - `specialize(pins: &HashMap<BaseVarId, i64>)` : propagation de constantes (`BoolDot` → 1 littéral ou `false`, simplification `BoolAnd`/`BoolOr`/`Implies`/`Linear`, élagage des contraintes trivialement vraies et des extras morts),
    - `filter(keep_constraint, keep_base, keep_obj)` : filtrage par empreinte (pour `SolveConfig` et `IncrementalStrategy`),
    - `objectify_constraints(...)` : transforme un ensemble de contraintes en pénalités `MaxZero` / `Abs` (et optionnellement `IntMax` pour $L_\infty$),
    - `IrModelDesc` (version effacée par indices `u32`, `Serialize` / `Deserialize` pour l'IPC).
  - Déplacer (ou réexporter) `ViolationImplication` et `MinimalBlame` dans `generic/model-ir` (avec réexport dans `ilp-modeler` pour compatibilité transitoire).
- **Tests** : tests unitaires complets sur l'arène CSR, détection de cycles, pruning, `DependencyGraph`, propagation de bornes, `specialize` (notamment `BoolDot` partiellement et totalement fixé), `filter`, `objectify`, aller-retour `IrModel ↔ IrModelDesc`.

### Étape 2 — Implémenter l'évaluateur programmatique (`CompiledEvaluator`)

- **Dans `generic/model-ir`** (module `eval`) :
  - `CompiledEvaluator<B, C>` compilé depuis `&IrModel<B, E, C>` (ou `IrModel::compile_evaluator()`).
  - `EvalScratch` réutilisable (`values: Vec<i64>`) : zéro allocation heap sur la boucle chaude.
  - Évaluation exacte en `i64` de toutes les `ExtraDef` dans l'ordre topologique :
    - `BoolAnd`, `BoolOr`, `BoolDot`, `Reify`, `IntMin`, `IntMax`, `MaxZero`, `Abs`.
  - Méthodes exposées :
    - `check(&self, base_values: &[i64], scratch: &mut EvalScratch) -> Vec<ConstraintId>` + helper `minimal_blame(...) -> MinimalBlame<&C>`,
    - `check_subset(&self, base_values: &[i64], constraint_ids: &[ConstraintId], ...)` (ne vérifie que les contraintes demandées — servira à `check_group_list`),
    - `reconstruct_extras(&self, base_values: &[i64]) -> Vec<i64>` (valeurs exactes de tous les extras sans solveur),
    - `eval_objective(&self, base_values: &[i64], scratch: &mut EvalScratch) -> f64` (et version exacte/détaillée par terme).
- **Tests** : tests unitaires de chaque primitive (y compris cas limites : slices vides, `IntMin`/`IntMax` négatifs, `Implies` avec antécédent faux, `Infeasible`, `BoolDot` vide ou avec plusieurs paires vraies).

### Étape 3 — Implémenter le compilateur ILP (`IrModel → collomatique_ilp::Problem`)

- **Dans `generic/model-ir`** (feature `ilp`, ou crate `generic/model-ir-ilp`) :
  - Analyse de polarité (`PosOnly`, `NegOnly`, `Both`) sur chaque `ExtraId` pour décider automatiquement entre linéarisation convexe (zéro binaire) et linéarisation exacte pour `IntMin`, `IntMax`, `MaxZero`, `Abs`.
  - Traduction complète de `IrModel` (et `IrModelDesc`) vers `collomatique_ilp::Problem` selon la table du §3.2.D :
    - `BoolAnd` / `BoolOr` sans big-M,
    - `BoolDot` linéarisé proprement (et déjà simplifié à 1 littéral après `specialize`),
    - `Implies` unidirectionnel (forme sans big-M quand `expr >= k` et `min(expr) >= 0`),
    - `Reify` avec bornes serrées issues de la propagation d'intervalles de l'étape 1.
  - Conservation du mapping `IrBaseVar ↔ IlpVar` pour reconvertir toute solution ILP en valeurs de base (les extras étant reconstruits par `CompiledEvaluator::reconstruct_extras`, plus par le solveur !).
- **Tests** :
  - Tests unitaires vérifiant les matrices produites sur chaque primitive (notamment absence de binaires superflues sur `IntMin`/`IntMax` pour l'équité `max - min <= tol` et sur `MaxZero`/`Abs` en minimisation).
  - Tests d'équivalence avec `ColloCbcSolver` : toute solution retournée par le solveur ILP est validée par `CompiledEvaluator` avec le même objectif, et inversement sur des problèmes infaisables ou des configurations perturbées.

### Étape 4 — Porter `constraints-colloscopes` vers `model-ir` (en coexistence) + Oracle & Benchmarks

- **Dans `colloscopes/constraints-colloscopes`** :
  - Créer le nouveau chemin de construction IR (`ir_builder` ou modules refactorés côte à côte) sans casser `build_model` / `SolveConfig::build_model` existants :
    - `build_ir(params: &Parameters, mode: BuildMode) -> ColloscopeIr` (**ne prend pas `fixed_group_lists`**),
    - toutes les familles portées (`extras` avec `BoolDot`, `groups` sans `if is_group_list_fixed`, `schedule_structure`, `pairings`, `misc`, `periodicity`, `balancing`),
    - `ColloscopeEvaluator::new(params: &Parameters)` compilé depuis `build_ir(params, BuildMode::CheckerOnly)`, avec :
      - conversion directe `Colloscope → Vec<i64>` (sans passer par `ConfigData<Var>` / `HashMap` !),
      - détection des placements d'élèves non concernés (`StudentNotConcernedByGroupList`) et groupes hors bornes lors de la lecture de `Colloscope.group_lists`,
      - indexation des contraintes par `GroupListId` pour `check_group_list(colloscope, gl_id)`,
      - méthode `check(&self, colloscope: &Colloscope) -> MinimalBlame<ConstraintDesc>`.
    - `SolveConfig::build_ir(&self, data: &InnerData, log)` :
      1. `build_ir(params, BuildMode::Full)`,
      2. `specialize` des listes de groupes fixées (`recompute: None`) — élimine automatiquement les `BoolDot` correspondants,
      3. filtrage par `DependencyGraph` selon les périodes recomputées,
      4. pins durs, anchors L1 (`Abs` ou linéaire binaire) et objectification cross-period (`MaxZero`/`Abs`).
- **Validation par double-check automatisé** (dans `constraints-colloscopes/tests/` et `colloscopes/property-tests/`) :
  - **Oracle d'équivalence vérification** : sur `examples/hogwarts.collomatique`, toutes les fixtures existantes et des centaines de documents/colloscopes générés (valides et cassés aléatoirement, avec groupes vides, partiels, hors bornes, élèves non concernés), vérifier que :
    `new_evaluator.check(&colloscope) == merge_minimal_blame(old_checker_blame, check_group_lists(&params, &colloscope))`.
  - **Oracle d'équivalence `group_list_checker`** : pour chaque `GroupListId`, `new_evaluator.check_group_list(&colloscope, gl_id)` coïncide exactement avec `group_list_checker::check_group_list`.
  - **Oracle d'équivalence `incompat_violations`** : sur les incompatibilités `Hard`, les violations de `state-colloscopes::all_incompat_violations` coïncident avec les `StructuralConstraint::Incompat*` de `new_evaluator`.
  - **Oracle d'équivalence solveur** : sur des petits documents, `lower_to_ilp(build_ir)` et l'ancien `build_model` donnent la même faisabilité et la même valeur optimale d'objectif.
- **Jalon Benchmark** (mesures réelles en `--release` et en `dev` avec `opt-level = 2`) :
  - Mesurer `ColloscopeEvaluator::new(params)`, `evaluator.check(&colloscope)`, `SolveConfig::build_ir` + `lower_to_ilp`.
  - Si un seuil du §4 est dépassé, implémenter ici l'optimisation ciblée (dirty DAG incrémental et/ou primitive `WindowedBound`) avant de passer à l'étape 5.

### Étape 5 — Basculer la vérification dans GTK4 et Python, et supprimer `group_list_checker.rs`

- **GTK4 (`colloscopes/gtk4/src/editor/colloscope.rs`)** :
  - Remplacer `IlpProblem` / `IlpRepr` / `ReprControl` / `launch_ilp_problem` / `launch_ilp_repr` / `SolverSubprocess` par un cache `(Parameters, Arc<ColloscopeEvaluator>)`.
  - **Édition de colloscope ou de groupes** (`params == cached_params`) : `evaluator.check(&colloscope)` direct, **sans debounce 500 ms et sans sous-processus** → mise à jour instantanée du bandeau/dialogue de blâme.
  - **Édition de `Parameters`** : reconstruction de `ColloscopeEvaluator` (synchrone si les benchmarks montrent < 15 ms, sinon `spawn_oneshot_command` avec annulation simple et sans sous-processus ni debounce long).
  - Mettre à jour `colloscopes/gtk4/src/editor/build_model/config_dialog.rs` pour utiliser `ColloscopeEvaluator::check_group_list` (avec `ConstraintDesc::recommends_recompute()`).
  - Nettoyer le log debug de vérification (afficher désormais les durées réelles de `build_ir` / `check` en ms).
- **Python (`colloscopes/python/src/model.rs` et `document.rs`)** :
  - Basculer `ColloscopeModel::check` sur `ColloscopeEvaluator` en mémoire (plus aucun lancement de `SolverSubprocess` pour vérifier un colloscope !).
  - Selon arbitrage du point ouvert §5.2 : garder compatibilité douce des kwargs ou ajouter `Document::check()` (avec tests Python complets).
- **Suppression du code dupliqué** :
  - Supprimer `colloscopes/constraints-colloscopes/src/group_list_checker.rs` et `merge_minimal_blame` (tout est désormais unifié dans `ColloscopeEvaluator`).
- **Tests** : `cargo test` complet sur le workspace, vérification manuelle dans la GUI GTK4 (édition rapide de cellules, drag-and-drop de groupes, édition de paramètres, `blame_dialog`, `config_dialog`).

### Étape 6 — Migrer `generic/strategies`, `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` vers `IrModel`

- **`generic/strategies`** :
  - Faire travailler `Strategy` sur `IrModel` au lieu de `ilp_modeler::Model` :
    - `IncrementalStrategy` utilise `ir.dependency_graph()`, `ir.filter(...)` et les ancres L1 en IR ;
    - `FindClosestStrategy` et `FuzzyStrategy` ajoutent l'objectif de distance L1 directement sur l'IR ;
    - `NoObjectiveStrategy`, `FindClosestStrategy`, `IncrementalStrategy` remplacent leurs appels solveur de **reconstruction finale d'extras** par un appel local instantané `evaluator.reconstruct_extras(&base_values)` !
- **`generic/rpc`, `generic/subprocesses`, `generic/rpc-engine`** :
  - Introduire `SolveRequest` portant `IrModelDesc` + `SolverBackendKind` (initialement `ColloCbc`, avec le lowering ILP exécuté côté `rpc-engine` juste avant d'appeler `ColloCbcSolver`).
  - L'export MPS (`colloscopes/gtk4/src/editor/advanced_tools/mps.rs`) appelle simplement `lower_to_ilp(&ir)` puis l'écrivain MPS existant.
- **Nettoyage dans `constraints-colloscopes`** :
  - Retirer les anciens builders basés sur `ilp-modeler`, `ColloscopeModel` / `ConfiguredColloscopeModel` deviennent les types basés sur `IrModel`.
  - Mettre à jour `colloscopes/gtk4/src/editor/run_solver` et `colloscopes/python/src/solve.rs`.
- **Tests** : toute la suite `generic/strategies`, `generic/rpc-engine`, `colloscopes/constraints-colloscopes`, `colloscopes/property-tests`, `colloscopes/python`.

### Étape 7 — Plomberie multi-solveurs et intégration optionnelle de HiGHS (ILP)

- Exposer `SolverBackendKind` dans la configuration de résolution :
  - dans `generic/rpc` / `generic/subprocesses` / `generic/rpc-engine`,
  - dans `colloscopes/gtk4/src/editor/run_solver` (sélecteur de solveur dans le dialogue de configuration du solveur),
  - dans `colloscopes/python/src/solve.rs` (parité API Python).
- *(Recommandé)* Implémenter un backend **HiGHS** dans `generic/ilp/src/solvers/highs.rs` (derrière feature Cargo `highs`) qui implémente `Solver` / `WarmSolver` / `CallbackSolverModel` / `IncumbentTimeLimitSolverModel` :
  - valide toute la plomberie multi-solveurs de bout en bout (GUI, Python, RPC, progression, arrêt coopératif) avant d'aborder le packaging d'OR-Tools ;
  - offre immédiatement un second solveur ILP beaucoup plus rapide que CBC.

### Étape 8 — Compilateur et backend CP-SAT (OR-Tools)

- **Compilateur pur Rust `IrModelDesc → CpModelProto`** (ex. crate `generic/cpsat-model` ou module dans `generic/collo-cpsat`) :
  - Génération de `CpModelProto` selon la table du §3.2.D :
    - `BoolVar` (`[0, 1]`), `IntVar` (`[min, max]` issus de la propagation de bornes),
    - `AddBoolAnd`, `AddBoolOr`, `OnlyEnforceIf`, `AddMinEquality`, `AddMaxEquality`, `AddAbsEquality`, `AddLinearConstraint`,
    - `AddHint` pour le warm start,
    - mise à l'échelle entière exacte des `ObjectiveWeight` rationnels en `i64` (avec détection explicite d'overflow et repli/erreur propre).
- **Exécution CP-SAT** (selon arbitrage du point ouvert §5.3) :
  - Soit FFI C++ directe (`generic/collo-cpsat`, miroir de `generic/collo-cbc`) reliée dans `rpc-engine`,
  - Soit worker subprocess CP-SAT dédié via `EngineExe` (très facile à tester d'abord avec `ortools` Python, puis remplaçable sans toucher au reste de l'app).
  - Mapping des callbacks de solution CP-SAT vers `SolverProgressData` (`best_obj`, `best_bound`, `solutions_found`, `incumbent_solution`) et respect de `time_limit`, `incumbent_time_limit`, `StopReason::Callback`.
- **Stratégie par défaut pour CP-SAT** :
  - CP-SAT dispose déjà d'un portfolio multi-thread (SAT/CDCL + LP + LNS) : exposer un preset « Résolution directe (CP-SAT) » dans le dialogue solveur et côté Python, sans imposer `Fuzzy`/`Incremental` par défaut (qui restent disponibles et utiles surtout pour CBC).
- **Validation** :
  - Suite de tests croisés `ColloCbc` vs `CpSat` vs `CompiledEvaluator` sur des documents variés (incluant groupes libres, `IncompatNonSaturated`, `IsLastTeacherSeen`, rotations soft/dures, et l'équité `IntMin`/`IntMax`).
  - Vérification du packaging sur Nix (`flake.nix`), Flatpak (`pkgs/flatpak/`) et Windows (`pkgs/windows/`).

### Étape 9 — Compatibilité `better_balancing` et enrichissements de l'éditeur (optionnel)

- À ce stade, la branche `better_balancing` (et la future refonte de la périodicité) peut s'appuyer directement sur `model-ir` :
  - les règles d'équité dures utilisent `ExtraDef::IntMin` / `ExtraDef::IntMax` sans écrire un seul big-M ni un seul checker séparé ;
  - les règles de déviation soft utilisent `ExtraDef::Abs` + poids rationnels exacts ;
  - toute nouvelle contrainte ajoutée dans `constraints-colloscopes` gagne **automatiquement** la vérification quasi-instantanée dans l'éditeur, le support ILP et le support CP-SAT.
- *(Optionnel, selon besoin UX)* Exploiter `CompiledEvaluator::eval_objective` dans l'éditeur pour afficher en temps réel des indicateurs de qualité soft (coût des colles, répétitions de colleurs, déséquilibres) à côté des violations dures.

### Étape 10 — Migration de `rooms/constraints-rooms` et retrait de `generic/ilp-modeler`

- Porter `rooms/constraints-rooms/src/builder/*.rs` sur `generic/model-ir` (simplifie notamment `proximity.rs` grâce à `ExtraDef::Abs`).
- Vérifier par tests que les solutions de `rooms` sont inchangées.
- Supprimer `generic/ilp-modeler` (et migrer `generic/ilp-modeler-derive` → `generic/model-ir-derive` si `DescribeVar` est conservé).
- Mettre à jour `Cargo.toml` et nettoyer les commentaires/docs obsolètes.

---

## 7. Résumé des invariants à préserver tout au long de la transition

- **Source unique de vérité** : à partir de l'étape 5, aucune contrainte de colloscope (hors coloration cellulaire `incompat_violations` dans `state-colloscopes`, verrouillée par test différentiel) n'est codée en double entre vérificateur, ILP et CP-SAT.
- **Zéro régression sémantique** : chaque bascule (vérification à l'étape 5, solveur ILP à l'étape 6, CP-SAT à l'étape 8) est précédée d'une phase de coexistence validée par tests différentiels et `property-tests`.
- **Parité `ops` / Python (`AGENTS.md`)** : toute évolution de surface exposée au solveur (choix du solveur, méthode `check`) est reflétée dans `colloscopes/python` avec tests.
- **Modèle UX GTK4 (`AGENTS.md`)** : la vérification en temps réel reste purement en lecture sur l'état du document (aucune mutation implicite, aucun dialogue bloquant).
