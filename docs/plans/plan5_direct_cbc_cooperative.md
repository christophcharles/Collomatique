# Plan 5 — Backend CoinCBC Direct en Sous-Processus & Résolution Coopérative Bidirectionnelle

*Date : 28 décembre 2026 — Suite directe de [`docs/plans/plan4d_ir_solver_ils_portfolio.md`](plan4d_ir_solver_ils_portfolio.md) (terminé, commit `c24faf7b`). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md).*

---

## 1. Objectif & Architecture Cible

À l'issue des Plans 4 à 4d, `generic/ir-solver` fournit un solveur heuristique pur Rust (`wasm32`-compatible) qui trouve rapidement une première solution valide, l'améliore en *anytime* via ILS (*ElitePool* + *Large Ruin*) et passe à l'échelle sur plusieurs cœurs via un portefeuille coopératif (`SharedEliteHub`). Il lui manque toutefois deux garanties que seule une méthode exacte apporte :

1. **Preuves exactes** : prouver qu'un modèle est globalement `Optimal` ou `Infeasible`, et fournir une **borne duale** (`best_bound`) permettant de mesurer l'écart d'optimalité (*gap*) en direct.
2. **Coupes globales & relaxation LP** : sortir de bassins locaux où les destructions LNS/ILS peinent à orchestrer une reconfiguration simultanée à grande échelle.

Inversement, CoinCBC seul sur `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`) est souvent lent à trouver son premier incumbent sur les instances serrées, alors qu'un bon *warm-start* (et des injections ultérieures d'incumbents meilleurs) lui permet immédiatement de couper l'arbre, d'appliquer le *reduced-cost fixing* et de faire monter la borne duale beaucoup plus vite.

### Architecture cible : Coopération bidirectionnelle autour de `SharedEliteHub`

```
                          ConfiguredIrModel (source unique de vérité)
                         /                                           \
    CompiledProblem + ObjectiveIndex                      lower_to_ilp_problem_with_desc
     + CompiledEvaluator                                    -> (ProblemDesc, IlpColumnMap)
            │                                                           │
            ▼                                                           ▼
  ┌───────────────────────────┐                            ┌─────────────────────────────┐
  │  N workers `ir-solver`    │                            │  Coordinateur CBC (hôte)    │
  │  (threads Rust natifs,    │◄───── SharedEliteHub ─────►│  + SolverSubprocess (IPC)   │
  │   ILS + Large Ruin)       │   (ElitePool K=8,          │    └─► <exe> --rpc-engine   │
  └───────────────────────────┘    best_revision Atomics,  │         └─► ColloCbcModel   │
                                   best_bound, Condvar,    │             + ColloMailbox  │
                                   ExactProof)             │               Heuristic     │
                                       │                   └─────────────────────────────┘
                                       ▼
                        Flux unique `IrSolverEvent`
                 (Snapshot, Incumbent monotone, Finished)
                                       │
                                       ▼
                     GTK4 `ir_solver::Dialog` + Minimap
```

Quatre principes directeurs structurent le Plan 5 :

