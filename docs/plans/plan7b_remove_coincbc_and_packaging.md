# Plan 7b — Retrait complet de CoinCBC & adaptation des chaînes de build/packaging

*Branche cible : `new_solver` — Prérequis : Plan 7a terminé.*

---

## 1. Objectif et périmètre

Le Plan 7a a basculé l'intégralité de l'application GTK4 (`colloscopes/gtk4`) et de la pile Python (`colloscopes/python`, `python-runner`, `ui-text`, `e2e`) sur le moteur coopératif **IR + HiGHS *in-process***, supprimé `generic/strategies` et rompu toute dépendance de `generic/model-ir` et `colloscopes/*` envers `collomatique-ilp-modeler`.

Le **Plan 7b** achève la migration en **retirant définitivement CoinCBC** (bibliothèques C++, binaire, shim FFI, backend `ir-coop`, moitié ILP du RPC/sous-processus et dépendances système) partout dans le workspace et dans toutes les chaînes de build, de packaging, de CI et de documentation.

### 1.1 Inclus dans le Plan 7b

1. **Nouveau solveur par défaut `collo_highs` (`ColloHighsSolver`) dans `generic/ilp` et migration des derniers appelants de `ColloCbcSolver`** :
   - Implémentation de `generic/ilp/src/solvers/collo_highs.rs` (et sa suite de tests `collo_highs/tests.rs`) encapsulant `generic/collo-highs` pour tous les traits de `collomatique_ilp::solvers` (`Solver`, `SolverModel`, `WarmSolver`, `TimeLimitSolverModel`, `CallbackSolverModel`, `IncumbentTimeLimitSolverModel`, plus `solve_with_time_limits_and_control`).
   - Promotion de `collo_highs` en feature par défaut de `generic/ilp` (`default = ["collo_highs"]`).
   - Bascule de tous les tests et oracles ILP du workspace (`generic/ilp-modeler/tests/*`, `generic/model-ir/src/{ilp_tests,transform_tests}.rs`, `colloscopes/constraints-colloscopes/tests/*`, `colloscopes/property-tests/tests/property_ir_equivalence.rs`, `colloscopes/python/tests/module.rs`) et échange minimal dans `rooms/rooms` (`src/lib.rs` et `tests/schedule_errors.rs`).

2. **Nettoyage complet de `generic/ir-coop`, `colloscopes/constraints-colloscopes`, `colloscopes/python` et de l'UI `colloscopes/gtk4/src/editor/ir_solver/*`** :
   - Suppression de `generic/ir-coop/src/cbc_worker.rs`, `generic/ir-coop/tests/subprocess_coop.rs`, de l'enum `ExactBackend`, du paramètre `EngineExe` et des dépendances `collomatique-subprocesses`, `collomatique-time`, `collomatique-rpc*` de `generic/ir-coop`.
   - Suppression des alias `serde` hérités (`CbcOnly`, `cbc_warm_start_wait_ms`, `cbc_live_injection`, `cbc_disable_logging`, `cbc_disable_heuristics`, `cbc_incumbents_*`, `cbc_best_objective`, `CbcStatus`, `CbcLogLines`), jamais persistés dans un format de fichier.
   - Conversion de `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` en tests d'intégration standard (`#[test]`, suppression de `harness = false`, `--rpc-engine` et des dev-dépendances `collomatique-rpc*`).
   - Nettoyage des noms et fichiers hérités CBC dans `colloscopes/gtk4/src/editor/ir_solver/*` (`cbc_console.rs` → `exact_console.rs`, `CbcConsoleView` → `ExactConsoleView`, `CbcWorkerUi` → `ExactWorkerUi`, `CbcCardWidgets` → `ExactCardWidgets`, `CbcTabWidgets` → `ExactTabWidgets`, `WorkerMsg::{CbcStatus, CbcLogBatch}` → `WorkerMsg::{ExactStatus, ExactLogBatch}`, suppression des chaînes/libellés `"CoinCBC"` et `"sous-processus"`) ainsi que des commentaires/noms de tests dans `generic/ir-solver`.

3. **Retrait de la seule moitié ILP dans `generic/rpc`, `generic/subprocesses` et `generic/rpc-engine`** :
   - Suppression de `generic/rpc/src/solver_msg.rs` (`InitMsg::SolveIlp`, `CmdMsg::Solver`, `ResultMsg::SolverControl*`), `generic/subprocesses/src/ilp_solver.rs` (`SolverSubprocess`, `SolverControl`, `IlpSolverConfig`), `solve_ilp` et `src/tests.rs` dans `generic/rpc-engine`.
   - Retrait des dépendances `collomatique-ilp`, `collomatique-time` et `ordered-float` devenues inutiles dans ces trois crates.
   - **Préservation intégrale** de `--rpc-engine`, `Worker`, `Process`, `EngineExe`, `AppProtocol`, `NoApp` et de `colloscopes/rpc*`, toujours indispensables au REPL Python, à l'exécution de scripts Python hébergés et à l'installation de paquets dans GTK4.

