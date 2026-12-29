# Plan 7a — Bascule complète sur le solveur IR + HiGHS & suppression du moteur hérité

*Branche cible : `new_solver` — Prérequis : Plan 6c terminé.*

---

## 1. Objectif et périmètre

Les Plans 1 à 6c ont construit et validé en production le nouveau socle IR + solveur coopératif (`generic/model-ir`, `generic/ir-solver`, `generic/ir-coop`, `generic/collo-highs`, tableau de bord `colloscopes/gtk4/src/editor/ir_solver/*`). Sur les instances réelles et les benchmarks `--release`, le mode hybride **Heuristique IR + HiGHS multicoeur *in-process*** surclasse nettement l'ancien moteur (`generic/strategies` + `ilp-modeler` + sous-processus CoinCBC).

Le **Plan 7a** réalise la bascule définitive de Collomatique (GTK4 et Python) et supprime toute la dette transitoire de l'ancien moteur de résolution, **sans encore retirer CoinCBC ni modifier les chaînes de build/packaging** (explicitement reportés au Plan 7b).

### 1.1 Inclus dans le Plan 7a

1. **Bascule complète de GTK4 (`colloscopes/gtk4`)** :
   - Promotion du solveur coopératif IR + HiGHS (`editor/ir_solver/*`) en bouton principal **Générer automatiquement** dans le panneau Colloscope (`editor/colloscope.rs`) et retrait du bouton secondaire expérimental.
   - Renommage du titre de la modale de configuration : `"Configuration du solveur (IR)"` → `"Configuration de la résolution"`, et des fenêtres de résolution : `"Solveur heuristique"` → `"Résolution du colloscope"` (et `"Résolution du colloscope {n}"` à partir de `n = 2`).
   - Suppression complète de `colloscopes/gtk4/src/editor/run_solver.rs`, de tout `colloscopes/gtk4/src/editor/run_solver/*` (13 fichiers), et de `colloscopes/gtk4/src/editor/build_model/loading_dialog.rs` (dont l'unique appelant était l'ancien solveur).
   - Retrait des dépendances `collomatique-strategies` et `collomatique-ilp-modeler` de `colloscopes/gtk4/Cargo.toml`.

2. **Bascule complète de l'API Python et du runner (`colloscopes/ui-text`, `colloscopes/python`, `colloscopes/python-runner`, `colloscopes/rpc-engine-colloscopes`, `colloscopes/gtk4` CLI + `e2e`)** :
   - Retrait de `collomatique-strategies` dans `colloscopes/ui-text` : `ui-text::solver` expose le vocabulaire français partagé du nouveau solveur (`SolveVerdict`, `SolverWarning` + `fixed_pin_violation_text` conservé), consommé à la fois par GTK4 et Python.
   - Bascule de `ColloscopeModel::solve` sur le moteur coopératif **IR + HiGHS *in-process*** (`solve_configured_ir_cooperative_with_telemetry` avec `ExactBackend::Highs`) : zéro sous-processus, zéro `COLLOMATIQUE_ENGINE`, zéro `engine=`, zéro `NoEngine`, retrait de `legacy_model` et de `collomatique-subprocesses` / `collomatique-strategies` dans `colloscopes/python`.
   - Remplacement des classes héritées (`ConductorStrategy`, `DefaultConfig`, `WarmStartConfig`, `IncrementalConfig`, `FuzzyConfig`, `ConductorWarning`) par une API Python sobre alignée sur la configuration GTK4 du Plan 6c (`SolverOptions` avec `.optimize()` / `.search()` / `.warnings()`, `SolverWarning`, `SolveStatus` enrichi de `INFEASIBLE`, `SolveProgress`, `SolveOutcome`, `SolveRun`).
   - Nettoyage du paramètre `engine` dans `colloscopes/python-runner`, `colloscopes/rpc-engine-colloscopes`, `colloscopes/gtk4/src/cli_script.rs`, `colloscopes/gtk4/src/main.rs` (`--python-no-engine`) et mise à jour des tests `colloscopes/python` et `colloscopes/gtk4/tests/e2e/*`.

3. **Suppression de l'ancien moteur dans le workspace** :
   - Suppression intégrale du crate `generic/strategies` (retiré de `Cargo.toml` racine et `[profile.dev.package.collomatique-strategies]`).
   - Retrait des messages et gestionnaires de stratégies dans `generic/rpc` (`strategy_msg.rs`, `InitMsg::RunStrategy`, `CmdMsg::Strategy`, `ResultMsg::StrategyControl`), `generic/subprocesses` (`strategy_solver.rs`, `subprocess_solve_backend.rs`, dépendances `collomatique-strategies`, `collomatique-ilp-modeler`, `async-trait`, `futures`) et `generic/rpc-engine` (`run_strategy`, dépendances `collomatique-strategies`, `collomatique-ilp-modeler`, `collomatique-subprocesses`, `tokio`).
   - Retrait des `[workspace.dependencies]` devenus orphelins (`async-trait`, `futures`).

