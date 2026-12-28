# Plan 4b — Renforcement heuristique & presolve générique du solveur IR (`generic/ir-solver`)

*Date : 27 décembre 2026 — Suite directe de [`docs/plans/plan4_heuristic_solver_minimap.md`](plan4_heuristic_solver_minimap.md) (terminé). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md) (§5.1, §5.4).*

---

## 1. Résumé exécutif, diagnostic & invariants de périmètre

### Objectif

Renforcer en profondeur le solveur heuristique incrémental par époques **`collomatique-ir-solver`** (`generic/ir-solver`) sur les problèmes d'ordonnancement booléens/entiers multi-époques fortement couplés :
- **capacités de blocs serrées** (effet tiroir / *pigeonhole* entre deux époques consécutives),
- **goulots de ressources locaux** (capacités journalières / créneaux disputés),
- **quotas globaux inter-époques** (bornes supérieures annuelles ou pluri-périodes traversant 15 à 30 époques),
- **déphasages de parité** (semaines de pause décalées entre sous-systèmes couplés).

Ce renforcement repose exclusivement sur des techniques classiques, éprouvées et **100 % génériques** de programmation par contraintes (CSP/CP) :
1. **Stabilisation de la recherche** (vieillissement `wdeg`, filtrage cohérent des contraintes futures, bruit cyclique borné, restarts Luby adaptés à la profondeur) ;
2. **Duo canonique CSP** : **MRV sur contraintes de demande** (« type DLX » / *fail-first* sur le slack) + **LCV** (*Least-Constraining Value*, `scarcity_penalty` sur les contraintes `<=`) ;
3. **Coupes agrégées automatiques de capacité au presolve** (*Surrogate Capacity Cuts*) mathématiquement prouvées saines ;
4. **Backjumping guidé par le conflit** (*Conflict-Directed Backjumping* inter-époques + remontée causale légère sur `BoundTrail`) ;
5. **Banc de tests synthétiques difficiles & non-régression** (`generic/ir-solver/src/tests.rs` et `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs`).

### Diagnostic des limites actuelles du Plan 4

L'inspection détaillée de `generic/ir-solver/src/` met en évidence **cinq goulets structurels** sur les instances fortement couplées :

1. **Verrouillage positif `wdeg` (*positive-feedback lock-in*)** (`search.rs:185-187, 664-669, 722-727, 840-888`) :
   - `constraint_weights`, `extra_weights` et `var_conflict_weights` ne subissent **aucun vieillissement** sur les redémarrages (seule une division par `2` au seuil `WEIGHT_HALVE_THRESHOLD = 1e6` existe — et elle fait même chuter les contraintes non touchées sous `1.0`).
   - Dans `compute_wdeg`, le filtre des contraintes d'époques futures `constraint_max_epoch[c] > node_epoch && !has_lb_deficit && w <= 1.0` présente un **effet falaise** : un unique conflit sur une contrainte globale (ex. quota annuel à l'époque 18) porte `w` à `2.0 > 1.0`, ouvrant définitivement le filtre aux époques 0 et 1. Après ~20–30 redémarrages, les poids accumulés des conflits tardifs dominent l'ordre local des époques initiales et verrouillent la recherche dans des branches perdantes.
2. **Bruit monotone qui noie `demand_pressure`** (`search.rs:753-763`) :
   - `noise_factor` croît de façon monotone jusqu'à `0.80` sur les restarts, et jusqu'à `2.80`–`4.30` avec `local_noise_boost` (plafonné à `2.0`) et `anytime_noise_boost` (plafonné à `1.5`).
   - Or `demand_bonus = demand * (2.0 * obj_scale)` vaut typiquement `0.5 * obj_scale` à `1.0 * obj_scale` pour `slack ∈ {1, 2, 3}` : le bruit finit par noyer le signal de faisabilité.
3. **Budget Luby aveugle à la profondeur d'époque** (`search.rs:417-418`) :
   - Sur un indice Luby valant `1` (50 % des redémarrages), `luby_threshold = 512` backtracks jette brutalement 15 à 20 époques valides après seulement 4 échecs d'époque (`epoch_backtrack_budget = 128`), avant même que l'escalade de rollbacks locaux ne puisse corriger le blocage.
4. **Cécité du MRV sur variables booléennes & absence de LCV** (`search.rs:625-627, 742-838`, `objective.rs:534-646`) :
   - Sur un encodage booléen (`x ∈ {0, 1}`), `dom_size` vaut toujours `2` : `dom_size / wdeg` ignore le *slack* fin des contraintes de demande (ex. `slack = 1` vs `slack = 12`).
   - Symétriquement, `choose_branches` ne regarde que les contraintes `>=` (`demand_pressure`, `coeff < 0`) et l'objectif marginal ; il est **aveugle aux contraintes `<=`** (`coeff > 0`), consommant sans discernement des ressources rares (créneaux disputés ou quotas annuels presque épuisés).
5. **Absence de raisonnement agrégé inter-époques & rollbacks aveugles** (`compile.rs`, `search.rs:481-558`) :
   - Deux époques couplées par des demandes `sum_{A_i} x + sum_{B_i} x >= 1` et des capacités `sum_{S_j} x <= c_j` peuvent cacher un effet tiroir détectable dès l'époque `e_a` (ex. 11 demandes, 6 places en `e_b` $\implies$ au moins 5 placements requis en `e_a`), invisible à la propagation individuelle contrainte par contrainte.
   - En cas d'échec à l'époque `e`, le rollback multi-époques recule d'une puissance de 2 arbitraire (`1, 2, 4, 8`) sans consulter quelles époques antérieures ont réellement causé le conflit.

### Invariants de périmètre (STRICT)