4. **Suppression définitive de `generic/collo-cbc` et des backends hérités de `generic/ilp`** :
   - Suppression intégrale du crate `generic/collo-cbc/` (retiré de `Cargo.toml` racine).
   - Retrait des trois features héritées de `generic/ilp` : `collo_cbc`, `coin_cbc` et `good_lp` (ainsi que des dépendances `collo-cbc`, `coin_cbc`, `gag`, `good_lp`, car `good_lp` active par défaut `good_lp/coin_cbc` et `lp-solvers` qui appelle le binaire externe `cbc` — les supprimer garantit que `--all-features` et `Cargo.lock` n'ont plus aucune trace de CoinCBC).
   - **Point de synchronisation `Cargo.lock` ↔ `pkgs/flatpak/cargo-sources.json`** : l'Étape **7b.4** est la **seule étape** du plan qui modifie les crates externes crates.io dans `Cargo.lock` ; une pause explicite y est prévue pour exécuter `./pkgs/flatpak/generate-cargo-sources.sh` avant commit (exigé par le hook `pre-commit`).

5. **Adaptation complète des chaînes de build, packaging, CI et documentation** :
   - **Nix** : `pkgs/nix/collomatique.nix` et `pkgs/nix/collomatique-python.nix` (retrait de `cbc` et de `env.COLLOMATIQUE_DEFAULT_ENGINE`, ajout de `cmake` + `dontUseCmakeConfigure = true` dans `collomatique-python.nix`, conservation de `rustPlatform.bindgenHook` requis par `highs-sys`).
   - **Flatpak** : `pkgs/flatpak/fr.collomatique.Collomatique.yml` (retrait des 5 modules COIN-OR `coinutils`, `osi`, `clp`, `cgl`, `cbc` et de `/share/coin`, ajout de l'extension SDK `org.freedesktop.Sdk.Extension.llvm21` avec `LIBCLANG_PATH` pour `bindgen`/`highs-sys`).
   - **Windows** : `pkgs/windows/bootstrap.ps1` (ajout de `Kitware.CMake` et `LLVM.LLVM` requis par `highs-sys` / `bindgen`), `pkgs/windows/build.ps1` (retrait du téléchargement/déballage/renommage MSVC et `cbc.pc`, vérifications préalables `cmake` + `libclang`), `pkgs/windows/triplets/x64-collomatique.cmake` (retrait du bloc statique COIN-OR / lapack).
   - **CI GitHub Actions** : `.github/workflows/tests.yml` (`coinor-libcbc-dev coinor-cbc` → `cmake libclang-dev`), `.github/workflows/flatpak.yml` (nettoyage commentaire CBC) et `.github/workflows/windows.yml` (mise à jour du commentaire d'outils préinstallés sur `windows-latest`).
   - **Documentation** : `README.md` (solveur HiGHS, dépendances Ubuntu `cmake libclang-dev`, tableau des crates `generic/` à jour) et `docs/plans/solver_architecture_roadmap.md`.

### 1.2 Invariants à préserver

- **WASM pur Rust** : `generic/model-ir` et `generic/ir-solver` restent 100 % Rust pur et compilent sur `wasm32-unknown-unknown --all-features`. `colloscopes/constraints-colloscopes` utilise `collomatique-ilp` avec `default-features = false` en dépendances normales (et `collo_highs` uniquement en `[dev-dependencies]`) afin de préserver sa compatibilité `wasm32`.
- **`generic/collo-highs` OS-agnostique** : zéro dépendance OS (`libc`, PTY, signaux, sous-processus), prêt pour `wasm32-unknown-emscripten`.
- **Infrastructure RPC Python intacte** : `--rpc-engine` dans `colloscopes/gtk4/src/main.rs`, `Worker`, `Process`, `EngineExe`, `AppProtocol`, `colloscopes/rpc-colloscopes` et `colloscopes/rpc-engine-colloscopes` restent intacts et validés par `cargo e2e` et les tests de `colloscopes/gtk4` / `colloscopes/rpc-colloscopes`.
- **Projet annexe `rooms/*` gelé** : `rooms/constraints-rooms`, `rooms/rooms-model` et `generic/ilp-modeler/src/*` restent strictement intouchés ; seul l'échange minimal `ColloCbcSolver` → `ColloHighsSolver` est effectué dans `rooms/rooms/src/lib.rs`, `rooms/rooms/tests/schedule_errors.rs` et `generic/ilp-modeler/tests/*` pour que tout le workspace compile et reste vert sans CoinCBC.
- **`AGENTS.md` (UI GTK4 & parité `ops`/Python)** : aucun changement d'interaction panneau/modale, zéro bouton console dans la fenêtre solveur, aucune modification d'`UpdateOp`.
- **Confidentialité** : aucune mention de fichier `.collomatique` privé externe.

---

## 2. Inventaire synthétique des fichiers ajoutés, renommés et supprimés

### Fichiers ajoutés / renommés

| Emplacement | Rôle | Étape |
|---|---|---|
| `generic/ilp/src/solvers/collo_highs.rs` | Backend `ColloHighsSolver` / `ColloHighsBuiltModel` au-dessus de `collo-highs` | 7b.1 |
| `generic/ilp/src/solvers/collo_highs/tests.rs` | Suite de tests complète de `ColloHighsSolver` (portée depuis `collo_cbc/tests.rs`) | 7b.1 |
| `colloscopes/gtk4/src/editor/ir_solver/exact_console.rs` | Renommage propre de `cbc_console.rs` (`ExactConsoleView`, `MAX_EXACT_CONSOLE_LINES`) | 7b.2 |

### Fichiers / dossiers supprimés

| Emplacement | Motif | Étape |
|---|---|---|
| `generic/ir-coop/src/cbc_worker.rs` | Coordinateur sous-processus CoinCBC remplacé par `highs_worker.rs` | 7b.2 |
| `generic/ir-coop/tests/subprocess_coop.rs` | Tests d'intégration sous-processus CoinCBC (couverts en *in-process* par `highs_coop.rs`) | 7b.2 |
| `colloscopes/gtk4/src/editor/ir_solver/cbc_console.rs` | Remplacé par `exact_console.rs` | 7b.2 |
| `generic/rpc/src/solver_msg.rs` | Messages RPC ILP (`IlpSolveRequest`, `SolverMsg`, `SolverProgressData`, `SolverResultData`) | 7b.3 |
| `generic/subprocesses/src/ilp_solver.rs` | `SolverSubprocess`, `SolverControl`, `IlpSolverConfig` | 7b.3 |
| `generic/rpc-engine/src/tests.rs` | Tests unitaires exclusivement dédiés aux helpers de `solve_ilp` | 7b.3 |
| `generic/collo-cbc/` *(crate complet)* | Shim C++ CoinCBC retiré du workspace | 7b.4 |
| `generic/ilp/src/solvers/collo_cbc.rs` + `collo_cbc/tests.rs` | Ancien backend `collo_cbc` | 7b.4 |
| `generic/ilp/src/solvers/coin_cbc.rs` + `coin_cbc/tests.rs` | Ancien backend `coin_cbc` | 7b.4 |
| `generic/ilp/src/solvers/good_lp.rs` + `good_lp/tests.rs` | Ancien backend `good_lp` (tirait `coin_cbc` par défaut et le binaire `cbc`) | 7b.4 |

### Impact `Cargo.lock` & `pkgs/flatpak/cargo-sources.json`

| Étape | Effet sur `Cargo.lock` | Action `generate-cargo-sources.sh` |
|---|---|---|
| **7b.1** | Arête interne workspace uniquement (`collomatique-ilp → collo-highs`), 0 crate externe ajouté/retiré | Non requise |
| **7b.2** | Retrait d'arêtes internes workspace (`ir-coop`, `constraints-colloscopes`), 0 crate externe modifié | Non requise |
| **7b.3** | Retrait d'arêtes internes workspace (`rpc`, `subprocesses`, `rpc-engine`), 0 crate externe modifié | Non requise |
| **7b.4** | **Retrait de crates externes** (`coin_cbc`, `coin_cbc_sys`, `gag`, `good_lp`, `lp-solvers`, et leurs dépendances transitives devenues orphelines) + suppression de `collo-cbc` | **⚠️ PAUSE OBLIGATOIRE** : demander à l'utilisateur d'exécuter `./pkgs/flatpak/generate-cargo-sources.sh` avant le commit de 7b.4 |
| **7b.5** | Aucun changement `Cargo.lock` | Non requise |
| **7b.6** | Aucun changement `Cargo.lock` | Non requise |

---

## 3. Découpage en étapes atomiques (workflow Plan → Implémentation → Relecture → Commit)

Chaque étape est autonome, laisse le workspace entièrement compilable et vert sur ses tests, et fait l'objet d'un commit dédié.

---

### Étape 7b.1 — Ajout de `collo_highs` (`ColloHighsSolver`) dans `generic/ilp` et bascule de tous les appelants de `ColloCbcSolver`

**Objectif :** introduire `ColloHighsSolver` (au-dessus de `generic/collo-highs`) comme solveur par défaut de `generic/ilp`, puis basculer l'ensemble des tests, oracles et `rooms/rooms` hors de `ColloCbcSolver` tout en gardant temporairement `collo_cbc` opt-in pour `generic/rpc-engine` jusqu'à l'Étape 7b.4.

**Fichiers ajoutés :**
- `generic/ilp/src/solvers/collo_highs.rs`
- `generic/ilp/src/solvers/collo_highs/tests.rs`

**Fichiers modifiés :**
- `generic/ilp/Cargo.toml`
- `generic/ilp/src/solvers.rs`
- `generic/ilp/src/solvers/collo_cbc.rs` *(alignement temporaire de la borne `+ Send` sur `CallbackSolverModel` / `IncumbentTimeLimitSolverModel` jusqu'à son retrait à l'Étape 7b.4)*
- `generic/ilp/src/lib.rs` *(doc-test ligne 146)*
- `generic/ilp-modeler/tests/basic.rs`
- `generic/ilp-modeler/tests/bundle.rs`
- `generic/ilp-modeler/tests/filtering.rs`
- `generic/model-ir/src/ilp_tests.rs`
- `generic/model-ir/src/transform_tests.rs`
- `colloscopes/constraints-colloscopes/Cargo.toml` *(passage de `collomatique-ilp` à `default-features = false` en `[dependencies]` + `collomatique-ilp` en `[dev-dependencies]`)*
- `colloscopes/constraints-colloscopes/tests/common/mod.rs`
- `colloscopes/constraints-colloscopes/tests/group_lists_unification.rs`
- `colloscopes/constraints-colloscopes/tests/incompats_levels.rs`
- `colloscopes/constraints-colloscopes/tests/ir_equivalence.rs`
- `colloscopes/constraints-colloscopes/tests/solve_config_ir.rs`
- `colloscopes/gtk4/Cargo.toml` *(passage de `collomatique-ilp` à `default-features = false` — seul `editor/diagnostics.rs` importe `collomatique_ilp::{Problem, UsableData, mat_repr::ProblemRepr}`)*
- `colloscopes/property-tests/tests/property_ir_equivalence.rs`
- `colloscopes/python/Cargo.toml` *(commentaire `[dev-dependencies]`)*
- `colloscopes/python/tests/module.rs`
- `rooms/rooms/src/lib.rs`
- `rooms/rooms/tests/schedule_errors.rs`

**Spécification détaillée :**

1. **Manifest & traits de `generic/ilp`** :
   - Dans `generic/ilp/Cargo.toml` :
     - Ajouter `collo-highs = { path = "../../generic/collo-highs", optional = true }`.
     - Ajouter la feature `collo_highs = ["dep:collo-highs"]` et passer `default = ["collo_highs"]` (les features `collo_cbc`, `coin_cbc`, `good_lp` restent temporairement définies en opt-in jusqu'à l'Étape 7b.4 afin que `generic/rpc-engine` continue de compiler sans modification à cette étape).
   - Dans `generic/ilp/src/solvers.rs` :
     - Exporter `#[cfg(feature = "collo_highs")] pub mod collo_highs;` et mettre à jour le doc-comment de module (`collo_highs` par défaut).
     - Ajouter la borne `+ Send` sur la closure `F` de `CallbackSolverModel::solve_with_callback` et `IncumbentTimeLimitSolverModel::solve_with_time_limits` :
       ```rust
       where
           F: FnMut(&Self::Progress) -> bool + Send;
       ```
       **Justification de sûreté :** `collo_highs::HighsModel::solve_with_control` exige `FProgress: Send` parce que HiGHS peut invoquer les callbacks depuis ses threads internes lorsque `threads > 1`. Tous les appelants du workspace passent déjà des closures `Send` (vérifié : `common/mod.rs`, `incompats_levels.rs`, `property_ir_equivalence.rs`, `rpc-engine`, tests de `ilp`). Aligner la même borne `+ Send` sur les impls temporaires de `generic/ilp/src/solvers/collo_cbc.rs` jusqu'à sa suppression à l'Étape 7b.4.

2. **Conception de `generic/ilp/src/solvers/collo_highs.rs`** :
   - **`pub struct ColloHighsSolver`** :
     - Champs : `disable_logging: bool`, `disable_heuristics: bool`, `threads: Option<usize>`.
     - Constructeurs / builders :
       - `new() -> Self` (`Default`) : `disable_logging: true`, `disable_heuristics: false`, `threads: Some(1)`. Le choix `Some(1)` par défaut évite la sur-souscription CPU lorsque `cargo test` exécute des dizaines de tests ILP en parallèle tout en garantissant le déterminisme ; `with_threads(mut self, threads: Option<usize>) -> Self` permet d'activer le multicoeur à la demande (ex. `None` = auto HiGHS ou `Some(n)`).
       - `with_disable_logging(disable_logging: bool) -> Self` (compatibilité directe avec `rooms/rooms`).
       - `with_disable_heuristics(mut self, disable_heuristics: bool) -> Self`.
   - **Construction CSR & bornes inversées (`build_model_internal`)** :
     - Extrait `var_order: Vec<V>`, `col_indices: HashMap<V, usize>`, `col_lower`, `col_upper`, `var_types`, `col_cost`, `sense`, `obj_constant`, puis parcourt `problem.get_constraints()` en CSR (`row_bounds`, `row_starts`, `col_indices`, `values`, en sautant les coefficients `0.0` et en normalisant `-0.0` → `+0.0` sur le membre de droite `rhs = if c.get_constant() == 0.0 { 0.0 } else { -c.get_constant() }`).
     - **Cas limite bornes inversées (`lb > ub`)** : `ProblemBuilder::build()` autorise une variable avec `min(5.0).max(2.0)` (problème trivialement infaisable), alors que `HighsModel::from_csr()` retourne `Err(HighsError::InvalidModel(...))`. Ne **jamais** paniquer avec `.expect(...)` sur ce cas : stocker `model: Option<collo_highs::HighsModel>` dans `ColloHighsBuiltModel` ; dès qu'une colonne a `lb > ub` (ou bornes vides), stocker `model: None` et retourner proprement `None` / `ControlledSolveStatus::Infeasible` (sans lancer HiGHS).
     - Warm-start (`WarmSolver::build_warm_model`) : projette `hint` dans `col_indices` (0.0 par défaut pour variables absentes), et appelle `let _ = model.set_initial_solution(&values);` uniquement si `model` est `Some` et que toutes les valeurs sont finies (contrat *best-effort* de `WarmSolver`).
   - **Invariant `obj_constant` critique (différence clé avec CoinCBC)** :
     - Contrairement à CoinCBC qui renvoyait des bornes non décalées, **`collo-highs` inclut déjà `obj_constant`** dans `HighsProgress::{dual_bound, primal_bound}` et `HighsSolution::{obj_value, best_bound}` (passé via `Highs_passMip`). **Ne jamais ajouter une seconde fois `obj_constant` !**
   - **`Progress<V>`** :
     - Implémente `ProgressBounds`, `ProgressStats`, `ProgressIncumbentInfo`, `ProgressIncumbentData<V>`.
     - Initialisation de `best_bound` selon le sens d'optimisation : `-f64::INFINITY` pour `ObjectiveSense::Minimize`, `+f64::INFINITY` pour `ObjectiveSense::Maximize`.
     - `update_from(&mut self, raw: &collo_highs::HighsProgress, col_indices: &HashMap<V, usize>, problem: &Problem<V, C, P>)` :
       - Met à jour `best_bound` lorsque `raw.dual_bound` est `Some(b)`.
       - Met à jour `nodes = raw.node_count`.
       - Réinitialise `incumbent_is_fresh = false` à chaque événement ; si `raw.incumbent_is_fresh` et `let Some(sol) = &raw.solution`, reconstruit `cfg_data: ConfigData<V>`, calcule `obj = raw.primal_bound.unwrap_or_else(|| problem.get_objective().eval(&cfg_data))` (repli sûr si `primal_bound == None` sur un événement `ImprovingSolution`), incrémente `solutions`, met à jour `best_objective`, `incumbent`, `incumbent_config` et pose `incumbent_is_fresh = true`.
   - **Logging** :
     - `HighsModel` n'écrit jamais sur stdout directement ; lorsque `!self.disable_logging`, `on_log` fait `println!("{line}")` (préserve les logs console attendus par `rooms/rooms/src/lib.rs:386`), et reste no-op avec `disable_logging: true` sinon.
   - **Implémentations de traits sur `ColloHighsBuiltModel` & table exhaustive de statuts** :
     - `Solver` & `WarmSolver` sur `ColloHighsSolver`.
     - **Mappage exhaustif `HighsStatus` → `ControlledSolveStatus`** et garde sur `reconstruct_config` :
       - `HighsStatus::Optimal` → `ControlledSolveStatus::Optimal`
       - `HighsStatus::Infeasible` → `ControlledSolveStatus::Infeasible` (`config: None`)
       - `HighsStatus::Stopped(collo_highs::StopReason::TimeLimit)` → `ControlledSolveStatus::Stopped(StopReason::TimeLimit)`
       - `HighsStatus::Stopped(collo_highs::StopReason::UserInterrupt)` → `ControlledSolveStatus::Stopped(if callback_stopped { StopReason::Callback } else { limit_stop.unwrap_or(StopReason::Callback) })`
       - `HighsStatus::Stopped(IterationLimit | SolutionLimit | ObjectiveBound | ObjectiveTarget)` → `ControlledSolveStatus::Stopped(StopReason::Callback)`
       - `HighsStatus::Stopped(MemoryLimit | Unbounded | UnboundedOrInfeasible | Other(_)) | HighsStatus::Error` → `ControlledSolveStatus::Error` (`config: None` ; ne **jamais** confondre `UnboundedOrInfeasible` avec `Infeasible` ni renvoyer un primal sur un statut d'erreur/non-borné).
     - `SolverModel::solve` : si `self.model` est `None`, renvoie `None` ; sinon résout (via `solve_with_control` si `!disable_logging`, `solve` sinon), retourne `None` sur `Infeasible` / `Error` / `Unbounded` / `UnboundedOrInfeasible`, et reconstruit `FeasibleConfig` via `reconstruct_config` (vérification de faisabilité + assertion en cas de `HighsStatus::Optimal` incohérent avec `TOLERANCE`).
     - `TimeLimitSolverModel::solve_with_time_limit` : si `self.model` est `None`, renvoie `TimeLimitSolution { config: None, time_limit_reached: false }` ; sinon passe directement `time_limit_secs = time_limit.duration().map(|d| d.as_secs_f64())` dans `HighsOptions` (respect strict du délai dès le presolve/LP racine), applique la même garde `None` sur `Infeasible` / `Error` / `Unbounded` / `UnboundedOrInfeasible`, et positionne `time_limit_reached = matches!(sol.status, HighsStatus::Stopped(collo_highs::StopReason::TimeLimit))`.
     - `solve_with_time_limits_and_control` : si `self.model` est `None`, renvoie `ControlledSolveSolution { status: ControlledSolveStatus::Infeasible, config: None, best_bound: None }`. Sinon combine `time_limit_secs` natif HiGHS + `SolveDeadlines` coopératif (pour `incumbent_time_limit`) et relais de `ControlResponse` :
       - **Injection à chaud sur tous les `ProgressKind`** : ne **PAS** filtrer `resp.inject_incumbent` sur `raw.kind == ProgressKind::UserSolutionQuery` ! `collo-highs` met déjà en tampon `inject_incumbent` dans `CallbackInner::pending_injection` quel que soit le `ProgressKind` et le transmet automatiquement au prochain `UserSolutionQuery`. Comme `collomatique_ilp::solvers::collo_highs::Progress<V>` n'expose pas `ProgressKind` (et que les appelants/tests émettent un `ControlResponse::inject_and_continue(...)` ponctuel ex. sur `nodes() >= 5`), `ColloHighsBuiltModel` doit relayer `resp.inject_incumbent` (remappé via `map_config_data_to_cols`, filtré pour n'accepter que des vecteurs 100 % finis) **sur chaque `ProgressKind`**.
     - `CallbackSolverModel::solve_with_callback` et `IncumbentTimeLimitSolverModel::solve_with_time_limits` : délèguent à `solve_with_time_limits_and_control`.
   - **Tests (`generic/ilp/src/solvers/collo_highs/tests.rs`)** :
     - Porter l'ensemble des scénarios pertinents de `collo_cbc/tests.rs` : résolution optimale, infaisable, bornes inversées (`lb > ub` sans panique), warm-start complet & partiel, `solve_with_callback` (sans arrêt, arrêt au 1er incumbent, faisabilité de `incumbent_data`, fraîcheur `incumbent_is_fresh`), `solve_with_time_limit` (sans limite & avec limite), `solve_with_time_limits` + `SolveDeadlines`, accord `obj_constant != 0` en minimisation et maximisation, `solve_with_time_limits_and_control` (remappage injection à chaud sur `nodes() >= N` & mappage statuts), modèle vide (`0` variables) et LP pur (variables continues).

3. **Bascule de tous les appelants de `ColloCbcSolver` vers `ColloHighsSolver`** :
   - `generic/ilp/src/lib.rs` (doc-test) : `solvers::collo_cbc::ColloCbcSolver::new()` → `solvers::collo_highs::ColloHighsSolver::new()`.
   - `generic/ilp-modeler/tests/{basic.rs, bundle.rs, filtering.rs}` : remplacer `collo_cbc::ColloCbcSolver` par `collo_highs::ColloHighsSolver`.
   - `generic/model-ir/src/{ilp_tests.rs, transform_tests.rs}` : idem + commentaires.
   - `colloscopes/constraints-colloscopes/Cargo.toml` : `collomatique-ilp = { path = "../../generic/ilp", default-features = false }` dans `[dependencies]`, et `collomatique-ilp = { path = "../../generic/ilp" }` dans `[dev-dependencies]`.
   - `colloscopes/constraints-colloscopes/tests/{common/mod.rs, group_lists_unification.rs, incompats_levels.rs, ir_equivalence.rs, solve_config_ir.rs}` : remplacer `collo_cbc::ColloCbcSolver` par `collo_highs::ColloHighsSolver` et mettre à jour les commentaires.
   - `colloscopes/gtk4/Cargo.toml` : `collomatique-ilp = { path = "../../generic/ilp", default-features = false }`.
   - `colloscopes/property-tests/tests/property_ir_equivalence.rs` : remplacer `collo_cbc::ColloCbcSolver` par `collo_highs::ColloHighsSolver`.
   - `colloscopes/python/tests/module.rs` : renommer `a_model_mps_export_preserves_polarity_and_solves_with_cbc` → `a_model_mps_export_preserves_polarity_and_solves_with_highs` et utiliser `ColloHighsSolver`. Mettre à jour le commentaire `[dev-dependencies]` dans `colloscopes/python/Cargo.toml`.
   - `rooms/rooms/src/lib.rs` (3 occurrences : lignes 149, 279, 386) et `rooms/rooms/tests/schedule_errors.rs` (1 import + 11 appels `with_disable_logging(true)`) : échange minimal `collo_cbc::ColloCbcSolver` → `collo_highs::ColloHighsSolver` (zéro autre changement dans `rooms/*`).

**Tests & validation Étape 7b.1 :**
- `cargo fmt --all --check`
- `cargo test -p collomatique-ilp --doc`
- `cargo test -p collomatique-ilp`
- `cargo test -p collomatique-ilp-modeler -p collomatique-model-ir`
- `cargo test -p collomatique-constraints-colloscopes -p collomatique-python`
- `cargo test -p collomatique-rooms -p collomatique-constraints-rooms`
- `cargo test -p collomatique-property-tests --features fuzz --no-run`
- `cargo check --workspace --all-targets`
- `cargo check -p collomatique-model-ir -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`

---

### Étape 7b.2 — Retrait de `ExactBackend::CoinCbc`, `cbc_worker.rs` et `EngineExe` dans `generic/ir-coop` + nettoyage HiGHS-only (`constraints-colloscopes`, `python`, `gtk4/ir_solver`, `ir-solver`)

**Objectif :** supprimer définitivement le backend CoinCBC de `generic/ir-coop`, retirer la dépendance de `ir-coop` envers `collomatique-subprocesses`/`collomatique-time`/`collomatique-rpc*`, convertir `ir_coop_real.rs` en tests standard sans `--rpc-engine`, et nettoyer tous les noms, types et libellés résiduels liés à CBC dans `colloscopes/gtk4/src/editor/ir_solver/*` et `generic/ir-solver`.

**Fichiers ajoutés / renommés :**
- `colloscopes/gtk4/src/editor/ir_solver/exact_console.rs` *(renommage de `cbc_console.rs`)*

**Fichiers supprimés :**
- `generic/ir-coop/src/cbc_worker.rs`
- `generic/ir-coop/tests/subprocess_coop.rs`
- `colloscopes/gtk4/src/editor/ir_solver/cbc_console.rs`

**Fichiers modifiés :**
- `generic/ir-coop/Cargo.toml`
- `generic/ir-coop/src/lib.rs`
- `generic/ir-coop/src/config.rs`
- `generic/ir-coop/src/error.rs`
- `generic/ir-coop/src/exact_common.rs`
- `generic/ir-coop/src/highs_worker.rs`
- `generic/ir-coop/src/telemetry.rs`
- `generic/ir-coop/tests/highs_coop.rs`
- `generic/ir-solver/src/portfolio.rs` *(doc-comments + nom de test `cooperative_zero_heuristic_workers_exact_only_mode`)*
- `generic/ir-solver/src/types.rs` *(doc-comments)*
- `colloscopes/constraints-colloscopes/Cargo.toml`
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/src/ir_solve.rs`
- `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`
- `colloscopes/python/src/data.rs`
- `colloscopes/python/src/solve.rs`
- `colloscopes/gtk4/src/editor/ir_solver/mod.rs`
- `colloscopes/gtk4/src/editor/ir_solver/candidates.rs`
- `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`
- `colloscopes/gtk4/src/editor/ir_solver/convergence_chart.rs` *(commentaires & nom de test `exact_only_dual_without_primal_and_non_positive_scores`)*
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`
- `colloscopes/gtk4/src/editor/ir_solver/solver_config_dialog.rs` *(vérifier tests sans référence CoinCBC obsolète)*
- `colloscopes/gtk4/src/editor/ir_solver/worker_views.rs`

**Spécification détaillée :**

1. **`generic/ir-coop` (100 % *in-process* HiGHS, zéro sous-processus)** :
   - `Cargo.toml` : retirer `collomatique-subprocesses` et `collomatique-time` de `[dependencies]`, retirer `collomatique-rpc-engine` et `collomatique-rpc` de `[dev-dependencies]`, et supprimer la section `[[test]] name = "subprocess_coop"`.
   - Supprimer `src/cbc_worker.rs` et `tests/subprocess_coop.rs`.
   - `src/error.rs` : retirer `use collomatique_subprocesses::WorkerSpawnError;` et la variante `CooperativeSolveError::SubprocessSpawn`.
   - `src/config.rs` :
     - Supprimer l'enum `ExactBackend` (désormais redondante : HiGHS est l'unique backend exact).
     - Retirer `pub exact_backend: ExactBackend` de `CooperativeConfig`, ainsi que les alias `serde` hérités (`CbcOnly`, `cbc_warm_start_wait_ms`, `cbc_live_injection`, `cbc_disable_logging`, `cbc_disable_heuristics`).
     - Simplifier `resolve_engine_slots` en retirant le paramètre `backend: ExactBackend` :
       ```rust
       pub fn resolve_engine_slots(
           mode: EngineMode,
           total_threads: Option<usize>,
           heuristic_workers_override: Option<usize>,
           exact_threads_override: Option<usize>,
           available_cpus: usize,
       ) -> EngineSlotPlan
       ```
     - Mettre à jour les tests unitaires de `config.rs` (supprimer `exact_backend_default_and_display_name` et les cas `CoinCbc` de la matrice `resolve_engine_slots`).
   - `src/telemetry.rs` :
     - Retirer `pub backend: ExactBackend` et `ExactTelemetry::new(backend)` (utiliser `ExactTelemetry::default()`).
     - Retirer les alias `serde` hérités (`cbc_incumbents_received`, `cbc_incumbents_accepted`, `cbc_best_objective`, `CbcStatus`, `CbcLogLines`).
     - Mettre à jour les tests de `telemetry.rs` (`normalize_exact_log_line` avec exemple HiGHS, `serde_round_trip_and_default_compat` sans alias CoinCBC).
   - `src/exact_common.rs` :
     - Retirer `use collomatique_time::TimeLimit;`, `ResidualBudget::to_cbc_time_limit`, `compute_residual_time_limit`, `PreparedExactProblem::cbc_time_limit`, et le paramètre `backend: ExactBackend` de `handle_exact_failure` (libellé direct `"HiGHS"` dans `handle_exact_failure` et `finalize_exact_result`).
     - Dans `prepare_exact_problem`, remplacer `let Some(cbc_time_limit) = budget.to_cbc_time_limit()` par `if budget.is_exhausted() { ... return Ok(PhaseOutcome::EarlyExit); }`.
     - Mettre à jour les tests unitaires de `exact_common.rs`.
   - `src/highs_worker.rs` : adapter aux signatures simplifiées (`ExactTelemetry::default()`, plus de `cbc_time_limit` ni `ExactBackend::Highs`).
   - `src/lib.rs` :
     - Retirer `mod cbc_worker;`, `pub use collomatique_subprocesses::EngineExe;`, `ExactBackend` des réexports.
     - Retirer le paramètre `engine: &EngineExe` des 3 points d'entrée `solve_ir_cooperative_with_telemetry`, `solve_ir_cooperative_with_events` et `solve_ir_cooperative`.
     - Appeler directement `highs_worker::run_highs_coordinator(...)` sans `match config.exact_backend`.
     - Mettre à jour les tests unitaires de `src/lib.rs` et les tests d'intégration de `tests/highs_coop.rs` (supprimer `bogus_engine_exe()` et `exact_backend: ExactBackend::Highs`).

2. **`colloscopes/constraints-colloscopes` & `colloscopes/python`** :
   - `colloscopes/constraints-colloscopes/Cargo.toml` : retirer `collomatique-rpc-engine`, `collomatique-rpc` de `[dev-dependencies]` et supprimer `[[test]] name = "ir_coop_real" harness = false`.
   - `colloscopes/constraints-colloscopes/src/lib.rs` : retirer `EngineExe` et `ExactBackend` des réexports de `collomatique_ir_coop`.
   - `colloscopes/constraints-colloscopes/src/ir_solve.rs` : retirer `engine: &EngineExe` des 3 façades `solve_configured_ir_cooperative{,_with_events,_with_telemetry}` et mettre à jour le test `cooperative_facade_heuristic_only_and_validation`.
   - `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` :
     - Supprimer le harnais custom (`main`, `parse_cli_args`, `--rpc-engine`, `TESTS`) et tous les anciens tests/benchmarks CoinCBC (`hogwarts_fixed_hybrid_and_cbc_only`, `fixtures_optimal_and_infeasible_proofs`, `synthetics_48s_and_tight_33s_hybrid_cooperation`, `telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture`, `bench_highs_vs_cbc`).
     - Transformer les 4 tests HiGHS en `#[test]` standard (`highs_fixtures_optimal_and_infeasible_proofs`, `highs_hogwarts_fixed_hybrid_telemetry_and_logs`, `highs_tight_coupled_33s_hybrid_proves_optimal`, `highs_default_auto_multicore_preset`), en y ajoutant la couverture du fixture `synthetics_48s` (en mode hybride HiGHS) si elle n'est pas déjà couverte, et remplacer le benchmark A/B par un unique `#[test] #[ignore] fn bench_highs_cooperative()` comparant `HeuristicOnly` / `ExactOnly` / `HybridCooperative` (lancement : `cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real bench_highs_cooperative -- --ignored --nocapture`).
   - `colloscopes/python/src/data.rs` : retirer `ExactBackend` de l'import, de `to_cooperative_config`, de `resolve_engine_slots(...)` et des tests unitaires.
   - `colloscopes/python/src/solve.rs` : retirer `EngineExe` de l'import et `&EngineExe::Current` de l'appel à `solve_configured_ir_cooperative_with_telemetry`.

3. **Nettoyage complet de `colloscopes/gtk4/src/editor/ir_solver/*` et `generic/ir-solver`** :
   - `cbc_console.rs` → **`exact_console.rs`** (et `mod.rs` : `pub mod exact_console;`) :
     - Renommer `MAX_CBC_CONSOLE_LINES` → `MAX_EXACT_CONSOLE_LINES`, `CbcConsoleView` → `ExactConsoleView`, nettoyer les doc-comments et chaînes de tests (`"Cbc line"` → `"HiGHS line"`).
   - `candidates.rs` :
     - Remplacer `CandidateOrigin::Exact(ExactBackend)` par la variante unitaire `CandidateOrigin::Exact` (`short_label` → `"HiGHS"`).
     - Simplifier `CandidateOrigin::from_incumbent_source(source: IncumbentSource) -> Self` (retire le paramètre `exact_backend`).
     - Mettre à jour les tests unitaires de `candidates.rs`.
   - `config_extension.rs` :
     - Retirer `ExactBackend` de l'import, de `resolve_engine_slots(...)`, de `to_cooperative_config` et des tests unitaires.
   - `worker_views.rs` :
     - Renommer les types/constantes/fonctions hérités CBC :
       - `CBC_PREVIEW_MAX_CHARS` → `EXACT_PREVIEW_MAX_CHARS`
       - `CBC_PHASE_CSS_CLASSES` → `EXACT_PHASE_CSS_CLASSES`
       - `format_cbc_phase` → `format_exact_phase`
       - `cbc_phase_css_class` → `exact_phase_css_class`
       - `format_cbc_card_preview` → `format_exact_card_preview`
       - `CbcDisplayMetrics` → `ExactDisplayMetrics` (champs `cbc_solutions` → `exact_solutions`, `cbc_best_objective` → `exact_best_objective`)
       - `format_cbc_metrics` → `format_exact_metrics`
       - `CbcCardWidgets` → `ExactCardWidgets`
       - `CbcTabWidgets` → `ExactTabWidgets` (champs `cbc_solutions_val` → `exact_solutions_val`, `cbc_best_val` → `exact_best_val`)
       - `CbcWorkerUi` → `ExactWorkerUi`
     - Simplifier `ExactUiLabels` : supprimer `for_backend(ExactBackend)` et toute branche `"CoinCBC"` / `"sous-processus"`, exposer directement les libellés HiGHS (`ExactUiLabels::HIGHS` ou méthodes sans paramètre `backend` : `format_detail_header(exact_threads)`, `format_card_title(exact_threads)`).
     - Simplifier `format_exact_card_preview` (supprimer le branchement sur `ExactBackend::CoinCbc`).
     - Mettre à jour tous les tests unitaires de `worker_views.rs`.
   - `dialog.rs` :
     - Retirer `EngineExe` et `ExactBackend` de l'import, du paramètre `engine: EngineExe` de `run_worker(...)`, de `Dialog`, de `format_engine_mode_summary` et de `finalize_pending_exact_detail`.
     - Renommer `CBC_CARD_PREVIEW_LINES` → `EXACT_CARD_PREVIEW_LINES`, `WorkerMsg::CbcStatus` → `WorkerMsg::ExactStatus`, `WorkerMsg::CbcLogBatch` → `WorkerMsg::ExactLogBatch`, `last_cbc_phase` → `last_exact_phase`, `cbc_telemetry` → `exact_telemetry`, `cbc_console_buf` → `exact_console_buf`, `cbc_console_synced` → `exact_console_synced`, `cbc_ui` → `exact_ui`, `sync_cbc_console_to_tab` → `sync_exact_console_to_tab`, `refresh_cbc_card` → `refresh_exact_card`, `refresh_cbc_tab` → `refresh_exact_tab`, `finalize_pending_cbc_telemetry` → `finalize_pending_exact_telemetry`.
     - Mettre à jour les tests unitaires de `dialog.rs` et `convergence_chart.rs` (commentaires + test `exact_only_dual_without_primal_and_non_positive_scores`).
   - `generic/ir-solver/src/{portfolio.rs, types.rs}` : nettoyer les commentaires mentionnant CoinCBC / `CbcOnly` et renommer le test `cooperative_zero_heuristic_workers_cbc_only_mode` → `cooperative_zero_heuristic_workers_exact_only_mode`.

**Tests & validation Étape 7b.2 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-ir-solver -p collomatique-ir-coop -p collomatique-constraints-colloscopes -p collomatique-python -p collomatique-gtk4 --no-deps --all-targets -- -D warnings`
- `cargo test -p collomatique-ir-solver`
- `cargo test -p collomatique-ir-coop --all-features`
- `cargo test -p collomatique-constraints-colloscopes`
- `cargo test -p collomatique-python`
- `cargo test -p collomatique-gtk4 --lib`
- `cargo check --workspace --all-targets`
- `cargo check -p collomatique-model-ir -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`

---

### Étape 7b.3 — Retrait de la moitié ILP de `generic/rpc`, `generic/subprocesses` et `generic/rpc-engine`

**Objectif :** supprimer toute la plomberie RPC et sous-processus dédiée aux jobs ILP (`SolveIlp`, `SolverSubprocess`, `solve_ilp`), tout en conservant intacte l'infrastructure générique (`--rpc-engine`, `Worker`, `Process`, `EngineExe`, `AppProtocol`, `NoApp`, `colloscopes/rpc*`) utilisée par le REPL Python, les scripts Python hébergés et l'installateur de paquets GTK4.

**Fichiers supprimés :**
- `generic/rpc/src/solver_msg.rs`
- `generic/subprocesses/src/ilp_solver.rs`
- `generic/rpc-engine/src/tests.rs`

**Fichiers modifiés :**
- `generic/rpc/Cargo.toml`
- `generic/rpc/src/lib.rs`
- `generic/subprocesses/Cargo.toml`
- `generic/subprocesses/src/lib.rs`
- `generic/subprocesses/src/worker.rs` *(nettoyage doc-comments mentionnant CBC / ILP)*
- `generic/rpc-engine/Cargo.toml`
- `generic/rpc-engine/src/lib.rs`
- `colloscopes/rpc-colloscopes/src/lib.rs` *(mise à jour doc-comment en tête)*
- `colloscopes/rpc-engine-colloscopes/src/lib.rs` *(mise à jour doc-comment de `run_rpc_engine`)*
- `colloscopes/gtk4/src/editor/python_repl.rs` *(retrait du bras `CmdMsg::Solver(_) => {}` ligne 418)*
- `colloscopes/gtk4/src/editor/run_python_script.rs` *(retrait du bras `CmdMsg::Solver(_) => {}` ligne 466)*
- `colloscopes/gtk4/src/windows_stdio.rs` *(mise à jour commentaires lignes 19 et 46 mentionnant CBC)*

**Spécification détaillée :**

1. **`generic/rpc`** :
   - Supprimer `generic/rpc/src/solver_msg.rs`.
   - Dans `generic/rpc/Cargo.toml` : retirer `collomatique-ilp`, `collomatique-time` et `ordered-float` (conserver `serde`, `serde_json`, `thiserror`, `interprocess`).
   - Dans `generic/rpc/src/lib.rs` :
     - Retirer `use ordered_float::OrderedFloat;`, `pub mod solver_msg;` et `pub use solver_msg::{...};`.
     - Retirer `InitMsg::SolveIlp(SerializedIlpProblem)`, `CmdMsg::Solver(SolverMsg)`, `ResultMsg::SolverControl(bool)` et `ResultMsg::SolverControlWithIncumbent { .. }`.
     - Conserver `AppProtocol`, `NoApp`, `NoAppMsg` (utilisé par `send_graceful_exit()`), `InitMsg::App`, `CmdMsg::App`, `ResultMsg::{InvalidMsg, Ack, GlobalError, App}`, `CompleteCmdMsg::{CmdMsg, GracefulExit}`, `RpcDecodeError`, `RpcError`, `connect_channel`, `receive_init`, `send_command`, `send_graceful_exit`.
     - Remplacer les anciens tests unitaires `SolverControl*` / `SolverProgressData` par un test de round-trip JSON sur `CompleteCmdMsg::<NoApp>::GracefulExit`, `ResultMsg::<NoApp>::{Ack, InvalidMsg, GlobalError}`, et le rejet de `NoAppMsg` à la désérialisation.
     - Mettre à jour les doc-comments de tête (protocole transport + enveloppes génériques pour `AppProtocol`, sans mention de jobs ILP).

2. **`generic/subprocesses`** :
   - Supprimer `generic/subprocesses/src/ilp_solver.rs`.
   - Dans `generic/subprocesses/Cargo.toml` : retirer `collomatique-ilp`, `collomatique-time` et `ordered-float` (conserver `collomatique-rpc`, `thiserror`, `portable-pty`, `libc`, `windows-sys`).
   - Dans `generic/subprocesses/src/lib.rs` : retirer `pub mod ilp_solver;` et `pub use ilp_solver::{...};` (conserver `RpcDecodeError`, `process::*`, `worker::*` dont `EngineExe` et `Worker`).
   - Dans `generic/subprocesses/src/worker.rs` : nettoyer les doc-comments mentionnant "CBC's C++ output" et "a channel that only runs an ILP" (sans changer aucun comportement), passer `pub(crate) fn send_via_rpc` en `fn send_via_rpc` privé (son seul appelant externe était `ilp_solver.rs`) et mettre à jour son doc-comment qui mentionnait un appelant `NoApp` hors module.

3. **`generic/rpc-engine`** :
   - Supprimer `generic/rpc-engine/src/tests.rs` (100 % de ses tests couvraient `ProgressThrottle`, `valid_dual_bound`, `decode_control_response`, `finalize_best_bound`, `map_controlled_status`, `encode_finite_solution` — tous privés à `solve_ilp`).
   - Dans `generic/rpc-engine/Cargo.toml` : retirer `collomatique-ilp` et `ordered-float` (conserver `collomatique-rpc`, `anyhow`, `libc` sur Unix).
   - Dans `generic/rpc-engine/src/lib.rs` :
     - Retirer `#[cfg(test)] mod tests;`, `ProgressThrottle`, `DUAL_BOUND_SENTINEL`, `valid_dual_bound`, `encode_finite_values`, `encode_finite_solution`, `map_controlled_status`, `decode_control_response`, `finalize_best_bound`, `fn solve_ilp`.
     - Conserver `send_exit` et `run_engine<P, F>` (dont la réinitialisation `libc::signal(libc::SIGHUP, libc::SIG_DFL)` sur Unix — mettre à jour le commentaire en retirant l'exemple "a future CBC build" → "a linked C library or embedded Python interpreter").
     - `match init_msg { InitMsg::App(app) => app_handler(app)? }` (ou `let InitMsg::App(app) = init_msg;`).

4. **Appelants GTK4 & doc-comments résiduels** :
   - `colloscopes/gtk4/src/editor/python_repl.rs:418` et `colloscopes/gtk4/src/editor/run_python_script.rs:466` : supprimer le bras `CmdMsg::Solver(_) => {}` (devenu invalide après suppression de `CmdMsg::Solver`).
   - `colloscopes/rpc-colloscopes/src/lib.rs`, `colloscopes/rpc-engine-colloscopes/src/lib.rs`, `colloscopes/gtk4/src/windows_stdio.rs` : nettoyer les commentaires obsolètes mentionnant des jobs ILP ou CBC.

**Tests & validation Étape 7b.3 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-rpc -p collomatique-subprocesses -p collomatique-rpc-engine -p collomatique-rpc-colloscopes -p collomatique-rpc-engine-colloscopes -p collomatique-gtk4 --no-deps --all-targets -- -D warnings`
- `cargo test -p collomatique-rpc -p collomatique-subprocesses -p collomatique-rpc-engine -p collomatique-rpc-colloscopes`
- `cargo test -p collomatique-gtk4 --lib`
- `cargo e2e` *(valide en conditions réelles `--rpc-engine`, scripts Python hébergés et REPL)*
- `cargo check --workspace --all-targets`

---

### Étape 7b.4 — Suppression définitive de `generic/collo-cbc` et des backends hérités de `generic/ilp` *(⚠️ modification `Cargo.lock`)*

**Objectif :** supprimer définitivement le crate `generic/collo-cbc` ainsi que les 3 features héritées de `generic/ilp` (`collo_cbc`, `coin_cbc`, `good_lp`), afin d'éliminer toute dépendance directe ou transitive envers CoinCBC dans le workspace, `Cargo.lock` et `pkgs/flatpak/cargo-sources.json`.

**Fichiers / dossiers supprimés :**
- `generic/collo-cbc/` *(tout le dossier : `Cargo.toml`, `build.rs`, `cpp/*`, `src/*`, `examples/*`, `tests/*`)*
- `generic/ilp/src/solvers/collo_cbc.rs`
- `generic/ilp/src/solvers/collo_cbc/tests.rs`
- `generic/ilp/src/solvers/coin_cbc.rs`
- `generic/ilp/src/solvers/coin_cbc/tests.rs`
- `generic/ilp/src/solvers/good_lp.rs`
- `generic/ilp/src/solvers/good_lp/tests.rs`

**Fichiers modifiés :**
- `Cargo.toml` *(racine)*
- `generic/ilp/Cargo.toml`
- `generic/ilp/src/solvers.rs`
- `generic/ilp/src/lib.rs` *(nettoyage doc-comment ligne 42–45 si mention de `coinc_cbc`)*
- `Cargo.lock` *(mis à jour automatiquement par Cargo)*
- `pkgs/flatpak/cargo-sources.json` *(régénéré par l'utilisateur via `./pkgs/flatpak/generate-cargo-sources.sh`)*

**Spécification détaillée :**

1. **Workspace racine (`Cargo.toml`)** :
   - Retirer `"generic/collo-cbc"` de `[workspace].members`.
   - Vérifier `[workspace.dependencies]` : toutes les entrées restantes (`anyhow`, `serde`, `serde_json`, `serde_with`, `semver`, `thiserror`, `tokio`, `clap`, `ordered-float`, `calamine`, `chardetng`, `chrono`, `csv`, `encoding_rs`, `non-empty-string`, `pyo3`, `rfd`, `sha2`) sont encore consommées par d'autres crates (aucune orpheline).

2. **`generic/ilp`** :
   - Supprimer `src/solvers/{collo_cbc,coin_cbc,good_lp}.rs` et `src/solvers/{collo_cbc,coin_cbc,good_lp}/tests.rs`.
   - Dans `generic/ilp/Cargo.toml` :
     - Retirer les dépendances optionnelles `coin_cbc`, `gag`, `collo-cbc`, `good_lp`.
     - Ne conserver que :
       ```toml
       [features]
       default = ["collo_highs"]
       collo_highs = ["dep:collo-highs"]
       serde = ["dep:serde", "dep:serde_json", "ordered-float/serde"]
       ```
   - Dans `generic/ilp/src/solvers.rs` :
     - Retirer les déclarations `pub mod coin_cbc;`, `pub mod collo_cbc;`, `pub mod good_lp;` et mettre à jour le doc-comment de module.
   - Vérifier que `generic/ilp` compile à la fois avec `--no-default-features`, avec les features par défaut (`collo_highs`), et avec `--all-features` (`collo_highs` + `serde`), sans aucune dépendance C++ CoinCBC.

3. **⚠️ PAUSE OBLIGATOIRE — Régénération de `pkgs/flatpak/cargo-sources.json`** :
   - Cette étape retire les crates externes `coin_cbc`, `coin_cbc_sys`, `gag`, `good_lp`, `lp-solvers` (et leurs sous-crates orphelins) de `Cargo.lock`.
   - Le hook `pre-commit` vérifie la synchronisation exacte entre `Cargo.lock` et `pkgs/flatpak/cargo-sources.json`, et le script `./pkgs/flatpak/generate-cargo-sources.sh` nécessite un accès réseau.
   - **Protocole coordinateur :** après exécution des vérifications Cargo ci-dessous et **avant de commiter l'Étape 7b.4**, mettre en pause et demander à l'utilisateur d'exécuter :
     ```bash
     ./pkgs/flatpak/generate-cargo-sources.sh
     ```
     puis vérifier qu'aucune entrée `coin_cbc`, `good_lp`, `lp-solvers` ou `gag` ne subsiste dans `Cargo.lock` ni dans `pkgs/flatpak/cargo-sources.json`, avant d'enregistrer le commit atomique de l'Étape 7b.4.

**Tests & validation Étape 7b.4 :**
- `cargo fmt --all --check`
- `cargo check -p collomatique-ilp --no-default-features`
- `cargo clippy --workspace --no-deps --all-targets --all-features`
- `cargo test --workspace --all-features` *(prouve que `--all-features` ne dépend plus d'aucune bibliothèque ni binaire CoinCBC !)*
- Vérification `Cargo.lock` & `pkgs/flatpak/cargo-sources.json` :
  ```bash
  grep -nE 'name = "(collo-cbc|coin_cbc|coin_cbc_sys|good_lp|lp-solvers|gag)"' Cargo.lock
  # Résultat attendu : vide
  ```

---

### Étape 7b.5 — Adaptation des chaînes de build, packaging, CI et documentation

**Objectif :** retirer CoinCBC de toutes les chaînes de build/empaquetage (Nix, Flatpak, Windows, GitHub Actions) et déclarer proprement les prérequis de compilation de `highs-sys` (`cmake` + `libclang`/`bindgen`) sur chaque plateforme, puis mettre `README.md` à jour.

> **Point technique vérifié sur `highs-sys 1.16.1`** : `highs-sys` (features `["build", "highs_release"]`) embarque les sources C++ de HiGHS dans le crate vendored et exécute **à la fois `cmake` et `bindgen` (`libclang`)** dans son `build.rs` pour compiler `libhighs.a` statiquement et générer `c_bindings.rs`. Chaque plateforme doit donc fournir `cmake` et `libclang` au moment du build, avec **zéro DLL externe à livrer** à l'exécution.

**Fichiers modifiés :**
- `pkgs/nix/collomatique.nix`
- `pkgs/nix/collomatique-python.nix`
- `pkgs/flatpak/fr.collomatique.Collomatique.yml`
- `pkgs/windows/bootstrap.ps1`
- `pkgs/windows/build.ps1`
- `pkgs/windows/triplets/x64-collomatique.cmake`
- `.github/workflows/tests.yml`
- `.github/workflows/flatpak.yml`
- `.github/workflows/windows.yml` *(mise à jour du commentaire d'outils préinstallés)*
- `README.md`

*(Fichiers vérifiés déjà propres — aucune modification nécessaire : `flake.nix`, `default.nix`, `pkgs/nix/python-env.nix`, `pkgs/flatpak/build.sh`, `pkgs/flatpak/generate-cargo-sources.sh`, `pkgs/windows/vcpkg.json`, `pkgs/windows/collomatique.iss`, `.github/workflows/release.yml`.)*

**Spécification détaillée :**

1. **Nix (`pkgs/nix/collomatique.nix` & `pkgs/nix/collomatique-python.nix`)** :
   - `pkgs/nix/collomatique.nix` :
     - Retirer `cbc` des paramètres de fonction (ligne 4), de `nativeBuildInputs` (ligne 53 `cbc # We need it for tests`) et de `buildInputs` (ligne 60).
     - Conserver `cmake`, `dontUseCmakeConfigure = true;` et `rustPlatform.bindgenHook` (requis par `highs-sys`).
   - `pkgs/nix/collomatique-python.nix` :
     - Retirer `cbc` des paramètres de fonction (ligne 12) et de `buildInputs` (ligne 62).
     - Retirer `env.COLLOMATIQUE_DEFAULT_ENGINE = "${collomatique}/bin/collomatique";` et son commentaire (lignes 66–70, caduc depuis la bascule *in-process* du Plan 7a).
     - **Conserver** le paramètre `collomatique` uniquement pour `cargoDeps = collomatique.cargoDeps;` (évite de dupliquer la dérivation de vendoring `Cargo.lock` sans déclencher la compilation du binaire GTK4 ; `flake.nix` et `pkgs/nix/python-env.nix` restent ainsi inchangés).
     - **Ajouter** `cmake` aux paramètres de fonction et à `nativeBuildInputs`, ainsi que `dontUseCmakeConfigure = true;` (critique : sans ce drapeau, le setup-hook nixpkgs de `cmake` remplace la `configurePhase` de `buildPythonPackage` !).
     - Conserver `rustPlatform.bindgenHook` et mettre à jour le commentaire au-dessus : `# highs-sys (via collo-highs) uses cmake and bindgen to build HiGHS from source.`.

2. **Flatpak (`pkgs/flatpak/fr.collomatique.Collomatique.yml` & `.github/workflows/flatpak.yml`)** :
   - `pkgs/flatpak/fr.collomatique.Collomatique.yml` :
     - Ajouter `- org.freedesktop.Sdk.Extension.llvm21` dans `sdk-extensions:` (car `org.gnome.Sdk//50` / `org.freedesktop.Sdk//25.08` embarque `cmake`, tandis que `libclang` requis par `bindgen` pour `highs-sys 1.16.1` est fourni par l'extension `llvm21` ; `.github/workflows/flatpak.yml` installe déjà automatiquement toutes les `sdk-extensions` déclarées via `--install-deps-only`).
     - Dans `modules[name=collomatique].build-options` :
       - Passer `append-path` à `/usr/lib/sdk/rust-stable/bin:/usr/lib/sdk/llvm21/bin`.
       - Ajouter `LIBCLANG_PATH: /usr/lib/sdk/llvm21/lib` dans `env:`.
     - Supprimer les 5 modules COIN-OR : `coinutils`, `osi`, `clp`, `cgl`, `cbc` (lignes 70–128).
     - Supprimer `- /share/coin` de `cleanup:` et mettre à jour le commentaire au-dessus (lignes 51–54 : retirer la mention "of the solver stack" → `Build leftovers of Tcl/Tk and Python`).
   - `.github/workflows/flatpak.yml` :
     - Ligne 38 : remplacer `# what spares rebuilding the CBC stack, tcl/tk and CPython on every run;` par `# what spares rebuilding tcl/tk and CPython on every run;`.

3. **Windows (`pkgs/windows/bootstrap.ps1`, `build.ps1`, `triplets/x64-collomatique.cmake`, `.github/workflows/windows.yml`)** :
   - `pkgs/windows/bootstrap.ps1` :
     - Mettre à jour l'en-tête : `vcpkg` ne fournit plus que Python et `pkgconf` (retirer "CBC and") ; documenter les 2 nouveaux outils (`CMake` et `LLVM`, total de 10 outils) requis par `highs-sys` (`cmake` + `bindgen`/`libclang.dll`).
     - Ajouter dans `$Packages` :
       - `Kitware.CMake` (`--scope machine`, `Verify` vérifiant `Get-Command cmake -ErrorAction SilentlyContinue` **ou** le chemin standard `Test-Path 'C:\Program Files\CMake\bin\cmake.exe'`).
       - `LLVM.LLVM` (`--scope machine`, `Verify = { [bool](Get-LibClangPath) }` vérifiant `LIBCLANG_PATH`, `C:\Program Files\LLVM\bin\libclang.dll` ou `clang` sur `PATH`).
       *(Sur GitHub Actions `windows-latest`, `cmake` et `LLVM` sont préinstallés et donc sautés automatiquement par `Verify` ; sur une VM Windows 11 vierge, `bootstrap.ps1` les installe proprement.)*
     - Ajouter `cmake --version` et le chemin `libclang.dll` dans le rapport final `installed versions`.
   - `pkgs/windows/build.ps1` :
     - Mettre à jour l'en-tête : deux sources de dépendances externes (GTK/libadwaita via gvsbuild + Python/pkgconf via vcpkg) ; HiGHS est compilé statiquement depuis ses sources C++ embarquées par `highs-sys` lors de `cargo build` (aucune DLL supplémentaire à livrer).
     - Supprimer `$CbcVersion`, `$CbcUrl`, `$CbcSha256`, `$CbcPrefix`, la ligne `Write-Note "cbc: ..."`, toute la section `# CBC, from COIN-OR's own release` (téléchargement, vérification SHA256, déballage, copie `lib*.lib -> *.lib`, lignes 164–262), la référence CBC dans le commentaire XlsxWriter, la ligne `cbc:` de `the two prefixes`, l'entrée `cbc.pc` de la vérification `.pc`, et `(Join-Path $CbcPrefix 'lib\pkgconfig')` de `$env:PKG_CONFIG_PATH`.
     - Mettre à jour les commentaires résiduels aux lignes 532 (`three prefixes` → `two prefixes`), 542 (`Three directories` → `Two directories`) et 528 (`--rpc-engine` sert aux workers Python hébergés, plus au solveur).
     - Ajouter avant `cargo build` un contrôle préalable explicite de `cmake` (en préfixant `C:\Program Files\CMake\bin` à `$env:PATH` si `cmake` n'est pas encore sur `PATH` et que `C:\Program Files\CMake\bin\cmake.exe` existe) et de `libclang.dll` (en exportant `$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'` si `LIBCLANG_PATH` n'est pas déjà défini et que le fichier existe à cet emplacement standard), avec message d'erreur clair renvoyant vers `bootstrap.ps1`.
   - `pkgs/windows/triplets/x64-collomatique.cmake` :
     - Supprimer le bloc `if(PORT MATCHES "^coin-or-" ...)` et tout le commentaire COIN-OR/lapack (lignes 15–54). Mettre à jour le commentaire en tête : `x64-windows` en mode `release` uniquement.
   - `.github/workflows/windows.yml` :
     - Lignes 24–27 : mentionner que `cmake` et `LLVM` font également partie des outils déjà préinstallés sur l'image `windows-latest` (`Windows Server 2025`), sautés par `bootstrap.ps1`.

4. **CI GitHub Actions (`.github/workflows/tests.yml`)** :
   - Remplacer `coinor-libcbc-dev coinor-cbc` par `cmake libclang-dev` dans la commande `sudo apt-get install -y` (lignes 24–27).

5. **Documentation (`README.md`)** :
   - Ligne 3 : remplacer `(actuellement COIN-CBC)` par une présentation fidèle du moteur actuel : modélisation IR/ILP résolue par un solveur hybride coopératif (heuristique + solveur exact **HiGHS**).
   - Ligne 68 (commande `sudo apt install` Ubuntu) : retirer `coinor-libcbc-dev coinor-cbc`, ajouter `cmake libclang-dev` (et `pkg-config` si absent).
   - Ligne 74 : supprimer la phrase obsolète `Le paquet coinor-cbc n'est nécessaire que pour l'exécution des tests.`.
   - Tableau `### generic/` (lignes 116–130) :
     - Retirer `collo-cbc/` et `strategies/`.
     - Ajouter `collo-highs/` (interface Rust sûre *in-process* vers le solveur HiGHS via `highs-sys`), `model-ir/` (représentation intermédiaire typée, évaluateur compilé et abaissement ILP), `ir-solver/` (moteur heuristique incrémental et portefeuille LNS/ILS), `ir-coop/` (orchestrateur coopératif hybride IR + HiGHS multicoeur), et `sheets/` (lecture unifiée CSV et classeurs).
     - Mettre à jour les descriptions de `subprocesses/` (gestion de sous-processus et workers RPC), `rpc/` (transport et enveloppes génériques du protocole RPC `AppProtocol`) et `rpc-engine/` (moteur générique exécutant les jobs `AppProtocol`).

**Tests & validation Étape 7b.5 :**
- Vérification syntaxique des fichiers Nix (si `nix-instantiate` / `nix` est disponible) :
  - `nix-instantiate --parse pkgs/nix/collomatique.nix pkgs/nix/collomatique-python.nix pkgs/nix/python-env.nix flake.nix default.nix`
  - Optionnel recommandé en environnement Nix : `nix-build` et `nix build .#collomatique-python` (valide de bout en bout que les deux dérivations compilent sans `cbc` et que `collomatique-python` trouve bien `cmake` + `bindgenHook` + `pythonImportsCheck` !).
- Vérification YAML des manifests Flatpak & CI (ex. `python3 -c 'import yaml; ...'` si PyYAML présent, ou revue attentive de l'indentation).
- Audit zéro-CBC dans `pkgs/`, `.github/`, `README.md` :
  ```bash
  grep -rn -iE "cbc|coin-or|coinutils|coinor" pkgs/ .github/ README.md
  # Résultat attendu : vide
  ```

---

### Étape 7b.6 — Validation globale bout-en-bout, audit zéro-CoinCBC & mise à jour de la roadmap

**Objectif :** vérifier l'absence totale de CoinCBC dans tout le dépôt (code, manifests, lockfile, sources Flatpak, packaging, CI, docs), exécuter l'ensemble des suites de tests et vérifications de compatibilité, et clôturer le Plan 7b dans la feuille de route.

**Fichiers modifiés :**
- `docs/plans/solver_architecture_roadmap.md`

**Vérifications obligatoires :**

1. **Audit zéro-CoinCBC exhaustif** :
   ```bash
   grep -rn --exclude-dir=.git --exclude-dir=target --exclude-dir=docs \
     -iE "\bcbc\b|cbc_|collo[-_]cbc|coin[-_]?cbc|coinor|coinutils|good_lp|lp[-_]solvers|ExactBackend|SolveIlp|SolverSubprocess|COLLOMATIQUE_DEFAULT_ENGINE" .
   # Résultat attendu : vide
   ```
   - Vérifier également `cargo tree` : aucune occurrence de `collo-cbc`, `coin_cbc`, `good_lp`, `lp-solvers`, `gag`.
   - Vérifier que `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine`, `generic/ir-coop` ne contiennent plus aucune dépendance superflue (`collomatique-ilp` absent des 3 premiers, `collomatique-subprocesses` et `collomatique-time` absents de `ir-coop`).
   - Vérifier que `rooms/constraints-rooms`, `rooms/rooms-model` et `generic/ilp-modeler/src/*` n'ont subi aucune modification.

2. **Suite complète de tests et vérifications** :
   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --no-deps --all-targets --all-features
   cargo test --workspace --all-features
   cargo e2e
   cargo fuzz
   cargo check -p collomatique-model-ir -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features
   ```
   *(Et si disponible dans l'environnement : `nix-build` + `nix build .#collomatique-python` ; validation CI Flatpak & Windows au push sur `staging`.)*

3. **Synchronisation de la roadmap (`docs/plans/solver_architecture_roadmap.md`)** :
   - Passer la ligne **Plan 7b** du tableau d'avancement à `✅ Terminé`.
   - Mettre à jour le tableau d'architecture des crates (`generic/ilp + generic/collo-highs` uniquement, retrait de `generic/collo-cbc`, mise à jour du rôle de `generic/rpc*` / `generic/subprocesses` pour Python uniquement).
   - Résumer les changements effectués dans la section `### Plan 7b`.

---

## 4. Risques et points de vigilance

| Risque / subtilité | Impact | Parade prévue dans ce plan |
|---|---|---|
| **Double ajout de `obj_constant` dans `ColloHighsSolver`** | Contrairement à CoinCBC qui travaillait sur des objectifs sans constante, `collo-highs` inclut déjà `obj_constant` dans `HighsProgress` et `HighsSolution`. Un `+ obj_constant` copié depuis `collo_cbc.rs` fausserait tous les scores/bornes. | Documenté explicitement à l'Étape **7b.1** et vérifié par le test dédié `collo_highs_nonzero_obj_constant_agreement_min_and_max`. |
| **Borne `+ Send` sur `CallbackSolverModel` / `IncumbentTimeLimitSolverModel`** | `collo_highs::HighsModel::solve_with_control` exige `FProgress: Send` (callbacks potentiellement appelés depuis un thread interne HiGHS). Sans `+ Send` sur les traits de `generic/ilp`, `ColloHighsBuiltModel` ne compile pas. | Ajout propre de `+ Send` sur `F` dans `generic/ilp/src/solvers.rs` dès l'Étape **7b.1** ; tous les appelants existants du workspace passent déjà des closures `Send`. |
| **Sur-souscription CPU sous `cargo test` parallèle** | Si `ColloHighsSolver::new()` laissait `threads: None` (auto HiGHS = tous les cœurs), des dizaines de tests parallèles lanceraient chacun `N` threads HiGHS. | `ColloHighsSolver::new()` fixe `threads: Some(1)` par défaut (déterministe, rapide en tests) et expose `with_threads(Option<usize>)` pour les usages multicoeur. |
| **Oubli de `cmake` ou `libclang` (`bindgen`) pour `highs-sys`** | `highs-sys 1.16.1` exécute **à la fois `cmake` et `bindgen` (`libclang`)** dans son `build.rs`. Un manque sur Ubuntu CI, Windows VM ou `collomatique-python.nix` casserait le build. | Vérifié sur `target/release/build/highs-sys-*/output` : `cmake` + `dontUseCmakeConfigure = true` + `bindgenHook` dans `collomatique-python.nix` ; `cmake libclang-dev` dans `tests.yml` et `README.md` ; `Kitware.CMake` + `LLVM.LLVM` + préflight `cmake`/`LIBCLANG_PATH` dans `pkgs/windows/{bootstrap,build}.ps1`. |
| **`dontUseCmakeConfigure = true` dans `collomatique-python.nix`** | Ajouter `cmake` dans `nativeBuildInputs` d'une dérivation nixpkgs active son setup-hook qui tente d'exécuter `cmake` dans `configurePhase` au lieu de laisser `maturinBuildHook` gérer le build. | `dontUseCmakeConfigure = true;` explicitement ajouté dans `pkgs/nix/collomatique-python.nix` (même garde-fou que dans `collomatique.nix:45`). |
| **Désynchronisation `Cargo.lock` ↔ `pkgs/flatpak/cargo-sources.json`** | Le hook `pre-commit` refuse tout commit où `Cargo.lock` et `cargo-sources.json` divergent ; `generate-cargo-sources.sh` nécessite un accès réseau. | Toutes les suppressions de crates externes (`coin_cbc`, `coin_cbc_sys`, `gag`, `good_lp`, `lp-solvers`) sont isolées dans l'unique Étape **7b.4**, avec pause coordinateur explicite avant commit. |
| **Suppression accidentelle de la plomberie RPC Python** | Casserait le REPL Python, l'exécution de scripts Python hébergés et l'installateur de paquets GTK4. | Seule la moitié ILP (`solver_msg.rs`, `ilp_solver.rs`, `solve_ilp`) est retirée à l'Étape **7b.3** ; `--rpc-engine`, `Worker`, `Process`, `EngineExe`, `AppProtocol` et `colloscopes/rpc*` sont explicitement préservés et re-testés par `cargo e2e`. |
| **Extension LLVM Flatpak pour `bindgen` (`highs-sys`)** | `org.gnome.Sdk//50` embarque `cmake` mais pas `libclang` ; sans extension LLVM, `bindgen` échoue en bac à sable Flatpak. | `org.freedesktop.Sdk.Extension.llvm21` explicitement ajoutée dans `sdk-extensions`, avec `/usr/lib/sdk/llvm21/bin` dans `append-path` et `LIBCLANG_PATH: /usr/lib/sdk/llvm21/lib` dans `build-options.env` à l'Étape **7b.5**. |
| **En-têtes MSVC (`stdio.h`) sous Windows avec `bindgen`/`libclang` hors `vcvars64.bat`** | Sur Visual Studio 2026 (`18.x`), `libclang` peut ne pas auto-détecter les répertoires `INCLUDE` du SDK Windows/MSVC si `cargo build` est lancé depuis un PowerShell standard sans `vcvars64.bat`. | À surveiller dès la première exécution de `.github/workflows/windows.yml` ; si `bindgen` échoue sur un en-tête standard manquant (`stdio.h` / `stdint.h`), charger l'environnement MSVC (`vcvars64.bat`) ou renseigner `INCLUDE` / `BINDGEN_EXTRA_CLANG_ARGS` avant `cargo build` dans `pkgs/windows/build.ps1`. |
| **Bornes de variables inversées (`lb > ub`) dans `ColloHighsSolver`** | `ProblemBuilder::build()` accepte `min(5.0).max(2.0)`, alors que `HighsModel::from_csr()` renvoie `Err(HighsError::InvalidModel(_))`. | `ColloHighsBuiltModel` stocke `model: Option<HighsModel>` et renvoie proprement `None` / `ControlledSolveStatus::Infeasible` sans paniquer dès l'Étape **7b.1**. |
| **Tests derrière features optionnels (`e2e`, `fuzz`)** | `cargo test --workspace` seul n'exécute ni `colloscopes/gtk4/tests/e2e` ni `colloscopes/property-tests/tests/property_ir_equivalence.rs`. | `cargo test -p collomatique-property-tests --features fuzz --no-run` dès **7b.1**, `cargo e2e` dès **7b.3**, puis `cargo e2e` + `cargo fuzz` + `cargo test --workspace --all-features` à l'Étape **7b.6**. |