4. **Rupture définitive avec `collomatique-ilp-modeler` côté `generic/model-ir` et `colloscopes/*`** :
   - Migration des 13 fichiers de tests de `colloscopes/constraints-colloscopes/tests/` et des 2 tests property (`colloscopes/property-tests/tests/property_ir_equivalence.rs` et `property_build_colloscopes.rs`) sur l'IR natif (`IrModel`, `lower_to_ilp_problem`, `CompiledEvaluator`, `ConfiguredColloscopeEvaluator`, `build_ir_epoch_plan`) afin de préserver 100 % des tests de non-régression métier sans `ilp-modeler`.
   - Propriété directe de `ViolationImplication` et `MinimalBlame` dans `generic/model-ir/src/violation_implication.rs` (les copies d'origine dans `generic/ilp-modeler` restent intactes pour `rooms/*`).
   - Suppression de `lower_to_modeler_model` / `lower_to_modeler_model_with_log` et de la dépendance `generic/model-ir → collomatique-ilp-modeler`.
   - Suppression de `SolveConfig::build_model`, `src/incremental.rs` (`build_incremental_epochs`), `ColloscopeModel`, `ConfiguredColloscopeModel` et de la dépendance `colloscopes/constraints-colloscopes → collomatique-ilp-modeler`.

### 1.2 Explicitement HORS périmètre (reporté au Plan 7b ou gelé)

- **CoinCBC & sous-processus ILP (Plan 7b)** :
  - NE PAS retirer `ExactBackend::CoinCbc`, `generic/ir-coop/src/cbc_worker.rs`, `generic/collo-cbc`, `collomatique_ilp::solvers::collo_cbc`, `generic/rpc/src/solver_msg.rs`, `InitMsg::SolveIlp`, `CmdMsg::Solver`, `ResultMsg::SolverControl*`, `generic/subprocesses/src/ilp_solver.rs` (`SolverSubprocess`), `EngineExe`, ni `solve_ilp` dans `generic/rpc-engine`.
  - NE PAS retirer `--rpc-engine` de `colloscopes/gtk4/src/main.rs` (toujours utilisé par le REPL Python, l'exécution de scripts Python hébergés et `ExactBackend::CoinCbc`).
- **Build / Packaging / Crates externes (Plan 7b)** :
  - NE PAS modifier `pkgs/nix/*` (note : `pkgs/nix/collomatique-python.nix:70` positionne `env.COLLOMATIQUE_DEFAULT_ENGINE` ; cette variable d'environnement simplement ignorée par Cargo reste sans effet jusqu'au Plan 7b), `pkgs/flatpak/*`, ni les scripts Windows/CI.
  - **Zéro ajout ou montée de version de crate crates.io dans `Cargo.lock`** : seules les suppressions de `collomatique-strategies` et des dépendances externes devenues inutilisées (`rand_distr`, `async-trait`, `futures` / sous-crates uniquement tirés par eux) sont autorisées dans `Cargo.lock`. Ce retrait laisse des entrées superflues mais inoffensives dans `pkgs/flatpak/cargo-sources.json` (car `cargo --offline` ignore les crates vendored non référencés par `Cargo.lock`) ; la régénération via `generate-cargo-sources.sh` est explicitement prévue au Plan 7b.
- **Projet annexe `rooms/*` (gelé, hors périmètre)** :
  - Audit vérifié : `rooms/rooms` et `rooms/constraints-rooms` dépendent **uniquement** de `collomatique-ilp-modeler` (et `collomatique-ilp`), et **nullement** de `generic/strategies`, `generic/rpc`, `generic/rpc-engine` ou `generic/subprocesses`.
  - Par conséquent, `generic/ilp-modeler`, `generic/ilp-modeler-derive`, `rooms/rooms`, `rooms/rooms-model` et `rooms/constraints-rooms` restent **strictement intouchés** et doivent compiler et passer tous leurs tests sans aucune modification.

### 1.3 Invariants à préserver

- **`AGENTS.md` (UI GTK4)** :
  - Panneaux appliquent immédiatement (`UpdateOp`) ; modales strictement transactionnelles (`Valider` / `Annuler` / `Escape`) ; zéro bouton console (`ToggleDebug` / `utilities-terminal-symbolic`) dans la fenêtre solveur ; avertissements destructifs uniquement avant mutation réelle.
- **`AGENTS.md` (parité `collomatique-ops` / Python)** :
  - Aucune `UpdateOp` de `colloscopes/ops` n'est modifiée dans ce plan ; la parité existante est intégralement préservée.
- **Compatibilité WASM** :
  - `generic/model-ir` et `generic/ir-solver` restent 100 % Rust pur et compilent sur `wasm32-unknown-unknown --all-features`.
- **Confidentialité** :
  - Aucune mention de fichier `.collomatique` privé externe dans le code, les tests, les docs ou les commits.

---

## 2. Inventaire synthétique des fichiers supprimés et modifiés

### Fichiers / dossiers supprimés

| Emplacement | Motif | Étape |
|---|---|---|
| `colloscopes/gtk4/src/editor/run_solver.rs` | Ancienne fenêtre solveur ILP | 7a.1 |
| `colloscopes/gtk4/src/editor/run_solver/` (12 fichiers : `conductor_config.rs`, `error_dialog.rs`, `rename_dialog.rs`, `strategy_display.rs`, `strategy_display/*_panel.rs` ×7, `strategy_extension.rs`, `warning_icon.rs`, `warning_running.rs`) | Anciennes UI des 6 stratégies ILP | 7a.1 |
| `colloscopes/gtk4/src/editor/build_model/loading_dialog.rs` | Modale de build `SolveConfig::build_model` sans plus aucun appelant (`mps.rs` utilise `build_ir` directement) | 7a.1 |
| `colloscopes/python/src/engine.rs` et `colloscopes/python/src/engine/tests.rs` | Résolution `engine=` / `COLLOMATIQUE_ENGINE` / `COLLOMATIQUE_DEFAULT_ENGINE` caduque avec HiGHS *in-process* | 7a.2 |
| `colloscopes/python/tests/scripts/strategy.py` et `strategy_warnings.py` | Remplacés par `solver_options.py` et `solver_warnings.py` | 7a.2 |
| `generic/strategies/` (crate complet) | Ancien moteur multi-stratégies ILP remplacé par `ir-solver` + `ir-coop` | 7a.3 |
| `generic/rpc/src/strategy_msg.rs` | Messages RPC `RunStrategy` / `StrategyMsg` / `StrategyResultData` | 7a.3 |
| `generic/subprocesses/src/strategy_solver.rs` et `subprocess_solve_backend.rs` | `StrategySubprocess` et `SubprocessSolveBackend` | 7a.3 |
| `colloscopes/constraints-colloscopes/src/incremental.rs` | `build_incremental_epochs` sur `ilp-modeler::Model` (remplacé par `build_ir_epoch_plan`) | 7a.5 |

### Crates conservés intouchés

- `rooms/rooms`, `rooms/rooms-model`, `rooms/constraints-rooms`
- `generic/ilp-modeler`, `generic/ilp-modeler-derive`
- `generic/collo-cbc`, `generic/collo-highs`, `generic/ilp`
- `generic/ir-coop` (dont `cbc_worker.rs` et `ExactBackend::CoinCbc`)
- `generic/ir-solver`
- `pkgs/nix/*`, `pkgs/flatpak/*`

---

## 3. Découpage en étapes atomiques (workflow Plan → Implémentation → Relecture → Commit)

Chaque étape est autonome, laisse le workspace entièrement compilable et vert sur ses tests, et fait l'objet d'un commit dédié.

---

### Étape 7a.1 — Bascule GTK4 sur le solveur IR + HiGHS & suppression de `run_solver*` et `loading_dialog`

**Objectif :** faire du solveur IR + HiGHS le seul et unique solveur de l'application GTK4 et supprimer tout le code hérité `run_solver*` et `build_model::loading_dialog`.

**Fichiers modifiés :**
- `colloscopes/gtk4/Cargo.toml`
- `colloscopes/gtk4/src/editor.rs`
- `colloscopes/gtk4/src/editor/build_model.rs`
- `colloscopes/gtk4/src/editor/colloscope.rs`
- `colloscopes/gtk4/src/editor/ir_solver/mod.rs`
- `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`

**Fichiers supprimés :**
- `colloscopes/gtk4/src/editor/run_solver.rs`
- `colloscopes/gtk4/src/editor/run_solver/` (tout le dossier, 12 fichiers)
- `colloscopes/gtk4/src/editor/build_model/loading_dialog.rs`

**Spécification détaillée :**

1. **Promotion du titre de configuration (`colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`)** :
   - Changer `ConfigExtension::WINDOW_TITLE` de `"Configuration du solveur (IR)"` en **`"Configuration de la résolution"`**.
   - Ajouter une assertion dédiée dans les tests unitaires de `config_extension.rs` : `assert_eq!(Extension::WINDOW_TITLE, "Configuration de la résolution");`.
   - Mettre à jour le doc-comment de `colloscopes/gtk4/src/editor/ir_solver/mod.rs` (retirer la mention d'isolation par rapport à `run_solver`).

2. **Promotion du bouton principal et nettoyage complet de `colloscopes/gtk4/src/editor/colloscope.rs`** :
   - Dans la barre d'outils (`view!`) :
     - Conserver le bouton principal `suggested-action` (`system-run-symbolic`, libellé `"Générer automatiquement"`, tooltip `"Lancer le solveur pour générer automatiquement le colloscope"`), connecté à `ColloscopeInput::SolveColloscopeClicked`.
     - **Supprimer** le bouton secondaire `applications-engineering-symbolic` (`"Nouveau solveur heuristique IR (expérimental)"`).
   - Alias et structures :
     - Remplacer `type ConfigDialog = config_dialog::Dialog<run_solver::strategy_extension::Extension>` et `type IrConfigDialog = ...` par un unique `type ConfigDialog = config_dialog::Dialog<ir_solver::config_extension::Extension>;`.
     - Supprimer `type SolverDialog`, `type ConfiguredInternalVar`, `fn build_incremental_payload`, `fn decode_solver_config`, `struct SolveInstance` (ancien), `push_import_redundancy` (ancien).
     - Promouvoir `IrSolveInstance` → `SolveInstance` (`dialog: Controller<ir_solver::Dialog>`, `incumbent: Option<Colloscope>`), `ir_solves` → `solves`, `ir_config_dialog` → `config_dialog`, `ir_solve_options` → `solve_options`, `push_ir_import_redundancy` → `push_import_redundancy`.
     - Supprimer les champs `loading_dialog`, `strategy: collomatique_strategies::ConductorStrategy`.
     - Conserver la persistance de session sur `self.solve_config` et `self.solve_options` (réinitialisés dans `ColloscopeInput::ResetSolveConfig`).
   - Messages `ColloscopeInput` :
     - Supprimer `ConductorConfigAccepted`, `ConductorConfigCancelled`, `ModelBuildCancelled`, `ModelBuilt`, `IrSolveColloscopeClicked`, `IrConfigAccepted`, `IrConfigCancelled`, `IrSolverIncumbent`, `IrSolveResult`, `IrSolverClosed`.
     - Unifier sur :
       - `SolveColloscopeClicked` → ouvre `self.config_dialog` avec `(self.solve_config.clone(), self.solve_options, self.params.clone(), self.colloscope.clone())`.
       - `SolveConfigAccepted(SolveConfig, ir_solver::IrSolveOptions, Parameters)` → mémorise `solve_config` et `solve_options`, mint `SolveId(self.next_solve_id)` et lance `ir_solver::Dialog` avec le titre **`"Résolution du colloscope"`** (pour `id.0 == 1`) ou **`format!("Résolution du colloscope {}", id.0)`** (pour `id.0 > 1`), puis envoie `ir_solver::DialogInput::Start { ... }`.
       - `SolveConfigCancelled` → no-op.
       - `SolverIncumbent(SolveId, Colloscope)` → met à jour `instance.incumbent` et `push_import_redundancy`.
       - `SolveResult(SolveId, Colloscope)` → émet `ColloscopeOutput::NewColloscope(id, colloscope)`.
       - `SolverInstallOutcome(SolveId, Result<(), String>)` → transmet directement `ir_solver::DialogInput::ImportOutcome(outcome)` à `self.solves.get(&id)`.
       - `SolverClosed(SolveId)` → retire `id` de `self.solves` et appelle `instance.dialog.widget().destroy()`.
   - Vérifier que `colloscope.rs` n'importe plus `loading_dialog`, `run_solver`, `collomatique_strategies`, ni `collomatique_ilp`.

3. **Suppression des modules morts et des dépendances GTK4** :
   - Supprimer `mod run_solver;` dans `colloscopes/gtk4/src/editor.rs`.
   - Supprimer `pub mod loading_dialog;` dans `colloscopes/gtk4/src/editor/build_model.rs` (mettre à jour le doc-comment de module : il n'héberge plus que `config_dialog` et `ConfigExtension` / `ExtensionOutput`).
   - Supprimer `colloscopes/gtk4/src/editor/run_solver.rs`, `colloscopes/gtk4/src/editor/run_solver/*`, et `colloscopes/gtk4/src/editor/build_model/loading_dialog.rs`.
   - Dans `colloscopes/gtk4/Cargo.toml` : retirer `collomatique-strategies` et `collomatique-ilp-modeler`. (Conserver `collomatique-ilp` utilisé par `editor/diagnostics.rs`, et `collomatique-subprocesses` / `collomatique-rpc*` utilisés par `python_repl.rs`, `run_python_script.rs`, `install_package.rs` et `--rpc-engine`.)
   - Conserver `widgets/debug_view.rs` (encore utilisé par `install_package.rs`, `naming_dialog.rs`, `python_repl.rs`, `run_python_script.rs`).

**Tests & validation Étape 7a.1 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-gtk4 --no-deps --lib --bins` (0 warning sur `editor/colloscope.rs`, `editor/build_model*`, `editor/ir_solver/*`)
- `cargo test -p collomatique-gtk4 --lib`
- `cargo test -p collomatique-gtk4 --bin collomatique-gtk4`
- `cargo check --workspace`

---

### Étape 7a.2 — Vocabulaire `colloscopes/ui-text` & bascule complète de `colloscopes/python` (+ runner, CLI, `e2e`) sur `ir-coop` + HiGHS

**Objectif :** basculer l'intégralité de la pile Python sur le nouveau moteur coopératif IR + HiGHS *in-process*, supprimer `legacy_model`, `ConductorStrategy`, `COLLOMATIQUE_ENGINE` et `NoEngine`, et libérer `colloscopes/ui-text` et `colloscopes/python` de toute dépendance envers `collomatique-strategies` et `collomatique-subprocesses`.

**Fichiers modifiés :**
- `colloscopes/ui-text/Cargo.toml`
- `colloscopes/ui-text/src/lib.rs`
- `colloscopes/ui-text/src/solver.rs`
- `colloscopes/ui-text/src/solver/tests.rs`
- `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs` *(délégation des libellés d'avertissements à `collomatique_ui_text::solver`)*
- `colloscopes/python/Cargo.toml`
- `colloscopes/python/src/lib.rs`
- `colloscopes/python/src/data.py`
- `colloscopes/python/src/data.rs`
- `colloscopes/python/src/errors.rs`
- `colloscopes/python/src/model.rs`
- `colloscopes/python/src/solve.rs`
- `colloscopes/python/tests/module.rs`
- `colloscopes/python-runner/src/lib.rs`
- `colloscopes/python-runner/tests/encoding.rs`
- `colloscopes/python-runner/tests/repl.rs`
- `colloscopes/python-runner/tests/script_args.rs`
- `colloscopes/rpc-engine-colloscopes/src/lib.rs`
- `colloscopes/gtk4/src/main.rs`
- `colloscopes/gtk4/src/cli_script.rs`
- `colloscopes/gtk4/src/editor/import_assistant/codegen.rs`
- `colloscopes/gtk4/tests/e2e/blame.rs`
- `colloscopes/gtk4/tests/e2e/open_and_solve.rs`
- `colloscopes/gtk4/tests/e2e/script_document.rs`
- `colloscopes/gtk4/tests/e2e/solve.rs`
- `colloscopes/gtk4/tests/e2e/scripts/solve_e2e.py`
- `colloscopes/gtk4/tests/e2e/scripts/open_and_solve_e2e.py`

**Fichiers ajoutés :**
- `colloscopes/python/tests/scripts/solver_options.py`
- `colloscopes/python/tests/scripts/solver_warnings.py`
- `colloscopes/python/tests/scripts/solve_in_process.py`

**Fichiers supprimés :**
- `colloscopes/python/src/engine.rs`
- `colloscopes/python/src/engine/tests.rs`
- `colloscopes/python/tests/scripts/strategy.py`
- `colloscopes/python/tests/scripts/strategy_warnings.py`

**Spécification détaillée :**

#### A. Vocabulaire partagé `colloscopes/ui-text/src/solver.rs`
1. Retirer `collomatique-strategies` de `colloscopes/ui-text/Cargo.toml`.
2. Remplacer les imports `collomatique_strategies::{ConductorWarning, SolveVerdict}` par deux enums propres à `collomatique_ui_text::solver` :
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
   pub enum SolveVerdict {
       Optimal,
       Feasible,
       Infeasible,
       NoSolution,
       Error,
   }

   #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
   pub enum SolverWarning {
       NoActiveThreads,
       FirstSolutionWithExactOnly,
       SeedIgnoredWithoutHeuristic,
       ExceedsAvailableCpus,
   }
   ```
3. Fonctions de rendu françaises :
   - `pub fn solve_verdict_text(verdict: SolveVerdict) -> &'static str` :
     - `Optimal` → `"Solution optimale trouvée !"`
     - `Feasible` → `"Solution trouvée !"`
     - `Infeasible` → `"Problème infaisable !"`
     - `NoSolution` → `"Pas de solution !"`
     - `Error` → `"Erreur pendant l'exécution"`
   - `pub fn solver_warning_text(warning: SolverWarning) -> &'static str` :
     - `NoActiveThreads` → `"Aucun fil de calcul actif : augmentez le nombre de fils heuristiques ou HiGHS pour pouvoir lancer la résolution."`
     - `FirstSolutionWithExactOnly` → `"L'option « S'arrêter à la première solution » ne s'applique pas au solveur exact seul : HiGHS recherche une solution optimale."`
     - `SeedIgnoredWithoutHeuristic` → `"La graine déterministe n'a pas d'effet lorsqu'aucun fil heuristique n'est actif."`
     - `ExceedsAvailableCpus` → `"Le nombre total de fils demandé dépasse le nombre de fils logiques disponibles sur cet ordinateur, ce qui peut ralentir la résolution."`
   - `pub fn exceeds_available_cpus_text(requested: usize, available: usize) -> String` : reprend exactement le message paramétré avec `fil logique` / `fils logiques` utilisé par GTK4.
   - Conserver intégralement `fixed_pin_violation_text` et ses 4 tests existants dans `ui-text/src/solver/tests.rs` (ajouter des tests unitaires pour `solve_verdict_text`, `solver_warning_text` et `exceeds_available_cpus_text`).
4. Dans `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`, faire déléguer `SolverConfigWarning::message` à `collomatique_ui_text::solver::{solver_warning_text, exceeds_available_cpus_text}` afin de garantir une source unique de vérité entre GTK4 et Python.

#### B. Nouvelle API Python (`colloscopes/python`)
1. **Dépendances (`colloscopes/python/Cargo.toml`)** :
   - Retirer `collomatique-strategies` et `collomatique-subprocesses`.
   - Ajouter `collomatique-ir-solver = { path = "../../generic/ir-solver" }` (pour `CancelToken`, `HeuristicConfig`, `IrSolverEvent`, `SolveStatus`, `SolveOutcome`).
   - Les façades coopératives (`CooperativeConfig`, `CooperativeEvent`, `EngineMode`, `ExactBackend`, `EngineExe`, `solve_configured_ir_cooperative_with_telemetry`, `decode_ir_solution`, `available_cpus`) sont déjà réexportées par `collomatique-constraints-colloscopes`.

2. **Dataclass `SolverOptions` dans `colloscopes/python/src/data.py` & extraction dans `src/data.rs`** :
   - Retirer de `__all__` et de `data.py` : `DefaultConfig`, `WarmStartConfig`, `IncrementalConfig`, `FuzzyConfig`, `ConductorStrategy`, ainsi que l'import `ConductorWarning` sous `TYPE_CHECKING`.
   - Ajouter `SolverOptions` dans `__all__` (et `SolverWarning` sous `TYPE_CHECKING`) :
     ```python
     @dataclass
     class SolverOptions:
         heuristic_threads: int | None = None
         highs_threads: int | None = None
         stop_on_first_solution: bool = False
         time_limit: int | None = None
         seed: int | None = None

         @classmethod
         def optimize(cls) -> SolverOptions:
             """Préréglage « Optimisation complète » : hybride auto IR + HiGHS multicoeur, sans limite de temps."""
             return cls()

         @classmethod
         def search(cls) -> SolverOptions:
             """Préréglage « Recherche simple » : 1 fil heuristique IR, arrêt à la 1re solution, sans HiGHS."""
             return cls(heuristic_threads=1, highs_threads=0, stop_on_first_solution=True)

         def warnings(self) -> tuple[SolverWarning, ...]:
             import collomatique
             return collomatique._solver_warnings(self)
     ```
   - Règles de validation strictes à la frontière (`data.rs::SolverOptions::from_py`, dans l'ordre des champs du dataclass, avec messages d'erreur nommant le champ comme tout `data.rs`) :
     - **Refus explicite de `bool` (`!value.is_instance_of::<PyBool>()`)** sur tous les paramètres entiers/durées (`heuristic_threads`, `highs_threads`, `time_limit`, `seed`), car en Python `isinstance(True, int)` est vrai et PyO3 extrairait sinon `True` en `1` / `False` en `0`.
     - `heuristic_threads`: `None` ou entier `>= 0` (`usize`). Les booléens, négatifs ou non-entiers sont refusés (`TypeError` / `ValueError`).
     - `highs_threads`: `None` ou entier `>= 0` (`usize`).
     - Si `heuristic_threads == Some(0) && highs_threads == Some(0)` : refusé avec `ValueError` (`"a SolverOptions needs at least one active thread (heuristic_threads and highs_threads cannot both be 0)"`).
     - `stop_on_first_solution`: `bool`.
     - `time_limit`: `None` ou entier `>= 1` (en secondes ; `0` refusé avec `ValueError`, négatif/non-entier/booléen refusé avec `TypeError`, cohérent avec les anciennes règles de `data.rs`).
     - `seed`: `None` ou entier non négatif dans `0..=u64::MAX` (`ValueError` si négatif ou hors bornes, `TypeError` si non-entier ou booléen).
     - Nettoyer dans `colloscopes/python/src/data.rs` tous les helpers privés devenus `dead_code` après le retrait de `ConductorStrategy` (`sub_config`, `default_config*`, `warm_start_config*`, `incremental_config*`, `fuzzy_config*`, `written_seconds`, ainsi que `nonnegative_number` / `time_limit` s'ils n'ont plus d'autre appelant).
   - Table de conversion complète et non ambiguë `ParsedSolverOptions::to_cooperative_config(&self, fallback_seed: u64, disable_logging: bool) -> CooperativeConfig` (toujours `exact_backend: ExactBackend::Highs`, `total_threads: None`, `exact_disable_logging: disable_logging`) :

     | `(heuristic_threads, highs_threads)` | `stop_on_first_solution` | `EngineMode` | `(heuristic_workers_override, exact_threads_override)` |
     |---|---|---|---|
     | `(None, None)` | `false` | `HybridCooperative` | `(None, None)` *(allocateur auto par affinité)* |
     | `(None, None)` | `true` | `HeuristicOnly` | `(Some(1), None)` *(parité exacte GTK4)* |
     | `(None, Some(0))` | `false` | `HeuristicOnly` | `(None, None)` *(auto fils heuristiques)* |
     | `(None, Some(0))` | `true` | `HeuristicOnly` | `(Some(1), None)` *(1 fil heuristique)* |
     | `(None, Some(e > 0))` | `false` ou `true` | `HybridCooperative` | `(None, Some(e))` |
     | `(Some(h > 0), None)` | `false` ou `true` | `HybridCooperative` | `(Some(h), None)` |
     | `(Some(0), None)` | `false` ou `true` | `ExactOnly` | `(None, None)` *(auto fils HiGHS)* |
     | `(Some(h > 0), Some(e > 0))` | `false` ou `true` | `HybridCooperative` | `(Some(h), Some(e))` |
     | `(Some(h > 0), Some(0))` | `false` ou `true` | `HeuristicOnly` | `(Some(h), None)` |
     | `(Some(0), Some(e > 0))` | `false` ou `true` | `ExactOnly` | `(None, Some(e))` |
     | `(Some(0), Some(0))` | * | *refusé à la frontière* (`ValueError`, équivalent bloquant de `NoActiveThreads`) | — |

     - `heuristic.seed = self.seed.unwrap_or(fallback_seed)` (si `self.seed` est `None`, générer une graine fraîche non déterministe par lancement à partir de `SystemTime`/compteur atomique).
     - `heuristic.stop_on_first_solution = self.stop_on_first_solution`.
     - `heuristic.time_limit_ms = self.time_limit_secs.map(|s| s.saturating_mul(1_000))`.
     - Vérifier en debug/tests que `cfg.validate().is_ok()` pour toute combinaison acceptée par `from_py`.
   - Préflight `ParsedSolverOptions::warnings(&self, available_cpus: usize) -> Vec<SolverWarning>` :
     - Résoudre les slots via la fonction libre existante `resolve_engine_slots(mode, ExactBackend::Highs, None, heuristic_workers_override, exact_threads_override, available_cpus)` (réexportée par `collomatique-constraints-colloscopes`).
     - Émet dans l'ordre fixe :
       1. `FirstSolutionWithExactOnly` si `mode == EngineMode::ExactOnly && self.stop_on_first_solution`.
       2. `SeedIgnoredWithoutHeuristic` si `mode == EngineMode::ExactOnly && self.seed.is_some()`.
       3. `ExceedsAvailableCpus` : **jamais émis** lorsque `(self.heuristic_threads, self.highs_threads) == (None, None)` (mode purement auto, même invariant que GTK4) ; sinon émis lorsque `slots.heuristic_workers + slots.exact_threads > available_cpus.max(1)`.

3. **Types de résolution (`colloscopes/python/src/solve.rs`)** :
   - Remplacer `ConductorWarning` par `SolverWarning` (`FIRST_SOLUTION_WITH_EXACT_ONLY`, `SEED_IGNORED_WITHOUT_HEURISTIC`, `EXCEEDS_AVAILABLE_CPUS`) avec `__str__` déléguant à `collomatique_ui_text::solver::solver_warning_text`.
   - Enrichir `SolveStatus` (`#[pyclass(module = "collomatique", frozen, eq, hash, skip_from_py_object)]`) :
     - `OPTIMAL`, `FEASIBLE`, `INFEASIBLE`, `NO_SOLUTION`, `ERROR` (`__str__` délègue à `collomatique_ui_text::solver::solve_verdict_text`).
     - Table exhaustive de conversion depuis `collomatique_ir_solver::SolveOutcome` (ou erreur worker) :

       | Issue du moteur coopératif (`collomatique_ir_solver::SolveStatus` / erreur) | `best_solution` présente | `SolveStatus` Python |
       |---|---|---|
       | `SolveStatus::Optimal` | `Some(_)` | `SolveStatus::Optimal` |
       | `SolveStatus::Optimal` *(défensif)* | `None` | `SolveStatus::NoSolution` |
       | `SolveStatus::Exhausted` | `Some(_)` | `SolveStatus::Optimal` *(arbre complet épuisé sans coupe incomplète ⇒ optimalité exacte)* |
       | `SolveStatus::Exhausted` | `None` | `SolveStatus::Infeasible` *(arbre complet épuisé à 0 solution ⇒ infaisabilité exacte)* |
       | `SolveStatus::Infeasible` | `None` *(ou défensif)* | `SolveStatus::Infeasible` |
       | `SolveStatus::FirstSolutionFound` | `Some(_)` | `SolveStatus::Feasible` |
       | `SolveStatus::FirstSolutionFound` *(défensif)* | `None` | `SolveStatus::NoSolution` |
       | `SolveStatus::Stopped` | `Some(_)` | `SolveStatus::Feasible` |
       | `SolveStatus::Stopped` | `None` | `SolveStatus::NoSolution` |
       | `Err(CooperativeSolveError)` avec incumbent déjà capturé | `Some(_)` | `SolveStatus::Error` *(conserve le meilleur colloscope trouvé)* |
       | `Err(CooperativeSolveError)` sans incumbent | `None` | lève `SolveError` |

   - Conserver `SolveProgress(objective: float | None, bound: float | None)` et `SolveOutcome(status: SolveStatus, objective: float | None, bound: float | None, colloscope: ColloscopeData | None)`.
   - Réécrire `SolveRun` sur un fil natif *in-process* (`std::thread::Builder::new().name("collomatique-py-solve".into()).spawn(...)`) :
     - Méthodes exposées : `progress(&self) -> Option<SolveProgress>` (non bloquant, renvoie le dernier snapshot `(objective, bound)` ou `None` avant le premier événement), `stop(&self)`, `wait(&self, py) -> PyResult<Py<SolveOutcome>>`, `__repr__(&self)`.
     - État interne : `cancel: CancelToken`, `dropped: Arc<AtomicBool>`, `receiver: Mutex<mpsc::Receiver<WorkerResult>>`, `arrived: Mutex<Option<WorkerResult>>`, `finished: Mutex<Option<Py<SolveOutcome>>>`, `progress: Arc<Mutex<Option<Snapshot>>>`, `failure: Arc<Mutex<Option<PyErr>>>`, `snapshot: Arc<ModelSnapshot>` (contenant `ir`, `params`, `fixed_group_lists`), `worker_thread: Mutex<Option<std::thread::JoinHandle<()>>>`.
     - Le thread worker appelle `solve_configured_ir_cooperative_with_telemetry(&snapshot.params, &snapshot.ir, &EngineExe::Current, &coop_cfg, &cancel, |ev| ...)` :
       - `ExactBackend::Highs` garantit qu'`EngineExe::Current` n'est **jamais** consulté ni lancé en sous-processus.
       - Sur `CooperativeEvent::Solver(IrSolverEvent::Incumbent(sol))` : met à jour `Snapshot { objective: Some(sol.objective), bound: valid_bound(sol.stats.best_bound).or(prev.bound) }`, mémorise le dernier `IncumbentSolution` localement (en cas d'erreur ultérieure), et appelle `on_progress` si non-`dropped` et pas déjà en `failure`.
       - Sur `CooperativeEvent::ExactStatus(tel)` : met à jour `bound` si `valid_bound(tel.best_bound)` a changé (filtre `b.is_finite() && b.abs() < 1e30`) et notifie `on_progress` uniquement si `(objective, bound)` a changé.
       - Sur `CooperativeEvent::ExactLogLines(lines)` : si `on_log` est présent et non-`dropped` et sans `failure`, appelle `on_log(line)` ligne par ligne (et passe `exact_disable_logging = on_log.is_none()` pour zéro surcoût quand `on_log` est absent).
       - À la fin : envoie `Ok(outcome)` ou `Err((err_msg, last_incumbent))` sur le canal `mpsc`.
     - **Sûreté GIL critique (`Drop` et `wait`)** :
       - **`impl Drop for SolveRun`** : pose `self.dropped.store(true, Ordering::Release)` puis appelle `self.cancel.cancel()` ; **ne jamais appeler `JoinHandle::join()` dans `Drop`** (car `Drop` s'exécute GIL tenu, et un callback `on_progress`/`on_log` peut attendre `Python::attach` → deadlock garanti si `Drop` joint le thread !).
       - **`run.stop(&self)`** : appelle `self.cancel.cancel()`. Idempotent (y compris après fin).
       - **Retrait de `run.kill()`** : il n'existe plus de sous-processus OS à tuer par signal ; `stop()` est l'unique arrêt coopératif immédiat (via `CancelToken` partagé par les fils IR et le callback `user_interrupt` HiGHS).
       - **`run.wait(&self, py)`** : boucle avec `py.detach(|| receiver.recv_timeout(100ms))` + `py.check_signals()?` (Ctrl-C réactif), puis une fois le résultat arrivé, joint proprement le `JoinHandle` dans `py.detach` (GIL relâché, zéro risque de deadlock), décode la solution via `decode_ir_solution(&params, &ir, &fixed_group_lists, &sol.base_values)`, et met en cache le `Py<SolveOutcome>` pour que deux `wait()` renvoient le même objet.
       - **Sémantique des erreurs** :
         - Si `on_progress` ou `on_log` a levé une exception Python : `wait()` relance cette exception (comme avant) et l'annulation est déclenchée.
         - Si `solve_configured_ir_cooperative_with_telemetry` échoue avec un incumbent déjà capturé : `SolveOutcome { status: SolveStatus::Error, colloscope: Some(...), ... }` ; sans incumbent : lève `SolveError`.
         - Si `decode_ir_solution` retourne `None` : lève `SolveError`.
     - **`run.__repr__`** : `"<SolveRun: finished>"` ou `"<SolveRun: running>"`.

4. **Mise à jour de `ColloscopeModel` (`colloscopes/python/src/model.rs`)** :
   - Encapsuler `(ir, params, fixed_group_lists)` dans `Arc<ModelSnapshot>` (clonage $O(1)$ au lancement de chaque `SolveRun`).
   - **Supprimer** le champ `legacy_model: OnceLock<...>` et la méthode `fn legacy_model()`.
   - Nouvelle signature de `ColloscopeModel::solve` :
     ```rust
     #[pyo3(signature = (options=None, *, on_progress=None, on_log=None))]
     fn solve(
         &self,
         py: Python<'_>,
         options: Option<&Bound<'_, PyAny>>,
         on_progress: Option<Py<PyAny>>,
         on_log: Option<Py<PyAny>>,
     ) -> PyResult<crate::solve::SolveRun>
     ```
     Si `options` est `None`, utilise `SolverOptions::optimize()` (`ParsedSolverOptions::optimize()`).
   - Mettre à jour le test unitaire `lazy_legacy_model_is_untouched_by_build_repr_blame_and_mps` dans `model.rs` (renommé ex. `model_repr_blame_and_mps_work_directly_on_ir`).

5. **Suppression de `engine.rs` & `NoEngine` et nettoyage du runner/CLI** :
   - Supprimer `colloscopes/python/src/engine.rs` et `colloscopes/python/src/engine/tests.rs`.
   - Retirer `pub mod engine;` et `pub use engine::{EngineExe, set_engine};` de `colloscopes/python/src/lib.rs`.
   - Retirer `NoEngine` de `colloscopes/python/src/errors.rs` (déclaration + `m.add("NoEngine", ...)`).
   - `colloscopes/python-runner/src/lib.rs` : retirer `pub use collomatique_python::EngineExe;`, retirer le paramètre `engine: Option<EngineExe>` de `run_python_script` et `run_python_repl`, ainsi que les appels `collomatique_python::set_engine(...)`. Mettre à jour les appels dans `colloscopes/python-runner/tests/{encoding,repl,script_args}.rs`.
   - `colloscopes/rpc-engine-colloscopes/src/lib.rs` : retirer l'argument `Some(EngineExe::Current)` des deux appels `run_python_repl` et `run_python_script`, et mettre à jour le doc-comment de `run_rpc_engine` (ne mentionner plus les jobs de stratégies ni le ré-exécutable moteur Python).
   - `colloscopes/gtk4/src/cli_script.rs` : retirer `EngineExe` et le paramètre `engine` de `cli_script::run`.
   - `colloscopes/gtk4/src/main.rs` : retirer le flag `--python-no-engine` (et son commentaire associé ; `--rpc-engine` reste inchangé pour Plan 7b).
   - `colloscopes/gtk4/src/editor/import_assistant/codegen.rs` : retirer le dernier argument `None` de l'appel à `collomatique_python_runner::run_python_script`.

6. **Tests Python & E2E (`colloscopes/python/tests/` et `colloscopes/gtk4/tests/e2e/`)** :
   - Remplacer `scripts/strategy.py` + `the_conductor_strategy_crosses_the_boundary` par `scripts/solver_options.py` + `the_solver_options_cross_the_boundary` (ordre des champs, défauts, `.optimize()`, `.search()`, champs explicites, refus `0+0`, négatifs, `time_limit=0`, non-entiers, booléens).
   - Remplacer `scripts/strategy_warnings.py` + `the_conductor_warnings_are_preflight` par `scripts/solver_warnings.py` + `the_solver_warnings_are_preflight` (3 variantes de `SolverWarning`, comparaison/hash, phrases françaises identiques à `collomatique_ui_text::solver::solver_warning_text`, mode auto sans avertissement, `0+0` refusé par `ValueError`).
   - **Nouveaux tests d'intégration *in-process* dans `colloscopes/python/tests/module.rs` (`scripts/solve_in_process.py`)** :
     - Résolution réelle sur petit document avec `SolverOptions.search()`, `SolverOptions.optimize()` (ou `model.solve()` sans argument + `time_limit`), `seed` déterministe, `on_progress`, `on_log` (vérifiant que les logs HiGHS arrivent quand `highs_threads > 0`), `stop()` coopératif, double `wait()` renvoyant le même objet, installation dans `doc.colloscope.install(...)`, et document infaisable renvoyant `SolveStatus.INFEASIBLE` !
     - Test d'exception dans `on_progress` / `on_log` propagée par `wait()` sans deadlock.
     - Test que `Drop` d'un `SolveRun` en cours sans `wait()` n'occasionne ni deadlock ni fuite durable.
   - Dans `colloscopes/python/tests/module.rs::a_model_mps_export_preserves_polarity_and_solves_with_cbc` : retirer l'étape 2 comparant contre `config.build_model` / `legacy_pb` / `legacy_sol` (et l'import `InternalVar`), en conservant l'étape 1 (parité MPS octet-pour-octet avec `lower_to_ilp_problem`) et l'étape 3 (solveur `ColloCbcSolver` + parité `CompiledEvaluator::eval_objective` à `1e-6`).
   - Dans `colloscopes/gtk4/tests/e2e/` :
     - Retirer les `.env_remove("COLLOMATIQUE_ENGINE")` résiduels dans `e2e/blame.rs`, `e2e/open_and_solve.rs` et `e2e/script_document.rs`.
     - Mettre à jour `scripts/open_and_solve_e2e.py` : `model.solve(clm.SolverOptions.search())` (plus d'`on_log` requis pour un run purement heuristique `search()`, ou test avec `SolverOptions(time_limit=5)`).
     - Mettre à jour `e2e/solve.rs` et `scripts/solve_e2e.py` : remplacer les anciens tests de résolution de rungs d'exécutable (`the_injected_engine_beats_the_environment`, `the_environment_names_the_engine`, `an_explicit_engine_beats_the_environment`, `no_engine_is_a_loud_refusal`, `a_dead_engine_fails_the_solve`) par des tests e2e pertinents du solveur *in-process* via `collomatique --python-file` :
       - `a_solve_runs_in_process_and_installs` (`SolverOptions.search()` + `SolverOptions(time_limit=2)` avec `on_progress`/`on_log`, `stop()`, vérification que `COLLOMATIQUE_ENGINE=/nonexistent/collomatique` est ignoré !),
       - `an_infeasible_problem_reports_infeasible` (`SolveStatus.INFEASIBLE`).

**Tests & validation Étape 7a.2 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-ui-text -p collomatique-python -p collomatique-python-runner -p collomatique-rpc-engine-colloscopes -p collomatique-gtk4 --no-deps --all-targets`
- `cargo test -p collomatique-ui-text`
- `cargo test -p collomatique-python`
- `cargo test -p collomatique-python-runner`
- `cargo test -p collomatique-gtk4 --lib`
- `cargo e2e` (`cargo test -p collomatique-gtk4 --features e2e`)

---

### Étape 7a.3 — Suppression de `generic/strategies` et nettoyage de `generic/rpc`, `generic/rpc-engine` et `generic/subprocesses`

**Objectif :** supprimer définitivement le crate `generic/strategies` ainsi que toute la plomberie RPC et sous-processus associée (`RunStrategy`, `StrategySubprocess`, `SubprocessSolveBackend`, `run_strategy`), tout en conservant intacte la plomberie `SolveIlp` / `SolverSubprocess` (Plan 7b).

**Fichiers modifiés :**
- `Cargo.toml` *(racine)*
- `generic/rpc/src/lib.rs`
- `generic/subprocesses/Cargo.toml`
- `generic/subprocesses/src/lib.rs`
- `generic/subprocesses/src/worker.rs` *(mise à jour doc-comment résiduel)*
- `generic/rpc-engine/Cargo.toml`
- `generic/rpc-engine/src/lib.rs`
- `generic/rpc-engine/src/tests.rs`
- `colloscopes/rpc-colloscopes/src/lib.rs` *(mise à jour doc-comment résiduel si mention de stratégies)*
- `colloscopes/gtk4/src/editor/python_repl.rs` *(ligne 418 : retrait du bras `CmdMsg::Strategy(_)`)*
- `colloscopes/gtk4/src/editor/run_python_script.rs` *(ligne 466 : retrait du bras `CmdMsg::Strategy(_)`)*

**Fichiers / dossiers supprimés :**
- `generic/strategies/` *(tout le dossier)*
- `generic/rpc/src/strategy_msg.rs`
- `generic/subprocesses/src/strategy_solver.rs`
- `generic/subprocesses/src/subprocess_solve_backend.rs`

**Spécification détaillée :**

1. **Workspace racine (`Cargo.toml`)** :
   - Retirer `"generic/strategies"` de `[workspace].members`.
   - Retirer `[profile.dev.package.collomatique-strategies]`.
   - Retirer `async-trait = "0.1"` et `futures = "0.3"` de `[workspace.dependencies]` (vérifier par `grep` qu'aucun autre `Cargo.toml` du workspace ne les référence).

2. **`generic/rpc`** :
   - Supprimer `generic/rpc/src/strategy_msg.rs`.
   - Dans `generic/rpc/src/lib.rs` :
     - Retirer `pub mod strategy_msg;` et `pub use strategy_msg::{...};`.
     - Retirer `InitMsg::RunStrategy(SerializedStrategyRequest)`, `CmdMsg::Strategy(StrategyMsg)`, `ResultMsg::StrategyControl(bool)`.
     - Mettre à jour les commentaires de doc mentionnant "ILP and strategy jobs" → "ILP jobs" (et `AppProtocol` / `NoApp`).
     - Conserver intégralement `solver_msg.rs`, `InitMsg::SolveIlp`, `CmdMsg::Solver`, `ResultMsg::SolverControl`, `ResultMsg::SolverControlWithIncumbent` et les tests associés.

3. **`generic/subprocesses`** :
   - Supprimer `generic/subprocesses/src/strategy_solver.rs` et `generic/subprocesses/src/subprocess_solve_backend.rs`.
   - Dans `generic/subprocesses/src/lib.rs` : retirer `pub mod strategy_solver;`, `pub mod subprocess_solve_backend;`, `pub use strategy_solver::...;`, `pub use subprocess_solve_backend::...;`.
   - Dans `generic/subprocesses/Cargo.toml` : retirer `collomatique-ilp-modeler`, `collomatique-strategies`, `async-trait`, `futures`. (Conserver `collomatique-rpc`, `collomatique-ilp`, `collomatique-time`, `ordered-float`, `thiserror`, `portable-pty`, `libc`, `windows-sys` — tous utilisés par `ilp_solver.rs`, `process.rs` ou `worker.rs`.)
   - Conserver intégralement `ilp_solver.rs` (`SolverSubprocess`, `SolverControl`, `IlpSolverConfig`), `worker.rs` (`EngineExe`, `Worker`) et `process.rs`.

4. **`generic/rpc-engine`, `colloscopes/gtk4` (pattern-match `CmdMsg`) & doc-comments résiduels** :
   - Dans `generic/rpc-engine/src/lib.rs` :
     - Retirer `fn run_strategy`, le bras `InitMsg::RunStrategy(serialized) => ...`, et les imports `SerializedStrategyRequest`, `StrategyMsg`, `StrategyResultData`, `StrategyStatus`.
     - Mettre à jour le doc-comment de `run_engine`.
     - Conserver intégralement `solve_ilp` et `InitMsg::SolveIlp`.
   - Dans `generic/rpc-engine/src/tests.rs` : retirer le sous-test `ResultMsg::StrategyControl(true)` dans `decode_control_response_handles_all_variants` (`ResultMsg::Ack` couvre déjà le cas de réponse inattendue).
   - Dans `generic/rpc-engine/Cargo.toml` : retirer `collomatique-ilp-modeler`, `collomatique-strategies`, `collomatique-subprocesses` et `tokio` (uniquement utilisé pour `tokio::runtime::Runtime::new()` dans `run_strategy`).
   - Dans `colloscopes/gtk4/src/editor/python_repl.rs` (ligne 418) et `colloscopes/gtk4/src/editor/run_python_script.rs` (ligne 466) : remplacer `CmdMsg::Solver(_) | CmdMsg::Strategy(_) => {}` par `CmdMsg::Solver(_) => {}` (bloquant : `CmdMsg::Strategy` n'existe plus !).
   - Mettre à jour les doc-comments résiduels mentionnant des jobs de stratégie dans `generic/subprocesses/src/worker.rs`, `colloscopes/rpc-colloscopes/src/lib.rs` et `colloscopes/rpc-engine-colloscopes/src/lib.rs`.

5. **Contrôle `Cargo.lock`** :
   - Vérifier que les seules entrées modifiées dans `Cargo.lock` sont les retraits de `collomatique-strategies`, des arêtes de dépendances retirées, et des crates externes orphelins (`rand_distr`, `async-trait`, `futures` / sous-crates uniquement tirés par eux) — **aucune** nouvelle dépendance ni montée de version. (Les entrées correspondantes devenues superflues dans `pkgs/flatpak/cargo-sources.json` restent inoffensives en `--offline` jusqu'à leur régénération au Plan 7b.)

**Tests & validation Étape 7a.3 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-rpc -p collomatique-subprocesses -p collomatique-rpc-engine -p collomatique-rpc-engine-colloscopes -p collomatique-ir-coop --no-deps --all-targets -- -D warnings`
- `cargo test -p collomatique-rpc -p collomatique-subprocesses -p collomatique-rpc-engine -p collomatique-ir-coop`
- `cargo test --workspace`

---

### Étape 7a.4 — Migration des tests de `constraints-colloscopes` et `property-tests` hors `ilp-modeler`

**Objectif :** migrer les 13 fichiers de tests de `colloscopes/constraints-colloscopes/tests/` ainsi que les 2 tests property (`colloscopes/property-tests/tests/property_ir_equivalence.rs` et `property_build_colloscopes.rs`) sur l'IR natif (`IrModel`, `lower_to_ilp_problem`, `CompiledEvaluator`, `ConfiguredColloscopeEvaluator`, `build_ir_epoch_plan`) sans perdre aucune couverture métier, afin de lever les derniers appelants de `lower_to_modeler_model`, `build_incremental_epochs` et `SolveConfig::build_model` avant leur suppression à l'Étape 7a.5.

**Fichiers modifiés :**
- `colloscopes/constraints-colloscopes/tests/common/mod.rs`
- `colloscopes/constraints-colloscopes/tests/consecutive_teachers_objective.rs`
- `colloscopes/constraints-colloscopes/tests/override_disable_regression.rs`
- `colloscopes/constraints-colloscopes/tests/pairing_build_regression.rs`
- `colloscopes/constraints-colloscopes/tests/rotation_fast_track.rs`
- `colloscopes/constraints-colloscopes/tests/no_slots_for_week_span.rs`
- `colloscopes/constraints-colloscopes/tests/subject_week_pattern.rs`
- `colloscopes/constraints-colloscopes/tests/group_lists_unification.rs`
- `colloscopes/constraints-colloscopes/tests/incompats_levels.rs`
- `colloscopes/constraints-colloscopes/tests/configured_evaluator.rs`
- `colloscopes/constraints-colloscopes/tests/solve_config_ir.rs`
- `colloscopes/constraints-colloscopes/tests/ir_equivalence.rs`
- `colloscopes/constraints-colloscopes/tests/ir_benchmark.rs`
- `colloscopes/property-tests/tests/property_ir_equivalence.rs`
- `colloscopes/property-tests/tests/property_build_colloscopes.rs`

**Spécification détaillée :**

1. **Helpers communs & protocole exact de l'oracle différentiel ILP (`tests/common/mod.rs`)** :
   - Remplacer `build_legacy_model(...) -> ColloscopeModel` par :
     - `pub fn build_specialized_ir(params: &Parameters, fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>) -> ColloscopeIrModel` (exécute `build_ir(params, BuildMode::Full)` puis `specialize_for_fixed_group_lists` si non vide).
     - Un helper générique de reconstruction/blâme ILP direct (ex. `ilp_check_blame_from_ir<E, C, O>(ir: &IrModel<Var, E, C, O>, base_config: &ConfigData<Var>) -> MinimalBlame<C>`) **strictement conforme aux 3 règles suivantes** (pour éviter tout faux positif de polarité ou d'infaisabilité) :
       1. **Abaissement sans objectifs** : appeler `lower_to_ilp_problem(&ir.without_objectives())` (et **jamais** `&ir` avec objectifs, car les linéarisations unilatérales `MaxZero`/`Abs` ne sont pas contraintes à l'égalité sous objectif nul ; sans objectifs, tous les extras atteignables par les contraintes dans `constraints-colloscopes` sont booléens et émettent une égalité exacte).
       2. **Problème de faisabilité pure des extras pour `ColloCbcSolver`** : construire un `ProblemBuilder` contenant **uniquement** :
          - toutes les variables du `Problem` abaissé,
          - les contraintes de définition d'extras (`IlpConstraintSource::DefiningExtra { .. }`),
          - une contrainte d'épinglage `var == val` pour chaque variable de base `IlpVar::Base(b)` présente dans le problème,
          - un **objectif nul** et **aucune** contrainte `IlpConstraintSource::User` (sinon tout colloscope invalide rendrait le problème infaisable avant même de pouvoir reconstruire les extras !).
       3. **Collecte du blâme minimal** : résoudre ce problème de faisabilité avec `ColloCbcSolver` (arrêt au premier incumbent), puis vérifier chaque contrainte `IlpConstraintSource::User { desc, .. }` du `Problem` abaissé contre la `ConfigData` retournée par CBC et pousser chaque `desc` violée dans `MinimalBlame::new()`.

2. **Tests structurels d'inspection de modèle (6 fichiers — migration directe sur `ColloscopeIrModel`)** :
   - `consecutive_teachers_objective.rs` : inspecter `ir.extra_names()` / `ir.iter_extras()` pour `ExtraVarName::AvoidTwiceInARowPenalty` (et `ir.objectives()` pour vérifier qu'il est bien présent à l'objectif) et `ir.constraints()` pour `ConstraintDesc::Level4(PreferenceConstraint::AvoidTwiceInARow { .. })`.
   - `override_disable_regression.rs` : inspecter `ir.constraints()` et `ir.extra_names()` / `ir.iter_extras()` directement.
   - `pairing_build_regression.rs` : construire l'IR + appeler `lower_to_ilp_problem(&ir)` (vérifie l'absence de panique sur tout le pipeline) et inspecter `ir.constraints()`.
   - `rotation_fast_track.rs` : inspecter `ir.constraints()` et `ir.extra_names()` / `ir.iter_extras()` directement.
   - `no_slots_for_week_span.rs` : inspecter `ir.constraints()` directement.
   - `subject_week_pattern.rs` : inspecter `ir.constraints()`, `ir.base_vars()` et `ir.extra_names()` / `ir.iter_extras()` directement (plus de `InternalVar` ni `ConstraintSource`).

3. **Tests structurels + solveur ILP (`group_lists_unification.rs`, `incompats_levels.rs`)** :
   - Remplacer `common::build_legacy_model` et `config.build_model` par `common::build_specialized_ir` / `config.build_ir` + `lower_to_ilp_problem`.
   - Remplacer les motifs `InternalVar::Base` / `InternalVar::Extra` / `InternalVar::Helper` / `ConstraintSource::User` par les homologues directs `IlpVar::Base` / `IlpVar::Extra` / `IlpVar::Helper` / `IlpConstraintSource::User`.
   - Pour les assertions de blâme qui utilisaient `model.checker_solution_from_data_with(...)`, utiliser le helper `ilp_check_blame_from_ir` (ou `ColloscopeEvaluator` / `ConfiguredColloscopeEvaluator` selon l'intention du test).

4. **Tests d'équivalence, de configuration et property tests (`configured_evaluator.rs`, `solve_config_ir.rs`, `ir_equivalence.rs`, `ir_benchmark.rs`, `property_ir_equivalence.rs`, `property_build_colloscopes.rs`)** :
   - **`configured_evaluator.rs`** : remplacer l'oracle `ConfiguredColloscopeModel::checker_solution_from_data_with` par le helper direct `ilp_check_blame_from_ir(&ir, &base_config)` (section 1 ci-dessus).
   - **`solve_config_ir.rs`** : retirer le bras `config.build_model` (et le check de log `build_model`) ; vérifier directement `config.build_ir` (y compris les 3 marqueurs `---` `(1/3)`, `(2/3)`, `(3/3)`), `lower_to_ilp_problem(&ir)`, `ColloCbcSolver` et `CompiledEvaluator` / `ConfiguredColloscopeEvaluator` (faisabilité, objectif exact à `1e-6`, pins, ancres L1, cross-period, scénario mixte Hogwarts).
   - **`ir_equivalence.rs`** :
     - Oracle 1 (`ColloscopeEvaluator::check` vs ILP) : basculer le côté ILP de `build_legacy_model` (`ilp-modeler`) vers le helper direct **`ilp_check_blame_from_ir(&specialized_ir, &config)`** (`lower_to_ilp_problem(&specialized_ir.without_objectives())`, fusionné avec `check_group_lists`). Cela préserve un véritable oracle différentiel **évaluateur IR ↔ linéarisation ILP directe** !
     - Oracles 2 et 3 : inchangés.
     - Oracle 4 : retirer le côté `lower_to_modeler_model` ; résoudre directement `lower_to_ilp_problem(&specialized_ir)` avec `ColloCbcSolver` et vérifier sur la solution optimale : 0 violation dans `ColloscopeEvaluator::check`, parité `CompiledEvaluator::eval_objective` à `1e-6`, et égalité exacte `sum(eval_objective_by_tag) == eval_objective`.
   - **`ir_benchmark.rs`** : retirer uniquement la mesure `lower_to_modeler_model` / `build_model` de `Metric 3`, en conservant toutes les mesures `build_ir`, `specialize_for_fixed_group_lists`, `lower_to_ilp_problem` et `ColloscopeEvaluator`.
   - **`colloscopes/property-tests/tests/property_ir_equivalence.rs`** :
     - Remplacer `build_legacy_model` / `ilp_model.checker_solution_from_data_with` dans Oracle 1 par le même protocole direct `lower_to_ilp_problem(&specialized_ir.without_objectives())` (variables + `DefiningExtra` + pins de base, objectif nul, sans contraintes `User`, puis vérification des `IlpConstraintSource::User` dans `MinimalBlame`).
     - Retirer l'appel `lower_to_modeler_model(&ir_spec)` en fin de `check_state_equivalence` (conserver `lower_to_ilp_problem(&ir_spec)`).
   - **`colloscopes/property-tests/tests/property_build_colloscopes.rs`** :
     - Remplacer `lower_to_modeler_model(&ir)` + `build_incremental_epochs(&model)` par `build_ir_epoch_plan(&inner.params, &ir)`.
     - Retirer les imports obsolètes (`build_incremental_epochs`, `lower_to_modeler_model`) et mettre à jour le doc-comment de tête (`SolveConfig::build_model` → `SolveConfig::build_ir`).

**Tests & validation Étape 7a.4 :**
- `cargo fmt --all --check`
- `cargo test -p collomatique-constraints-colloscopes` (y compris tous les tests d'intégration migrés !)
- `cargo test -p collomatique-property-tests --features fuzz --no-run` (vérifie la compilation des property tests derrière le feature `fuzz`)
- `cargo clippy -p collomatique-constraints-colloscopes -p collomatique-property-tests --no-deps --all-targets --all-features -- -D warnings`

---

### Étape 7a.5 — Coupure définitive de `collomatique-ilp-modeler` dans `generic/model-ir` et `colloscopes/constraints-colloscopes`

**Objectif :** supprimer `lower_to_modeler_model`, `SolveConfig::build_model`, `incremental.rs` et rompre complètement toute dépendance de `generic/model-ir` et `colloscopes/constraints-colloscopes` envers `collomatique-ilp-modeler`, tout en laissant `generic/ilp-modeler` et `rooms/*` strictement intacts.

**Fichiers ajoutés :**
- `generic/model-ir/src/violation_implication.rs`

**Fichiers modifiés :**
- `generic/model-ir/Cargo.toml`
- `generic/model-ir/src/lib.rs`
- `generic/model-ir/src/eval.rs`
- `generic/model-ir/src/ilp.rs`
- `generic/model-ir/src/ilp_tests.rs`
- `generic/model-ir/src/tests.rs`
- `colloscopes/constraints-colloscopes/Cargo.toml`
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/src/config.rs`
- `colloscopes/constraints-colloscopes/src/config/tests.rs`
- `colloscopes/constraints-colloscopes/src/types/violation_order.rs`

**Fichiers supprimés :**
- `colloscopes/constraints-colloscopes/src/incremental.rs`

**Spécification détaillée :**

1. **`generic/model-ir`** :
   - Créer `generic/model-ir/src/violation_implication.rs` reprenant exactement `pub trait ViolationImplication`, `impl<T: ViolationImplication> ViolationImplication for &T`, `pub struct MinimalBlame<T>` (`new`, `push`, `into_vec`, `iter`, `len`, `is_empty`, `FromIterator`, `Default`) et sa suite de tests unitaires (copiée de `generic/ilp-modeler/src/violation_implication.rs` sans modifier le fichier d'origine pour `rooms/*`).
   - Dans `generic/model-ir/src/lib.rs` :
     - Ajouter `pub mod violation_implication;` et `pub use violation_implication::{MinimalBlame, ViolationImplication};`.
     - Retirer `pub use collomatique_ilp_modeler::{DescribeVar, MinimalBlame, ViolationImplication};`.
     - Retirer `lower_to_modeler_model` et `lower_to_modeler_model_with_log` des réexports de `ilp`.
     - Conserver `constraint_reachable_extras` (utilisé par `generic/ir-solver/src/compile.rs` !).
   - Dans `generic/model-ir/src/eval.rs` : remplacer `use collomatique_ilp_modeler::{MinimalBlame, ViolationImplication};` par `use crate::violation_implication::{MinimalBlame, ViolationImplication};`.
   - Dans `generic/model-ir/src/ilp.rs` :
     - Retirer `use collomatique_ilp_modeler::{ExtraVar, Model, Modeler, Var};`, `enum DraftVar`, `pub fn lower_to_modeler_model`, `pub fn lower_to_modeler_model_with_log`, `IrModel::lower_to_modeler_model`, `IrModel::lower_to_modeler_model_with_log`, et tout import devenu inutilisé (`std::convert::Infallible`, `constraint_reachable_extras` si plus utilisé dans `ilp.rs`).
     - Mettre à jour le doc-comment en tête de `ilp.rs`.
   - Dans `generic/model-ir/src/ilp_tests.rs` :
     - Retirer `use collomatique_ilp_modeler::InternalVar;`, `fn count_modeler_helpers`, les appels `lower_to_modeler_model*` et le groupe 4 (`modeler_*`).
     - Conserver intégralement toutes les assertions sur `lower_to_ilp_problem`, `lower_to_ilp_problem_with_desc`, `Polarity`, `constraint_reachable_extras`, `IlpColumnMap` et l'oracle force brute ! (Ex. dans `equity_int_max_minus_int_min_zero_helpers_in_ilp_and_exact_in_modeler` et les tests d'erreurs de bornes, garder la moitié `lower_to_ilp_problem` intacte.)
   - Dans `generic/model-ir/src/tests.rs` : retirer la ligne `fn _assert_describe<T: DescribeVar>() {}`.
   - Dans `generic/model-ir/Cargo.toml` : retirer `collomatique-ilp-modeler = { path = "../../generic/ilp-modeler", default-features = false }`.

2. **`colloscopes/constraints-colloscopes`** :
   - Supprimer `colloscopes/constraints-colloscopes/src/incremental.rs`.
   - Dans `colloscopes/constraints-colloscopes/src/config.rs` :
     - Supprimer `SolveConfig::build_model` et l'import `ConfiguredColloscopeModel`.
     - Remplacer `use collomatique_ilp_modeler::ViolationImplication;` par `use collomatique_model_ir::ViolationImplication;`.
     - Mettre à jour les doc-comments mentionnant `ConfiguredColloscopeModel` / `SolveConfig::build_model` → `ConfiguredIrModel` / `SolveConfig::build_ir`.
   - Dans `colloscopes/constraints-colloscopes/src/config/tests.rs` : remplacer `use collomatique_ilp_modeler::MinimalBlame;` par `use collomatique_model_ir::MinimalBlame;`.
   - Dans `colloscopes/constraints-colloscopes/src/types/violation_order.rs` : remplacer `collomatique_ilp_modeler::ViolationImplication` par `collomatique_model_ir::ViolationImplication` (lignes 541 et 1153).
   - Dans `colloscopes/constraints-colloscopes/src/lib.rs` :
     - Retirer `mod incremental;` et `pub use incremental::build_incremental_epochs;`.
     - Retirer `pub use collomatique_ilp_modeler::{...};`.
     - Retirer `lower_to_modeler_model` et `lower_to_modeler_model_with_log` des réexports de `collomatique_model_ir`.
     - Ajouter `MinimalBlame, ViolationImplication` dans `pub use collomatique_model_ir::{...};` (et `IlpConstraintSource, IlpVar` si utile aux tests).
     - Retirer les alias `pub type ColloscopeModel = ...;` et `pub type ConfiguredColloscopeModel = ...;`.
   - Dans `colloscopes/constraints-colloscopes/Cargo.toml` : retirer `collomatique-ilp-modeler = { path = "../../generic/ilp-modeler" }`.

**Tests & validation Étape 7a.5 :**
- `cargo fmt --all --check`
- `cargo clippy -p collomatique-model-ir -p collomatique-constraints-colloscopes -p collomatique-ir-solver -p collomatique-ir-coop --no-deps --all-targets --all-features -- -D warnings`
- `cargo test -p collomatique-model-ir --all-features`
- `cargo test -p collomatique-constraints-colloscopes`
- `cargo test -p collomatique-rooms -p collomatique-constraints-rooms -p collomatique-ilp-modeler` *(vérifie que `rooms/*` et `ilp-modeler` passent sans aucune modification !)*
- `cargo check --workspace --all-targets --all-features`
- `cargo check -p collomatique-model-ir -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`

---

### Étape 7a.6 — Validation globale bout-en-bout, audit de graphe de dépendances & mise à jour de la roadmap

**Objectif :** vérifier tous les invariants transverses sur l'ensemble du workspace et synchroniser la documentation d'architecture.

**Fichiers modifiés :**
- `docs/plans/solver_architecture_roadmap.md`

**Vérifications obligatoires :**

1. **Audit du graphe de dépendances et des invariants de périmètre** :
   - Aucune occurrence de `collomatique-strategies` / `collomatique_strategies` dans le code ou les `Cargo.toml`.
   - Aucun crate de `colloscopes/*` ni de `generic/*` (hors `generic/ilp-modeler` et `generic/ilp-modeler-derive`) ne dépend de `collomatique-ilp-modeler` :
     ```bash
     grep -rn --exclude-dir=.git --exclude-dir=target 'collomatique-ilp-modeler' --include='Cargo.toml' .
     # Résultat attendu uniquement : Cargo.toml (profile.dev), generic/ilp-modeler*, rooms/constraints-rooms, rooms/rooms
     ```
   - `colloscopes/python/Cargo.toml` n'a aucune dépendance envers `collomatique-subprocesses` ni `collomatique-strategies`, et aucune référence à `COLLOMATIQUE_ENGINE` ou `legacy_model` ne subsiste dans `colloscopes/python/src/`.
   - `rooms/*`, `generic/collo-cbc`, `generic/ir-coop/src/cbc_worker.rs`, `pkgs/nix/*`, `pkgs/flatpak/*` n'ont subi aucune modification.
   - `Cargo.lock` ne comporte aucun ajout ni changement de version de crate externe crates.io.

2. **Suite complète de tests et vérifications** :
   ```bash
   cargo fmt --all --check
   cargo clippy --workspace --no-deps --all-targets --all-features
   cargo test --workspace
   cargo e2e
   cargo test -p collomatique-property-tests --features fuzz --no-run
   cargo check -p collomatique-model-ir -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features
   ```
   *(Optionnel recommandé si temps disponible : exécuter `cargo test -p collomatique-property-tests --features fuzz --test property_ir_equivalence` pour valider l'oracle différentiel migré sur les marches aléatoires.)*

3. **Synchronisation de la roadmap (`docs/plans/solver_architecture_roadmap.md`)** :
   - Passer la ligne **Plan 7a** du tableau d'avancement à `✅ Terminé`, résumer les changements effectués dans la section `### Plan 7a`, et préciser le périmètre restant exact pour le **Plan 7b** (retrait de `ExactBackend::CoinCbc`, `cbc_worker.rs`, `collo-cbc`, `InitMsg::SolveIlp` / `SolverSubprocess` / `EngineExe` dans `ir-coop`, nettoyage de `env.COLLOMATIQUE_DEFAULT_ENGINE` dans `pkgs/nix/collomatique-python.nix`, retrait de `cbc` dans Nix/Flatpak/Windows/CI).

---

## 4. Risques et points de vigilance

| Risque / subtilité | Impact | Parade prévue dans ce plan |
|---|---|---|
| **Deadlock GIL dans `Drop for SolveRun` (Python)** | Si `Drop` appelle `JoinHandle::join()` alors que Python tient le GIL et qu'un callback `on_progress`/`on_log` attend `Python::attach`, le processus se fige définitivement. | `Drop` pose uniquement `dropped = true` (`AtomicBool`) + `cancel.cancel()`, sans jamais joindre. Les callbacks testent `dropped` avant `Python::attach`. Le `JoinHandle` n'est joint que dans `wait()` à l'intérieur de `py.detach(...)`. Test dédié dans `solve_in_process.py`. |
| **Collision de trait `ViolationImplication` entre `model-ir` et `ilp-modeler`** | Si `model-ir` définit son propre trait `ViolationImplication` alors que `constraints-colloscopes` dépend encore d'`ilp-modeler`, les impls ne correspondent plus. | La création de `generic/model-ir/src/violation_implication.rs` et la bascule de `constraints-colloscopes` hors `ilp-modeler` sont regroupées dans la même étape atomique (**7a.5**), une fois tous les tests migrés en **7a.4**. |
| **`constraint_reachable_extras` utilisé par `generic/ir-solver`** | Pourrait être supprimé par erreur lors du retrait de `lower_to_modeler_model`. | Explicitement conservé dans `generic/model-ir/src/polarity.rs` et réexporté par `generic/model-ir/src/lib.rs` (appelé dans `generic/ir-solver/src/compile.rs:228`). |
| **Cibles derrière features optionnels (`e2e`, `fuzz`)** | `cargo test --workspace` seul ne compile ni `colloscopes/gtk4/tests/e2e.rs` (`--features e2e`) ni `colloscopes/property-tests/tests/{property_ir_equivalence,property_build_colloscopes}.rs` (`--features fuzz`). | Validations explicites `cargo e2e` dès l'Étape **7a.2**, `cargo test -p collomatique-property-tests --features fuzz --no-run` dès l'Étape **7a.4**, `cargo check --workspace --all-targets --all-features` à l'Étape **7a.5**, puis `cargo clippy --workspace --all-targets --all-features` à l'Étape **7a.6**. |
| **Oracle ILP différentiel sans `ilp-modeler` (Étape 7a.4)** | Abaisser `&ir` avec objectifs laisse des linéarisations unilatérales `MaxZero`/`Abs` sous-contraintes sous objectif nul, et inclure les contraintes `User` rendrait infaisable tout colloscope invalide. | Toujours abaisser `ir.without_objectives()` et ne passer à `ColloCbcSolver` que les variables, les contraintes `DefiningExtra` et les pins `IlpVar::Base` (objectif nul, 0 contrainte `User`), puis évaluer les contraintes `IlpConstraintSource::User` contre la solution reconstruite. |
| **Appelant discret de `run_python_script` dans `import_assistant/codegen.rs`** | Casserait la compilation de `colloscopes/gtk4` lors du retrait du paramètre `engine` dans `collomatique-python-runner`. | Explicitement inventorié dans l'Étape **7a.2** (`colloscopes/gtk4/src/editor/import_assistant/codegen.rs:2771`). |
| **Rétro-impact involontaire sur `rooms/*` ou CoinCBC (Plan 7b)** | Hors périmètre ; casserait `rooms/*` ou forcerait des modifications Nix/Flatpak prématurées. | `generic/ilp-modeler*`, `rooms/*`, `generic/collo-cbc`, `generic/ir-coop/src/cbc_worker.rs`, `InitMsg::SolveIlp`, `SolverSubprocess` et `pkgs/*` sont verrouillés intacts et re-testés explicitement à chaque étape critique. |
| **Invariant `AGENTS.md` (modales transactionnelles & 0 bouton console)** | Régression UX lors de la promotion du solveur GTK4. | `ir_solver::config_extension` et `solver_config_dialog` restent strictement transactionnels ; `ir_solver::Dialog` reste non-modal sans aucun bouton console ; seul `WINDOW_TITLE` et le titre des fenêtres évoluent. |