- **100 % générique & agnostique du domaine dans `generic/ir-solver`** : aucune notion de « matière », « créneau », « groupe », « professeur » ou « semaine » dans `collomatique-ir-solver`. Tout s'exprime uniquement sur `IrModel`, `CompiledProblem`, `BoundTrail`, `EpochPlan`.
- **100 % Rust pur, WASM-compatible, zéro nouvelle dépendance** : `generic/ir-solver/Cargo.toml` reste inchangé (`collomatique-model-ir`, `thiserror`, `serde` optionnel ; zéro `ilp-modeler`, `collo-cbc`, `tokio`, `rand`).
- **Zéro allocation tas dans la boucle chaude de recherche** : toutes les nouvelles structures de travail (scoring MRV/LCV, analyse causale CBJ, compteurs d'époques coupables) sont préallouées dans `SearchEngine::new` ou `CompiledProblem::compile`.
- **Sûreté absolue des statuts terminaux et des solutions** :
  - `SolveStatus::Infeasible` et `SolveStatus::Exhausted` ne sont **JAMAIS** retournés si un mécanisme incomplet (restart, coupe de budget, rollback non-chronologique, CBJ sautant une alternative non épuisée) a eu lieu : l'invariant `debug_assert!(!self.search_incomplete || !matches!(status, SolveStatus::Infeasible | SolveStatus::Exhausted))` (`search.rs:1040-1044`) est **absolu**.
  - Chaque coupe ajoutée au presolve (Étape 4b.3) est **mathématiquement impliquée** par les contraintes originales (ne supprime aucune solution faisable).
  - Tout incumbent continue d'être vérifié exactement par `CompiledEvaluator::{is_feasible, eval_objective}`.
- **Rétrocompatibilité publique** : aucun champ public de `HeuristicConfig`, `SolverStats`, `VisualSnapshot`, `SolveOutcome`, `IrSolverEvent` n'est supprimé ou cassé ; les tests existants de `collomatique-ir-solver`, `collomatique-constraints-colloscopes` (dont `examples/hogwarts.collomatique` et `tests/fixtures/*`) et `collomatique-gtk4` continuent de compiler et de passer sans régression.
- **Hors périmètre** : `colloscopes/gtk4` (aucune modification UI requise), `collomatique-ops`, `colloscopes/python`, `generic/ilp-modeler`, `generic/collo-cbc`, LNS post-incumbent et CDCL/LCG complet (voir §5).

---

## 2. Séquence d'étapes atomiques commitables

Chaque étape est autonome, testable, revoyable et passe `cargo test --workspace` + `cargo clippy -p collomatique-ir-solver --no-deps --all-targets` sans avertissement.

| Étape | Fichiers modifiés | Commit logique |
|---|---|---|
| **4b.1** | `generic/ir-solver/src/search.rs`, `generic/ir-solver/src/types.rs` *(docs/tests)* | Stabilisation de la recherche : vieillissement géométrique `wdeg` + soft reset périodique, atténuation continue des contraintes futures, bruit cyclique borné protégeant la demande critique, et budget Luby adapté à la profondeur d'époque |
| **4b.2** | `generic/ir-solver/src/compile.rs`, `generic/ir-solver/src/objective.rs`, `generic/ir-solver/src/search.rs` | Duo canonique CSP : index CSR `epoch_demand_constraints` + MRV sur contraintes de demande (« type DLX ») + LCV (`scarcity_penalty` sur contraintes `<=` locales et globales) avec zéro allocation en boucle chaude |
| **4b.3** | `generic/ir-solver/src/compile.rs` | Presolve générique de coupes agrégées de capacité (*Surrogate Capacity Cuts*) inter-époques $(e_a, e_b)$, détection `root_infeasible` immédiate, déduplication et oracle de sûreté par force brute |
| **4b.4** | `generic/ir-solver/src/trail.rs`, `generic/ir-solver/src/propagator.rs`, `generic/ir-solver/src/search.rs` | Suivi causal léger (`lb_level`/`ub_level` + `lb_reason`/`ub_reason`) sur `BoundTrail` sans alourdir la taille du trail, analyse de conflit bornée, et CBJ inter-époques (avec garde stricte `search_incomplete = true`) |
| **4b.5** | `generic/ir-solver/src/tests.rs`, `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` | Banc de tests synthétiques difficiles (blocs serrés 11×4×6, goulot journalier + quotas annuels durs sur 20 semaines, pause décalée mi-année) + non-régression Hogwarts & fixtures |

---

## 3. Détail étape par étape

---

### Étape 4b.1 — Stabilisation de la recherche : vieillissement `wdeg`, bruit cyclique borné & Luby adapté à la profondeur

#### Objectifs
1. Éliminer le verrouillage positif de `wdeg` causé par des poids de conflits non décroissants et par le filtre binaire `w <= 1.0` sur les contraintes futures.
2. Remplacer la croissance monotone de `noise_factor` par un cycle borné alternant exploitation fine et exploration contrôlée, sans jamais noyer les demandes critiques (`slack <= 1`).
3. Adapter le seuil de redémarrage global Luby à la profondeur d'époque atteinte dans le run courant pour ne plus raser 15+ époques valides après quelques échecs locaux.

#### Fichiers modifiés
- `generic/ir-solver/src/search.rs`
- `generic/ir-solver/src/types.rs` *(mise à jour du doc-comment de `HeuristicConfig::initial_noise` pour refléter le planning cyclique borné ; aucun changement de signature ni de défaut)*

#### Spécification technique précise

##### 4b.1.1 Constantes calibrées (`search.rs`)
```rust
const WDEG_RESTART_DECAY: f64 = 0.85;
const WDEG_SOFT_RESET_PERIOD: u64 = 16;
const WDEG_SOFT_RESET_KEEP: f64 = 0.25;
const FUTURE_CONFLICT_DAMPING: f64 = 0.15;
const FUTURE_EXCESS_THRESHOLD: f64 = 0.25;

const NOISE_CYCLE_MULT: [f64; 4] = [0.5, 1.5, 3.0, 6.0];
const JITTER_CYCLE: [f64; 4] = [0.02, 0.05, 0.10, 0.16];
const MAX_SEARCH_NOISE_FACTOR: f64 = 0.45;
const MAX_ANYTIME_NOISE_FACTOR: f64 = 0.60;
const MAX_LOCAL_NOISE_BOOST: f64 = 0.45;
const LOCAL_NOISE_STEP: f64 = 0.10;
const MAX_LUBY_DEPTH_MULT: u64 = 4;
```
**Rétrocompatibilité `HeuristicConfig`** : tous les champs existants et `HeuristicConfig::default()` restent **strictement identiques** (y compris la sérialisation `serde`, `types.rs::default_config_is_valid`, et `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`).

##### 4b.1.2 Vieillissement `wdeg` (*aging*) & correction de la réduction au seuil
1. **Correction dans `bump_conflict_weights` (`search.rs:877-887`)** :
   Lorsqu'un poids dépasse `WEIGHT_HALVE_THRESHOLD`, diviser uniquement l'**excès au-dessus de `1.0`** pour `constraint_weights` et `extra_weights` :
   ```rust
   if need_halve {
       for w in &mut self.constraint_weights {
           *w = 1.0 + (*w - 1.0) * 0.5;
       }
       for w in &mut self.extra_weights {
           *w = 1.0 + (*w - 1.0) * 0.5;
       }
       for w in &mut self.var_conflict_weights {
           *w *= 0.5;
       }
   }
   ```
   *Invariant garanti* : `constraint_weights[c] >= 1.0` et `extra_weights[e] >= 1.0` à tout instant.
2. **Méthode `decay_conflict_weights(&mut self, keep_factor: f64)` appelée dans `global_restart`** :
   ```rust
   let keep = if self.stats.restarts.is_multiple_of(WDEG_SOFT_RESET_PERIOD) {
       WDEG_SOFT_RESET_KEEP
   } else {
       WDEG_RESTART_DECAY
   };
   self.decay_conflict_weights(keep);
   ```
   où :
   - `constraint_weights[c] = 1.0 + (w - 1.0) * keep` (si `w > 1.0`) ;
   - `extra_weights[e] = 1.0 + (w - 1.0) * keep` (si `w > 1.0`) ;
   - `var_conflict_weights[v] *= keep` (et remis à `0.0` si `< 1e-6`).
   - *Complexité* : $O(|C| + |E| + |V|)$ uniquement à chaque redémarrage global (négligeable devant les milliers de propagations entre deux restarts).

##### 4b.1.3 Filtrage cohérent des contraintes futures dans `compute_wdeg` (`search.rs:640-738`)
Extraire un helper interne `constraint_wdeg_contribution(&self, c: ConstraintIdx, node_epoch: usize, scale: f64) -> f64` partagé par les boucles directe (`scale = 1.0`) et 1-hop extra (`scale = 0.5`) :
- Vérifier `cc.cond` (`hi == 0` → `0.0`) et `state.max_act[c] <= cc.rhs` → `0.0`.
- Calculer :
  - `w = self.constraint_weights[c.index()]`,
  - `slack = cc.rhs.saturating_sub(state.min_act[c.index()])`,
  - `has_lb_deficit = cond_active && state.lb_act[c.index()] > cc.rhs`,
  - `c_max_ep = self.compiled.constraint_max_epoch[c.index()]`.
- **Cas 1 : contrainte locale ou clôturante (`c_max_ep <= node_epoch`)** :
  - Contribution pleine : `scale * (w + if slack <= 1 { 2.0 * w } else if has_lb_deficit { w } else { 0.0 })`.
- **Cas 2 : contrainte future (`c_max_ep > node_epoch`)**, `horizon = (c_max_ep - node_epoch) as f64` :
  - **Sous-cas 2a (`has_lb_deficit`)** : demande ouverte couvrant des époques futures. Contribution pondérée par l'horizon :
    `let decay = 1.0 / (1.0 + 0.25 * horizon);`
    `scale * decay * (w + if slack <= 1 { 2.0 * w } else { w })`.
  - **Sous-cas 2b (`!has_lb_deficit && cond_active && slack <= 1`)** : contrainte `<=` future active et presque saturée (ex. quota annuel presque plein ; exige `cond_active` pour ne pas compter une `Implies` inactive). Elle devient localement critique :
    `scale * w`.
  - **Sous-cas 2c (`!has_lb_deficit && (!cond_active || slack > 1)`)** : contrainte future non tendue (ou conditionnelle encore inactive). **Ne jamais réintégrer le poids de base `1.0` !** Seul l'excès de conflit significatif contribue, fortement amorti par l'horizon :
    ```rust
    let excess = (w - 1.0).max(0.0);
    if excess < FUTURE_EXCESS_THRESHOLD {
        return 0.0;
    }
    scale * (FUTURE_CONFLICT_DAMPING * excess / horizon)
    ```
- **Effet obtenu** : les conflits de l'époque 18 sur un quota annuel n'écrasent plus l'ordre des variables aux époques 0 et 1, mais restent perçus de façon douce et proportionnelle lorsqu'ils sont récurrents ou que le quota approche de la saturation (`slack <= 1`).

##### 4b.1.4 Bruit cyclique borné & protection de la demande critique (`search.rs:608-613, 753-796`)
1. Dans `choose_branches` (et factorisé dans une méthode `effective_noise_amp(&self, demand: f64, demand_bonus: f64) -> f64`) :
   ```rust
   let obj_scale = self.obj_index.obj_scale;
   let base_noise = if self.stats.restarts == 0 {
       self.config.initial_noise
   } else {
       let phase = ((self.stats.restarts - 1) % 4) as usize;
       let seed_base = self.config.initial_noise.max(0.02);
       (seed_base * NOISE_CYCLE_MULT[phase]).min(0.35)
   };
   let local_boost = self.local_noise_boost[self.current_epoch].min(MAX_LOCAL_NOISE_BOOST);
   let cap = if self.stats.solutions_found > 0 {
       MAX_ANYTIME_NOISE_FACTOR
   } else {
       MAX_SEARCH_NOISE_FACTOR
   };
   let anytime_boost = if self.stats.solutions_found > 0 {
       // Cycle piloté par `restarts + solutions_found` afin de continuer à alterner
       // exploitation et exploration même si plusieurs restarts ne trouvent pas de nouvel incumbent.
       let sol_phase = (self.stats.restarts.wrapping_add(self.stats.solutions_found) % 4) as usize;
       [0.08, 0.18, 0.30, 0.45][sol_phase]
   } else {
       0.0
   };
   let noise_factor = (base_noise + local_boost + anytime_boost).min(cap);
   let raw_amp = obj_scale * noise_factor;
   // Protection monotone des demandes critiques (slack == 1 => demand >= 0.5, slack == 0 => demand >= 1.0) :
   // le bruit ne dépasse jamais 30 % de `demand_bonus` dès que `demand >= 0.5`.
   let noise_amp = if demand >= 0.5 {
       raw_amp.min(0.30 * demand_bonus)
   } else {
       raw_amp
   };
   ```
   - *Cas limite `initial_noise == 0.0` au run 0* : `base_noise == 0.0`, `local_boost == 0.0`, `anytime_boost == 0.0` $\implies$ `noise_amp == 0.0` exactement (préserve 100 % des tests déterministes sans bruit).
   - *Dans `handle_conflict` (ligne 544)* : réduire l'incrément de `local_noise_boost[target_e]` à `(local_noise_boost[target_e] + LOCAL_NOISE_STEP).min(MAX_LOCAL_NOISE_BOOST)`.
   - *Champ `anytime_noise_boost`* : peut être supprimé (remplacé par la phase cyclique sur `self.stats.solutions_found`), ce qui évite que le bruit anytime reste collé au plafond `1.5`.
2. Dans `select_variable` :
   ```rust
   let jitter_scale = if self.stats.restarts > 0 {
       let phase = ((self.stats.restarts - 1) % 4) as usize;
       (JITTER_CYCLE[phase] + 0.08 * self.local_noise_boost[epoch]).min(0.20)
   } else if self.local_noise_boost[epoch] > 0.0 {
       (0.08 * self.local_noise_boost[epoch]).min(0.15)
   } else {
       0.0
   };
   ```

##### 4b.1.5 Budget Luby adapté à la profondeur (`depth-aware`)
- Ajouter `max_epoch_this_run: usize` à `SearchEngine` (initialisé à `0`, réinitialisé à `0` dans `global_restart`, mis à jour dans `run` à chaque entrée d'époque : `self.max_epoch_this_run = self.max_epoch_this_run.max(self.current_epoch)`).
- Dans `handle_conflict` (`search.rs:417`) :
  ```rust
  let num_epochs = self.compiled.epochs.len();
  let depth_mult = if num_epochs <= 1 {
      1u64
  } else {
      let denom = (num_epochs - 1) as u64;
      let scaled = 1u64
          + (self.max_epoch_this_run as u64).saturating_mul(MAX_LUBY_DEPTH_MULT - 1) / denom;
      scaled.min(MAX_LUBY_DEPTH_MULT)
  };
  let luby_threshold = luby(self.stats.restarts + 1)
      .saturating_mul(self.config.luby_unit)
      .saturating_mul(depth_mult);
  ```
- **Interaction avec les rollbacks inter-époques** :
  - Sur 1 époque (`EpochPlan::single`), `depth_mult == 1` (comportement inchangé).
  - Sur $N > 1$ époques, la division par $N - 1$ garantit que `depth_mult` atteint effectivement `MAX_LUBY_DEPTH_MULT = 4` à la dernière époque (`max_epoch_this_run == N - 1`). Sur 24 époques, si le solveur atteint l'époque 18 (`1 + 18 * 3 / 23 = 3`), `luby_threshold` passe de `512` à `1536`, laissant au moteur le temps d'effectuer plusieurs rollbacks locaux progressifs avant de tout réinitialiser à l'époque 0.
  - Les limites `max_restarts`, `max_nodes`, `time_limit_ms` et `CancelToken` restent exactement respectées ; `search_incomplete` reste posé avant tout `global_restart` (`search.rs:426`).

#### Tests unitaires & validation de l'étape 4b.1
- `wdeg_aging_decays_weights_on_restart_and_preserves_unit_floor` : vérifier la décroissance géométrique (×0.85), le soft reset à `restarts == 16` (×0.25) et le plancher `>= 1.0`.
- `future_constraint_conflicts_do_not_hijack_early_epoch_wdeg` : modèle 20 époques où une contrainte globale subit 50 conflits ; vérifier qu'à l'époque 0 une contrainte locale de poids `1.0` et `slack == 1` garde un `wdeg` supérieur au bruit de la contrainte globale non tendue.
- `cyclic_noise_is_bounded_and_never_overrides_critical_demand` : vérifier sur 25 restarts que `noise_amp <= MAX_SEARCH_NOISE_FACTOR * obj_scale` et que pour `demand >= 0.5` (dont `slack == 0` et `slack == 1`), `noise_amp <= 0.30 * demand_bonus`.
- `depth_aware_luby_scales_with_epoch_progress` : vérifier `depth_mult == 1` en mono-époque et la croissance monotone atteignant exactement `MAX_LUBY_DEPTH_MULT = 4` à `max_epoch_this_run == num_epochs - 1`.
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-constraints-colloscopes --test ir_solver_real
  cargo clippy -p collomatique-ir-solver --no-deps --all-targets
  ```

---

### Étape 4b.2 — Duo canonique CSP : MRV sur contraintes de demande (« type DLX ») + LCV (`scarcity_penalty`)

#### Objectifs
1. Précalculer en CSR dans `CompiledProblem` les contraintes de demande purement négatives clôturant à chaque époque (`epoch_demand_constraints`).
2. Implémenter dans `objective.rs` **`scarcity_penalty`** (LCV — *Least-Constraining Value*), symétrique de `demand_pressure`, pénalisant la consommation de contraintes `<=` locales et globales (en particulier les quotas annuels) selon leur capacité résiduelle et leur degré de contention.
3. Implémenter dans `search.rs` une passe générique **Demand-Constraint MRV** choisissant d'abord la contrainte de demande active la plus serrée (`(slack + 1) / w`), puis en son sein le meilleur candidat selon *(objectif marginal + demande conjointe + LCV `scarcity_penalty` + bruit borné)*, avec repli (*fallback*) propre sur `dom/wdeg` dès qu'aucune contrainte de demande locale n'est active.

#### Fichiers modifiés
- `generic/ir-solver/src/compile.rs`
- `generic/ir-solver/src/objective.rs`
- `generic/ir-solver/src/search.rs`

#### Spécification technique précise

##### 4b.2.1 Index CSR `epoch_demand_constraints` (`compile.rs`)
Ajouter à `CompiledProblem` (`compile.rs:161-191`) :
```rust
/// Per-epoch CSR of pure lower-bound constraints (`all coeff < 0`, `terms_len >= 2`)
/// closing at epoch `ep` (`constraint_max_epoch[c] == ep`).
pub epoch_demand_constraints_offsets: Vec<u32>,
pub epoch_demand_constraints: Vec<ConstraintIdx>,
```
Avec accesseur en $O(1)$ :
```rust
#[inline]
pub fn epoch_demand_constraints(&self, epoch: usize) -> &[ConstraintIdx] {
    let start = self.epoch_demand_constraints_offsets[epoch] as usize;
    let end = self.epoch_demand_constraints_offsets[epoch + 1] as usize;
    &self.epoch_demand_constraints[start..end]
}
```
**Critère d'inclusion (100 % générique)** :
Une contrainte `c` est incluse dans `epoch_demand_constraints[ep]` (où `ep = constraint_max_epoch[c]`) si et seulement si :
1. `cc.terms_len >= 2` ;
2. Tous ses termes `(node, coeff)` vérifient `coeff < 0` (forme canonique d'une borne inférieure $\sum_i |a_i| x_i \ge -R$) ;
3. Elle possède au moins un terme atteignant une variable de base dans l'époque `ep` :
   - soit directement (`node.index() < num_base_vars && var_epoch[node.index()] == ep`),
   - soit à 1 saut via un extra propagé monotone (`BoolOr`, `BoolAnd`, `BoolDot`) de `node_max_epoch[node] == ep` contenant au moins un littéral positif sur une variable de base de l'époque `ep`.
   *(Le cas 1 saut garantit que le Demand-Constraint MRV fonctionne aussi lorsque les listes de groupes sont libres et que la périodicité porte sur `StudentAtInterrogation` = `BoolDot` !)*

*Propriété mathématique exploitée en $O(1)$* : puisque tous les `coeff < 0`, dans `BoundTrail` on a exactement `max_act[c] == lb_act[c]` (`sum coeff_i * lb_i`) et `min_act[c]` (`sum coeff_i * ub_i`). Donc :
- `state.max_act[c] <= cc.rhs` $\iff$ la demande est déjà satisfaite par les bornes basses courantes ;
- `slack = cc.rhs.saturating_sub(state.min_act[c]).max(0)` est exactement la marge de choix restante (pour des booléens unitaires $\sum x_i \ge r$ avec $k$ variables fixées à $1$ et $f$ variables libres, $\text{slack} = (k + f) - r$, analogue exact au nombre de lignes disponibles d'une colonne dans Algorithm X / DLX).

##### 4b.2.2 LCV générique : `scarcity_penalty` (`objective.rs`)
Ajouter la fonction publique :
```rust
pub fn scarcity_penalty(
    compiled: &CompiledProblem,
    state: &BoundTrail,
    node: PropNodeId,
) -> f64
```
**Algorithme (zéro allocation)** :
1. `node_epoch = compiled.node_max_epoch[node.index()]`.
2. Pour chaque `(c, coeff)` dans `compiled.node_constraints(node)` avec `coeff > 0` :
   ajouter `constraint_scarcity_cost(compiled, state, c, coeff, node_epoch)`.
3. À 1 saut, pour chaque `e` dans `compiled.node_fwd_extras(node)` tant que `compiled.extra_max_epoch(e) <= node_epoch` :
   - Même détection de couplage positif `coupling ∈ {0.0, 0.5, 1.0}` que dans `demand_pressure` (`objective.rs:552-596`, factorisée dans un helper privé `positive_extra_coupling(compiled, state, e, pos_lit) -> f64` !).
   - Si `coupling > 0.0`, sommer `constraint_scarcity_cost(compiled, state, c, coeff, node_epoch)` sur les `(c, coeff)` de `compiled.node_constraints(z)` avec `coeff > 0`, pondéré par `coupling`.

**Calcul de `constraint_scarcity_cost(compiled, state, c, coeff, node_epoch)`** :
```rust
debug_assert!(coeff > 0);
let cc = compiled.constraints[c.index()];
if let Some(cond) = cc.cond {
    let (cond_lo, _) = prop_lit_bounds(state, cond);
    if cond_lo != 1 {
        return 0.0;
    }
}
let max_act = state.max_act[c.index()];
if max_act <= cc.rhs {
    // Contrainte déjà satisfaite quoi qu'il arrive : aucune rareté.
    return 0.0;
}
let min_act = state.min_act[c.index()];
let remaining = cc.rhs.saturating_sub(min_act).max(0);
let free_potential = max_act.saturating_sub(min_act);
if free_potential <= 0 {
    return 0.0;
}
// Taux de contention dans [0, 1] : combien de la demande potentielle dépasse la capacité restante.
let contention = (free_potential.saturating_sub(remaining) as f64 / (free_potential as f64)).clamp(0.0, 1.0);
// Fraction de capacité restante consommée par l'incrément unitaire `coeff`.
let pressure = ((coeff as f64) / ((remaining as f64) + 1.0)).min(1.0);
// Distinguer contraintes globales/quotas inter-époques (poids plein 1.0)
// et contraintes locales / mutexes (poids modéré 0.35 pour ne pas sur-compter les mutexes locaux).
let scope_weight = if compiled.constraint_max_epoch[c.index()] > node_epoch {
    // Quota / capacité inter-époques (ex. quota annuel de professeur, limite pluri-semaines)
    1.0
} else if cc.rhs >= 2 {
    // Capacité locale agrégée ou multi-places (ex. limite journalière <= 2 ou coupe agrégée)
    0.55
} else {
    // Mutex local (rhs <= 1) : départage les créneaux très disputés des créneaux peu disputés
    0.35
};
scope_weight * pressure * contention
```
**Analyse de comportement sur cas concrets** :
- *Quota annuel serré* ($\sum_{w=0}^{19} x_{g,t,w} \le 2$) : quand un professeur n'a plus que `remaining = 1` sur 10 semaines restantes (`free_potential = 10`), `pressure = 0.5`, `contention = 0.9`, `scope_weight = 1.0` $\implies$ `0.45`. Pour un autre professeur ayant encore `remaining = 2` (`free_potential = 10`), `pressure = 0.333`, `contention = 0.8` $\implies$ `0.267`. LCV privilégie immédiatement le professeur ayant le plus de quota résiduel !
- *Mutex local de créneau* ($\sum_g x_{g,s,w} \le 1$) : créneau disputé par 10 groupes (`0.35 * 0.5 * 0.9 = 0.1575`) vs créneau disputé par 2 groupes (`0.35 * 0.5 * 0.5 = 0.0875`) $\implies$ LCV préserve les créneaux goulots pour les groupes plus contraints.
- *Sac à dos pondéré* (`tests.rs:260`) : une seule contrainte locale (`rhs = 15`), `scarcity_penalty` est proportionnelle au poids de l'objet `w_i`, ce qui favorise naturellement les objets légers à profit égal !

##### 4b.2.3 Passe Demand-Constraint MRV & intégration dans `SearchEngine` (`search.rs`)
Remplacer l'appel séquentiel `select_variable` + `choose_branches` dans `run` (`search.rs:368-382`) par une méthode unifiée :
```rust
fn select_branch(&mut self, epoch: usize) -> Option<(PropNodeId, BranchAction, BranchAction)>
```
1. **Avancement du curseur `first_unfixed[epoch]`** :
   - Exactement comme aujourd'hui (`search.rs:598-606`) : si toutes les variables de `epoch` sont fixées, retourner `None`.
2. **Passe 1 — Demand-Constraint MRV (`select_demand_mrv_branch(epoch)`)** :
   - Parcourir `c` dans `self.compiled.epoch_demand_constraints(epoch)` :
     - Ignorer si `cc.cond` est présent et non vrai (`prop_lit_bounds.0 != 1`).
     - Ignorer si `state.max_act[c.index()] <= cc.rhs` (déjà satisfaite).
     - Calculer d'abord en **$O(1)$** le score *fail-first* pondéré par conflit **avant** tout scan des termes :
       ```rust
       let slack = cc.rhs.saturating_sub(state.min_act[c.index()]).max(0);
       let w = self.constraint_weights[c.index()];
       let mut c_score = ((slack as f64) + 1.0) / (w + 1e-6);
       if jitter_scale > 0.0 {
           c_score *= 1.0 + jitter_scale * (self.rng.next_f64_unit() - 0.5);
       }
       if c_score >= best_c_score {
           continue; // élagage O(1) sans parcourir les termes de `c`
       }
       ```
     - Seulement si `c_score < best_c_score`, vérifier qu'il existe au moins une variable de base libre appartenant à `epoch` atteignable depuis `c` (directement ou à 1 saut via un extra monotone libre) — en $O(\text{deg}(c))$ sans allocation — puis mettre à jour `(best_c, best_c_score)`.
   - Si `best_c` existe :
     - Collecter / itérer les variables de base libres `v` appartenant à `epoch` atteignables depuis `best_c` (en évitant les doublons sur les extras 1-hop grâce au tampon de génération existant `bfs_seen_gen`/`bfs_gen` — **zéro allocation**), avec les règles strictes de collecte à 1 saut pour un nœud extra `z` de `best_c` :
       - ignorer `z` s'il est déjà fixé (`state.is_fixed(z)`) ;
       - `PropExtraDef::BoolOr` / `PropExtraDef::BoolAnd` : ne retenir que les littéraux **positifs** (`!lit.negated`) dont `lit.node` est une variable de base libre de `epoch` ;
       - `PropExtraDef::BoolDot` : ne parcourir que les paires **vivantes** `(a, b)` où le partenaire n'est pas fixé à `0` (`prop_lit_bounds(state, partner).1 == 1`), et ne retenir que les littéraux **positifs** (`!lit.negated`) pointant vers une variable de base libre de `epoch`.
     - Définir explicitement le bruit de départage entre candidats :
       `let mrv_candidate_noise = 0.5 * self.effective_noise_amp(0.0, 0.0);`
       *(strictement égal à `0.0` quand `initial_noise == 0.0 && restarts == 0 && local_noise_boost[epoch] == 0.0 && solutions_found == 0`)*.
     - Évaluer chaque candidat `v` :
       - Calculer `delta_obj = obj(hi_rep) - obj(lo_rep)` (coût marginal de monter `v` vers sa borne haute pour satisfaire `best_c`),
       - `demand = demand_pressure(compiled, state, v)`,
       - `scarcity = scarcity_penalty(compiled, state, v)`,
       - `noise = self.rng.next_f64_unit() * mrv_candidate_noise`,
       - Score de sélection du candidat (plus bas = meilleur) :
         ```rust
         let cand_score = delta_obj
             - demand * (1.25 * obj_scale)
             + scarcity * (0.80 * obj_scale)
             + noise;
         ```
       - Retenir `best_v` minimisant `cand_score`.
     - Construire la paire de branches pour `best_v` :
       - Par défaut, orienter **vers la satisfaction de `best_c`** (`prefer_hi = true`), inversé uniquement si `self.phase_flip[best_v.index()]` est actif (consommé en one-shot) :
         - si `ub - lb == 1` : `(Assign(hi), Assign(lo))` (ou inversé si `flipped`) ;
         - si `ub - lb > 1` : `(TightenLb(mid + 1), TightenUb(mid))` (ou inversé si `flipped`).
       - Retourner `Some((best_v, first_branch, alt_branch))`.
3. **Passe 2 — Fallback `dom/wdeg` + `choose_branches` enrichi LCV** :
   - Si aucune contrainte active dans `epoch_demand_constraints(epoch)` n'a de candidat libre dans `epoch` :
     - Sélectionner `node` par `select_variable_wdeg(epoch)` (existant, stabilisé en 4b.1).
     - Appeler `choose_branches(node)` qui intègre désormais `scarcity_penalty` de façon calibrée :
       ```rust
       let scarcity = scarcity_penalty(self.compiled, &self.prop.state, node);
       let raw_scarcity_cost = scarcity * (0.25 * obj_scale);
       let scarcity_cost = if demand > 0.0 {
           raw_scarcity_cost.min(0.5 * demand_bonus)
       } else {
           raw_scarcity_cost.min(0.40 * obj_scale)
       };
       let score_hi = obj_hi - demand_bonus + scarcity_cost + self.rng.next_f64_unit() * noise_amp;
       ```
     - *Garantie de calibration* : en fallback `wdeg`, `scarcity_cost` ne peut jamais écraser ni `demand_bonus` ni un gain objectif fort (`weighted_knapsack` préservé), tout en orientant les choix libres vers les ressources les moins rares.

#### Invariants de sûreté & cas limites
- **Complétude exacte 100 % préservée** : dans les deux passes (Demand-Constraint MRV et fallback `wdeg`), la paire `(first_branch, alt_branch)` partitionne exactement `[lb, ub]` et `alt_branch` est poussée sur `choice_stack`. Aucune affectation valide n'est jamais élaguée.
- **Contraintes de demande à termes mixtes ou conditions fausses** : exclues de `epoch_demand_constraints` ou sautées si `cond_lo != 1`.
- **Variables `Int` (`ub - lb > 1`)** : gérées nativement par bissection `[mid + 1, ub]` / `[lb, mid]`.
- **Variables libres en mode `BoolDot` (listes de groupes libres)** : les demandes clôturantes portant sur `StudentAtInterrogation` résolvent leurs candidats de base de `epoch` à 1 saut via `extra_pairs` (paires vivantes où le partenaire n'est pas fixé à `0`), dédupliquées via `bfs_seen_gen`.

#### Tests unitaires & validation de l'étape 4b.2
- `epoch_demand_constraints_indexes_pure_negative_closing_constraints_only` (`compile.rs`) : vérifier que les contraintes `>=` / `==` (côté négatif) sont indexées sur `constraint_max_epoch`, et que les contraintes `<=` ou mixtes n'y figurent pas.
- `scarcity_penalty_prefers_higher_remaining_global_quota_and_less_contended_slot` (`objective.rs`) : vérifier l'ordre exact sur un quota annuel (`rem = 1` vs `rem = 4`) et sur deux mutex locaux de contention différente (`10` vs `2` variables).
- `demand_mrv_picks_tightest_slack_constraint_first` (`tests.rs`) : modèle à deux demandes (`slack = 1` vs `slack = 6`), vérifier que la première décision tombe dans la contrainte de `slack = 1` et choisit le candidat de plus faible `scarcity_penalty`.
- `demand_mrv_fallback_handles_upper_bound_only_models` (`tests.rs`) : vérifier `weighted_knapsack_optimizes_objective`, `deep_25_layer_is_last_teacher_seen_chain_avoids_consecutive_repeats`, et `free_group_bool_dot_periodicity_solved_via_demand_pressure`.
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-constraints-colloscopes --test ir_solver_real
  cargo clippy -p collomatique-ir-solver --no-deps --all-targets
  ```

---

### Étape 4b.3 — Coupes agrégées automatiques de capacité au presolve (*Surrogate Capacity Cuts*)

#### Objectifs
1. Ajouter au presolve de `CompiledProblem::compile` (`compile.rs`) une passe générique en $O(\text{nnz})$, **mathématiquement prouvée saine**, détectant automatiquement les goulots de capacité inter-époques $(e_a, e_b)$ entre demandes unitaires booléennes et capacités unitaires booléennes disjointes.
2. Émettre les coupes agrégées impliquées (borne inférieure sur $e_a$, borne inférieure symétrique sur $e_b$, borne supérieure agrégée sur $e_a$), détecter immédiatement `root_infeasible` lorsque $\sum r_i > \sum c_A + \sum c_B$, et les passer par la déduplication/subsomption existante.
3. Valider la sûreté par un **oracle exhaustif force brute** prouvant qu'aucune affectation faisable n'est jamais exclue.

#### Fichiers modifiés
- `generic/ir-solver/src/compile.rs`

#### Spécification mathématique & algorithmique précise

##### 4b.3.1 Point d'insertion dans `CompiledProblem::compile` (`compile.rs:328`)
Juste après la boucle de canonicalisation/absorption des contraintes (étape 3 de `compile`, lorsque `linear_list`, `linear_dedup`, `init_lb`, `init_ub`, `var_epoch` et `root_infeasible` sont déjà établis), et **avant** l'assemblage des arènes CSR (étape 4) :
```rust
let surrogate_cuts_added = if !root_infeasible && epochs.len() >= 2 {
    generate_surrogate_capacity_cuts(
        num_base_vars,
        &var_epoch,
        &init_lb,
        &init_ub,
        &mut linear_dedup,
        &mut linear_list,
        &mut root_infeasible,
    )
} else {
    0
};
```
Stocker `pub surrogate_cuts_added: usize` sur `CompiledProblem` (utile pour les tests unitaires et la télémétrie de debug sans modifier `SolverStats`).

##### 4b.3.2 Définition exacte des contraintes éligibles
Une variable `v` est **booléenne de base** si `v.index() < num_base_vars && init_lb[v.index()] >= 0 && init_ub[v.index()] <= 1` (et **libre** si `init_lb == 0 && init_ub == 1`).

1. **Capacité unitaire d'époque `e`** (`UnitCap { epoch, vars: Vec<PropNodeId>, cap: i128 }`) :
   Extraite d'une contrainte inconditionnelle `(terms, rhs)` de `linear_list` si :
   - Tous les termes `(v, coeff)` ont `coeff == 1` et `v` est booléenne de base ;
   - Toutes les variables **libres** de `terms` appartiennent à la même époque `e` (`var_epoch[v] == e`) ;
   - En soustrayant de façon sûre les variables déjà fixées à `1` (`let Some(cap) = rhs.checked_sub(fixed_ones) else { continue; };`) :
     - si `cap < 0` → `root_infeasible = true` immédiatement ;
     - on retient la contrainte dès que `0 <= cap < (free_vars.len() as i128)` (y compris `cap == 0`, parfaitement sain et maximalement serré dans $\sum c_j$, tandis que `cap >= free_vars.len()` est redondant).

2. **Demande unitaire bi-époques `(e_a, e_b)` avec `e_a < e_b`** (`BiEpochDemand { e_a, e_b, vars_a: Vec<PropNodeId>, vars_b: Vec<PropNodeId>, req: i128 }`) :
   Extraite d'une contrainte inconditionnelle `(terms, rhs)` de `linear_list` si :
   - Tous les termes `(v, coeff)` ont `coeff == -1` et `v` est booléenne de base ;
   - En soustrayant de façon sûre les variables déjà fixées à `1` (`let Some(req) = rhs.checked_neg().and_then(|r| r.checked_sub(fixed_ones)) else { continue; };`), la demande résiduelle vérifie `req >= 1` ;
   - Ses variables libres se répartissent dans **exactement deux époques distinctes** `e_a < e_b` (`!vars_a.is_empty() && !vars_b.is_empty()`).

##### 4b.3.3 Algorithme de regroupement, disjonction stricte et composantes connexes ($O(\text{nnz})$)
Constantes anti-explosion :
```rust
const MAX_SURROGATE_TERMS: usize = 512;
const MAX_SURROGATE_CUTS: usize = 4096;
```
Pour chaque paire d'époques `(e_a, e_b)` dans un `BTreeMap<(usize, usize), Vec<usize>>` (ordre 100 % déterministe) contenant au moins 2 demandes :

1. **Helper `select_disjoint_cover(target_vars, epoch_caps, var_stamp)`** :
   Étant donné un ensemble de variables booléennes cibles `T` dans une époque `e` et la liste des capacités unitaires `epoch_caps` de cette époque :
   - Pour chaque capacité `C_j = (S_j, c_j)` de `epoch_caps`, compter `overlap_j = |S_j ∩ T|`. Ignorer si `overlap_j == 0`.
   - Trier les capacités candidates via `sort_by` avec une **comparaison entière exacte et 100 % déterministe** (sans `f64`, donc `Ord` total et sans NaN) par produit en croix en `u128` :
     ```rust
     candidates.sort_by(|a, b| {
         let lhs = (a.cap as u128).saturating_mul(b.overlap as u128);
         let rhs = (b.cap as u128).saturating_mul(a.overlap as u128);
         lhs.cmp(&rhs)
             .then_with(|| b.overlap.cmp(&a.overlap))
             .then_with(|| a.cap_idx.cmp(&b.cap_idx))
     });
     ```
     *(Sélectionne automatiquement les capacités les plus serrées par variable couverte — ex. capacités de créneaux `1/11` ou `0/k` avant les mutexes transverses `1/2` — sans aucune connaissance métier.)*
   - Parcourir dans cet ordre et accepter `C_j` si et seulement si **aucune** variable `v ∈ S_j` (dans tout `S_j`, pas seulement `S_j ∩ T` !) n'est déjà possédée par une capacité acceptée.
   - Marquer chaque `v ∈ S_j` avec `owner_cap[v] = Some(local_cap_id)`.
   - *Invariant garanti par construction* : les supports $S_j$ des capacités acceptées sont **strictement deux à deux disjoints**.

2. **Couverture des parties $B_i$ dans $e_b$ & extraction d'un sous-ensemble disjoint de demandes** :
   - Appeler `select_disjoint_cover(∪ B_i, caps[e_b])` $\implies$ ensemble disjoint $\mathcal{C}_B$.
   - Garder uniquement les demandes $D_i$ dont **100 %** des variables de $B_i$ sont couvertes par $\mathcal{C}_B$ (`vars_b.iter().all(|v| owner_cap[v].is_some())`).
   - Parcourir ces demandes dans leur ordre déterministe et n'accepter $D_i$ que si aucune variable de $A_i$ ni de $B_i$ n'est déjà marquée utilisée par une demande acceptée (`var_used_dem`).
   - *Invariant garanti par construction* : parmi les demandes acceptées $\mathcal{D}$, les $A_i$ sont deux à deux disjoints **et** les $B_i$ sont deux à deux disjoints.

3. **Partition en composantes connexes du graphe biparti $(\mathcal{D}, \mathcal{C}_B)$** :
   - Utiliser un Union-Find (DSU) léger sur les indices des demandes acceptées : deux demandes $D_i, D_{i'}$ sont reliées si elles touchent la même capacité $C_j \in \mathcal{C}_B$.
   - Regrouper par racine DSU (en ordre déterministe). Cette décomposition isole proprement les sous-problèmes indépendants (ex. différentes matières partageant les mêmes semaines) et produit des coupes **courtes et maximales**.

4. **Émission des coupes par composante connexe $(\mathcal{D}_k, \mathcal{C}_{B,k})$ avec $|\mathcal{D}_k| \ge 2$** :
   - Calculer en `i128` sécurisé (`checked_add`) :
     - $R = \sum_{D_i \in \mathcal{D}_k} r_i$,
     - $C_B = \sum_{C_j \in \mathcal{C}_{B,k}} c_j$ (où $\mathcal{C}_{B,k}$ ne comprend **que** les capacités de $\mathcal{C}_B$ effectivement touchées par $\bigcup_{i \in \mathcal{D}_k} B_i$).
     - Si overflow `i128` → sauter la composante.
   - Construire $U_A = \bigcup_{i \in \mathcal{D}_k} A_i$ et $U_B = \bigcup_{i \in \mathcal{D}_k} B_i$ (triés par `PropNodeId`).
   - **Preuve de validité vérifiée en `debug_assert!`** : `u_a.len() >= 2 && u_b.len() >= 2` (garanti par $|\mathcal{D}_k| \ge 2$, $A_i, B_i$ non vides et disjoints), $|U_A| == \sum |A_i|$, $|U_B| == \sum |B_i|$, et chaque $v \in U_B$ appartient à une unique capacité de $\mathcal{C}_{B,k}$.
   - **Coupe 1 — Borne inférieure sur $e_a$** : si `R > C_B` :
     - `need_a = R - C_B` ($\ge 1$).
     - Si `(U_A.len() as i128) < need_a` $\implies$ `root_infeasible = true` (car chaque $v \in U_A$ vaut au plus $1$).
     - Sinon, si `U_A.len() <= MAX_SURROGATE_TERMS && emitted < MAX_SURROGATE_CUTS` :
       insérer $\sum_{v \in U_A} (-1) \cdot v \le -\text{need\_a}$ dans `linear_dedup` / `linear_list` (dédupliquée/subsumée automatiquement !).
   - **Analyse symétrique sur $e_a$** :
     - Appeler `select_disjoint_cover(U_A, caps[e_a])` $\implies$ $\mathcal{C}_{A,k}$.
     - Si **100 %** des variables de $U_A$ sont couvertes par $\mathcal{C}_{A,k}$, calculer $C_A = \sum_{C' \in \mathcal{C}_{A,k}} c'$ (via `checked_add`).
     - **Détection `root_infeasible` immédiate** : si `C_A.checked_add(C_B).is_some_and(|cap_tot| R > cap_tot)` $\implies$ `root_infeasible = true` !
     - **Coupe 2 — Borne inférieure symétrique sur $e_b$** : si `R > C_A` :
       - `need_b = R - C_A` ($\ge 1$).
       - Si `(U_B.len() as i128) < need_b` $\implies$ `root_infeasible = true`.
       - Sinon, si `U_B.len() <= MAX_SURROGATE_TERMS && emitted < MAX_SURROGATE_CUTS` :
         insérer $\sum_{v \in U_B} (-1) \cdot v \le -\text{need\_b}$ dans `linear_dedup` / `linear_list`.
     - **Coupe 3 — Borne supérieure agrégée sur $e_a$** : si `C_{A,k}.len() >= 2 && C_A < (U_A.len() as i128) && U_A.len() <= MAX_SURROGATE_TERMS && emitted < MAX_SURROGATE_CUTS` :
       - Insérer $\sum_{v \in U_A} (+1) \cdot v \le C_A$ dans `linear_dedup` / `linear_list` (fournit une vue agrégée directe pour `scarcity_penalty` et la propagation globale sur la composante).

##### 4b.3.4 Preuve de sûreté (Soundness)
Pour toute affectation faisable $x$ satisfaisant le modèle original :
1. Toutes les variables de $U_A$ et $U_B$ vérifient $x_v \in \{0, 1\}$, en particulier $x_v \ge 0$.
2. Les $A_i$ et $B_i$ ($i \in \mathcal{D}_k$) étant deux à deux disjoints et chaque $D_i$ étant satisfaite :
   $$\sum_{v \in U_A} x_v + \sum_{v \in U_B} x_v = \sum_{i \in \mathcal{D}_k} \left(\sum_{v \in A_i} x_v + \sum_{v \in B_i} x_v\right) \ge \sum_{i \in \mathcal{D}_k} r_i = R.$$
3. Les supports $S_j$ ($j \in \mathcal{C}_{B,k}$) étant deux à deux disjoints, couvrant $U_B \subseteq \bigcup S_j$, et $x_v \ge 0$ :
   $$\sum_{v \in U_B} x_v \le \sum_{v \in \bigcup S_j} x_v = \sum_{j \in \mathcal{C}_{B,k}} \sum_{v \in S_j} x_v \le \sum_{j \in \mathcal{C}_{B,k}} c_j = C_B.$$
4. Par différence : $\sum_{v \in U_A} x_v \ge R - C_B$. (Idem symétriquement pour $\sum_{v \in U_B} x_v \ge R - C_A$, $\sum_{v \in U_A} x_v \le C_A$, et la contradiction si $R > C_A + C_B$.)
5. **Aucune solution faisable n'est donc jamais éliminée.** De plus, les demandes intra-époque (ex. `build_multi_epoch_pigeonhole`) ne sont pas modifiées, préservant intégralement les tests unitaires existants de recherche/annulation/throttling.

#### Tests unitaires & validation de l'étape 4b.3
- `surrogate_cuts_11_groups_6_slots_emits_exact_floor_and_cap_cuts` : vérifier l'émission exacte de $\sum_{w_0} x \ge 5$, $\sum_{w_1} x \ge 5$ et $\sum_{w_0} x \le 6$ sur 11 groupes × 6 créneaux × 2 semaines.
- `surrogate_cuts_detects_root_infeasible_pigeonhole` : 13 groupes × 6 créneaux × 2 semaines $\implies$ `compiled.root_infeasible == true` sans explorer 1 seul nœud.
- `surrogate_cuts_separates_independent_components` : 2 groupes de demandes disjoints (2 « matières ») sur les mêmes 2 époques $\implies$ 2 coupes indépendantes serrées et non une coupe fusionnée.
- `surrogate_cuts_ignores_overlapping_capacities_safely` : capacités se chevauchant partiellement ; vérifier que seules des capacités strictement disjointes sont agrégées.
- `surrogate_cuts_brute_force_soundness_oracle` : sur 40 instances aléatoires déterministes à $n \in [8, 13]$ variables booléennes sur 2 époques (mélangeant demandes `>= r_i`, `== r_i`, capacités disjointes et chevauchantes, variables fixées au presolve, et `Implies`), énumérer les $2^n$ affectations via `CompiledEvaluator::is_feasible` et vérifier que **100 % des solutions faisables satisfont toutes les coupes générées** et que `root_infeasible` n'est jamais faux positif.
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-constraints-colloscopes --test ir_solver_real
  cargo clippy -p collomatique-ir-solver --no-deps --all-targets
  ```

---

### Étape 4b.4 — Backjumping guidé par le conflit (*Conflict-Directed Backjumping* inter-époques & suivi causal léger)

#### Objectifs
1. Enrichir `BoundTrail` (`trail.rs`) d'un suivi léger des niveaux et sources de resserrement (`lb_level`, `ub_level`, `lb_reason`, `ub_reason`, `level_epoch`) **sans augmenter la taille mémoire d'une entrée de trail** et avec un coût nul sur la propagation.
2. Implémenter dans `search.rs` une **analyse causale bornée** remontant les `reason` depuis `ConflictSource` jusqu'aux décisions impliquées (réutilisant le tampon BFS existant, zéro allocation).
3. Utiliser ce diagnostic pour :
   - cibler chirurgicalement l'époque coupable `target_e` lors des rollbacks inter-époques (au lieu d'un recul aveugle en puissance de 2),
   - cibler `phase_flip` sur les variables réellement impliquées dans `target_e`,
   - enrichir `VisualSnapshot::conflict_vars` avec les variables de décision responsables du conflit.

#### Analyse d'exactitude (pourquoi cette architecture plutôt qu'un CBJ exact par bitsets ?)
- Dans un propagateur d'intervalles couvrant **3 `ConstraintExpr` et 8 `ExtraDef`** (`BoolAnd`, `BoolOr`, `BoolDot`, `Reify`, `IntMin`, `IntMax`, `MaxZero`, `Abs`), un CBJ *exact* (autorisé à retourner `SolveStatus::Infeasible` après un saut non-chronologique) exige de propager l'union bitset de **tous** les niveaux de décision antécédents à chaque borne de chaque règle — y compris les resserrements antérieurs d'une même variable `Int` et les supports éliminés d'`IntMin`/`IntMax`/`BoolDot`.
  - Coût : ×5 à ×10 de mémoire trail, overhead CPU à chaque `apply_lb`/`apply_ub`, et risque élevé de bug silencieux d'exactitude si un seul antécédent manque dans une règle d'extra.
- À l'inverse, l'architecture **suivi causal léger (`level` + `reason`) + CBJ heuristique inter-époques avec garde stricte `search_incomplete = true`** :
  - **Ne rajoute aucune allocation et garde `BoundChange` à 24 octets** ;
  - **Ne touche aucune règle logique des 8 `ExtraDef`** (seule la signature interne de `apply_lb`/`apply_ub` reçoit `src: ConflictSource`, déjà présent dans `tighten_lb_i128` et `tighten_ub_i128` !) ;
  - **Est 100 % prouvée saine pour l'exactitude** :
    - tant que le solveur fait du backtracking chronologique pur (local ou `rollback_depth == 1` sur le sommet de `choice_stack` sans budget coupé), `search_incomplete` reste `false` (exactitude préservée sur tous les petits problèmes et tests `Infeasible` / `Exhausted`) ;
    - dès que le CBJ saute au-delà d'un `ChoiceFrame` non épuisé (ou qu'un budget local est dépassé), `self.search_incomplete = true` est **inconditionnellement posé**, interdisant tout faux `Infeasible` ou `Exhausted` !

#### Fichiers modifiés
- `generic/ir-solver/src/trail.rs`
- `generic/ir-solver/src/propagator.rs`
- `generic/ir-solver/src/search.rs`

#### Spécification technique précise

##### 4b.4.1 `BoundTrail` étendu avec provenance légère (`trail.rs`, `propagator.rs`)
Déplacer `ConflictSource` dans `trail.rs` (ou `compile.rs`, puis réexporter `pub use crate::trail::ConflictSource;` dans `propagator.rs` pour zéro rupture d'API interne).

Pour garantir une taille **strictement égale à 24 octets** (identique à l'existant, zéro padding caché), `BoundSide` est encodé dans le bit 31 de `old_level_and_side: u32` (supportant jusqu'à $2^{31} - 1$ niveaux de décision) :
```rust
const BOUND_SIDE_UB_BIT: u32 = 1u32 << 31;
const BOUND_LEVEL_MASK: u32 = !BOUND_SIDE_UB_BIT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundSide {
    Lb,
    Ub,
}

/// Single reversible bound modification recorded on [`BoundTrail`].
/// Restores only the modified side (`lb` or `ub`) plus its causal level and reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundChange {
    pub old_val: i64,
    pub old_reason: ConflictSource,
    pub node: PropNodeId,
    /// Low 31 bits: previous decision level (`0..=2^31 - 1`); bit 31: `0 = Lb`, `1 = Ub`.
    pub old_level_and_side: u32,
}

const _: () = assert!(std::mem::size_of::<BoundChange>() == 24);
```
Champs ajoutés à `BoundTrail` :
```rust
pub lb_level: Vec<u32>,
pub ub_level: Vec<u32>,
pub lb_reason: Vec<ConflictSource>,
pub ub_reason: Vec<ConflictSource>,
/// Epoch index that opened decision level `lvl` (indexed by `lvl - 1`).
pub level_epoch: Vec<usize>,
```
Modifications de signatures internes (toutes dans `generic/ir-solver`, aucun type public cassé) :
- `BoundTrail::push_level_for_epoch(&mut self, epoch_idx: usize) -> usize` et `Propagator::push_level_for_epoch(&mut self, epoch_idx: usize) -> usize` : poussent `self.trail.len()` dans `level_marks` et `epoch_idx` dans `level_epoch` (avec `debug_assert!((self.level_marks.len() as u32) <= BOUND_LEVEL_MASK)`).
- **Garde anti-oubli obligatoire** :
  - Mettre à jour **les deux** points d'ouverture de niveau de décision dans `search.rs` :
    1. `search.rs:261` (exécution d'une `pending_alt` issue d'un `ChoiceFrame` dépilé) → `self.prop.push_level_for_epoch(self.current_epoch);`
    2. `search.rs:390` (exécution de `first_branch`) → `self.prop.push_level_for_epoch(self.current_epoch);`
  - Mettre les anciens helpers sans paramètre `BoundTrail::push_level(&mut self)` et `Propagator::push_level(&mut self)` derrière `#[cfg(test)]` afin qu'aucun appel en code de production ne puisse jamais étiqueter accidentellement un niveau avec `epoch_idx = 0` !
- `BoundTrail::apply_lb(&mut self, compiled: &CompiledProblem, node: PropNodeId, new_lb: i64, reason: ConflictSource)` :
  - Si `!self.level_marks.is_empty()` : pousser `BoundChange::new_lb(node, old_lb, self.lb_level[idx], self.lb_reason[idx])`.
  - Mettre à jour `self.lb[idx] = new_lb`, `self.lb_level[idx] = cur_lvl`, `self.lb_reason[idx] = reason`, et les activités (`min_act`/`max_act`/`lb_act`).
- Symétrique pour `BoundTrail::apply_ub(..., reason: ConflictSource)` avec `BoundChange::new_ub(...)`.
- Dans `BoundTrail::undo_to_level_with` :
  - Tronquer `self.level_marks.truncate(target_level)` ET `self.level_epoch.truncate(target_level)`.
  - À chaque `pop()` : décoder `(side, old_level)` depuis `old_level_and_side`, restaurer uniquement le côté `BoundSide::Lb` ou `BoundSide::Ub` (avec son `old_level` et son `old_reason`) et mettre à jour uniquement la dérivée `dlb` ou `dub` dans `min_act`/`max_act`/`lb_act` (1 branche au lieu de 2 — gain de vitesse net au `undo` !).
  - *Invariant de réversibilité* : après `undo_to_level(target_level)`, `lb`, `ub`, `min_act`, `max_act`, `lb_act`, `lb_level`, `ub_level`, `lb_reason`, `ub_reason` et `level_epoch` sont **bit-à-bit identiques** à l'état au niveau `target_level`.
- Dans `Propagator::tighten_lb_i128` / `tighten_ub_i128` (`propagator.rs:179, 203`) : passer simplement `src` à `self.state.apply_lb(compiled, node, new_lb_i64, src)` et `self.state.apply_ub(compiled, node, new_ub_i64, src)`.

##### 4b.4.2 Analyse causale bornée sur conflit (`search.rs`)
Ajouter à `SearchEngine` (tous préalloués dans `SearchEngine::new`, zéro allocation en boucle chaude) :
```rust
const MAX_CONFLICT_ANALYSIS_STEPS: usize = 128;

// Dans SearchEngine :
c_seen_gen: Vec<u32>,               // taille num_constraints
e_seen_gen: Vec<u32>,               // taille num_prop_extras
analysis_gen: u32,
analysis_c_queue: VecDeque<ConstraintIdx>,
analysis_e_queue: VecDeque<PropExtraIdx>,
epoch_culprit_hits: Vec<u32>,       // taille num_epochs (réinitialisé à chaque changement d'époque)
epoch_culprit_vars: Vec<BaseVarId>, // dédupliqué, cap MAX_CONFLICT_VARS
epoch_cbj_tries: Vec<u32>,          // taille num_epochs (compteur de sauts CBJ depuis chaque époque)
culprits_scratch: Vec<usize>,       // capacité num_epochs (buffer réutilisé sans allocation)
```
**Invariant de propreté des compteurs causaux** : exécuter le helper `clear_epoch_culprits(&mut self)` (`self.epoch_culprit_hits.fill(0); self.epoch_culprit_vars.clear();`) sur **chaque** changement d'époque :
1. entrée dans une époque (`entering_epoch == true`),
2. retour arrière chronologique inter-époques (`Case 1`, retour vers `frame.epoch_idx`),
3. saut non-chronologique CBJ (`Case 2`, saut vers `target_e`),
4. `global_restart`.
Ainsi, aucun hit résiduel d'une époque précédente ne peut jamais contaminer le diagnostic CBJ d'une autre époque.

Méthode `analyze_conflict_causality(&mut self, conflict: ConflictSource) -> Option<usize>` (retourne la plus récente époque strictement antérieure `< current_epoch` identifiée pour ce conflit) :
1. Incrémenter `analysis_gen` (wraparound-safe), vider `analysis_c_queue` et `analysis_e_queue`.
2. Initialiser `let mut latest_earlier_epoch: Option<usize> = None;`.
3. Enfiler la source initiale `conflict` **en la marquant immédiatement dans `c_seen_gen` / `e_seen_gen`** (évite qu'un extra `e` dont la sortie `z` a `reason == ConflictSource::Extra(e)` ne puisse se ré-enfiler lui-même !) :
   - `Constraint(c)` → `c_seen_gen[c.index()] = gen; analysis_c_queue.push_back(c);`
   - `Extra(e)` → `e_seen_gen[e.index()] = gen; analysis_e_queue.push_back(e);`
   - `Decision(node)` → inspecter `lb_level`/`ub_level` de `node`.
4. Helper `inspect_bound_cause(node, side)` :
   - Lire `lvl = if side == Lb { state.lb_level[idx] } else { state.ub_level[idx] }`.
   - Si `lvl == 0` (racine) → ignorer.
   - Lire `reason = if side == Lb { state.lb_reason[idx] } else { state.ub_reason[idx] }`.
   - Selon `reason` :
     - `ConflictSource::Decision(_)` :
       - `ep = state.level_epoch[(lvl - 1) as usize]`.
       - Si `ep < self.current_epoch` :
         - `self.epoch_culprit_hits[ep] = self.epoch_culprit_hits[ep].saturating_add(1);`
         - `latest_earlier_epoch = Some(latest_earlier_epoch.map_or(ep, |prev| prev.max(ep)));`
         - Si `node.index() < num_base_vars && self.epoch_culprit_vars.len() < MAX_CONFLICT_VARS` :
           ```rust
           let base_id = self.compiled.base_ids[node.index()];
           if !self.epoch_culprit_vars.contains(&base_id) {
               self.epoch_culprit_vars.push(base_id);
           }
           ```
     - `ConflictSource::Constraint(c2)` → si `c_seen_gen[c2.index()] != gen`, marquer et pousser dans `analysis_c_queue`.
     - `ConflictSource::Extra(e2)` → si `e_seen_gen[e2.index()] != gen`, marquer et pousser dans `analysis_e_queue`.
     - `ConflictSource::RootInfeasible` → ignorer.
5. Boucle bornée à `MAX_CONFLICT_ANALYSIS_STEPS` (128) :
   - Pour chaque `c` dépilée de `analysis_c_queue` :
     - Si `cc.cond = Some(cond)` : inspecter le côté qui rend `cond` vrai (`Lb` si `!cond.negated`, `Ub` si `cond.negated`).
     - Pour chaque `(node, coeff)` de `compiled.constraint_terms(c)` :
       - si `coeff > 0` → `inspect_bound_cause(node, BoundSide::Lb)` (seul un `lb` relevé augmente `min_act`) ;
       - si `coeff < 0` → `inspect_bound_cause(node, BoundSide::Ub)` (seul un `ub` abaissé augmente `min_act`).
   - Pour chaque `e` dépilée de `analysis_e_queue` :
     - Inspecter `z = compiled.extra_node(e)` (les deux côtés `Lb` et `Ub` si `level > 0`) et les opérandes de `extra_defs[e]` dont le niveau `lb_level > 0` ou `ub_level > 0`.
6. **Fusion avec `last_conflict_vars` pour `VisualSnapshot::conflict_vars`** :
   Après `self.capture_conflict_vars(conflict)` et `self.analyze_conflict_causality(conflict)`, compléter `self.last_conflict_vars` avec les variables de décision causales de `self.epoch_culprit_vars` non déjà présentes (`!self.last_conflict_vars.contains(&v)`), jusqu'au plafond `MAX_CONFLICT_VARS` (32). La miniature GTK4 affiche ainsi à la fois la contrainte en conflit et ses causes amont.

*Propriété de vitesse* : au plus 128 dépilages par conflit (quelques microsecondes), zéro allocation tas, et aucune surcharge durant la propagation réussie !

##### 4b.4.3 Rollback inter-époques guidé par le conflit (`handle_conflict` dans `search.rs`)
À l'entrée de la branche succès d'une époque (`select_branch == None`), réinitialiser `self.epoch_cbj_tries[self.current_epoch] = 0;` en même temps que `self.consecutive_epoch_failures[self.current_epoch] = 0;` (et `self.epoch_cbj_tries.fill(0);` dans `global_restart`).

Lorsqu'une époque `current_epoch > 0` échoue (`handle_conflict`, étape 3) :
- Calculer `most_recent_culprit: Option<usize>` = plus grand `e < self.current_epoch` tel que `self.epoch_culprit_hits[e] > 0`.
- **Partition exhaustive en deux cas disjoints** :
  1. **Cas 1 — Backtrack chronologique (`choice_stack.pop()`)** :
     ```rust
     let use_chronological = fails == 1
         && (self.epoch_bt < self.config.epoch_backtrack_budget
             || most_recent_culprit.is_none_or(|c| c >= self.current_epoch - 1));
     ```
     - Exécute exactement le pop chronologique d'un seul `ChoiceFrame` sur `choice_stack` (sans poser `search_incomplete` !).
     - **Propriétés** :
       - Préserve **100 % l'exactitude** dès que `!self.search_incomplete` (y compris à travers des époques intermédiaires à 0 décision) ;
       - Conserve un backtrack chronologique bon marché sur 1 frame après un restart lorsque `fails == 1` et que le budget local n'a pas été dépassé ;
       - Déclenche au contraire un saut CBJ immédiat dès `fails == 1` lorsque `self.epoch_bt >= self.config.epoch_backtrack_budget` (auquel cas `self.search_incomplete` est déjà `true` !) **et** que `most_recent_culprit < Some(self.current_epoch - 1)` — sautant directement par-dessus les époques intermédiaires innocentes !
     - Nettoie `self.clear_epoch_culprits()` avant de reprendre sur `frame.epoch_idx`.
     - Si `choice_stack` est vide : terminaison identique à aujourd'hui (`Exhausted` / `Infeasible` si `!self.search_incomplete`, sinon `Stopped` / `global_restart`).
  2. **Cas 2 — Rollback non-chronologique CBJ / effacement multi-époques** (tous les autres cas : `fails >= 2`, OU `fails == 1 && self.epoch_bt >= budget && most_recent_culprit < Some(current_epoch - 1)`) :
     - **Garde de sûreté absolue** : poser inconditionnellement `self.search_incomplete = true;`.
     - Lire le rang d'essai CBJ pour cette époque :
       ```rust
       let rank = self.epoch_cbj_tries[self.current_epoch] as usize;
       self.epoch_cbj_tries[self.current_epoch] =
           self.epoch_cbj_tries[self.current_epoch].saturating_add(1);
       ```
     - Remplir `self.culprits_scratch` (zéro allocation) avec les époques `e` de `(0..self.current_epoch).rev()` vérifiant `self.epoch_culprit_hits[e] > 0` (triées décroissantes) :
       ```rust
       let target_e = if rank < self.culprits_scratch.len() {
           // rank == 0 : époque coupable la plus récente ; rank == 1 : deuxième plus récente, etc.
           self.culprits_scratch[rank]
       } else if let Some(&oldest_culprit) = self.culprits_scratch.last() {
           // Escalade arrière depuis la plus ancienne époque coupable identifiée
           let step = 1usize << (rank - self.culprits_scratch.len()).min(4);
           oldest_culprit.saturating_sub(step)
       } else {
           // Aucune époque antérieure coupable remontée : escalade exponentielle de secours
           let depth = (1usize << (rank + 1).min(4)).min(self.current_epoch);
           self.current_epoch - depth
       };
       ```
     - Dépiler tous les `ChoiceFrame` de `epoch_idx >= target_e`, annuler le trail jusqu'à `self.prop.state.epoch_start_level(target_e)`.
     - Diversification chirurgicale : `local_noise_boost[target_e]` borné + `phase_flip` sur `last_target_node` et sur les variables de `self.epoch_culprit_vars` appartenant à `target_e`.
     - Appeler `self.clear_epoch_culprits()`, puis `self.current_epoch = target_e; self.epoch_bt = 0; *entering_epoch = true; *pending_alt = None;`.

#### Tests unitaires & validation de l'étape 4b.4
- `bound_trail_undo_restores_levels_and_reasons_bit_exact` (`trail.rs`) : vérifier après tightenings multiples `Lb`/`Ub` sur 3 niveaux + `undo_to_level` que `lb`, `ub`, `min_act`, `max_act`, `lb_act`, `lb_level`, `ub_level`, `lb_reason`, `ub_reason`, `level_epoch` sont bit-à-bit restaurés.
- `cbj_jumps_directly_to_causal_epoch_past_four_unrelated_epochs` (`tests.rs`) : modèle 6 époques :
  - Époque 0 : variable `a ∈ {0, 1}`, objectif `+1000 * a` (essaie `a = 0` en premier).
  - Époques 1..4 : 4 époques indépendantes contenant chacune 6 variables booléennes libres ($2^{24}$ combinaisons !).
  - Époque 5 : piège 3 pigeons dans `2 + a` trous (infaisable tant que `a = 0`, couplé à `a` via `Implies` ou `sum - a <= 0`).
  - Vérifier que le solveur trouve `a = 1` en très peu de rollbacks (`inter_epoch_rollbacks <= 3`, `restarts == 0`) en sautant directement de l'époque 5 à l'époque 0 !
- `cbj_preserves_soundness_never_returns_false_infeasible` (`tests.rs`) : instance UNSAT multi-époques déclenchant CBJ avec petit `epoch_backtrack_budget` → vérifie `SolveStatus::Stopped` (jamais `Infeasible`), tandis qu'un modèle exact sans coupure retourne toujours `Infeasible` / `Exhausted`.
- Commandes :
  ```bash
  cargo test -p collomatique-ir-solver
  cargo test -p collomatique-constraints-colloscopes --test ir_solver_real
  cargo clippy -p collomatique-ir-solver --no-deps --all-targets
  ```

---

### Étape 4b.5 — Banc de tests synthétiques difficiles & validation non-régression

#### Objectifs
1. Ajouter dans `generic/ir-solver/src/tests.rs` une batterie de **3 benchmarks synthétiques abstraits difficiles** (100 % construits en Rust sur `IrBuilder`, zéro fichier externe) reproduisant fidèlement les pathologies structurelles visées par les étapes 4b.1–4b.4.
2. Ajouter dans `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` un **scénario synthétique couplé** construit via l'API `AppState`/`Op` + vérifier la non-régression complète sur `examples/hogwarts.collomatique`, `tests/fixtures/*`, et `synthetic_48s_5subj_16g_30w_hard_all_windows`.

#### Fichiers modifiés
- `generic/ir-solver/src/tests.rs`
- `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs`

#### Spécification des 4 benchmarks synthétiques & critères d'acceptation

##### 4b.5.1 Dans `generic/ir-solver/src/tests.rs` (purs `IrBuilder`, zéro domaine)
1. **`hard_tight_block_capacity_11g_4s_6slots_12w`** (stresse **4b.3 Surrogate Cuts** + **4b.2 Demand MRV / LCV**) :
   - 11 groupes, 4 matières, 6 créneaux par matière et par semaine, 12 semaines (= 6 blocs de 2 semaines).
   - Contraintes dures :
     - `ExactlyPeriodic(2)` par `(g, s, bloc)` : $\sum_{w \in \text{bloc}} \sum_{t=0}^5 x_{g, s, t, w} = 1$ ;
     - Capacité stricte de créneau : $\sum_{g=0}^{10} x_{g, s, t, w} \le 1$ (donc 11 demandes pour 12 places sur 2 semaines : **$\sum_{w_{\text{pair}}} \ge 5$** requis sur chaque matière !) ;
     - Chevauchement horaire inter-matières : pour chaque $(g, w, t)$, $x_{g, s, t, w} + x_{g, (s+1)\%4, t, w} \le 1$ ;
     - Limite journalière : créneaux répartis sur 4 jours, au plus 1 passage par `(g, jour, w)` ;
     - `AvoidTwiceInARow` dur sur blocs consécutifs par `(g, s, t)`.
   - Objectif : `+100` sur chaque variable (biaisant naïvement vers `0`), + `+15` sur les créneaux `0..3` (créant un biais de symétrie).
   - **Assertions** :
     - `CompiledProblem::compile` émet des coupes agrégées (`surrogate_cuts_added >= 24`) ;
     - `HeuristicSolver::solve` trouve une solution faisable vérifiée par `verify_solution_exact` avec `stop_on_first_solution: true` et `time_limit_ms: Some(5_000)`.

2. **`hard_daily_bottleneck_and_annual_teacher_quotas_20w`** (stresse **4b.2 LCV `scarcity_penalty`** + **4b.1 `wdeg` aging & bruit borné** + **4b.4 CBJ**) :
   - 10 groupes, 3 matières, 5 professeurs/créneaux par matière, 20 semaines (= 10 blocs de 2 semaines).
   - Contraintes dures :
     - `ExactlyPeriodic(2)` (10 passages par an pour chaque `(g, s)`) ;
     - Capacité de créneau $\le 1$ groupe par `(s, t, w)` ;
     - **Goulot journalier** : affectation déterministe vérifiée faisable `days = [0, 0, 1, 2, 3]` pour les 5 créneaux de chaque matière (2 des 5 créneaux tombent sur le jour goulot `0`, soit 40 % de la charge hebdomadaire = 6 créneaux sur 15 pour 10 groupes, et 1 créneau sur chacun des jours `1, 2, 3`), avec au plus `1` passage par `(groupe, jour, semaine)` (`<= 1`) ;
     - **Quotas annuels durs serrés à l'égalité exacte** (`BalancingYearRotation`-like) : pour chaque `(g, s, t)`, $\sum_{w=0}^{19} x_{g, s, t, w} \le 2$ (10 passages répartis sur 5 professeurs $\implies$ quota strict `2`, marge nulle sur l'année !).
     - `AvoidTwiceInARow` dur entre blocs consécutifs.
   - **Assertions** :
     - Solution faisable vérifiée (`0` violation sur `CompiledEvaluator`) dans `time_limit_ms: Some(5_000)` avec `stop_on_first_solution: true`.

3. **`hard_shifted_midyear_pause_week_parity_shift_15w`** (stresse **4b.3** + **4b.4 CBJ** + **4b.1**) :
   - 12 groupes, 3 matières, 6 créneaux par matière et par semaine, 15 semaines.
   - Semaine 7 désactivée (pause) **uniquement pour la matière 1** :
     - Matières 0 et 2 : blocs `(0,1), (2,3), (4,5), (6,7), (8,9), (10,11), (12,13)` ;
     - Matière 1 : blocs décalés `(0,1), (2,3), (4,5), (6,8), (9,10), (11,12), (13,14)` ;
   - Capacité de créneau $\le 1$ (12 groupes pour 6+6=12 places → **marge exactement 0** sur chaque bloc !), chevauchements horaires inter-matières (`t` de matière `s` chevauche `t` de matière `(s+1)%3`), et `AvoidTwiceInARow` dur.
   - **Assertions** :
     - Solution faisable vérifiée (`0` violation sur `CompiledEvaluator`) dans `time_limit_ms: Some(5_000)`.

##### 4b.5.2 Dans `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs`
1. **Constructeur synthétique couplé `build_tight_coupled_synthetic_class()`** :
   - 33 élèves (11 groupes de 3), 4 matières, 6 créneaux/matière (3 professeurs × 2 créneaux concentrés sur 4 jours), 2 périodes × 10 semaines (20 semaines) avec `WeekPattern` créant une pause mi-année décalée sur une matière, `ExactlyPeriodic(2)`, `BalancingOptions { avoid_twice_in_a_row: Some(hard(())), year_teacher_rotation: true, teacher_rotation: Some(hard(())), .. }`, et incompatibilités de créneaux.
   - Test d'intégration `tight_coupled_synthetic_class_finds_valid_solution` : vérifie `FirstSolutionFound`, `decode_ir_solution` valide, et **0 violation** sur `ConfiguredColloscopeEvaluator` et `ColloscopeEvaluator`.
   - Ajout de ce scénario au benchmark ignoré `bench_hogwarts_and_synthetic_48s_release` pour mesurer en `--release` le temps de 1ère solution, le ratio de presolve, les nœuds/s, les rollbacks, les restarts et la courbe d'objectif anytime (`1st / 1s / 3s`).
2. **Non-régression complète** :
   - Tous les tests existants sur `examples/hogwarts.collomatique` (groupes fixés, période partielle + ancres + cross-period, anytime monotone), `tests/fixtures/*` (fixes, groupes libres avec `BoolDot`, groupes libres non ancrés, infaisable) et `synthetic_48s_5subj_16g_30w_hard_all_windows` doivent passer avec amélioration ou stabilité des métriques.

#### Validation globale finale du Plan 4b
```bash
cargo test -p collomatique-ir-solver
cargo test -p collomatique-ir-solver --features serde
cargo test -p collomatique-constraints-colloscopes --test ir_solver_real -- --nocapture
cargo test --release -p collomatique-constraints-colloscopes --test ir_solver_real -- --ignored --nocapture
cargo clippy --workspace --all-targets
cargo test --workspace
```

---

## 4. Matrice de synthèse des risques & garde-fous

| Risque | Probabilité | Garde-fou intégré au plan |
|---|---|---|
| Faux `Infeasible` ou faux `Exhausted` suite au CBJ ou à un rollback ciblé | Critique si non maîtrisé | Invariant strict `self.search_incomplete = true` dès qu'un `ChoiceFrame` non épuisé est sauté ; `debug_assert!` dans `SearchEngine::finish` ; tests UNSAT dédiés (4b.4). |
| Coupe agrégée invalide (exclusion d'une solution faisable) par chevauchement de capacités ou overflow `i128` | Moyenne | Vérification de disjonction stricte sur $A_i$, $B_i$ et $S_j$ ; arithmétique `checked_add`/`checked_sub` en `i128` ; **oracle exhaustif force brute** sur 40 instances aléatoires (4b.3). |
| Régression sur `weighted_knapsack` ou `deep_25_layer` par `scarcity_penalty` trop agressive | Moyenne | Plafonnement de `scarcity_cost` dans `choose_branches` (`<= 0.5 * demand_bonus` ou `<= 0.40 * obj_scale`), et poids plein `0.80 * obj_scale` uniquement dans Demand-Constraint MRV où `x = 1` est déjà acquis (4b.2). |
| Régression sur les tests existants `build_multi_epoch_pigeonhole` (`max_nodes`, `max_restarts`, `cooperative_cancel`) | Faible | Les coupes agrégées 4b.3 ne ciblent que les demandes **bi-époques** ($e_a < e_b$) avec capacités intra-époque ; `depth_mult` Luby plafonné à `4` (4b.1, 4b.3). |
| Dégradation du débit (nœuds/s) dans la boucle chaude | Moyenne | Zéro allocation tas ajoutée en recherche ; `epoch_demand_constraints` précalculé en CSR ; `BoundChange` reste à 24 octets ; analyse causale CBJ exécutée **uniquement sur conflit** et bornée à 128 pas. |
| Rupture d'API ou de compatibilité `collomatique-gtk4` / WASM | Faible | Aucun changement d'API publique de `HeuristicConfig`, `SolverStats`, `IrSolverEvent`, `HeuristicSolver` ; zéro dépendance ajoutée dans `Cargo.toml`. |

---

## 5. Ouvertures (hors périmètre de ce plan)

Deux pistes complémentaires sont volontairement laissées hors du Plan 4b afin de garder ce chantier ciblé, simple et rapide à livrer :

1. **LNS (*Large Neighborhood Search*) post-incumbent pour l'optimisation *anytime*** :
   Une fois une première solution faisable trouvée, plutôt que de relancer uniquement des redémarrages complets depuis l'époque 0 avec bruit cyclique, une boucle LNS peut geler 70–85 % des époques (ou des composantes connexes) aux valeurs de `best_solution` et ré-explorer les 15–30 % libres (avec une coupe objectif optionnelle ou une recherche locale guidée). Cette extension s'intégrera proprement au-dessus de `SearchEngine` dans un plan ultérieur sans toucher au propagateur ni au presolve.
2. **Apprentissage de clauses 1-UIP / CDCL / LCG (*Lazy Clause Generation*) complet** :
   Un apprentissage complet de clauses sur bornes entières avec littéraux surveillés (*2-watched literals*) et explications minimales pour les 8 `ExtraDef` relève d'un solveur CP-SAT dédié (de type Pumpkin). Dans la feuille de route Collomatique, la preuve d'optimalité / d'infaisabilité globale et la résolution des instances combinatoires extrêmes relèvent du **Plan 5 (backend exact CoinCBC direct sur `IrModel` + warm-start depuis l'incumbent du solveur heuristique)**.