1. **CoinCBC s'exécute EXCLUSIVEMENT en sous-processus** via l'infrastructure existante `generic/subprocesses` (`SolverSubprocess`, `EngineExe`) + `generic/rpc` + `generic/rpc-engine`, **jamais** *in-process* dans le processus hôte GTK4 (isolation crash/mémoire, interruption fiable, compatibilité Windows/Unix PTY).
2. **Coopération bidirectionnelle sans redémarrage de CoinCBC** :
   - **Monnaie commune** : `base_values: Vec<i64>` + validation et score exacts via `CompiledEvaluator` (~2 ms sur `examples/hogwarts.collomatique`).
   - **Pool élite partagé (`SharedEliteHub` / `ElitePool`)** : capacité configurable (défaut `8`), conçu de façon générique pour accueillir demain d'autres moteurs (ex. **Pumpkin** CP/LCG) sans modifier le contrat du hub.
   - **CoinCBC → Hub → `ir-solver`** : chaque nouvel incumbent CBC (déjà post-résolu dans l'espace des colonnes d'origine par `ColloEventHandler`) est projeté en $O(N)$ sur `base_values`, validé/scoré par `CompiledEvaluator` et injecté dans `SharedEliteHub`. Les workers LNS/ILS détectent immédiatement `best_revision` et polissent la trouvaille de CBC ; les bornes duales `best_bound` et preuves `Optimal` / `Infeasible` remontent dans le même flux unifié.
   - **`ir-solver` → Hub → CoinCBC (warm-start initial + injection à chaud en cours de résolution)** :
     - **Reconstruction déterministe complète** (`IrModel` `base_values` → `Vec<f64>` complet dans l'ordre exact des colonnes de `Problem::get_desc()` : `IlpVar::Base`, `IlpVar::Extra` via `CompiledEvaluator`, **et** chaque `IlpVar::Helper` émis par `lower_to_ilp_problem`).
     - **Fenêtre d'attente warm-start courte et interruptible** (`cbc_warm_start_wait_ms`, défaut `1 500 ms`) sur `Condvar` : en mode hybride, CoinCBC démarre dès que `ir-solver` trouve son 1er incumbent (souvent < 150 ms) ou à expiration de la fenêtre, afin de bénéficier d'un MIP start fort dès l'espace d'origine (avant prétraitement CBC). En mode *Première solution*, si `ir-solver` réussit avant la fenêtre, CoinCBC n'est même pas lancé ; sinon CoinCBC démarre en renfort/prouveur d'infaisabilité.
     - **Injection à chaud sans redémarrer CBC** : à chaque aller-retour RPC `SolverMsg::Progress` → `ResultMsg`, l'hôte embarque l'éventuel nouvel incumbent global strictement meilleur (`ResultMsg::SolverControlWithIncumbent`) ; côté `rpc-engine` / `collo-cbc`, un `CbcHeuristic` dédié (`ColloMailboxHeuristic`) sondant une boîte aux lettres à coût quasi nul (~1 ns tant que vide) traduit l'incumbent dans l'espace prétraité/redémarré de `model_`, complète les éventuelles variables continues/slacks de prétraitement sur un clone de `continuousSolver()`, vérifie faisabilité et amélioration stricte via `model_->checkSolution(...)`, et retourne `1` (ou `0` sans risque en cas d'impossibilité).
3. **Frontières de crates & préservation totale de `wasm32`** :
   - `generic/ir-solver` reste **100 % pur Rust, compatible `wasm32`, zéro dépendance** envers `collo-cbc`, `ilp`, `rpc` ou `subprocesses`. Son module natif `portfolio.rs` (`#[cfg(not(target_arch = "wasm32"))]`) expose uniquement des primitives synchrones pures (`CooperativeHub`, `run_cooperative_portfolio`).
   - L'orchestrateur natif générique combinant `ir-solver` + `SolverSubprocess` (CoinCBC) vit dans un nouveau crate dédié **`generic/ir-coop`** (`collomatique-ir-coop`), strictement agnostique du domaine (remplaçant proprement à terme `generic/strategies`, réutilisable par GTK4 au Plan 5 et par Python au Plan 6).
4. **Budget de concurrence configurable & prudent par défaut** :
   - Modes explicites : `HybridCooperative` (défaut), `HeuristicOnly`, `CbcOnly`.
   - Politique automatique par défaut visant à **ne pas dépasser environ la moitié des cœurs logiques** : `auto_total = (available_parallelism / 2).clamp(1, 4)` (ex. sur 8 cœurs → budget `4` = `3` workers `ir-solver` + `1` sous-processus CoinCBC ; sur 4 cœurs → budget `2` = `1` worker `ir-solver` + `1` CoinCBC ; en `HeuristicOnly` → tous les slots vont à `ir-solver` ; `1` thread explicitement sélectionnable). *Note : ce barème par défaut est isolé dans une fonction dédiée (`resolve_engine_slots`) afin de pouvoir être ajusté facilement après retours d'usage.*

### Invariants de périmètre

- **Rétrocompatibilité totale jusqu'au Plan 6** : l'ancien moteur (`generic/strategies`, `Conductor`, `lower_to_modeler_model`, `run_solver.rs`, `SubprocessSolveBackend`, `rooms/*`) reste **strictement intact et fonctionnel**.
- **Correction de deux subtilités existantes détectées à l'audit** :
  1. **Constante d'objectif manquante dans `ColloCbcBuiltModel::Progress`** (`generic/ilp/src/solvers/collo_cbc.rs`) : `obj_constant = problem.get_objective().get_function().get_constant()` n'était pas ajoutée à `best_bound` / `best_obj` pendant les callbacks (alors que `FeasibleConfig::eval()` et `CompiledEvaluator::eval_objective` l'incluent), ce qui fausserait l'écart d'optimalité dès qu'un objectif IR contient une constante (ancres `SolveConfig`, littéraux niés).
  2. **Sérialisation redondante & sortie silencieuse dans `rpc-engine` / `SolverSubprocess`** : `rpc-engine` resérialisait tout le vecteur `incumbent_solution` à 10 Hz même sur les ticks sans nouvel incumbent, initialisait `last_best_bound` à `0.0` (faux si résolution optimale en 0 nœud), et `SolverSubprocess` ignorait `WorkerEvent::ProcessExited` / `WorkerEvent::Error` (risque de blocage si le sous-processus plante).
- **Conformité `AGENTS.md`** : aucune nouvelle modale GTK4, aucune nouvelle opération `collomatique-ops`. Les réglages s'ajoutent proprement au popover transactionnel de `ConfigExtension`, et `ir_solver::Dialog` affiche borne duale, écart d'optimalité et preuve `Optimal` de façon minimale (la refonte complète de l'interface viendra après le solveur).

---

## 2. Découpage en 6 étapes atomiques

| Étape | Fichiers principaux | Contenu |
|---|---|---|
| **5.1** | `generic/model-ir/src/{ilp.rs, lib.rs}` | `lower_to_ilp_problem_with_desc` + `IlpColumnMap` (`IlpColSource`, `HelperRecipe`, `base_cols`), reconstruction exacte `reconstruct_ilp_values` (base + extras + tous les `IlpVar::Helper` des 6 variantes) et extraction $O(N)$ `extract_base_values`, tests unitaires exhaustifs (tous `ExtraDef` × toutes `Polarity`) |
| **5.2** | `generic/collo-cbc/{cpp/collo_cbc.h, cpp/collo_cbc.cpp, src/sys.rs, src/lib.rs, tests/live_inject.rs}`, `generic/ilp/src/solvers.rs`, `generic/ilp/src/solvers/{collo_cbc.rs, collo_cbc/tests.rs}` | Correction `obj_constant` + `best_bound` final + statut exact (`Error` préservé) + remapping `ConfigData<V>` → `col_indices` dans `ColloCbcBuiltModel` ; `ExternalIncumbentMailbox` (cache `originalColumns()` avant tout `postProcess`) + `ColloMailboxHeuristic` (`CbcHeuristic`, garde `specialOptions() & 2048`, fixation des entières mappées + complétion LP globale sur clone `continuousSolver()` + garde `model_->checkSolution`), `collo_cbc_inject_incumbent` sans deadlock `CBC_LOCK`, `Model::solve_with_control`, tests C++/Rust d'injection à chaud avec prétraitement actif |
| **5.3** | `generic/rpc/src/{lib.rs, solver_msg.rs}`, `generic/rpc-engine/src/lib.rs`, `generic/subprocesses/src/ilp_solver.rs` | Extension RPC rétrocompatible (`ResultMsg::SolverControlWithIncumbent`, `SolverProgressData::incumbent_is_fresh`), cache incumbent côté hôte (zéro sérialisation redondante à 10 Hz), handle `SolverControl` + `SolverSubprocess::spawn_with_control` (injection & arrêt depuis `progress_callback`), remapping via `solution_to_config_data` + `best_bound` filtré (`|b| < 1e30`) + préservation `SolverStatus::Error` dans `rpc-engine`, garde anti-deadlock sur crash/sortie inattendue du sous-processus, tests unitaires |
| **5.4** | `generic/ir-solver/src/{lns.rs, types.rs, portfolio.rs, search.rs, lib.rs}` | 100 % pur Rust / `wasm32` préservé : `ElitePool` à capacité configurable (défaut `8`), `SolveStatus::Optimal`, `SolverStats::exact_nodes`, exposition publique de `CooperativeHub` (`submit_external_incumbent`, `update_dual_bound`, `report_exact_proof`, `wait_for_first_incumbent` sur `Condvar`, `snapshot_best`, `snapshot_elites`) et `run_cooperative_portfolio`, synchronisation réactive immédiate des workers sur record externe, tests unitaires |
| **5.5** | `generic/ir-coop/{Cargo.toml, src/*, tests/subprocess_coop.rs}`, `Cargo.toml` | Nouveau crate générique `collomatique-ir-coop` : `EngineMode`, `CooperativeConfig`, `resolve_engine_slots` (politique ~moitié des cœurs, extensible), coordinateur CoinCBC sous-processus bidirectionnel (fenêtre warm-start `Condvar`, injection à chaud, validation `CompiledEvaluator`, propagation borne duale + preuves), tests unitaires (backend simulé) + tests d'intégration sous-processus réels (`harness = false` + `EngineExe::Current`) |
| **5.6** | `colloscopes/constraints-colloscopes/{Cargo.toml, src/ir_solve.rs, src/lib.rs, tests/ir_coop_real.rs}`, `colloscopes/gtk4/src/editor/ir_solver/{mod.rs, config_extension.rs, dialog.rs}` | Façade `solve_configured_ir_cooperative_with_events`, sélecteur « Moteur » dans `ConfigExtension` (transactional, `AGENTS.md`), câblage `EngineExe::Current` + affichage borne duale / écart d'optimalité / `Optimal prouvé` dans `ir_solver::Dialog`, benchmarks comparatifs (`HeuristicOnly` vs `CbcOnly` vs `HybridCooperative`) sur `examples/hogwarts.collomatique`, `tests/fixtures/*` et synthétiques, validation complète du workspace |

---

## 3. Détail technique des étapes

### Étape 5.1 — Mapping ILP bidirectionnel & reconstruction exacte des MIP starts (`generic/model-ir`)

**Problème à résoudre** : `Problem::get_desc()` (`generic/ilp/src/problem_desc.rs`) parcourt les variables d'une `HashMap`, donc l'ordre des colonnes de `ProblemDesc` est arbitraire. De plus, `lower_to_ilp_problem` émet trois familles de variables `IlpVar<B, E>` : `Base(B)`, `Extra(E)` et `Helper { owner: E, id: u32 }`. Pour fournir un MIP start 100 % faisable à CoinCBC (au démarrage et à chaud) sans dupliquer la logique de linéarisation — et donc sans risque de divergence future — il faut enregistrer la recette de chaque `Helper` au moment exact où `lower_extra_def` l'alloue.

1. **Recettes de helpers dans `generic/model-ir/src/ilp.rs`** :
   - Définir `HelperRecipe` (interne ou `pub(crate)`, clonable) couvrant **exactement les 6 points d'appel** de `new_helper` dans `lower_extra_def` :
     1. `BoolDotPair(BoolLit, BoolLit)` — `ExtraDef::BoolDot` (`pairs.len() >= 2`, `a != b && a != b.negated()`) : `h = eval_lit(a) & eval_lit(b) ∈ {0, 1}`.
     2. `ReifyEqLeq { expr: LinExprRef, rhs: i64 }` et `ReifyEqGeq { expr: LinExprRef, rhs: i64 }` — `ExtraDef::Reify(Eq)` (`lo < rhs < hi`) : `z_leq = 1` ssi `eval(expr) <= rhs`, `z_geq = 1` ssi `eval(expr) >= rhs`.
     3. `MaxZeroActive(LinExprRef)` — `ExtraDef::MaxZero` non convexe (`lo < 0 < hi`, `polarity != PosOnly`) : `b = 1` ssi `eval(expr) > 0` (`0` si `<= 0`).
     4. `AbsNonNegative(LinExprRef)` — `ExtraDef::Abs` non convexe (`lo < 0 < hi`, `polarity != PosOnly`) : `b = 1` ssi `eval(expr) >= 0` (`0` si `< 0`).
     5. `IntMaxSelector { slice: SliceRef<LinExprRef>, idx: usize }` — `ExtraDef::IntMax` non convexe (`exprs.len() >= 2`, pas de raccourci de dominance, `polarity != PosOnly`) : `b_i = 1` pour le premier `i` atteignant `max_j eval(exprs[j])`, `0` sinon.
     6. `IntMinSelector { slice: SliceRef<LinExprRef>, idx: usize }` — `ExtraDef::IntMin` non convexe (`exprs.len() >= 2`, pas de raccourci de dominance, `polarity != NegOnly`) : `b_i = 1` pour le premier `i` atteignant `min_j eval(exprs[j])`, `0` sinon.
   - Faire évoluer le callback `new_helper` de `lower_extra_def` pour prendre `(Variable, HelperRecipe)` (zéro duplication des seuils `lo`/`hi`/dominance/polarité !).
2. **`IlpColumnMap` / `lower_to_ilp_problem_with_desc`** :
   - Exposer une structure `IlpColumnMap` (avec méthodes `num_cols()`, `num_base_vars()`, `objective_constant()`) construite directement à partir de `var_order: &[IlpVar<B, E>]` (issu de `Problem::get_desc()`), stockant :
     - `base_cols: Vec<usize>` (indexé par `BaseVarId::index()`, donnant l'indice de colonne dans `ProblemDesc` en $O(1)$) ;
     - `col_sources: Vec<IlpColSource>` (`Base(BaseVarId)` | `Extra(ExtraId)` | `Helper(HelperRecipe)`).
   - Fournir deux opérations $O(\text{num\_cols})$ sans `HashMap` sur le chemin chaud :
     - `reconstruct_ilp_values(&self, model: &IrModel<B, E, C, O>, evaluator: &CompiledEvaluator<B, C, O>, base_values: &[i64], scratch: &mut EvalScratch) -> Result<Vec<f64>, EvalError>` : évalue tous les extras via `evaluator.eval_extras(base_values, scratch)?`, puis remplit `Vec<f64>` en une passe linéaire (`Base` → `base_values[id] as f64`, `Extra` → `extra_values[id] as f64`, `Helper` → évaluation exacte `i128` de la recette).
     - `extract_base_values(&self, model: &IrModel<B, E, C, O>, ilp_solution: &[f64]) -> Option<Vec<i64>>` : lit `ilp_solution[base_cols[i]]`, vérifie finitude et intégralité (`|x - round(x)| <= 1e-4`), arrondit en `i64` et contrôle les bornes `VarKind::bounds()`.
   - Conserver `lower_to_ilp_problem` inchangé (simple délégation interne) pour zéro rupture.
3. **Tests unitaires dans `generic/model-ir`** :
   - Couvrir les 8 `ExtraDef` × les 3 `Polarity` (`PosOnly`, `NegOnly`, `Both`) + cas limites (`expr == 0` sur `MaxZero`/`Abs`, ex æquo sur `IntMax`/`IntMin`, `BoolDot` avec paires redondantes `a == b` et contradictoires `a == !b`, `Reify(Eq)` à `rhs`, `rhs - 1`, `rhs + 1`) : vérifier que le `Vec<f64>` reconstruit passe `problem.build_config(...)` + `config.is_feasible()` (tolérance `collomatique_ilp::TOLERANCE`) et que son objectif `config.eval()` égale exactement `CompiledEvaluator::eval_objective` !
   - Vérifier le round-trip `base_values → reconstruct_ilp_values → extract_base_values == base_values`.

---

### Étape 5.2 — Injection à chaud dans `collo-cbc` (`ColloMailboxHeuristic`) & correction `obj_constant` (`generic/ilp`)

**Points critiques vérifiés dans CBC 2.10.12 (`CbcHeuristic.hpp`, `CbcModel.hpp`, `CglPreProcess.hpp`)** :
- `CbcModel::addHeuristic(CbcHeuristic *generator, const char *name = NULL, int before = -1)` clone l'heuristique (`before = 0` la place en tête de liste, avant les heuristiques coûteuses de CBC) ; l'appelant reste propriétaire de l'objet passé.
- `CbcHeuristic` exige `clone()`, `resetModel(CbcModel*)`, `solution(double &objectiveValue, double *newSolution)` et autorise la surcharge de `shouldHeurRun(int whereFrom)`.
- `CbcModel::checkSolution(double cutoff, double *solution, int fixVariables, double originalObjValue)` est `public` et valide faisabilité + objectif dans l'espace interne exact de `model_` (sens, tolérances, offset de prétraitement) sans muter `continuousSolver_` quand `fixVariables == 0`.
- `CglPreProcess::originalColumns()` fournit le mapping `col_prétraitée -> col_originale` (avec indices `>= orig_num_cols` ou `< 0` possibles pour les slacks de cliques ajoutés par le prétraitement), **mais `CglPreProcess.hpp:168-170` avertit explicitement qu'il DOIT être appelé avant tout `postProcess`**, faute de quoi il renvoie simplement `0, 1, 2…` ! Comme `reconstruct_incumbent` dans `ColloEventHandler` appelle `postProcess` dès le 1er incumbent CBC, il est **impératif** de mettre en cache ce tableau une fois pour toutes avant le premier `postProcess`.
- **`CBC_LOCK` dans `generic/collo-cbc/src/lib.rs`** : `Model::solve_with_callback` tient `CBC_LOCK` pendant tout `collo_cbc_solve` ; l'injection appelée depuis le callback **ne doit jamais** reprendre `CBC_LOCK` (sinon deadlock immédiat !).
- **Ordre des colonnes dans `ColloCbcSolver`** (`generic/ilp/src/solvers/collo_cbc.rs:164-170`) : `ColloCbcSolver::build_model_internal` assigne les colonnes CBC dans l'ordre d'une `HashMap` (`self.col_indices: HashMap<V, usize>`), qui **diffère** de l'ordre des colonnes de `ProblemDesc` (`0..num_vars`). Tout incumbent injecté depuis `rpc-engine` doit donc être remappé via `ConfigData<V>` et `self.col_indices` (exactement comme `warm_start`), jamais passé brut en `Vec<f64>`.

1. **Côté C++ (`generic/collo-cbc/cpp/collo_cbc.h` & `collo_cbc.cpp`)** :
   - Définir `ExternalIncumbentMailbox` (allouée sur la pile de `collo_cbc_solve`, pointée par `m->active_mailbox` uniquement pendant la durée de `CbcMain1`, remise à `nullptr` immédiatement après) :
     - `std::mutex mu;`
     - `std::atomic<uint64_t> generation{0};`
     - `std::vector<double> orig_solution;` (taille `orig_num_cols`)
     - `std::vector<int> cached_pre_orig_cols;` + `const CglPreProcess* cached_pre_ptr = nullptr;` : cache du vecteur `cbcPreProcessPointer->originalColumns()` (longueur `preprocessed->getNumCols()`) capturé **avant** le premier appel à `cbcPreProcessPointer->postProcess(...)` (initialisé paresseusement dès le premier événement `ColloEventHandler::event` **avant** `reconstruct_incumbent`, ainsi que dans `setModel` / `resetModel` de `ColloMailboxHeuristic`).
     - `uint64_t accepted_count = 0;` (télémétrie/debug `COLLO_CBC_DEBUG_EVENTS=1`)
   - Exposer dans `collo_cbc.h` :
     ```c
     int collo_cbc_inject_incumbent(
         ColloCbcModel* m,
         const double* values,
         int32_t num_cols
     );
     ```
     Copie `values[0..num_cols]` dans `m->active_mailbox->orig_solution` sous `mailbox->mu` et incrémente `generation` en `memory_order_release` (retourne `0` si accepté en boîte aux lettres, non nul si `num_cols != m->num_cols` ou pas de solve actif).
   - Implémenter `ColloMailboxHeuristic : public CbcHeuristic` :
     - Membres partagés (pointeurs, recopiés dans `clone()`) : `ExternalIncumbentMailbox* mailbox_`, `int32_t orig_num_cols_`.
     - État local : `uint64_t last_seen_gen_ = 0` (remis à `0` dans **`setModel(CbcModel*)` ET `resetModel(CbcModel*)`** pour qu'un modèle prétraité ou redémarré re-teste immédiatement la dernière solution disponible ; capture aussi `cached_pre_orig_cols` si `cbcPreProcessPointer` est non nul et non encore mis en cache).
     - Configuration dans le constructeur : `setWhen(3)` (racine + arbre), `setWhereFrom(31)` (bits 0..4 : avant/pendant/après coupes à la racine et aux nœuds).
     - `shouldHeurRun(int /*whereFrom*/)` : si `!mailbox_` ou `when_ == 0`, retourne `false` ; si `mailbox_->generation.load(std::memory_order_acquire) == last_seen_gen_`, retourne `false` (**coût ~1 ns hors injection**). Sinon retourne `true`.
     - `solution(double &objectiveValue, double *newSolution)` :
       1. **Garde préalable avant de consommer la génération** : vérifier `model_ != nullptr && (model_->specialOptions() & 2048) == 0 && model_->continuousSolver() != nullptr` (évite d'avaler une injection trop précoce à la racine et ignore les sous-MIP heuristiques imbriqués de type `smallBranchAndBound`). Si la garde échoue, retourner `0` **sans** modifier `last_seen_gen_`.
       2. Copie `orig_sol` et `gen` sous `mailbox_->mu` ; met à jour `last_seen_gen_ = gen` (évite de retenter indéfiniment une solution déjà injectée ou rejetée sur ce modèle).
       3. Construit le mapping `col_de_model_ -> col_originale` (ou `-1` si slack de prétraitement) :
          - Sans `cbcPreProcessPointer` : identité si `model_->getNumCols() == orig_num_cols_`, sinon abandon (`return 0`).
          - Avec `cbcPreProcessPointer` : utilise le cache `mailbox_->cached_pre_orig_cols` (capturé avant tout `postProcess`, jamais `originalColumns()` après un `postProcess` !), remonte la chaîne `parentModel()` (en composant `child->originalColumns()`) jusqu'à `preprocessed = cbcPreProcessPointer->modifiedModel(num_solvers - 1)` (exactement le miroir de `reconstruct_incumbent`), puis compose avec `cached_pre_orig_cols`.
       4. Clone `model_->continuousSolver()` (**bornes globales**, jamais `model_->solver()` qui porte les bornes locales de branchement du nœud courant !).
       5. **Fixation uniforme des colonnes entières mappées uniquement** (en miroir exact de `reconstruct_incumbent` lignes 186–191) : pour chaque colonne `c` mappée sur `j ∈ [0, orig_num_cols_)` telle que `clone->isInteger(c)` :
          - Lit `val = std::floor(orig_sol[j] + 0.5)`.
          - Vérifie les bornes globales `[lb[c] - 1e-6, ub[c] + 1e-6]` (abandon `return 0` si hors bornes, ex. si un *reduced-cost fixing* antérieur contredit `orig_sol`).
          - Fixe `clone->setColBounds(c, clamped, clamped)`.
          Toutes les colonnes continues (mappées ou slacks de cliques ajoutés par le prétraitement) sont laissées libres pour que Clp les calcule de façon cohérente et optimale.
       6. Résout le LP fixé sur `clone` (`lp->setLogLevel(0); lp->allSlackBasis(); lp->initialSolve();`), vérifie `lp->isProvenOptimal()` et l'intégralité de toutes les colonnes `isInteger(i)` à `1e-6` près.
       7. Calcule `double cand_obj = clone->getObjValue() * model_->getObjSense();` (intègre `OsiObjOffset` et convertit dans le sens de minimisation interne de `model_`) puis appelle `double checked = model_->checkSolution(objectiveValue, cand.data(), /*fixVariables=*/0, cand_obj);`.
       8. Si `std::isfinite(checked) && checked < objectiveValue - 1e-7` : copie `cand` dans `newSolution`, pose `objectiveValue = checked`, trace si `debug_events()`, incrémente `accepted_count` et **retourne `1`** ; sinon retourne `0`.
     - Enregistrer `cbcModel.addHeuristic(&mailbox_heur, "ColloMailbox", 0);` après `CbcMain0` et avant `CbcMain1`.
     - Vérifier empiriquement sous `COLLO_CBC_DEBUG_EVENTS=1` que `CbcMain1` conserve et invoque bien `ColloMailboxHeuristic` après son prétraitement (et après un éventuel restart *reduced-cost fixing*).
2. **Côté Rust (`generic/collo-cbc/src/{sys.rs, lib.rs}`)** :
   - Déclarer `collo_cbc_inject_incumbent` dans `sys.rs`.
   - Ajouter `pub struct CallbackResponse { pub keep_going: bool, pub inject_incumbent: Option<Vec<f64>> }` (avec `CallbackResponse::continue_solving()`, `CallbackResponse::stop()`, `CallbackResponse::inject_and_continue(Vec<f64>)`).
   - Ajouter `Model::solve_with_control<F: FnMut(&Progress) -> CallbackResponse>(&mut self, callback: F) -> SolveResult` (et faire déléguer `solve_with_callback` vers `solve_with_control` sans casser l'API existante).
   - Dans le `trampoline` de `solve_with_control`, si `resp.inject_incumbent` est `Some(sol)`, appeler directement `unsafe { sys::collo_cbc_inject_incumbent(ctx.model_ptr, sol.as_ptr(), sol.len() as i32) }` **sans acquérir `CBC_LOCK`** (on est déjà sur le thread détenteur de `CBC_LOCK` pendant `collo_cbc_solve`).
3. **Côté `generic/ilp/src/solvers.rs` & `generic/ilp/src/solvers/collo_cbc.rs`** :
   - **Correction `obj_constant`** : stocker `obj_constant: f64 = problem.get_objective().get_function().get_constant()` dans `ColloCbcBuiltModel` et l'ajouter à `best_bound` et `best_objective` (ainsi qu'à `incumbent.objective`) dans `Progress::update_from` lorsque la valeur brute est finie et non sentinelle (`raw.best_bound.is_finite() && raw.best_bound.abs() < 1e30`). Mettre à jour les appels directs à `Progress::update_from` dans `generic/ilp/src/solvers/collo_cbc/tests.rs` pour passer `obj_constant`.
   - Définir les types de contrôle typés :
     - `pub struct ControlResponse<V: UsableData> { pub keep_going: bool, pub inject_incumbent: Option<ConfigData<V>> }`
     - `pub enum ControlledSolveStatus { Optimal, Infeasible, Stopped(StopReason), Error }`
     - `pub struct ControlledSolveSolution<'a, V, C, P> { pub status: ControlledSolveStatus, pub config: Option<FeasibleConfig<'a, V, C, P>>, pub best_bound: Option<f64> }`
   - Ajouter `ColloCbcBuiltModel::solve_with_time_limits_and_control` :
     - Remappe `resp.inject_incumbent: Option<ConfigData<V>>` en `Vec<f64>` dans l'ordre exact des colonnes CBC via **`self.col_indices`** (identique à `build_model_internal` lignes 258–266 pour `warm_start`, éliminant tout mélange de colonnes !).
     - Préserve explicitement `collo_cbc::Status::Error` dans `ControlledSolveStatus::Error` (un abandon numérique CBC ne peut jamais dégénérer en faux `Optimal` ou `Infeasible` !).
     - Calcule `best_bound: Option<f64>` à partir de `result.best_bound` filtré (`b.is_finite() && b.abs() < 1e30`) + `self.obj_constant`.
     - Laisse `CallbackSolverModel` et `IncumbentTimeLimitSolverModel` 100 % rétrocompatibles.
4. **Tests (`generic/collo-cbc/tests/live_inject.rs` + `generic/ilp/src/solvers/collo_cbc/tests.rs`)** :
   - Test 1 : MIP avec **prétraitement CBC actif** (variables fixées + égalités doubletons + contraintes cliques) et branchement réel (sac à dos / couverture combinatoire) : injecter une solution strictement meilleure lors d'un événement `TreeStatus` en cours de recherche (y compris **après** un 1er incumbent CBC ayant déclenché `postProcess`, prouvant la validité du cache `cached_pre_orig_cols` !) ; vérifier que CBC l'accepte immédiatement (`heuristicSolution` / `obj_value` amélioré, solution finale optimale et faisable, zéro crash/deadlock).
   - Test 2 : Injection d'une solution **infaisable** ou **moins bonne** ou de **mauvaise longueur** : vérifier que `ColloMailboxHeuristic` la rejette silencieusement (`return 0`) et que CBC converge vers le vrai optimum exact (preuve de sûreté).
   - Test 3 (`generic/ilp`) : problème avec constante d'objectif non nulle (ex. `obj = 2x + 100.0`) vérifiant que `Progress::best_bound()`, `Progress::best_objective()`, `ControlledSolveSolution::best_bound` et `FeasibleConfig::eval()` concordent exactement ; plus un test vérifiant que l'injection via `ControlResponse<V>` (`ConfigData<V>`) est remappée fidèlement à travers `self.col_indices` malgré l'ordre non déterministe de `HashMap`.

---

### Étape 5.3 — Extension RPC, `rpc-engine` & `SolverSubprocess` (rétrocompatible)

1. **`generic/rpc/src/{lib.rs, solver_msg.rs}`** :
   - Dans `ResultMsg<P>` (`generic/rpc/src/lib.rs`), ajouter la variante additive :
     ```rust
     SolverControlWithIncumbent {
         keep_going: bool,
         incumbent: Vec<OrderedFloat<f64>>,
     },
     ```
     en conservant `SolverControl(bool)` intact (coût nul sur les ticks ordinaires sans injection).
   - Dans `SolverProgressData` (`generic/rpc/src/solver_msg.rs`), ajouter `#[serde(default)] pub incumbent_is_fresh: bool`.
2. **`generic/rpc-engine/src/lib.rs` (`solve_ilp`)** :
   - Passer sur `model.solve_with_time_limits_and_control(...)` :
     - N'inclure `incumbent_solution: Some(...)` sur le fil RPC **que lorsque `progress.incumbent_is_fresh()` est `true`** (suppression des mégaoctets de JSON redondants à 10 Hz !).
     - Interpréter la réponse RPC en `ControlResponse<usize>` :
       - `Ok(ResultMsg::SolverControl(cont))` → `ControlResponse { keep_going: cont, inject_incumbent: None }`
       - `Ok(ResultMsg::SolverControlWithIncumbent { keep_going, incumbent })` → convertit le vecteur dans l'ordre `ProblemDesc` (`0..num_vars`) en `ConfigData<usize>` via **`collomatique_ilp::solution_to_config_data(&raw, &var_indices)`** (exactement comme `warm_start`, garantissant le remapping correct à travers `ColloCbcBuiltModel::col_indices` !) → `ControlResponse { keep_going, inject_incumbent: Some(cfg) }`
       - autre / erreur → `ControlResponse { keep_going: false, inject_incumbent: None }`
   - Mapper le statut terminal de `ControlledSolveSolution` **sans perte** : `ControlledSolveStatus::Optimal => SolverStatus::Optimal`, `Infeasible => SolverStatus::Infeasible`, `Stopped(reason) => SolverStatus::Stopped(reason)`, `Error => SolverStatus::Error` (un `collo_cbc::Status::Error` ne peut plus jamais se transformer en faux `Optimal` ou `Infeasible`).
   - Remplacer `last_best_bound = 0.0f64` par `last_best_bound: Option<f64>` (mis à jour uniquement sur valeur finie non sentinelle : `b.is_finite() && b.abs() < 1e30`, afin d'écarter les sentinelles CBC `±1e50`), et dans le `SolverResultData` final utiliser `result.best_bound.or(last_best_bound)` (et en cas de `Optimal` avec `obj_value: Some(v)`, garantir un `best_bound` cohérent même si CBC a résolu en 0 nœud sans émettre d'événement).
3. **`generic/subprocesses/src/ilp_solver.rs`** :
   - Ajouter `pub incumbent_is_fresh: bool` dans `IlpProgress`.
   - Ajouter un cache `last_incumbent: Option<Vec<f64>>` dans la boucle événementielle de `SolverSubprocess::spawn` : quand `data.incumbent_solution` est `Some`, mettre à jour le cache ; sinon recopier le cache dans `IlpProgress::incumbent_solution` (préservant **100 % la sémantique existante** pour `SubprocessSolveBackend` et `generic/strategies` !) tout en exposant `incumbent_is_fresh: data.incumbent_is_fresh`.
   - Introduire un handle clonable **`SolverControl`** (`Arc`-backed : `stop_flag: Arc<AtomicBool>` + `pending_incumbent: Arc<Mutex<Option<Vec<f64>>>>`) exposant `stop(&self)` et `inject_incumbent(&self, solution: Vec<f64>)` (politique *latest-wins* : écrase une éventuelle solution en attente plus ancienne) :
     - Ajouter **`SolverSubprocess::spawn_with_control`** qui passe `&SolverControl` directement dans `progress_callback: impl Fn(&IlpProgress, &SolverControl) + Send + 'static` — permettant à l'hôte d'injecter un incumbent ou de demander l'arrêt **sur le même aller-retour RPC**, sans jamais avoir à capturer le `SolverSubprocess` non encore retourné !
     - Exposer aussi `SolverSubprocess::control(&self) -> SolverControl`, `SolverSubprocess::inject_incumbent(&self, solution: Vec<f64>)` (délègue au handle) et conserver `SolverSubprocess::spawn` inchangé (simple délégation vers `spawn_with_control`).
     - Lors de la réponse à `SolverMsg::Progress` (juste après le retour de `progress_callback`), si `!stopped` et qu'un incumbent est présent dans `pending_incumbent`, répondre `ResultMsg::SolverControlWithIncumbent { keep_going: true, incumbent }`.
   - **Garde anti-deadlock** : suivre `result_sent: Arc<AtomicBool>` ; si `WorkerEvent::ProcessExited(_)` ou `WorkerEvent::Error(_)` survient avant `SolverMsg::Result`, émettre une unique fois `IlpResult { status: IlpStatus::Error, obj_value: None, best_bound: None, node_count: 0, solution: None }` vers `result_callback` pour qu'aucun appelant ne reste bloqué indéfiniment sur un crash ou un échec de connexion.
4. **Tests unitaires** :
   - Round-trip `serde` de `ResultMsg::SolverControlWithIncumbent` et rétrocompatibilité `SolverProgressData` sans `incumbent_is_fresh`.
   - Tests du cache incumbent & `inject_incumbent` (*latest-wins*) dans `generic/subprocesses`.

---

### Étape 5.4 — `CooperativeHub` générique & extensible dans `generic/ir-solver` (100 % pur Rust, `wasm32` intact)

**Invariant absolu** : `generic/ir-solver/Cargo.toml` ne gagne **aucune** dépendance (toujours uniquement `collomatique-model-ir`, `thiserror`, et `serde` optionnel). Tout le code multi-thread reste confiné dans `portfolio.rs` sous `#[cfg(not(target_arch = "wasm32"))]`.

1. **Capacité configurable de `ElitePool` (`generic/ir-solver/src/lns.rs` & `types.rs`)** :
   - Remplacer la constante figée `ELITE_POOL_CAPACITY = 5` par `DEFAULT_ELITE_POOL_CAPACITY = 8` et `MAX_ELITE_POOL_CAPACITY = 64` ; ajouter `ElitePool::with_capacity(capacity: usize, num_base_vars: usize, total_free_vars: usize)` (borné à `1..=MAX_ELITE_POOL_CAPACITY`, avec `ElitePool::new` conservé comme alias sur le défaut).
   - Dans `ElitePool::try_insert` (`lns.rs`), **élargir `near_mask` de `u8` à `u64`** (évite tout dépassement de décalage de bit au-delà de 8 entrées !), remplacer les comparaisons codées en dur contre `ELITE_POOL_CAPACITY` par `self.entries.len()`, mettre à jour l'assertion statique en `MAX_ELITE_POOL_CAPACITY <= 64`, et propager `config.elite_pool_capacity` dans `LnsState::new`.
   - Ajouter `#[cfg_attr(feature = "serde", serde(default = "default_elite_pool_capacity"))] pub elite_pool_capacity: usize` dans `HeuristicConfig` (validé `>= 1` dans `HeuristicConfig::validate`).
2. **Types publics (`generic/ir-solver/src/types.rs`)** :
   - Ajouter `SolveStatus::Optimal` (optimalité globale prouvée par un backend exact ; distinct de `Exhausted`).
   - Ajouter `#[cfg_attr(feature = "serde", serde(default))] pub exact_nodes: u64` dans `SolverStats` (aux côtés de `pub best_bound: Option<f64>` déjà présent !).
   - Définir `pub enum ExactProof { Optimal, Infeasible }` (agnostique du solveur exact : CoinCBC aujourd'hui, autre solveur demain).
3. **`CooperativeHub` & `run_cooperative_portfolio` (`generic/ir-solver/src/portfolio.rs`)** :
   - Enrichir `HubState` :
     - `best_bound: Option<f64>` (mise à jour monotone croissante sous minimisation, recopiée dans `aggregated_stats()`),
     - `exact_nodes: u64`,
     - `external_solutions_found: u64` (incrémenté à chaque incumbent externe accepté, sommé dans `aggregated_stats().solutions_found` afin que le compteur soit exact même en mode `CbcOnly` où `heuristic_workers == 0`),
     - `proven_status: Option<ExactProof>`,
     - `root_fixed_mask: Vec<bool>`,
     - `best_condvar: Condvar` (réveillé sur tout nouveau record global, preuve exacte ou annulation).
   - Exposer une façade publique sûre **`CooperativeHub`** (référence empruntée `&CooperativeHub`, respectant la même hiérarchie de verrous stricte `emitter -> state` sans jamais tenir `state` pendant `on_event`) :
     - `submit_external_incumbent(&self, base_values: &[i64], objective: f64) -> bool` : acquiert `emitter` puis `state`, insère dans `shared_pool` et incrémente `external_solutions_found` ; si strictement meilleur que `best_objective - OBJECTIVE_IMPROVEMENT_EPS`, met à jour `best_solution`, incrémente `best_revision`, réveille `best_condvar`, relâche `state`, puis émet `IrSolverEvent::Incumbent` (et un `VisualSnapshot` synthétisé si `heuristic_workers == 0`, pour que la minimap s'actualise en mode `CbcOnly` !), et annule les pairs si `stop_on_first_solution`.
     - `update_dual_bound(&self, bound: f64, exact_nodes: u64)` : filtre toute valeur non finie ou sentinelle (`!bound.is_finite() || bound.abs() >= 1e30` → ignore la borne tout en mettant à jour `exact_nodes`), resserre `best_bound` de façon monotone ; lorsque `heuristic_workers == 0` doit émettre un `VisualSnapshot` bridé (~10 Hz), **respecter strictement l'ordre de verrous `emitter -> state`** (relâcher `state` avant `(emitter.on_event)(...)` pour éviter toute inversion de verrou !).
     - `report_exact_proof(&self, proof: ExactProof)` : enregistre la preuve (garde de sûreté : `Optimal` seulement si `best_solution.is_some()`, `Infeasible` seulement si `best_solution.is_none()`), annule `internal_cancel`, réveille `best_condvar`.
     - `best_revision(&self) -> u64` (atomique lock-free), `snapshot_best(&self) -> Option<(u64, Vec<i64>, f64)>`, `snapshot_elites(&self) -> Vec<(Vec<i64>, f64)>`.
     - `wait_for_first_incumbent(&self, timeout: Duration, external_cancel: &CancelToken) -> Option<(u64, Vec<i64>, f64)>` : attente sans attente active sur `Condvar` (avec sondage court ≤ 50 ms ou réveil direct sur annulation externe).
     - `is_cancelled(&self, external_cancel: &CancelToken) -> bool`, `cancel_all(&self)`, `elapsed_ms(&self) -> u64`.
   - Exposer `run_cooperative_portfolio` (acceptant `heuristic_workers: usize` — y compris `0` pour `CbcOnly` et `1` pour `1 IR + CBC` ! — et une fermeture `run_external: impl FnOnce(&CooperativeHub, &CompiledEvaluator<B, C, O>) -> Result<(), ExtErr> + Send`) :
     - Envelopper le thread `run_external` avec **`CancelOnUnwind`** (exactement comme les workers heuristiques) et, en cas d'erreur `Err(ext_err)` ou de panique, appeler `hub.cancel_all()` et propager proprement `Err(CooperativeError::External(ext_err))` (ou `resume_unwind`).
     - Si `heuristic_workers == 0`, ne compile même pas `CompiledProblem` ni `ObjectiveIndex` (uniquement `CompiledEvaluator` + `SharedEliteHub` : démarrage instantané en mode `CbcOnly`).
     - Si `heuristic_workers >= 1`, compile `PreparedProblem` une seule fois ; si `propagate_root` prouve `root_infeasible` immédiatement, retourne `SolveStatus::Infeasible` sans lancer `run_external` (gain immédiat sur les modèles trivialement infaisables).
     - Dans `finalize`, priorité des statuts terminaux :
       1. `ExactProof::Optimal` (avec `best_solution.is_some()`) → `SolveStatus::Optimal`, en s'assurant que `best_bound` est présent et **borné par `<= best_obj`** (`best_bound = Some(best_bound.map_or(best_obj, |b| b.min(best_obj)))` afin qu'aucune dérive flottante ne produise un gap négatif).
       2. `ExactProof::Infeasible` (avec `best_solution.is_none()`) → `SolveStatus::Infeasible`.
       3. Sinon, règles existantes (`FirstSolutionFound`, `Exhausted` exact, `Infeasible` exact, `Stopped`).
4. **Synchronisation réactive immédiate dans `SearchEngine` (`generic/ir-solver/src/search.rs`)** :
   - Au début de chaque itération LNS (`run_lns_round_with`), tester en lock-free `port.hub.best_revision() != port.last_seen_revision` (~1 ns). Si une nouvelle meilleure solution globale a été publiée (ex. par CoinCBC), synchroniser `lns.elite_pool` et recaler immédiatement `working_values` (`lns.reseed`) sur ce nouveau record pour que le LNS le polisse sans attendre 20 itérations de stagnation.
   - En phase constructive (sur frontière de restart), si `self.best_solution.is_none()`, `config.lns_enabled`, `!config.stop_on_first_solution`, **`!self.obj_index.atoms.is_empty()`** et que `port.hub.best_revision() > 0`, importer l'incumbent du hub, poser **`self.search_incomplete = true`** (préservant la sûreté de `Exhausted`/`Infeasible`) et basculer directement en LNS (utile quand CoinCBC trouve une solution faisable avant l'heuristique).
5. **Tests unitaires (`generic/ir-solver/src/portfolio.rs`)** :
   - Injection externe depuis `run_external` → workers LNS importent et améliorent la solution.
   - `report_exact_proof(Optimal)` et `report_exact_proof(Infeasible)` stoppent immédiatement tous les workers heuristiques et produisent le statut exact + `best_bound`.
   - `heuristic_workers == 0` (`CbcOnly` simulé) et `heuristic_workers == 1` (`1 IR + externe`).
   - `wait_for_first_incumbent` se réveille en quelques millisecondes dès qu'un worker trouve une solution, et sort proprement en cas de timeout ou d'annulation.
   - Capacité d'`ElitePool` configurable (`capacity = 8`, rétrocompatibilité `serde`).

---

### Étape 5.5 — Nouveau crate générique natif `generic/ir-coop` (`collomatique-ir-coop`)

**Rôle** : orchestrateur natif générique et sans aucune dépendance métier, combinant `generic/ir-solver` (en threads Rust) et CoinCBC (exclusivement en sous-processus via `generic/subprocesses::SolverSubprocess`) autour de `CooperativeHub`.

1. **Structure du crate (`generic/ir-coop/Cargo.toml` + ajout dans `Cargo.toml` workspace & `[profile.dev.package.collomatique-ir-coop] opt-level = 2`)** :
   - `[dependencies]` : `collomatique-model-ir`, `collomatique-ir-solver`, `collomatique-ilp` (`default-features = false`), `collomatique-subprocesses`, `collomatique-time`, `thiserror`. *(Zéro dépendance de production envers `collo-cbc`, `ilp-modeler`, `strategies` ou `colloscopes/*` !)*
   - `[dev-dependencies]` : `collomatique-rpc-engine`, `collomatique-rpc`, `serde_json` (uniquement pour les tests d'intégration sous-processus réels).
2. **Configuration & politique de concurrence (`generic/ir-coop/src/config.rs`)** :
   - `pub enum EngineMode { HybridCooperative, HeuristicOnly, CbcOnly }` (défaut `HybridCooperative`).
   - `pub struct CooperativeConfig` :
     - `engine_mode: EngineMode`
     - `total_threads: Option<usize>` (`None` = auto visant ~moitié des cœurs logiques : `(available_parallelism / 2).clamp(1, DEFAULT_AUTO_MAX_SLOTS)` avec `DEFAULT_AUTO_MAX_SLOTS = 4`)
     - `heuristic_workers_override: Option<usize>`
     - `elite_pool_capacity: usize` (défaut `8`)
     - `cbc_warm_start_wait_ms: u64` (défaut `1_500`)
     - `cbc_live_injection: bool` (défaut `true`)
     - `cbc_disable_logging: bool` (défaut `true`)
     - `heuristic: HeuristicConfig`
   - `pub struct EngineSlotPlan { pub heuristic_workers: usize, pub run_cbc: bool }` (prêt à accueillir un futur champ `pumpkin_workers: usize` sans casser les appelants !) et fonction pure testable `resolve_engine_slots(mode, total_threads, heuristic_override, available_cpus) -> EngineSlotPlan` :
     - `HeuristicOnly` → `heuristic_workers = effective_total.max(1)`, `run_cbc = false`.
     - `CbcOnly` → `heuristic_workers = 0`, `run_cbc = true`.
     - `HybridCooperative` → `run_cbc = true`, `heuristic_workers = heuristic_override.unwrap_or_else(|| effective_total.saturating_sub(1).max(1))` (ex. 8 cœurs → `auto = 4` → `3 IR + 1 CBC` ; 4 cœurs → `auto = 2` → `1 IR + 1 CBC` ; 2 cœurs → `1 IR + 1 CBC` ; l'utilisateur peut aussi forcer explicitement `HeuristicOnly` + `1` thread s'il souhaite strictement 1 cœur).
     - *Point ouvert documenté pour ajustement ultérieur* : la borne `DEFAULT_AUTO_MAX_SLOTS = 4` et le ratio `cpus / 2` sont centralisés dans deux constantes uniques.
3. **Coordinateur CoinCBC sous-processus (`generic/ir-coop/src/cbc_worker.rs` & `lib.rs`)** :
   - Point d'entrée public :
     ```rust
     pub fn solve_ir_cooperative_with_events<B, E, C, O, F>(
         model: &IrModel<B, E, C, O>,
         plan: &EpochPlan,
         engine: &EngineExe,
         config: &CooperativeConfig,
         cancel: &CancelToken,
         on_event: F,
     ) -> Result<SolveOutcome, CooperativeSolveError>
     ```
   - Chemin rapide `HeuristicOnly` : délègue directement à `HeuristicSolver::solve_portfolio_with_events` (zéro compilation ILP, zéro sous-processus, chemin mono-thread direct si `workers == 1`).
   - Chemin `HybridCooperative` / `CbcOnly` :
     1. Appelle `lower_to_ilp_problem_with_desc(model)` → `(problem_desc, ilp_map)`.
     2. Lance `run_cooperative_portfolio(model, plan, &effective_heuristic_cfg, slots.heuristic_workers, cancel, on_event, |hub, evaluator| { ... })`.
     3. Dans la tâche coordinateur CBC :
        - **Phase A — Attente warm-start (en `HybridCooperative` seulement)** : si `cbc_warm_start_wait_ms > 0`, appelle `hub.wait_for_first_incumbent(Duration::from_millis(cbc_warm_start_wait_ms), cancel)`. Si annulé (ex. `FirstSolution` déjà trouvée par `ir-solver` !), sort immédiatement **sans jamais spawner CoinCBC**.
        - **Phase B — Préparation du MIP start initial** : si le hub possède déjà un incumbent `(rev, base_values, obj)`, reconstruit `warm_start: Vec<f64>` via `ilp_map.reconstruct_ilp_values(model, evaluator, &base_values, &mut scratch)` et mémorise `last_sent_rev = rev`, `last_cbc_known_obj = obj`.
        - **Phase C — Lancement de `SolverSubprocess::spawn_with_control(engine, ilp_cfg, ...)`** :
          - Calcule le `TimeLimit` résiduel (`time_limit_ms - hub.elapsed_ms()`).
          - Sur chaque `IlpProgress` reçu dans `progress_callback(progress, control: &SolverControl)` :
            - Si `progress.best_bound.is_finite() && progress.best_bound.abs() < 1e30`, appelle `hub.update_dual_bound(progress.best_bound, progress.node_count)`.
            - Si `progress.incumbent_is_fresh` et `progress.incumbent_solution` est `Some(sol)` : extrait `base_values` via `ilp_map.extract_base_values(model, sol)`, vérifie `evaluator.is_feasible(&base_values, &mut scratch)` et calcule `exact_obj = evaluator.eval_objective(&base_values, &mut scratch)` (zéro confiance aveugle dans les flottants CBC !), met à jour `last_cbc_known_obj`, et soumet `hub.submit_external_incumbent(&base_values, exact_obj)`.
            - **Injection à chaud (`cbc_live_injection`)** : si `hub.best_revision() != last_sent_rev`, récupère `hub.snapshot_best()` ; si `best_obj < last_cbc_known_obj - OBJECTIVE_IMPROVEMENT_EPS`, reconstruit `Vec<f64>` via `ilp_map` et appelle `control.inject_incumbent(vec)` directement sur le même aller-retour RPC (en mettant à jour `last_sent_rev` et `last_cbc_known_obj` — anti-écho garanti !).
            - Si `hub.is_cancelled(cancel)`, appelle `control.stop()`.
          - Boucle d'attente courte (ex. `recv_timeout(50 ms)` sur le `oneshot`/channel de fin du sous-processus) vérifiant aussi `hub.is_cancelled(cancel)` pour relayer `subprocess.control().stop()` rapidement, et si le sous-processus ne répond plus après grâce d'arrêt (ex. 2 s), laisse le `Drop` de `SolverSubprocess` tuer proprement le processus enfant.
        - **Phase D — Traitement du `IlpResult` final** :
          - Si `result.solution` est `Some(sol)` : extrait, valide via `CompiledEvaluator` et soumet au hub (capture un éventuel ultime incumbent non encore émis sur un événement de progrès).
          - Si `result.best_bound` est `Some(b)` avec `b.is_finite() && b.abs() < 1e30` : `hub.update_dual_bound(b, result.node_count)`.
          - Selon `result.status` :
            - `IlpStatus::Optimal` → `hub.report_exact_proof(ExactProof::Optimal)` (uniquement si un incumbent validé existe dans le hub !).
            - `IlpStatus::Infeasible` → `hub.report_exact_proof(ExactProof::Infeasible)`.
            - `IlpStatus::Stopped(_)` → fin normale.
            - `IlpStatus::Error` → en `CbcOnly`, propage une erreur claire `CooperativeSolveError::SubprocessFailed` ; en `HybridCooperative`, journalise l'incident et laisse les workers `ir-solver` poursuivre proprement sans faire échouer l'utilisateur (résilience !).
4. **Tests (`generic/ir-coop`)** :
   - Tests unitaires purs de `resolve_engine_slots` (toutes tailles de machines 1/2/4/8/16 cœurs × 3 modes × surcharges).
   - Tests d'intégration **vrais sous-processus** dans `generic/ir-coop/tests/subprocess_coop.rs` avec **`harness = false`** : quand le binaire de test est lancé avec `--rpc-engine`, il appelle `collomatique_rpc_engine::run_engine::<collomatique_rpc::NoApp, _>(|m| match m {})` ; sinon il ignore gracieusement les options Cargo bénignes (`--nocapture`, `--list`, `--ignored`) et exécute avec `&EngineExe::Current` :
     1. `cbc_only_proves_optimal_and_infeasible` (vérifie `SolveStatus::Optimal`, `best_bound ≈ best_objective`, et `SolveStatus::Infeasible` sur modèle contradictoire) ;
     2. `hybrid_cooperative_exchanges_incumbents_and_proves_optimal` (vérifie warm-start + coopération bidirectionnelle + flux `Incumbent` strictement décroissant + `SolveStatus::Optimal`) ;
     3. `hybrid_cooperative_cancel_terminates_subprocess_cleanly` (vérifie qu'annuler `CancelToken` stoppe proprement `ir-solver` ET le sous-processus CoinCBC sans processus orphelin ni blocage) ;
     4. `hybrid_first_solution_skips_cbc_when_heuristic_is_fast`.

---

### Étape 5.6 — Intégration `constraints-colloscopes`, câblage minimal GTK4 & benchmarks comparatifs

1. **`colloscopes/constraints-colloscopes`** :
   - Ajouter `collomatique-ir-coop = { path = "../../generic/ir-coop" }` sous `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` dans `Cargo.toml`, ajouter `collomatique-rpc-engine` et `collomatique-rpc` dans `[dev-dependencies]`, et déclarer `[[test]] name = "ir_coop_real" harness = false`.
   - Exposer dans `src/ir_solve.rs` (sous `#[cfg(not(target_arch = "wasm32"))]`) :
     - `solve_configured_ir_cooperative_with_events(params, ir, engine, config, cancel, on_event)` (construit `build_ir_epoch_plan(params, ir)` et délègue à `collomatique_ir_coop::solve_ir_cooperative_with_events`) ;
     - `solve_configured_ir_cooperative(...)` (wrapper sans événements).
   - Ré-exporter `EngineMode`, `CooperativeConfig`, `CooperativeSolveError`, `EngineExe` de façon ergonomique depuis `collomatique-constraints-colloscopes`.
2. **Câblage minimal GTK4 (`colloscopes/gtk4/src/editor/ir_solver/{config_extension.rs, dialog.rs}` — strict respect `AGENTS.md`)** :
   - **`config_extension.rs`** :
     - Ajouter `pub engine_mode: EngineMode` (défaut `EngineMode::HybridCooperative`) dans `IrSolveOptions`, et `to_cooperative_config(self, fallback_seed) -> CooperativeConfig`.
     - Ajouter un `gtk::DropDown` **"Moteur"** (`Hybride (IR + CoinCBC)`, `Heuristique (IR seul)`, `CoinCBC seul`) dans le popover avancé transactionnel de `ConfigExtension` (zéro nouvelle modale, `Valider` applique tout d'un bloc, `Annuler`/`Escape` rejette tout).
     - Adapter les libellés du sélecteur `Threads` pour refléter le budget total (`Auto (N)` selon `resolve_engine_slots`) et désactiver les contrôles purement heuristiques (`Graine déterministe`, `Budget de retours / époque`) quand `engine_mode == CbcOnly`.
     - Mettre à jour `WINDOW_TITLE` → `"Configuration du solveur (IR)"`.
   - **`dialog.rs`** :
     - Dans `run_worker`, appeler `solve_configured_ir_cooperative_with_events(&params, &ir, &EngineExe::Current, &coop_cfg, &cancel, ...)` (paramétrable par `EngineExe` dans `run_worker`).
     - Dans les tests unitaires headless `libtest` existants de `dialog.rs` (`run_worker_*`), fixer explicitement `engine_mode: EngineMode::HeuristicOnly` (le binaire de test `libtest` n'implémente pas `--rpc-engine`).
     - Gérer `SolveStatus::Optimal` dans `format_header_subtitle` (`"Solution optimale prouvée"`) et dans les icônes de statut (coche verte `object-select-symbolic`).
     - Dans `score_summary()` : afficher la borne duale et l'écart relatif dès que `latest_stats.best_bound` est fini :
       - `Optimal` → `"Meilleur score : X · Optimal prouvé"`
       - Avec incumbent et borne finie → `"Meilleur score : X · Borne : Y (écart Z %)"` (garde sur `|best| < 1e-9` : afficher l'écart absolu ou `0,0 %` sans division par zéro)
       - Sans incumbent mais borne finie → `"Aucune solution pour l'instant · Borne : Y"`
     - Dans les lignes debug (`format_debug_line_primary` / `format_debug_line_secondary`) : afficher discrètement `Borne : ...`, les nœuds exacts (`CBC : ... nœuds`) quand `exact_nodes > 0`, et le résumé du mode actif (ex. `· Hybride (3 IR + CBC)` ou `· CoinCBC`).
     - Conserver la miniature, les boutons d'import et la mise en page générale **inchangés** (la refonte UI complète est prévue après le solveur).
3. **Tests & benchmarks comparatifs (`colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`, `harness = false` + `EngineExe::Current`)** :
   - Le binaire `harness = false` intercepte `--rpc-engine` pour lancer `collomatique_rpc_engine::run_engine::<collomatique_rpc::NoApp, _>(|m| match m {})`, ignore gracieusement les options Cargo bénignes (`--nocapture`, `--list`, `--ignored`), et déclenche les benchmarks comparatifs uniquement lorsque le drapeau explicite `--bench` est passé (aucun `#[ignore]` sur une cible `harness = false`).
   - Tests fonctionnels (exécutés par défaut par `cargo test --workspace`) :
     - `examples/hogwarts.collomatique` (groupes fixés) en `HybridCooperative` (1re solution + 3 s *anytime*) et `CbcOnly` (court) : 0 violation vérifiée par `ConfiguredColloscopeEvaluator`, score exact égal à `CompiledEvaluator`, `best_bound` cohérent (`best_bound <= best_objective + 1e-6`).
     - Fixtures existantes de `colloscopes/constraints-colloscopes/tests/fixtures/*` (dont cas infaisable prouvé `SolveStatus::Infeasible` par `CbcOnly` et `HybridCooperative`).
     - Modèles synthétiques (`synthetic_48s`, `tight_coupled_synthetic_33s`) : vérification de la coopération et de l'absence de régression.
   - Benchmark comparatif en `--release` (invoqué via `cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real -- --bench`) mesurant côte à côte **`HeuristicOnly` vs `CbcOnly` vs `HybridCooperative`** sur :
     - `examples/hogwarts.collomatique` (groupes fixés & groupes libres) à `1st / 2 s / 10 s / 30 s` : temps à la 1re solution, score, borne duale, écart d'optimalité ;
     - scénarios synthétiques serrés (`synthetic_48s`, `tight_coupled_synthetic_33s`) : temps à la 1re solution et qualité *anytime*.
4. **Validation finale complète** :
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - Vérification explicite que `generic/ir-solver` n'a aucune dépendance native/ILP/IPC (`cargo tree -p collomatique-ir-solver` et, si la cible `wasm32-unknown-unknown` est installée, `cargo check --target wasm32-unknown-unknown -p collomatique-ir-solver`).
