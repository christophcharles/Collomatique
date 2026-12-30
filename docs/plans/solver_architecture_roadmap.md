# Rapport d'architecture et feuille de route (`solver_revamp`)

*Date : 29 décembre 2026 — État de référence : branche `solver_revamp` (Plans 1 à 8 terminés : retrait complet de CoinCBC au Plan 7b, puis ajout au Plan 8 de l'archive multi-critères passive Pareto de bout en bout de `generic/model-ir` jusqu'au tableau de bord GTK4).*

### État d'avancement global

| Phase | Document détaillé | Statut |
|---|---|---|
| **Plan 1** — Socle `generic/model-ir`, `CompiledEvaluator`, `lower_to_ilp_problem`, `ir_builder`, `group_list_checker` | `docs/plans/solver_revamp.md` | ✅ Terminé |
| **Plan 2** — Grand ménage & vérification instantanée en mémoire dans GTK4 (~2 ms) & Python | `docs/plans/plan2_instant_verification_cleanup.md` | ✅ Terminé |
| **Plan 3** — `SolveConfig::build_ir`, `DependencyGraph`/`filter`/`objectify`/`IrModelDesc`, Export MPS direct, frontière `ConfiguredIrModel` | `docs/plans/plan3_solve_config_ir.md` | ✅ Terminé |
| **Plan 4** — Solveur heuristique incrémental (`generic/ir-solver`, par époques) + Miniature temps réel GTK4 (bouton dédié) | `docs/plans/plan4_heuristic_solver_minimap.md` | ✅ Terminé |
| **Plan 4b** — Renforcement heuristique & presolve générique (`wdeg` aging, MRV demandes, LCV, coupes agrégées, CBJ) | `docs/plans/plan4b_ir_solver_heuristics.md` | ✅ Terminé |
| **Plan 4c** — Optimisation *anytime* par LNS (*Ruin & Recreate*) post-incumbent dans `generic/ir-solver` | `docs/plans/plan4c_ir_solver_lns.md` | ✅ Terminé |
| **Plan 4d** — ILS (*Large Ruin* + Pool Élite) & Portefeuille multi-graines coopératif | `docs/plans/plan4d_ir_solver_ils_portfolio.md` | ✅ Terminé |
| **Plan 5** — Backend CoinCBC direct en sous-processus & résolution coopérative bidirectionnelle (`SharedEliteHub`, injection à chaud `CbcHeuristic`) | `docs/plans/plan5_direct_cbc_cooperative.md` | ✅ Terminé |
| **Plan 6** — Refonte du tableau de bord GTK4 & télémétrie multi-moteurs (courbe score/borne, miniatures par fil, console CoinCBC, détail par famille) | `docs/plans/plan6_solver_dashboard_telemetry.md` | ✅ Terminé |
| **Plan 6b** — Backend exact **HiGHS** (*in-process* via `collo-highs` / `highs-sys`, choix CoinCBC/HiGHS dans l'UI, benchmarks A/B) | `docs/plans/plan6b_highs_backend.md` | ✅ Terminé |
| **Plan 6c** — Répartition des cœurs par affinité (*weighted water-filling*), **HiGHS multicoeur** en hybride, refonte de la configuration (préréglages + modale dédiée sans CoinCBC) & retouches UI | `docs/plans/plan6c_solver_config_and_multicore_highs.md` | ✅ Terminé |
| **Plan 7a** — Bascule complète & nettoyage du moteur hérité (GTK4, Python, `ui-text`, suppression `generic/strategies`, `SolveConfig::build_model`, `incremental.rs`, `lower_to_modeler_model`, `RunStrategy`, rupture définitive avec `collomatique-ilp-modeler`) | `docs/plans/plan7a_solver_cutover_cleanup.md` | ✅ Terminé |
| **Plan 7b** — Retrait complet de CoinCBC & adaptation des chaînes de build/packaging (`ColloHighsSolver` par défaut dans `generic/ilp`, retrait `collo-cbc`/`coin_cbc`/`good_lp`/`cbc_worker`, moitié ILP `SolveIlp`/`SolverSubprocess` de `rpc*`/`subprocesses` — en conservant le transport `Worker`/`--rpc-engine` pour REPL/scripts Python hébergés —, Nix, Flatpak, Windows/CI) | `docs/plans/plan7b_remove_coincbc_and_packaging.md` | ✅ Terminé |
| **Plan 8** — Archive multi-critères passive (Front de Pareto / Profils par `ObjectiveTag`) | `docs/plans/plan8_pareto_archive.md` | ✅ Terminé |

Ce document conserve l'analyse d'origine post-Plan 1 (sections 1 à 4, annotées au fil des Plans 2 à 8), puis présente l'architecture cible (section 5) et la feuille de route à jour (section 6).

---

## 1. Réponse rapide à la question : « Où reste-t-il de l'ancien ILP ? »

> **Statut post-Plan 7b** : les points 1 à 5 ci-dessous sont **intégralement réglés** (Plans 2, 3, 4–6c, 7a et 7b ✅). Plus aucun crate de `colloscopes/*` ni de `generic/model-ir` ne dépend de `collomatique-ilp-modeler` ou de `generic/strategies` (supprimé), GTK4 comme Python s'exécutent 100 % sur l'IR natif + solveur coopératif IR + HiGHS *in-process*, et **CoinCBC est intégralement retiré** du workspace, de `Cargo.lock`, de `pkgs/flatpak/cargo-sources.json` et de toutes les chaînes de packaging/CI (Nix, Flatpak, Windows, GitHub Actions). Seul le projet annexe gelé `rooms/*` (point 6, hors périmètre, désormais lui aussi basculé sur `ColloHighsSolver`) reste sur `generic/ilp-modeler`.

En résumé, il en reste **un peu plus que la seule résolution**, parce que le Plan 1 avait volontairement gelé `colloscopes/gtk4`, `colloscopes/python`, `generic/strategies`, `generic/rpc*`, `generic/subprocesses` et `rooms/*` :

1. **La vérification temps réel du colloscope dans GTK4 (`colloscopes/gtk4/src/editor/colloscope.rs`) utilise encore 100 % l'ancien chemin ILP + sous-processus CoinCBC !**
   - Seule la vérification des *listes de groupes* (`group_list_checker.rs`, appelée dans `config_dialog.rs`) a été basculée sur l'IR au Plan 1.
   - Le panneau Colloscope, lui, continue sur chaque édition (après 500 ms de debounce) de construire un `ColloscopeModel` complet (`ilp-modeler`) puis de **lancer un sous-processus CoinCBC** (`SolverSubprocess`) juste pour reconstruire les variables intermédiaires et calculer le blâme.
2. **La vérification dans l'API Python (`colloscopes/python/src/model.rs::blame`) utilise aussi encore l'ancien chemin `ilp-modeler` + sous-processus CoinCBC.**
3. **Des éléments de debug / statistiques ILP dans l'interface sont déjà quasi caducs** :
   - Le bouton terminal de `blame_dialog.rs` (log CBC de 10 000 lignes sur chaque édition),
   - Les statistiques `IlpProblemInfo` (`Variables ILP`, `Contraintes ILP`) dans `advanced_tools.rs`, alimentées par le build de fond de `colloscope.rs`,
   - Et même une anomalie héritée : dans `advanced_tools.rs`, le bouton **Exporter le problème ILP (MPS)** est grisé tant que `ilp_info.is_none()`, alors que `mps::Workflow` (`advanced_tools/mps.rs`) n'utilise **pas du tout** le problème ILP de fond et reconstruit toujours un nouveau `ConfiguredColloscopeModel` à la demande !
4. **La résolution (`SolveConfig`, `generic/strategies`, `generic/rpc*`, `generic/subprocesses`, `run_solver.rs`, `python/src/solve.rs`)** repose encore intégralement sur `generic/ilp-modeler`, ce qui crée un **pipeline hybride sous-optimal** (IR → `ilp-modeler` #1 → filtrage `ilp-modeler` → `ilp-modeler` #2 → sérialisation `ModelDesc` → `ilp-modeler` #3 dans le worker → sous-processus CBC de reconstruction d'extras).
5. **L'export MPS** (`advanced_tools/mps.rs`, `diagnostics.rs`, `python/src/model.rs::export_mps`) passe par `SolveConfig::build_model` (`ilp-modeler`), avec une option « Vérification seule » (`checker=True`).
6. **Le projet annexe `rooms/constraints-rooms`** utilise encore `generic/ilp-modeler`.

---

## 2. Inventaire complet des composants et de leur statut

### 2.1 Composants pérennes (socle déjà en place)

| Composant | Rôle actuel | État |
|---|---|---|
| `generic/model-ir` (noyau, arène CSR, DFS, bornes, `specialize`, `DependencyGraph`, `filter`, `objectify`, `IrModelDesc`, `violation_implication`) | IR déclarative générique, source unique de vérité ; propriétaire direct de `ViolationImplication` et `MinimalBlame` (0 dépendance `ilp-modeler`) | **Pérenne** — complet & indépendant (Plans 1, 3 & 7a ✅) |
| `generic/model-ir/src/eval.rs` (`CompiledEvaluator`, `EvalScratch`, `ObjectiveAxisMap`) | Évaluateur exact en `i64` : contraintes, `MinimalBlame`, `reconstruct_extras`, `eval_objective`, `eval_objective_by_tag`, évaluation vectorielle mono-passe `eval_objective_with_axes` et `check_and_eval_objective_with_axes` (zéro allocation / zéro `HashMap` en boucle chaude) | **Pérenne** — en production dans GTK4 & Python (~2 ms sur Hogwarts ; Plans 1, 2 & 8 ✅) |
| `generic/model-ir/src/ilp.rs` (`lower_to_ilp_problem`, `lower_to_ilp_problem_with_desc`, `IlpColumnMap`) + `polarity.rs` | Compilateur pur `IrModel → collomatique_ilp::Problem` avec analyse de polarité complète et reconstruction exacte des MIP starts (`Base`/`Extra`/`Helper`) ; pont `lower_to_modeler_model` supprimé | **Pérenne** — en production sur l'export MPS (Plan 3 ✅) et sur le solveur coopératif (Plans 5, 6b & 7a ✅) |
| `colloscopes/constraints-colloscopes/src/ir_builder.rs` + `ir_builder/*` + `config.rs` (`SolveConfig::build_ir`) | Traduction canonique unique `Parameters → ColloscopeIrModel → ConfiguredIrModel` (`SolveConfig::build_model` et `incremental.rs` supprimés, 0 dépendance `ilp-modeler`) | **Pérenne** — source unique de vérité métier (Plans 1, 3 & 7a ✅) |
| `colloscopes/constraints-colloscopes/src/evaluator.rs` (`ColloscopeEvaluator`, `ConfiguredColloscopeEvaluator`, `GroupListsCore`) | Vérification complète + listes de groupes + calcul du score/tags sans reconstruction d'IR sur édition | **Pérenne** — en production dans GTK4 & Python (Plans 2 & 3 ✅) |
| `generic/ir-solver` (`collomatique-ir-solver`) + `generic/ir-coop` (`collomatique-ir-coop`) + `colloscopes/constraints-colloscopes/src/{ir_solve,pareto}.rs` | Moteur de résolution unique de GTK4 & Python : solveur heuristique incrémental 100 % Rust/WASM (`ir-solver`) + archive multi-critères passive générique (`ParetoFront`, `ParetoFilter`, `ParetoPlan`, `ParetoArchive`, `ParetoSolution`, `ParetoRole`, `ParetoConfig`, `IrSolverEvent::ParetoArchive`) + orchestrateur natif coopératif bidirectionnel 100 % *in-process* HiGHS (`ir-coop`, zéro dépendance directe `subprocesses`/`time`/`rpc*` : allocateur par affinité `allocate_threads_by_affinity` / `TaskAffinity` avec budget auto `(cpus/2).clamp(1, 8)`, HiGHS multicoeur en `ExactOnly` et `HybridCooperative`, `exact_threads_override`, `exact_common.rs`, `highs_worker.rs` *in-process*, flux de logs borné) + macro-axes métier (`ColloscopeParetoAxis::{ProximityContinuity, Rotations, ComfortCosts, Pairings}`, `build_colloscope_pareto_plan`, `label_pareto_archive`, `format_pareto_axis_highlights`) | **Pérenne** — moteur unique en production (Plans 4–8 ✅) |
| `colloscopes/gtk4/src/editor/ir_solver/*` (`Dialog`, `ColloscopeMinimap`, `ConvergenceChart`, `ParetoCandidatesCard` dans `pareto_list.rs`, `ExactConsoleView` dans `exact_console.rs`, `ExactWorkerUi` dans `worker_views.rs`, `CandidateStore`, `ScoreBreakdown`, `ScoreBreakdownDelta`, `ConfigExtension`, `solver_config_dialog`) | Seul solveur de l'application GTK4 (`run_solver*` et `loading_dialog` supprimés) : tableau de bord non-modal multi-moteurs (`adw::ViewStack` + barre inférieure de mini-cartes cliquables, 0 bouton console), KPIs permanents avec `Dialog::best_objective()` ancré sur `global_best()` et nombre de fils HiGHS (ex. `2 IR + 4 HiGHS`), bouton `"Arrêter"` explicite, grande miniature GPU + décomposition du score par `ConfiguredObjectiveTag` avec colonne `Δ vs Meilleure globale` (`ScoreBreakdownDelta`), courbe vectorielle primal/dual (`Afficher les 5 dernières minutes`) + carte `"Solutions retenues (N)"` (`ParetoCandidatesCard`, préservation stable de la sélection via `CandidateStore::replace_from_pareto`), vues détaillées par fil `Heuristique 1..N` + vue/console HiGHS multicoeur (`ExactConsoleView` / `ExactWorkerUi`), modale transactionnelle `"Configuration de la résolution"` (**Optimisation complète** / **Recherche simple** + **Personnalisée**, 100 % HiGHS) | **Pérenne** — seul solveur GTK4 en production (Plans 4–8 ✅) |
| `colloscopes/python` + `colloscopes/ui-text::solver` | API Python *in-process* (`SolverOptions` avec `.optimize()` / `.search()` / `.warnings()`, `SolverWarning`, `SolveStatus::{OPTIMAL, FEASIBLE, INFEASIBLE, NO_SOLUTION, ERROR}`, `SolveProgress`, `SolveOutcome`, `SolveRun` sur thread natif sans sous-processus ni `COLLOMATIQUE_ENGINE`), partageant le vocabulaire français (`SolveVerdict`, `SolverWarning`) avec GTK4 via `colloscopes/ui-text::solver` | **Pérenne** — en production, 0 sous-processus / 0 `strategies` (Plan 7a ✅) |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | Façade historique de vérification des groupes (délègue à `GroupListsCore`) | **Pérenne / simplifiable** (déjà unifié sur l'IR) |
| `generic/ilp` + `generic/collo-highs` | Représentation matricielle ILP (`generic/ilp`, feature par défaut `collo_highs` exposant `ColloHighsSolver`, `default-features = false` pur Rust / WASM-safe ; anciens backends `collo_cbc`/`coin_cbc`/`good_lp` supprimés) et wrapper Rust FFI sûr *in-process* autour de `highs-sys` (`collo-highs`, sans dépendance OS / prêt `wasm32-unknown-emscripten`, chargement CSR, `mip_heuristic_effort = 0.0`, callbacks logs/progression/injection à chaud) | **Pérenne** — 100 % HiGHS, zéro CoinCBC (Plans 6b & 7b ✅) |
| `generic/mps` | Sérialisation d'un `collomatique_ilp::Problem` vers `.mps` | **Pérenne** (outil de diagnostic/benchmark externe) |
| `generic/rpc` + `generic/rpc-engine` + `generic/subprocesses` + `colloscopes/rpc*` | Transport générique `Worker` / `Process` / `--rpc-engine` et protocole `AppProtocol` dédiés au REPL Python, à l'exécution de scripts Python hébergés et à l'installateur de paquets GTK4 (zéro dépendance `collomatique-ilp` / `collomatique-time` / `ordered-float` dans la couche `generic/`) | **Pérenne** — Python hébergé uniquement (Plans 7a & 7b ✅) |
| `colloscopes/greedy-groups` | Heuristique gloutonne autonome de remplissage des listes de groupes | **Existant à conserver en l'état** — l'objectif métier d'un « bon découpage » reste un sujet de réflexion ouvert ; à terme unifiable dans `IrModel` (voir §5.4) |

### 2.2 Éléments caducs — supprimés / nettoyés au Plan 2 ✅

> **Statut** : tous les points de ce tableau ont été traités et validés au **Plan 2** (`docs/plans/plan2_instant_verification_cleanup.md`). L'export MPS est également passé sur `ConfiguredIrModel → lower_to_ilp_problem` au **Plan 3**.

| Emplacement | Élément | Pourquoi il est caduc |
|---|---|---|
| `colloscopes/gtk4/src/editor/colloscope.rs` | `DEBOUNCE_DURATION` (500 ms), `IlpProblem`, `IlpRepr`, `ReprControl`, `ComputationArtifact`, `InflightComputation::{IlpProblem, IlpRepr}`, `launch_ilp_problem`, `launch_ilp_repr`, `kill_inflight_repr` | Tout cet échafaudage n'existait que parce que la vérification prenait ~2 s et lançait un sous-processus CoinCBC non interruptible. `ColloscopeEvaluator` vérifie Hogwarts en **~2 ms** en mémoire (0 ms de build IR sur édition de colloscope/groupes ; ~30 ms de build IR uniquement quand `Parameters` change). |
| `colloscopes/gtk4/src/editor/colloscope/blame_dialog.rs` | Bouton terminal + `DebugView` de 10 000 lignes + états `Debouncing` / `ComputingConstraints` / `RecomputingWarnings` | Le log CBC par édition n'a plus de sens sans solveur de vérification. (Si souhaité, on peut garder un petit résumé discret de timing/taille IR ou simplement supprimer la vue debug de ce dialogue.) |
| `colloscopes/gtk4/src/editor.rs` & `advanced_tools.rs` | `ColloscopeOutput::UpdateIlpProblem`, `EditorInput::UpdateIlpProblem`, `IlpProblemInfo` (`Variables ILP` / `Contraintes ILP`), condition `model.ilp_info.is_some()` sur le bouton *Exporter MPS* | Aucune raison de construire un problème ILP en tâche de fond juste pour 2 compteurs dans *Outils avancés*. On peut remplacer ces compteurs par des statistiques IR légères (issues du `ColloscopeEvaluator` caché) — ou les calculer uniquement à la demande — et rendre *Exporter MPS* toujours actif dès qu'un document est ouvert. |
| `colloscopes/python/src/model.rs` | `SolverSubprocess` + boucle `recv_timeout(100ms)` + `check_signals` + `engine=` dans `ColloscopeModel::blame` | Plus besoin d'un processus externe ni de CoinCBC pour vérifier un colloscope. (`engine` et `on_log` peuvent être dépréciés ou gardés en no-op le temps d'une transition si l'on tient à la rétrocompatibilité des scripts.) |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | `merge_minimal_blame` | N'existait que pour fusionner le blâme ILP (sans les listes de groupes fixées) avec le blâme séparé des groupes. `ColloscopeEvaluator::check` produit directement le `MinimalBlame` complet unifié. |
| `colloscopes/gtk4/src/editor/advanced_tools/mps/checker_extension.rs` | À arbitrer : l'option `Vérification seule` (`checker=True`) de l'export MPS (et `checker=True` en Python) | **Nuance** : le nom « Vérification seule » vient de l'ancien `checker_problem`, mais exporter le problème de **faisabilité pure sans objectif** reste utile pour déboguer une infaisabilité avec un solveur externe (CBC, HiGHS, Gurobi…). À renommer éventuellement en « Faisabilité seule (sans objectif) » plutôt que de le supprimer aveuglément. |

### 2.3 Éléments transitoires — approche *Strangler* (Plans 3 → 7)

Plutôt que de migrer tout l'ancien `generic/strategies` (et ses 7 panneaux GTK4) sur l'IR *pour ensuite le remplacer*, on adopte une **stratégie Strangler** :
- Au **Plan 3** (✅ terminé), `SolveConfig::build_ir` a posé la frontière unique `ConfiguredIrModel` devant l'ancien moteur de résolution (qui reste intact via un unique pont `SolveConfig::build_model` / `ColloscopeModel::legacy_model`).
- Aux **Plans 4 et 5** (✅ terminés), le nouveau moteur natif IR (heuristique + miniature, puis CoinCBC direct coopératif) a été construit **en parallèle**, déclenché par un petit bouton dédié à côté de *Générer le colloscope*.
- Au **Plan 6** (✅ terminé), l'interface du nouveau solveur a été refondue en un véritable tableau de bord multi-moteurs (télémétrie par fil heuristique, cycle de vie & console exacte, courbe de convergence primal/dual, décomposition par famille `ConfiguredObjectiveTag`, stockage `CandidateStore` prêt pour le Plan 8) afin d'égaler et dépasser l'ancienne UI avant bascule.
- Au **Plan 6b** (✅ terminé), **HiGHS** a été intégré *in-process* (`generic/collo-highs` + `highs_worker.rs`) en second backend exact au choix (`ExactBackend::{CoinCbc, Highs}`), sans sous-processus ni sérialisation RPC, et comparé objectivement à CoinCBC nettoyé en `--release`.
- Au **Plan 6c** (✅ terminé), l'allocation CPU de `generic/ir-coop` a été généralisée par un allocateur par affinité (*weighted water-filling*, plafond auto `8`) activant **HiGHS multicoeur** en mode `HybridCooperative` avec `ExactBackend::Highs` par défaut, la configuration GTK4 du nouveau solveur a été alignée sur l'ergonomie de l'ancien solveur (**Optimisation complète** / **Recherche simple** + modale transactionnelle **Personnalisée** sans CoinCBC), et le tableau de bord a été poli (bouton `"Arrêter"`, affichage multi-fils HiGHS, libellé clair sur 5 minutes) avant la bascule du Plan 7.
- Au **Plan 7a** (✅ terminé), l'ancien bouton, tout `run_solver*`, `loading_dialog`, tout le crate `generic/strategies`, `RunStrategy`/`StrategySubprocess`, `SolveConfig::build_model`, `incremental.rs` et `lower_to_modeler_model` ont été retirés, Python et `ui-text` ont basculé sur le moteur coopératif IR + HiGHS *in-process* (sans `COLLOMATIQUE_ENGINE` ni `NoEngine`), `ViolationImplication`/`MinimalBlame` ont été rapatriés dans `generic/model-ir` (zéro dépendance `ilp-modeler` côté Collomatique), et le nouveau solveur est devenu l'unique solveur de GTK4.
- Au **Plan 7b** (✅ terminé), `ColloHighsSolver` est devenu le solveur par défaut de `generic/ilp` (et tous les tests, oracles et `rooms/rooms` y ont basculé), CoinCBC (`ExactBackend`, `cbc_worker.rs`, `generic/collo-cbc`, features `collo_cbc`/`coin_cbc`/`good_lp` de `generic/ilp`) et la **moitié ILP seulement** de `rpc*`/`subprocesses` (`solver_msg.rs`, `InitMsg::SolveIlp`, `SolverSubprocess`, `solve_ilp`) ont été intégralement retirés, et les chaînes de build, packaging et CI (Nix, Flatpak, Windows, GitHub Actions, `README.md`) ont été adaptées pour HiGHS (`cmake` + `libclang`/`bindgen`), tout en conservant intact le transport générique `Worker` / `Process` / `--rpc-engine` nécessaire au REPL et aux scripts Python hébergés dans GTK4.

| Emplacement | Élément | Rôle transitoire & moment de retrait |
|---|---|---|
| `colloscopes/constraints-colloscopes/src/builder.rs`, `config.rs` & `incremental.rs` | `build_model`, `build_model_with_log`, `SolveConfig::build_model`, `incremental.rs` (`build_incremental_epochs`), alias `ColloscopeModel` / `ConfiguredColloscopeModel` | ✅ **Intégralement supprimés** (`build_model*` au Plan 3 ; `SolveConfig::build_model`, `incremental.rs` et la dépendance `ilp-modeler` au **Plan 7a**). |
| `generic/model-ir/src/ilp.rs` | `lower_to_modeler_model` / `lower_to_modeler_model_with_log` + dépendance `generic/model-ir → collomatique-ilp-modeler` | ✅ **Supprimés au Plan 7a** (`ViolationImplication` / `MinimalBlame` désormais propres à `generic/model-ir`). |
| `generic/strategies` | `ConductorStrategy`, ses 6 sous-stratégies ILP (`Incremental`, `NoObjective`, `FindClosest`, `Fuzzy`, etc.), `ModelDesc`, passes `reconstruction_problem` | ✅ **Crate supprimé au Plan 7a** (ainsi que `colloscopes/gtk4/src/editor/run_solver*` et `ConductorStrategy` côté Python). |
| `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` | `InitMsg::RunStrategy` / `StrategySubprocess` (stratégies) et `InitMsg::SolveIlp` / `SolverSubprocess` (CoinCBC) | ✅ **Intégralement nettoyés** : moitié stratégies (`RunStrategy`, `strategy_msg.rs`, `strategy_solver.rs`, `subprocess_solve_backend.rs`, `run_strategy`) supprimée au **Plan 7a**, moitié ILP (`solver_msg.rs`, `InitMsg::SolveIlp`, `SolverSubprocess`, `solve_ilp`) supprimée au **Plan 7b** ; le transport `Worker` / `Process` / `--rpc-engine` reste pérenne pour le REPL et les scripts Python GTK4. |
| `generic/ilp-modeler` + `generic/ilp-modeler-derive` + `rooms/*` | Ancien modeleur ILP et projet annexe `rooms/` | ✅ **Coupure terminée au Plan 7a** : Collomatique (`colloscopes/*` et `generic/model-ir`) ne dépend plus du tout d'`ilp-modeler`. Au **Plan 7b**, seul un échange minimal `ColloCbcSolver → ColloHighsSolver` a été appliqué dans `rooms/rooms` ; `rooms/constraints-rooms`, `rooms/rooms-model` et `generic/ilp-modeler/src/*` sont restés strictement intacts (retrait éventuel d'`ilp-modeler` relégué en piste annexe). |
| `generic/collo-cbc` + `generic/ir-coop/src/cbc_worker.rs` + backends `collo_cbc`/`coin_cbc`/`good_lp` de `generic/ilp` | Wrapper C++ CoinCBC, coordinateur sous-processus CBC et anciens adaptateurs ILP | ✅ **Intégralement supprimés au Plan 7b** (y compris `coin_cbc`, `coin_cbc_sys`, `good_lp`, `lp-solvers` et `gag` dans `Cargo.lock` et `pkgs/flatpak/cargo-sources.json`). |

---

## 3. Audit des pipelines actuels et de leur optimalité

### 3.1 Pipeline de vérification temps réel (GTK4)

**Actuel (hérité d'avant le Plan 1, très sous-optimal) :**

```
Édition dans GTK4 (même un seul clic de groupe ou de colle)
  └─▶ Debounce 500 ms (UI : "En attente des données…")
        └─▶ Si Parameters OU placements de groupes changés :
              build_ir(Full) [~28 ms]
              └─▶ specialize_for_fixed_group_lists [~10 ms]
              └─▶ lower_to_modeler_model → Modeler::build (4 matrices sprs) [~1 370 ms !]
        └─▶ build_complete_config [~1 ms]
        └─▶ checker_solution_from_data_with (construit un 5e problème de reconstruction)
              └─▶ sérialise ProblemDesc → spawn SolverSubprocess (binaire Collomatique)
              └─▶ CoinCBC résout la faisabilité pour retrouver les extras [~200-800 ms+]
              └─▶ renvoie la solution par IPC → reconstruit ConfigData
        └─▶ sol.minimal_blame() + check_group_lists() (reconstruit un GroupListsCore !)
        └─▶ merge_minimal_blame() → mise à jour du bandeau & blame_dialog
```

- **Coût réel constaté sur Hogwarts** : **~2 à 3 secondes** (dont 500 ms de debounce) sur changement de groupe ou paramètre, et **~0,7 à 1,5 s** sur une simple modification d'une cellule du colloscope.
- **Défaut majeur** : modifier un élève dans un groupe invalide `fixed_group_lists` et déclenche la reconstruction complète du modèle ILP !

**Cible (Plan 2, disponible quasi immédiatement) :**

```
Édition dans GTK4 :
  ├─ Si Colloscope seul changé (colle OU groupe de colle) :
  │    0 ms de build IR !
  │    └─▶ evaluator.check_with_scratch(&colloscope, &mut scratch) [~2,15 ms sur Hogwarts]
  │    └─▶ mise à jour synchrone ou quasi-instantanée du bandeau & blame_dialog
  └─ Si Parameters changé :
       build en tâche de fond (debounce très court ~50-100 ms ou immédiat off-thread) :
       └─▶ ColloscopeEvaluator::new(&params) [~30 ms sur Hogwarts]
       └─▶ check_with_scratch(&colloscope, &mut scratch) [~2 ms]
```

- **Gain** : facteur **×100 à ×1 000**, disparition totale des sous-processus pendant l'édition, disparition de la reconstruction quand on édite des groupes de colle.

### 3.2 Pipeline de vérification Python (`ColloscopeModel::blame`)

**Actuel :**

```
doc.build_colloscope_model(config)   [double build ilp-modeler, ~3 s]
  └─▶ model.blame(colloscope_data)
        └─▶ build_complete_config + vérif fixed_group_lists
        └─▶ spawn SolverSubprocess (requiert engine= / COLLOMATIQUE_ENGINE !)
        └─▶ CoinCBC reconstruit les extras
        └─▶ merge_minimal_blame(solution.minimal_blame(), check_group_lists(...))
```

**Cible (Plan 2 puis Plan 3) :**

- Dès le Plan 2 : `ColloscopeModel::blame` (ou un `ColloscopeEvaluator` embarqué dans `ColloscopeModel`, voire une méthode directe `doc.blame()` / `doc.check_colloscope()`) évalue directement en mémoire via `CompiledEvaluator` en **~2 ms**, sans jamais lancer de processus externe ni exiger `COLLOMATIQUE_ENGINE`.
- Au Plan 3 (quand `ColloscopeModel` encapsule directement l'`IrModel` configuré) : `model.blame(...)` évalue exactement les contraintes du modèle configuré (y compris les `Fixed` pins de `SolveConfig`), toujours en mémoire en ~2 ms.

### 3.3 Évaluation du score (objectif) par l'interpréteur — État réel

> *Question posée : a-t-on bien implémenté l'évaluation du score de la solution par l'interpréteur ?*

**Oui, elle est déjà implémentée, exacte et testée !**

- Dans `generic/model-ir/src/eval.rs` :
  - `CompiledEvaluator::eval_objective(&self, base_values, scratch) -> Result<f64, EvalError>`
  - `CompiledEvaluator::eval_objective_by_tag(&self, base_values, scratch) -> Result<HashMap<O, f64>, EvalError>`
- Dans `colloscopes/constraints-colloscopes/src/evaluator.rs` :
  - `ColloscopeEvaluator::eval_objective(&self, colloscope) -> f64` (et `*_with_scratch`)
  - `ColloscopeEvaluator::eval_objective_by_tag(&self, colloscope) -> HashMap<ObjectiveTag, f64>` (et `*_with_scratch`)
  - Avec décomposition sur les 8 familles d'`ObjectiveTag` : `InterrogationCost`, `Incompat`, `Limits`, `SubjectPairing`, `SlotPairing`, `AvoidTwiceInARow`, `TeacherRotation`, `SlotRotation`.
  - Validé contre la valeur optimale ILP (`ColloHighsSolver`) par l'Oracle 4 dans `tests/ir_equivalence.rs`.

**Trois pistes d'évolution (hors Plan 2, qui reste un nettoyage pur) :**

1. **Mode de construction** : `ColloscopeEvaluator::new(params)` construit aujourd'hui en `BuildMode::CheckerOnly` (par performance pour la vérification pure), donc `eval_objective` renvoie `0.0` sauf si l'on appelle `ColloscopeEvaluator::new_with_mode(params, BuildMode::Full)`. Le jour où l'on souhaitera afficher le score en direct dans l'interface, il suffira de mesurer le surcoût réel de `BuildMode::Full`.
2. **Double parcours évitable** : ajouter plus tard une méthode `evaluate_all(&self, base_values, scratch)` dans `CompiledEvaluator` permettra d'obtenir contraintes + objectif + décomposition par tag en **un seul passage DAG**.
3. **Évaluation incrémentale (delta-eval)** : indispensable pour le futur solveur heuristique / recuit simulé / LNS (voir §5.2).

### 3.4 Pipeline de résolution (historique vs production)

**Ancien pipeline (historique pré-Plan 7a — intégralement supprimé au Plan 7a ✅) :**

```
1. SolveConfig::build_model(&data) :
     ├─ build_ir(Full)                                        [~30 ms]
     ├─ specialize_for_fixed_group_lists                      [~10 ms]
     ├─ lower_to_modeler_model ──▶ Modeler::build #1          [~1 370 ms, 4 matrices sprs, Polarity::Both forcée]
     ├─ base.dependency_graph() + base.filter(...)            [coût sur matrices ILP déjà linéarisées]
     ├─ transmute + Modeler::from_model_problem
     ├─ pins + anchors L1 + objectify cross-period
     └─ Modeler::build #2                                     [~1 000 ms, 4 matrices sprs de nouveau !]

2. StrategySubprocess::spawn :
     ├─ sérialise ModelDesc en JSON (contient 4 problèmes !)  [~500 ms+]
     ├─ lance un sous-processus worker
     └─ worker désérialise + ModelDesc::to_model() (#3 !)     [~500 ms+]

3. ConductorStrategy (dans le worker) :
     └─ lance N sous-processus stratégies (Incremental, Default, Fuzzy, FindClosest…) :
          ├─ IncrementalStrategy : pour CHAQUE semaine k=0..W :
          │    ├─ filter sur le graphe ILP + transmute + Modeler::build
          │    ├─ spawn un sous-processus CBC pour l'époque k
          │    └─ à la fin : spawn un AUTRE sous-processus CBC (`reconstruction_problem`)
          │       UNIQUEMENT pour recalculer les extras et le vrai score !
          └─ Default / Fuzzy / NoObjective : idem, `NoObjective` et `FindClosest`
             relancent un solveur CBC de reconstruction à la fin.
```

**Constat sans appel :**

- On construit des matrices `ilp-modeler` **3 fois avant même que CBC ne démarre** (plus une fois par époque dans `Incremental`).
- L'adaptateur `lower_to_modeler_model` bride l'analyse de polarité (forçant `Polarity::Both` sur tous les extras atteignables par contraintes), donc **la résolution de production ne profite même pas encore pleinement** de la réduction de variables de `lower_to_ilp_problem` !
- Le filtrage et l'objectification (`SolveConfig`, `Incremental`) opèrent sur des équations ILP déjà aplaties (big-M + helpers), au lieu de travailler sur le DAG sémantique de l'IR.
- Les passes de `reconstruction_problem` lancent CoinCBC pour une tâche purement déterministe que `CompiledEvaluator` exécute en ~2 ms.

**Pipeline en production (post-Plan 7b ✅) :**

```
Parameters + Colloscope + SolveConfig
  └─▶ SolveConfig::build_ir(...)                              [~115 ms sur Hogwarts, 100 % en IR — zéro ilp-modeler]
        ├─ [Vérification ✅ Plan 2–3] ──▶ ConfiguredColloscopeEvaluator / CompiledEvaluator (~2 ms en mémoire)
        ├─ [Export MPS ✅ Plan 3]     ──▶ lower_to_ilp_problem (polarité complète) ──▶ .mps
        └─ [Résolution unique GTK4 & Python ✅ Plans 4–7b] ──▶ ConfiguredIrModel → ir-solver + ir-coop
              ├─ Moteur Heuristique incrémental + LNS/ILS + Portefeuille coopératif (`generic/ir-solver`, 100 % Rust/WASM)
              │     ├─ émet des snapshots visuels (10–20 Hz) → miniature colloscope temps réel GTK4
              │     ├─ presolve coupes agrégées, MRV demandes, LCV, CBJ inter-époques
              │     └─ polissage *anytime* LNS/ILS (Pool Élite + *Large Ruin*) & portefeuille multi-graines (`SharedEliteHub`)
              ├─ Backend exact coopératif *in-process* unique : HiGHS (`generic/ir-coop` + `lower_to_ilp_problem_with_desc`, allocateur par affinité)
              │     ├─ `highs_worker.rs` → `generic/collo-highs` (seul backend exact *in-process*, zéro CoinCBC / zéro sous-processus / zéro RPC) :
              │     │    CSR direct, `mip_heuristic_effort = 0.0`, multi-thread en `ExactOnly` & `HybridCooperative`
              │     └─ échange bidirectionnel via `SharedEliteHub` + incumbents validés par `CompiledEvaluator` + borne duale + preuves `Optimal` / `Infeasible`
              └─ Pistes annexes (plus tard, hors chemin critique) :
                    ├─ Évaluateur incrémental *dirty-DAG* / Recuit simulé haute fréquence (si besoin mesuré)
                    └─ Backends CP additionnels : Pumpkin (Rust/WASM), CP-SAT
```

---

## 4. Points ouverts du Plan 1 et interaction avec la nouvelle vision

| Point ouvert du Plan 1 (`docs/plans/solver_revamp.md`) | État actuel | Interaction avec la nouvelle vision |
|---|---|---|
| **Plan 2 : GTK4 & Python sur `ColloscopeEvaluator`** | ✅ **Terminé** | Vérification instantanée en mémoire (~2 ms sur Hogwarts) en place ; plomberie ILP de vérification supprimée. |
| **Option A (`SolveConfig::build_ir`) + `DependencyGraph` / `filter` / `objectify` dans `model-ir`** | ✅ **Terminé (Plan 3)** | `ConfiguredIrModel` en place ; export MPS direct via `lower_to_ilp_problem` ; ancien `Conductor` isolé derrière un unique pont. |
| **Soupapes de sécurité §4** (`dirty-DAG` incrémental ; `WindowedBound`) | Non nécessaire à l'usage actuel (Hogwarts = ~2 ms check) | **Relégué en piste annexe.** L'évaluation UI est déjà instantanée ; un `IncrementalEvaluator` (*dirty-DAG*) ne sera envisagé que si une future recherche locale / recuit simulé en a besoin. |
| **Ouverture `better_balancing`** (`IntMin`/`IntMax`, poids de créneaux entiers, déviations bidirectionnelles) | Primitives déjà prêtes dans `model-ir`, `eval.rs` et `ilp.rs` | Tant que le solveur heuristique s'appuie sur les primitives de `model-ir` (et non sur du code métier recodé en dur), `better_balancing` et la future **refonte de la périodicité** fonctionneront automatiquement sans réécrire le solveur ! |
| **Poids personnalisés (`todo_soft_constraint_weights.md`)** | `ObjectiveTag` et `ObjectiveWeight { num, den }` déjà en place | Permet de repondérer les critères sans reconstruire l'IR et d'afficher le détail du score par famille dans l'UI (vérification ET fenêtre solveur). |
| **Retraite d'`ilp-modeler` et sort de `rooms/`** | ✅ **Coupure terminée (Plan 7a)** (`rooms/` gelé hors périmètre) | Collomatique (`colloscopes/*` et `generic/model-ir`) n'a plus aucune dépendance envers `ilp-modeler` ; `rooms/*` reste intact et compilable (retrait éventuel d'`ilp-modeler` relégué en piste annexe). |
| **Petits polishs Step 5b** | ✅ **Terminé (Plan 2)** | `concerned_by_gl` factorisé et `debug_assert!` ajouté dans `GroupListsCore::new`. |

---

## 5. Conception de l'architecture idéale du solveur

### 5.1 Le contrat unique : le solveur consomme `IrModel`

> **Effectif à 100 % en production (post-Plan 7b ✅)** : GTK4 et Python sont intégralement unifiés sur `ConfiguredIrModel` → `ir-solver` + `ir-coop` / HiGHS *in-process*, avec zéro dépendance envers `collomatique-ilp-modeler` côté Collomatique et zéro CoinCBC dans tout le workspace.

La couche application (`constraints-colloscopes`) ne produit plus qu'un **`IrModel` configuré** (plus des métadonnées légères de structure : découpage en époques par semaine / liste de groupes, et éventuellement groupement des variables exclusives).

Chaque moteur de résolution consomme cet `IrModel` selon ses forces :

- **Vérificateur** → `CompiledEvaluator` (✅ en production dans GTK4 & Python, ~2 ms).
- **Export MPS** → `lower_to_ilp_problem` → `collomatique_mps::generate_mps` (✅ en production).
- **Solveur Heuristique incrémental par époques + LNS/ILS + Portefeuille** (Plans 4 ✅, 4b ✅, 4c ✅, 4d ✅) → directement sur `IrModel` (100 % Rust, compatible WASM), observé en direct via la miniature temps réel, poli en *anytime* par LNS/ILS (*Large Ruin* + Pool Élite) et parallélisé via `SharedEliteHub`.
- **Solveur ILP direct coopératif — HiGHS *in-process*** (Plans 6b–7b ✅, unique backend exact du workspace) → `generic/ir-coop` + `lower_to_ilp_problem_with_desc` (polarité complète, zéro `ilp-modeler`, zéro CoinCBC / sous-processus, `exact_common.rs` + `highs_worker.rs`, coopération bidirectionnelle via `SharedEliteHub` : warm-start initial, injection à chaud sans redémarrage, désactivation des heuristiques primales redondantes en mode hybride, multi-thread en `ExactOnly` et `HybridCooperative`, borne duale et preuves exactes).
- **Pistes annexes / futures (hors chemin critique)** : évaluateur incrémental (*dirty-DAG*) / recuit simulé à très haute fréquence (uniquement si le profilage le justifie), **Pumpkin** (CP/LCG pur Rust / WASM), **CP-SAT** (OR-Tools).

### 5.2 Analyse technique de la méthode heuristique (recherche incrémentale par époques)

L'intuition proposée — *un DLX modifié où l'on choisit quelle branche non déterministe explorer en premier par heuristique, semaine par semaine* — est **très pertinente**, et correspond à une famille d'algorithmes bien connue en programmation par contraintes (CSP) et en *timetabling* (emplois du temps).

#### Pourquoi pas du DLX « pur », et qu'est-ce qui y ressemble exactement ?

- **DLX (Algorithm X / Dancing Links de Knuth)** est conçu pour l'**Exact Cover** : une matrice 0/1 où chaque colonne doit être couverte *exactement une fois*. Sa force vient de deux idées :
  1. L'heuristique **MRV / Fail-First** (*Minimum Remaining Values*) : brancher d'abord sur la contrainte ayant le plus petit nombre d'options encore possibles (échec immédiat dès qu'une colonne tombe à 0).
  2. Le **backtracking réversible en $O(1)$** (retirer/restaurer des choix sans copier l'état).
- Dans un colloscope, une partie du cœur structurel ressemble à de l'Exact Cover (chaque groupe doit avoir sa colle de maths dans la période, au plus un créneau simultané), **mais** la majorité des règles sont des **contraintes numériques et logiques générales** :
  - inégalités $\le / \ge$ (bornes jour/semaine, min/max groupes par créneau, rotations dures),
  - implications (`Implies`), `AvoidTwiceInARow`,
  - et surtout des **objectifs soft** (le problème n'est pas que de la faisabilité, il faut minimiser un score).

L'équivalent direct de cette idée sur `IrModel` pour le **Plan 4** repose sur **deux briques cœur** :

1. **Un propagateur de contraintes incrémental léger sur l'IR (mini-CP / FD avec undo trail)** :
   - Chaque variable de base a un domaine `{0, 1}` (ou `[min, max]`) qui peut être fixé (`Assigned(v)`) ou libre (`Unassigned`).
   - Chaque contrainte linéaire $\sum a_i x_i \le b$ maintient en $O(1)$ par affectation sa borne basse courante (`min_activity`) et sa borne haute courante (`max_activity`) :
     - si `min_activity > b` → **conflit immédiat** (backtrack instantané, exactement comme une colonne vide dans DLX !) ;
     - si pour une variable libre $x_j$ avec $a_j > 0$, `min_activity + a_j > b` → **propagation unitaire** : $x_j$ est forcée à `0` immédiatement !
   - De même pour `BoolOr`, `BoolAnd`, `BoolDot`, `Implies` (comme les *watched literals* d'un solveur SAT/CP).
   - Un **trail réversible** (pile des affectations et bornes précédentes) annule les décisions en $O(1)$ au backtrack, sans aucune allocation — exactement l'esprit de Dancing Links.

2. **Recherche constructive par époques (semaine par semaine) guidée par heuristique + LDS** :
   - **Découpage par époques** : semaine $0$, semaine $1$, …, semaine $W$ (avec une prudence particulière sur la place des groupes de colle, voir §5.4 : on ne veut pas figer l'architecture sur une « époque 0 aveugle »).
   - À l'intérieur d'une semaine :
     - **Choix de la prochaine décision (Variable ordering, façon DLX)** : **MRV / Fail-First** (ex. le créneau ou le groupe le plus contraint, pondéré par `dom/wdeg` : les contraintes qui ont causé des conflits récemment montent en priorité).
     - **Choix de la branche à explorer en premier (Value ordering)** : tri des candidats par **coût marginal estimé** (delta d'objectif soft sur la semaine courante : éviter de répéter un colleur, équilibrer les rotations, éviter les incompatibilités soft, minimiser le coût des créneaux).
     - **Backtracking intelligent** : **LDS (*Limited Discrepancy Search*)** ou redémarrages géométriques (*Luby restarts*) avec petit bruit aléatoire. Si la semaine $k$ s'avère bloquée par un choix malheureux de la semaine $k-1$, on peut défaire la semaine $k-1$ (fenêtre glissante de retour arrière) au lieu de rester bloqué indéfiniment.
   - **Propriété clé** : on obtient une première solution 100 % valide rapidement, sans lancer CoinCBC, et la **miniature temps réel** (§5.5) permet d'observer directement où la recherche progresse ou bloque.

#### Prolongement *anytime* (Plan 4c) & pistes ultérieures

- **Optimisation *anytime* par LNS (*Ruin & Recreate*) post-incumbent — promue au Plan 4c (`docs/plans/plan4c_ir_solver_lns.md`)** :
  - Une fois la recherche constructive validée et renforcée aux Plans 4 & 4b, le mode *anytime* bénéficie directement d'une boucle LNS générique réutilisant `Propagator` + `BoundTrail` : scoring exact des points chauds d'objectif, destruction par fenêtres d'époques, clusters couplés 1–2 sauts et paires d'époques distantes, réparation bornée avec visibilité sur les époques futures épinglées, et échappements constructifs périodiques.
- **Évaluateur incrémental (*dirty-DAG*) & recuit simulé haute fréquence (piste annexe)** :
  - L'UI n'a **aucun** besoin d'un évaluateur incrémental (`CompiledEvaluator` à ~2 ms est déjà instantané).
  - Un `IncrementalEvaluator` (*dirty-DAG* recalculant un delta-score en quelques microsecondes au lieu de ~2 ms) ne deviendra pertinent que **si** le profilage du LNS montre que l'évaluation des candidats devient un goulot, ou si l'on ajoute plus tard du recuit simulé effectuant des dizaines de milliers de petits mouvements par seconde.

> **Point de vigilance anti-divergence** : parce que le moteur heuristique lit directement les structures de `IrModel`, il n'y a **aucune règle métier dupliquée**. Toute nouvelle contrainte ajoutée dans `ir_builder` (`better_balancing`, nouvelle périodicité, nouvelle règle d'appariement) est immédiatement comprise et respectée !

### 5.3 Backend exact coopératif (HiGHS *in-process* — Plans 6b–7b ; CoinCBC historique Plan 5 retiré) & pistes annexes (Pumpkin, CP-SAT)

Une fois le moteur heuristique incrémental validé, renforcé et doté du polissage *anytime* LNS/ILS + portefeuille multi-graines (Plans 4, 4b, 4c et 4d ✅), le **Plan 5** (`docs/plans/plan5_direct_cbc_cooperative.md`) a ouvert la coopération bidirectionnelle autour de `SharedEliteHub` avec CoinCBC en sous-processus directement sur `lower_to_ilp_problem` (zéro `ilp-modeler`, polarité complète). Le **Plan 6b** (`docs/plans/plan6b_highs_backend.md`) a ensuite intégré **HiGHS en mode *in-process*** via `generic/collo-highs` (`highs-sys`, zéro sous-processus, zéro sérialisation RPC, `mip_heuristic_effort = 0.0` en hybride), puis le **Plan 6c** a généralisé HiGHS en multicoeur (`ExactOnly` et `HybridCooperative`) et le **Plan 7b** a retiré définitivement CoinCBC, faisant de **HiGHS l'unique backend exact** du workspace. Le rôle du moteur exact reste concentré sur les bornes duales, les coupes et la preuve d'optimalité / d'infaisabilité, laissant les heuristiques primales rapides à `ir-solver`.

| Moteur | Horizon | Force principale & rôle |
|---|---|---|
| **1. Heuristique incrémentale par époques + LNS/ILS + Portefeuille** (Rust pur sur `IrModel`) | **Plans 4 ✅, 4b ✅, 4c ✅, 4d ✅** (cœur) | 1re solution rapide + polissage *anytime* par LNS/ILS (*Large Ruin* + Pool Élite), 100 % Rust / compatible WASM, visualisation live dans la miniature ; alimente et consomme `SharedEliteHub` |
| **2. ILP direct coopératif — HiGHS *in-process*** (`generic/ir-coop` → `generic/collo-highs` → `highs-sys`) | **Plans 6b–7b ✅** (cœur — unique backend exact) | Exécution *in-process* sans sous-processus ni RPC, multi-thread en `ExactOnly` et `HybridCooperative`, `mip_heuristic_effort = 0.0` en hybride ; nettement supérieur à CoinCBC en montée en charge sur les bornes duales des modèles moyens/grands (`soft_8w_3s`, `hogwarts_fixed`) et en respect strict du budget temps, et prêt `wasm32-unknown-emscripten` |
| **3. ILP direct coopératif — CoinCBC en sous-processus** *(historique)* | **Plan 5 ✅ → Retiré au Plan 7b** | Prototype historique isolé en sous-processus (`SolverSubprocess` + `collo-cbc` + `ColloMailboxHeuristic`) ayant servi de référence A/B aux Plans 6b–6c avant retrait complet de CoinCBC |
| **4. Pumpkin** (CP/LCG pur Rust, `ConSol-Lab/Pumpkin`) | **Annexe (plus tard)** | 100 % Rust, WASM natif, `Brancher` custom ; intéressant à explorer plus tard pour un portage Web/WASM ou comme réparateur CP, mais hors périmètre immédiat (API `0.5.x`, domaines `i32`, pas de relaxation LP) |
| **5. CP-SAT** (OR-Tools) | **Annexe (optionnel)** | Très puissant mais packaging C++ lourd et hors WASM ; uniquement si un besoin concret se présente face à `ir-solver` + HiGHS |

*Note sur la preuve d'infaisabilité et d'optimalité* : un solveur heuristique ne peut pas prouver qu'une solution est `OPTIMAL` ni qu'un problème est `INFEASIBLE` (au sens global). Garder un solveur exact (HiGHS *in-process*, Plans 6b–7b) dans le moteur cible reste donc indispensable pour ces deux garanties.

### 5.4 Groupes de colle : un chantier de réflexion métier ouvert, mais unifiable dans `IrModel`

La question des groupes de colle (`StudentInGroup`, actuellement traités soit à part dans `colloscopes/greedy-groups`, soit en « époque 0 » d'`IncrementalStrategy`) mérite une place explicite dans cette architecture, car elle mêle deux réalités :

1. **C'est d'abord un sujet de réflexion métier subtil (pas un simple détail d'implémentation)** :
   - On sait reconnaître immédiatement un « mauvais » découpage en groupes, mais formaliser un bon objectif reste difficile et comporte au moins deux dimensions distinctes :
     - *Praticité pour la construction du colloscope* (éviter les découpages qui rigidifient le graphe de conflits ou mélangent des incompatibilités contradictoires — avec des subtilités fines : par exemple, une incompatibilité d'un élève d'allemand LV1 sur un créneau d'anglais ne gêne pas les colles d'anglais qu'il ne suit pas, alors qu'elle gêne les colles de maths qu'il partage avec son groupe).
     - *Praticité humaine pour les élèves* (groupes stables entre matières et dans le temps, faciles à retenir — sachant que les numéros internes n'importent pas puisque les groupes portent des noms qui peuvent être harmonisés dès que les groupes sont cohérents).
2. **Mais architecturalement, cet objectif a toute sa place dans `IrModel`** :
   - Les contraintes pures sur les groupes sont faciles à satisfaire constructivement (chaque élève dans un groupe, bornes d'effectifs) : un algorithme glouton / heuristique guidé par un objectif défini dans l'IR est garanti de trouver une affectation valide.
   - Exprimer le futur objectif de qualité des groupes **directement dans `IrModel`** (sur `StudentInGroup`, avec son propre `ObjectiveTag`) unifie alors trois besoins aujourd'hui séparés :
     1. **Génération autonome des groupes** (remplaçant à terme `greedy-groups`) = extraire la tranche `StudentInGroup` de l'`IrModel` via `filter` et la résoudre par glouton/heuristique guidé par l'objectif IR.
     2. **Initialisation du solveur heuristique global** (quand des listes de groupes sont libres) = littéralement le même glouton/heuristique sur la tranche groupes — plus d'« époque 0 aveugle » !
     3. **Optimisation globale** = la qualité des groupes est intégrée à l'objectif global du colloscope quand ils sont libres, et disparaît à **coût zéro** par `specialize` quand ils sont fixés.

### 5.5 Visualisation en temps réel : miniature du colloscope pendant la recherche

L'idée d'afficher une **miniature du colloscope qui évolue en direct** pendant la recherche heuristique (et à chaque nouvel incumbent des autres moteurs) est parfaitement réalisable sans pénaliser les performances, à condition de respecter 3 règles d'architecture :

1. **Ne jamais streamer chaque nœud du solveur** :
   - Le moteur heuristique tourne à des milliers/millions d'opérations par seconde.
   - Il conserve en mémoire l'état courant exploré (ou un *atomic/lock-free* ou simple compteur horodaté) et n'envoie un `VisualSnapshot` sur le canal borné entre le thread worker natif et le thread UI GTK4 qu'à **10 à 20 Hz maximum** (toutes les 50–100 ms, bridé côté `SharedEliteHub::relay_snapshot` sans surcharger la boucle principale).
2. **Transport ultra-compact (variables de base uniquement)** :
   - Inutile de sérialiser des `Colloscope`, des `HashMap` ou des extras : on envoie uniquement un vecteur compact des valeurs de base (`Vec<u8>` ou bitset : quelques kilo-octets seulement !) + quelques scalaires (`phase`, `current_epoch_week`, `hard_violations`, `current_objective`, `best_objective`).
   - Sur le côté GTK4, on dispose déjà de l'indexation `(slot, week, group) ↔ BaseVarId` construite une fois au lancement de la fenêtre de résolution.
3. **Rendu dédié ultra-léger (`gtk::DrawingArea` / `gtk::Snapshot`)** :
   - Ne **pas** réutiliser `ColloscopeGridCanvas` (qui reconstruit toute la mise en page texte/polices/popovers).
   - Écrire un petit composant **minimap** (`colloscope_minimap.rs`) qui dessine la matrice `(lignes = créneaux groupés par matière, colonnes = semaines)` directement en rectangles vectoriels via `gtk::Snapshot` :
     - Couleur de la matière quand la cellule est affectée (opacité ou motif selon le remplissage / nombre de groupes),
     - Cellule vide en gris très pâle (ou hachurée si hors période / semaine sans colles),
     - Bordure ou point rouge sur les cellules impliquées dans une violation temporaire,
     - Mise en évidence douce (colonne surlignée) de la **semaine en cours d'exploration** pendant la phase constructive, et léger *flash/halo* sur les cellules modifiées lors d'un mouvement LNS / recuit simulé.
   - Coût CPU côté GTK4 : **< 1 ms par frame** même pour 50 créneaux × 35 semaines.
   - Bonus : un sélecteur « Vue en direct (exploration) » / « Meilleure solution trouvée » permet à la fois d'observer le solveur réfléchir et de voir la meilleure grille stabilisée.

---

## 6. Plan d'action découpé en phases et étapes

Chaque phase ci-dessous forme un **plan autonome**, livrable et mergé proprement, compatible avec le workflow *Planification → Implémentation → Relecture → Commit* étape par étape.

---

### Plan 2 — Grand ménage & vérification instantanée dans GTK4 & Python — ✅ Terminé

*Plan détaillé : `docs/plans/plan2_instant_verification_cleanup.md`.*

- Vérification temps réel dans GTK4 basculée sur `ColloscopeEvaluator` en mémoire (~2 ms sur Hogwarts), suppression du debounce 500 ms, de `SolverSubprocess` dans `colloscope.rs`, du log CBC dans `blame_dialog.rs`, et de `IlpProblemInfo` dans `advanced_tools.rs`.
- Vérification Python (`ColloscopeModel::blame`) basculée en mémoire sans sous-processus.
- Suppression de `merge_minimal_blame` et factorisation de `concerned_by_gl`.

---

### Plan 3 — `SolveConfig::build_ir`, Export MPS direct & frontière propre vers l'ancien solveur — ✅ Terminé

*Plan détaillé : `docs/plans/plan3_solve_config_ir.md`.*

- Ajout de `DependencyGraph`, `filter`, `objectify`, `filter_and_objectify`, `ObjectiveWeight::from_f64` et `IrModelDesc` (avec feature `serde` optionnelle) dans `generic/model-ir`.
- Implémentation de `SolveConfig::build_ir` produisant `ConfiguredIrModel` (~117 ms sur Hogwarts) et de `ConfiguredColloscopeEvaluator` 100 % natif IR (~2,5 ms par check).
- Export MPS (GTK4 et Python) branché directement sur `ConfiguredIrModel → lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
- Suppression de `builder::build_model` / `build_model_with_log` ; conservation du seul pont transitoire `SolveConfig::build_model` / `ColloscopeModel::legacy_model` alimentant l'ancien `Conductor` intact.

---

### Plan 4 — Solveur heuristique incrémental (par époques) & Miniature temps réel — ✅ Terminé

*Plan détaillé : `docs/plans/plan4_heuristic_solver_minimap.md`.*

- Création de `generic/ir-solver` (`collomatique-ir-solver`, 100 % Rust pur / WASM, zéro dépendance ILP) avec compilation CSR + presolve/déduplication, propagateur bidirectionnel sur les 8 `ExtraDef` et les 3 `ConstraintExpr`, `BoundTrail` réversible, scoring objectif marginal, recherche par époques avec rollbacks et restarts Luby, et vérification exacte `CompiledEvaluator`.
- Pont `colloscopes/constraints-colloscopes/src/ir_solve.rs` (`build_ir_epoch_plan`, `decode_ir_solution`, `solve_configured_ir_with_events`) et tests d'intégration sur `examples/hogwarts.collomatique`, `tests/fixtures/*` et benchmarks synthétiques.
- Câblage GTK4 en parallèle (petit bouton dédié, modale de configuration transactionnelle, fenêtre non-modale `ir_solver::Dialog` + miniature GPU `ColloscopeMinimap` à ~15 Hz, bascule « Exploration en direct » / « Meilleure solution » et importation dans le document).

---

### Plan 4b — Renforcement heuristique & presolve générique dans `generic/ir-solver` — ✅ Terminé

*Plan détaillé : `docs/plans/plan4b_ir_solver_heuristics.md`.*

- Stabilisation de la recherche : vieillissement géométrique `wdeg` + soft reset périodique, atténuation continue par horizon des contraintes futures, bruit cyclique borné protégeant les demandes critiques, et budget Luby adapté à la profondeur d'époque.
- Duo canonique CSP : index CSR `epoch_demand_constraints` + **Demand-Constraint MRV** (« type DLX ») + **LCV** (`scarcity_penalty` sur capacités locales et quotas globaux).
- Presolve générique de **coupes agrégées de capacité inter-époques** (*Surrogate Capacity Cuts*) prouvées saines (avec oracle exhaustif force brute) et détection immédiate `root_infeasible`.
- Suivi causal léger (`lb_level`/`ub_level`, `lb_reason`/`ub_reason`) sur `BoundTrail` (24 octets inchangé) et **Conflict-Directed Backjumping (CBJ)** inter-époques avec garde stricte `search_incomplete = true`.
- Banc de tests synthétiques difficiles (`generic/ir-solver/src/tests.rs`) et scénario couplé serré (`tight_coupled_synthetic_class` dans `ir_solver_real.rs`).

---

### Plan 4c — Optimisation *anytime* par LNS (*Ruin & Recreate*) post-incumbent — ✅ Terminé

*Plan détaillé : `docs/plans/plan4c_ir_solver_lns.md`.*

- Contrats publics (`SolverPhase`, `lns_enabled`, `lns_repair_backtrack_budget`, `lns_iterations`, `lns_improvements`, rétrocompatibles `serde`), CSR complets dans `ObjectiveIndex` (`all_var_atoms`, `atom_vars`, `atom_epochs`, `best_contrib`, `eval_var_all_atoms`), et télémétrie LNS légère dans `ir_solver::Dialog`.
- Module `lns.rs` zéro-allocation (scoring exact des points chauds, 3 opérateurs génériques `EpochWindow` / `HotspotCluster` à couplage 1–2 sauts / `DistantEpochPair`, adaptation ALNS).
- Moteur de réparation réversible au niveau `LNS_PIN_LEVEL = 1` dans `SearchEngine` avec snapshots émis au niveau d'épinglage, restauration bit-exacte niveau 0 et validation comparative sur synthétiques + Hogwarts (`-1 460` pts groupes fixés et `-1 376` pts groupes libres en 3 s, 0 surcoût en faisabilité pure).

---

### Plan 4d — ILS (*Large Ruin* + Pool Élite) & Portefeuille multi-graines coopératif — ✅ Terminé

*Plan détaillé : `docs/plans/plan4d_ir_solver_ils_portfolio.md`.*

- **ILS + Pool Élite (`4d.1`)** : `ElitePool` diversifié (filtre de Hamming, zéro allocation en boucle chaude) + opérateur `LargeRuin` (25–35 % des époques, budget `4×`) et hiérarchie d'échappement à 3 niveaux (LNS local → *Large Ruin* → restart constructif rare).
- **Portefeuille multi-graines coopératif (`4d.2`)** : module `portfolio.rs` natif (`#[cfg(not(target_arch = "wasm32"))]`, `std::thread::scope`, zéro nouvelle dépendance) partageant en lecture seule `CompiledProblem`/`ObjectiveIndex`/`CompiledEvaluator`, avec `SharedEliteHub`, arrêt coopératif en mode 1re solution et snapshots suivis sur le worker leader.
- **Intégration GTK4 & benchmarks mesurés en `--release` (`4d.3–4d.4`)** : sélecteur discret `Threads` (`Auto` / `1` / `2` / `4`) dans `ConfigExtension` et affichage dans la ligne debug. Résultats mesurés :
  - `hogwarts_fixed` (3 s) : **`-466,57 pts` (`-1,40 %`)**, `0` restart constructif ;
  - `hogwarts_free` (3 s) : **`-303,04 pts` (`-0,88 %`)**, `0` restart constructif ;
  - `synthetic_48s` : **`1,13×` plus rapide en 4 threads** ; `tight_coupled_synthetic_33s` : **`1,83×` plus rapide en 4 threads**.

---

### Plan 5 — Backend CoinCBC direct en sous-processus & Résolution coopérative bidirectionnelle — ✅ Terminé

*Plan détaillé : `docs/plans/plan5_direct_cbc_cooperative.md` (commits `1f3b144e`..`eb6df2b6` + lowering ILP différé dans le thread coordinateur CBC).*

- **Mapping ILP bidirectionnel (`5.1`)** : `lower_to_ilp_problem_with_desc`, `HelperRecipe` et `IlpColumnMap` dans `generic/model-ir` reconstruisant en $O(N)$ `IlpVar::Base`, `IlpVar::Extra` et tous les `IlpVar::Helper` (6 familles) depuis `base_values` + `CompiledEvaluator`.
- **Injection à chaud `ColloMailboxHeuristic` & `obj_constant` (`5.2`)** : boîte aux lettres C++ (`ExternalIncumbentMailbox` mettant en cache `CglPreProcess::originalColumns()` avant `postProcess`) + `ColloMailboxHeuristic` (`CbcHeuristic` avec complétion LP globale sur clone `continuousSolver()` et garde `checkSolution`), `Model::solve_with_control` (avec `catch_unwind`), correction de la constante d'objectif dans `ColloCbcBuiltModel::Progress` et remapping `ControlResponse<V>` via `col_indices`.
- **Extension RPC & `SolverSubprocess` (`5.3`)** : `ResultMsg::SolverControlWithIncumbent`, `incumbent_is_fresh` (cache incumbent hôte supprimant la resérialisation à 10 Hz), `SolverControl` + `SolverSubprocess::spawn_with_control`, garde anti-deadlock et synchronisation `Condvar` sur `rpc_slot`.
- **`CooperativeHub` pur Rust / `wasm32` (`5.4`)** : `ElitePool` configurable (`1..=64`, défaut `8`, `near_mask: u64`), `SolveStatus::Optimal`, `SolverStats::exact_nodes`, `CooperativeHub` + `run_cooperative_portfolio`, et synchronisation réactive immédiate des workers LNS / constructifs (zéro nouvelle dépendance dans `generic/ir-solver`).
- **Orchestrateur natif `generic/ir-coop` (`5.5`)** : `EngineMode` (`HybridCooperative` / `HeuristicOnly` / `CbcOnly`), `resolve_engine_slots` (~moitié des cœurs, plafonné à 4), fenêtre warm-start sur `Condvar`, lowering ILP différé dans le thread coordinateur (démarrage heuristique à `t = 0`), injection à chaud synchrone sur le même aller-retour RPC, validation systématique par `CompiledEvaluator` et 4 tests sous-processus réels (`subprocess_coop.rs`).
- **Intégration `constraints-colloscopes`, GTK4 & benchmarks `--release` (`5.6`)** : façades `solve_configured_ir_cooperative*`, sélecteur **Moteur** dans le popover transactionnel de `ConfigExtension` (conforme `AGENTS.md`), affichage borne duale / écart / `Optimal prouvé` dans `ir_solver::Dialog`, et banc comparatif `ir_coop_real.rs` (`tight_coupled_synthetic_33s` : `HeuristicOnly` trouve `0.0` sans preuve en 10 s, `CbcOnly` ne trouve rien en 10 s, **`HybridCooperative` trouve `0.0` et prouve `Optimal (0.0 %)` en `2,25 s`**).

---

### Plan 6 — Refonte du tableau de bord GTK4 & télémétrie multi-moteurs — ✅ Terminé

*Plan détaillé : `docs/plans/plan6_solver_dashboard_telemetry.md`.*

- **Télémétrie multi-fils pure Rust / `wasm32` (`6.1`)** : ajout de `IncumbentSource`, `SolverStats::first_solution_ms` et `VisualSnapshot::{worker_id, worker_stats, local_stats()}` (rétrocompatibles `serde`) dans `generic/ir-solver`, et streaming bridé (~15 Hz hors boucle chaude) de tous les workers heuristiques dans `SharedEliteHub::relay_snapshot` et `finalize` (zéro nouvelle dépendance, `wasm32-unknown-unknown` vérifié).
- **Cycle de vie, métriques & logs CoinCBC (`6.2`)** : ajout de `CbcPhase`, `CbcTelemetry`, `CooperativeEvent::{Solver, CbcStatus, CbcLogLines}`, normalisation CR/LF + ANSI CSI et file bornée non bloquante `BoundedLogQueue` dans `generic/ir-coop`, hiérarchie de verrous acyclique garantissant `Finished` en dernier, et façades `solve_ir_cooperative_with_telemetry` / `solve_configured_ir_cooperative_with_telemetry`.
- **Briques métier & `ColloscopeMinimap` compacte (`6.3`)** : module `score_breakdown.rs` (décomposition sur les 10 familles `ConfiguredObjectiveTag` dans l'ordre français canonique via `CompiledEvaluator::eval_objective_by_tag`), module `candidates.rs` (`CandidateStore` prêt pour l'archive multi-critères du Plan 8), mode `MinimapDensity::Compact` sur `ColloscopeMinimap`, et activation des logs exacts côté GTK4 (`cbc_disable_logging: false` à l'époque, renommé `exact_disable_logging` au Plan 6b puis nettoyé au Plan 7b).
- **Widget vectoriel `ConvergenceChart` (`6.4`)** : courbe en escalier primal + borne duale depuis `t = 0` (`gtk::Widget` + `append_cairo` + Pango, zéro nouvelle dépendance), filtrage des sentinelles `±1e50`, décimation bornée (`≤ 2 048` points préservant exactement `t_1st` et les `256` derniers points), bascule **Échelle globale** / **Échelle locale** avec indicateur de pic initial hors échelle et infobulle au survol.
- **Refonte complète de `ir_solver::Dialog` (`6.5`)** : navigation `adw::ViewStack` + `adw::ViewSwitcher` *(remplacé ensuite par une barre inférieure de mini-cartes cliquables)*, suppression définitive de `ToggleDebug` / `utilities-terminal-symbolic` (zéro bouton console dans toute l'UI), KPIs synthétiques permanents, grande minimap de la candidate sélectionnée + décomposition par famille + `ConvergenceChart` + bandeau vivant de mini-cartes cliquables, onglets dynamiques `Heuristique 1..N` (grande minimap live + stats techniques complètes) et onglet `CoinCBC` *(basculé sur HiGHS aux Plans 6b–7b)* avec console scrollable bornée (`ConsoleRingBuffer`, auto-scroll intelligent).
- **Validation bout-en-bout (`6.6`)** : tests headless multi-fils et simulation hybride `Optimal` complète dans `dialog.rs`, test sous-processus réel `telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture` dans `ir_coop_real.rs`, vérification `wasm32` de `generic/ir-solver`, et suite complète `--workspace` + `clippy`.

---

### Plan 6b — Intégration du backend exact HiGHS (*in-process* via `highs-sys`) — ✅ Terminé

*Plan détaillé : `docs/plans/plan6b_highs_backend.md` (commits `0628bce5`, `415967c0`, `fd32c117`, `880f51bc`, `a4842cee` + étape `6b.5`).*

- **Nix (`cmake`) & wrapper sûr `generic/collo-highs` (`6b.1`, `0628bce5`, `415967c0`)** : ajout de `cmake` dans `pkgs/nix/collomatique.nix`, création du crate OS-agnostique `generic/collo-highs` (zéro `libc`/PTY/signaux POSIX, `highs-sys 1.16.1` compilé en Release même sous `cargo test`) exposant `HighsModel` (`RAII` + `Send` / `!Sync`), chargement CSR direct `Highs_passMip`, gestion exacte de `obj_constant` (primal & dual en min/max), warm-start `Highs_setSolution`, `mip_heuristic_effort = 0.0`, callbacks FFI protégés par `catch_unwind` (logs, progression, annulation `user_interrupt`, injection à chaud `kHighsCallbackMipUserSolution` vérifiée contre le bug amont #3381), et réinitialisation automatique du scheduler thread-local HiGHS (`Highs_getThreadSchedulerNumThreads` / `Highs_resetThreadScheduler`) lors d'un changement de nombre de fils entre résolutions séquentielles.
- **Généralisation de `generic/ir-coop` (`6b.2`, `fd32c117`)** : `ExactBackend::{CoinCbc, Highs}`, `EngineMode::ExactOnly` (alias `serde` `CbcOnly`), `ExactPhase`, `ExactTelemetry { backend, ... }`, `CooperativeEvent::{ExactStatus, ExactLogLines}` (alias rétrocompatibles), allocation multi-fils `EngineSlotPlan` (`exact_threads = total_slots` pour `ExactOnly + Highs`), et extraction intégrale de la logique commune dans `exact_common.rs`.
- **Coordinateur *in-process* `highs_worker.rs` (`6b.3`, `880f51bc`)** : conversion `ProblemDesc → CsrMip` en $O(\text{cols} + \text{rows} + \text{nnz})$ zéro `HashMap`, exécution directe *in-process* (zéro sous-processus, `EngineExe` jamais consulté), budget temps sous-seconde natif, validation systématique des incumbents par `CompiledEvaluator`, injection à chaud depuis `CooperativeHub`, et 5 tests d'intégration (`highs_coop.rs`).
- **Câblage domaine & UI GTK4 (`6b.4`, `a4842cee`)** : réexports dans `constraints-colloscopes`, sélecteur transactionnel **Moteur exact** (`CoinCBC` / `HiGHS`) dans `ConfigExtension` (Option A, conforme `AGENTS.md`, `CoinCBC` par défaut — retiré aux Plans 6c–7b), résumé d'allocation de cœurs dynamique, et libellés/onglet/console dynamiques via `backend.display_name()` dans `Dialog`, `worker_views` et `cbc_console` *(renommé `exact_console` au Plan 7b ; toujours 0 bouton console)*.
- **Tests domaine réels & benchmark A/B reproductible `--release` (`6b.5`)** : 3 tests d'intégration HiGHS dans `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` (4 fixtures publiques + infaisable, `hogwarts_fixed` hybride 5 s + télémétrie/logs + 1re solution, `tight_coupled_33s` preuve `Optimal`, tous avec un `EngineExe` factice inexistant), et banc A/B reproductible (`seed = 0xC01107A71C0E0001`) :

```bash
cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real bench_highs_vs_cbc -- --ignored --nocapture
```

#### Résultats mesurés en `--release` (CoinCBC vs HiGHS, `seed = 0xC01107A71C0E0001`)

- **`soft_4w_2s`** — budget `5 s` — IR (`4 ms`) : `192` base, `1 472` extras, `496` contraintes, `1 561` objectifs, `4` époques — ILP : `1 664 × 3 024`

| Config | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `716 ms` | `7 773.8` | `8 514.0` | `8.7%` | `18` | `1` | `0` | `Stopped` | `5.14 s` |
| `Hybrid+HiGHS(clean)` | `258 ms` | `6 908.5` | `8 514.0` | `18.9%` | `2` | `1` | `0` | `Stopped` | `5.01 s` |
| `Hybrid+HiGHS(def)` | `251 ms` | `6 924.8` | `8 514.0` | `18.7%` | `2` | `1` | `0` | `Stopped` | `5.01 s` |
| `ExactOnly+CBC(1t)` | `674 ms` | `7 704.6` | `8 525.0` | `9.6%` | `6` | `0` | `4` | `Stopped` | `5.48 s` |
| `ExactOnly+HiGHS(1t)` | `270 ms` | `6 984.8` | `8 525.0` | `18.1%` | `2` | `0` | `2` | `Stopped` | `5.00 s` |
| `ExactOnly+HiGHS(4t)` | `234 ms` | `6 962.0` | `8 517.0` | `18.3%` | `1` | `0` | `2` | `Stopped` | `5.00 s` |

- **`soft_8w_3s`** — budget `10 s` — IR (`18 ms`) : `960` base, `6 120` extras, `3 120` contraintes, `6 337` objectifs, `8` époques — ILP : `7 080 × 14 232`

| Config | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `-` | `-` | `35 255.0` | `-` | `0` | `0` | `0` | `Stopped` | `12.07 s` |
| `Hybrid+HiGHS(clean)` | `593 ms` | `23 951.1` | `35 902.0` | `33.3%` | `0` | `4` | `0` | `Stopped` | `10.03 s` |
| `Hybrid+HiGHS(def)` | `588 ms` | `23 800.1` | `35 072.0` | `32.1%` | `0` | `3` | `0` | `Stopped` | `10.02 s` |
| `ExactOnly+CBC(1t)` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `12.10 s` |
| `ExactOnly+HiGHS(1t)` | `513 ms` | `24 144.7` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.04 s` |
| `ExactOnly+HiGHS(4t)` | `511 ms` | `24 029.9` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.29 s` |

- **`tight_coupled_33s`** — budget `8 s` — IR (`227 ms`) : `5 214` base, `474` extras, `107 538` contraintes, `0` objectifs, `20` époques — ILP : `5 688 × 113 226`

| Config | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `1.95 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.33 s` |
| `Hybrid+HiGHS(clean)` | `2.99 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `3.01 s` |
| `Hybrid+HiGHS(def)` | `2.92 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.94 s` |
| `ExactOnly+CBC(1t)` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.11 s` |
| `ExactOnly+HiGHS(1t)` | `2.98 s` | `0.0` | `0.0` | `0.0% (OPT)` | `1` | `0` | `1` | `Optimal` | `2.99 s` |
| `ExactOnly+HiGHS(4t)` | `2.99 s` | `0.0` | `0.0` | `0.0% (OPT)` | `1` | `0` | `1` | `Optimal` | `3.00 s` |

- **`hogwarts_fixed`** — budget `10 s` — IR (`118 ms`) : `3 498` base, `12 692` extras, `27 274` contraintes, `12 231` objectifs, `22` époques — ILP : `16 190 × 55 694`

| Config | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `-` | `-` | `32 709.0` | `-` | `0` | `0` | `0` | `Stopped` | `12.10 s` |
| `Hybrid+HiGHS(clean)` | `3.91 s` | `2.8` | `32 595.9` | `100.0%` | `0` | `2` | `0` | `Stopped` | `10.07 s` |
| `Hybrid+HiGHS(def)` | `3.92 s` | `2.8` | `33 053.0` | `100.0%` | `0` | `1` | `0` | `Stopped` | `10.08 s` |
| `ExactOnly+CBC(1t)` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `12.07 s` |
| `ExactOnly+HiGHS(1t)` | `4.06 s` | `2.8` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.04 s` |
| `ExactOnly+HiGHS(4t)` | `4.16 s` | `2.8` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.04 s` |

#### Bilan objectif & enseignement pour le Plan 7

1. **Hybride (`ir-solver` + exact) indétrônable** : sur les deux grandes instances à contraintes soft (`soft_8w_3s`, `hogwarts_fixed`), aucun solveur exact seul (`CoinCBC` ou `HiGHS`, même sur 4 fils) ne trouve de solution primale en 10 s, alors que le mode hybride trouve immédiatement des solutions vérifiées de haute qualité tout en recevant une borne duale et des injections à chaud (`inj = 1..4`).
2. **HiGHS nettement supérieur en montée en charge et en réactivité** : 1ʳᵉ borne duale **2,5–3× plus rapide** sur `soft_4w_2s`, borne duale publiée en `~0,55 s` (`23 951`, écart `32–33 %`) sur `soft_8w_3s` et en `~3,9 s` sur `hogwarts_fixed` là où CoinCBC n'a toujours pas quitté la racine après 10 s, preuve `Optimal` en `2,99 s` en mode `ExactOnly` sur `tight_coupled_33s` (échec de `ExactOnly+CBC`), respect strict du budget temps (`10.0–10.3 s` vs `12.1 s` de dépassement sous-processus pour CBC), et zéro sous-processus / zéro RPC.
3. **CoinCBC (`clean`) conserve un avantage réel sur petits MIP soft denses** : sur `soft_4w_2s`, CoinCBC serre nettement mieux la borne duale (`7 773.8`, écart `8.7 %` vs `6 908.5`, écart `18.9 %` pour HiGHS) et prouve légèrement plus vite `tight_coupled_33s` en hybride (`2.33 s` vs `2.94 s`).
4. **Décision issue des essais en production (post-Plan 6b → Plan 6c)** : sur des colloscopes réels de grande taille, HiGHS surclasse nettement CoinCBC (borne duale nettement plus réactive et deux fois meilleure en moins de temps, zéro sous-processus). Le **Plan 6c** promeut donc **HiGHS** comme seul moteur exact exposé dans l'UI du nouveau solveur (et backend par défaut de `ir-coop`), active **HiGHS multicoeur** en mode hybride via un allocateur générique par affinité, et aligne la fenêtre de configuration sur le modèle de l'ancien solveur avant la bascule complète du Plan 7.

---

### Plan 6c — Répartition des cœurs par affinité, HiGHS multicoeur & refonte UX du nouveau solveur — ✅ Terminé

*Plan détaillé : `docs/plans/plan6c_solver_config_and_multicore_highs.md`.*

- **Allocateur par affinité & HiGHS multicoeur (`6c.1`)** : montée du plafond automatique à `DEFAULT_AUTO_MAX_SLOTS = 8` (`resolve_auto_total_slots(cpus) = (cpus / 2).clamp(1, 8)`), ajout de `TaskAffinity` (`DEFAULT_HEURISTIC_AFFINITY`, `DEFAULT_HIGHS_AFFINITY`) et de l'algorithme pur *weighted water-filling* `allocate_threads_by_affinity`, ajout de `CooperativeConfig::exact_threads_override`, bascule de `ExactBackend::default()` sur `ExactBackend::Highs`, activation de HiGHS multicoeur en mode `HybridCooperative` (`1+1`, `2+1`, `2+2`, `2+4`, `2+6`), et test d'intégration `hybrid_highs_multicore_with_live_injection_and_logs` dans `generic/ir-coop/tests/highs_coop.rs`.
- **Modale de configuration personnalisée & préréglages (`6c.2`)** : refonte de `IrSolveOptions` (`ThreadAllocation::{Auto, Manual}`, préréglages `complete_optimization()` / `simple_search()`, avertissements purs `SolverConfigWarning`), création de la fenêtre modale strictement transactionnelle `colloscopes/gtk4/src/editor/ir_solver/solver_config_dialog.rs` (`Annuler` / `Valider` / `Escape`), et refonte de `config_extension.rs` sur le modèle de `strategy_extension.rs` (**Optimisation complète** / **Recherche simple** + indicateur & bouton **Personnalisée**, retrait de CoinCBC, du sélecteur Moteur et du budget de retours de l'UI).
- **Retouches du tableau de bord (`6c.3`)** : suppression du sous-titre global du `HeaderBar` dans `dialog.rs`, remplacement du bouton rond par un bouton explicite `"Arrêter"` avec icône `media-playback-stop-symbolic`, renommage en `"Afficher les 5 dernières minutes"`, dérivation unique du `EngineSlotPlan` depuis `CooperativeConfig::resolve_slots()`, et affichage multi-fils HiGHS dans le KPI **Moteurs** (ex. `Hybride (2 IR + 4 HiGHS)`) ainsi que dans l'en-tête de l'onglet HiGHS (`worker_views.rs`).
- **Validation bout-en-bout & benchmark multicoeur `--release` (`6c.4`)** : ajout du test d'intégration par défaut `highs_default_auto_multicore_preset` (préréglage `CooperativeConfig::default()` auto sur `hogwarts_fixed` + scénario garanti `2h+4e` sur `soft_4w_2s`, tous deux avec `EngineExe` factice inexistant), extension du mode `--bench` (`HybridHiGHS` `2h+4e`) et du banc A/B reproductible `bench_highs_vs_cbc` avec colonne `Slots` :

```bash
cargo test --release -p collomatique-constraints-colloscopes --test ir_coop_real bench_highs_vs_cbc -- --ignored --nocapture
```

#### Résultats mesurés en `--release` (HiGHS hybride mono-fil vs multicoeur, `seed = 0xC01107A71C0E0001`)

*Machine de référence : `12` fils logiques → budget auto `6` → préréglage par défaut `Hybrid+HiGHS(auto)` = `2h+4e`.*

- **`soft_4w_2s`** — budget `5 s` — IR (`4 ms`) : `192` base, `1 472` extras, `496` contraintes, `1 561` objectifs, `4` époques — ILP : `1 664 × 3 024`

| Config | `Slots` | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `2h+1e` | `619 ms` | `7 775.1` | `8 514.0` | `8.7%` | `84` | `1` | `0` | `Stopped` | `5.16 s` |
| `Hybrid+HiGHS(1e)` | `2h+1e` | `242 ms` | `6 882.4` | `8 514.0` | `19.2%` | `2` | `1` | `0` | `Stopped` | `5.01 s` |
| `Hybrid+HiGHS(2h+4e)` | `2h+4e` | `154 ms` | `6 943.0` | `8 514.0` | `18.5%` | `1` | `2` | `0` | `Stopped` | `5.01 s` |
| `Hybrid+HiGHS(auto)` | `2h+4e` | `157 ms` | `7 000.4` | `8 514.0` | `17.8%` | `1` | `3` | `1` | `Stopped` | `5.01 s` |
| `Hybrid+HiGHS(def)` | `2h+1e` | `238 ms` | `6 994.6` | `8 514.0` | `17.8%` | `2` | `1` | `0` | `Stopped` | `5.01 s` |
| `ExactOnly+CBC(1t)` | `0h+1e` | `617 ms` | `7 723.1` | `8 514.0` | `9.3%` | `4` | `0` | `2` | `Stopped` | `5.53 s` |
| `ExactOnly+HiGHS(1t)` | `0h+1e` | `246 ms` | `6 926.7` | `8 517.0` | `18.7%` | `2` | `0` | `2` | `Stopped` | `5.00 s` |
| `ExactOnly+HiGHS(4t)` | `0h+4e` | `256 ms` | `6 972.5` | `8 525.0` | `18.2%` | `1` | `0` | `2` | `Stopped` | `5.00 s` |

- **`soft_8w_3s`** — budget `10 s` — IR (`17 ms`) : `960` base, `6 120` extras, `3 120` contraintes, `6 337` objectifs, `8` époques — ILP : `7 080 × 14 232`

| Config | `Slots` | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `2h+1e` | `-` | `-` | `34 973.0` | `-` | `0` | `0` | `0` | `Stopped` | `12.09 s` |
| `Hybrid+HiGHS(1e)` | `2h+1e` | `494 ms` | `24 178.5` | `35 123.0` | `31.2%` | `0` | `5` | `0` | `Stopped` | `10.02 s` |
| `Hybrid+HiGHS(2h+4e)` | `2h+4e` | `512 ms` | `24 135.0` | `35 192.0` | `31.4%` | `0` | `3` | `0` | `Stopped` | `10.03 s` |
| `Hybrid+HiGHS(auto)` | `2h+4e` | `499 ms` | `24 126.8` | `35 490.0` | `32.0%` | `0` | `2` | `0` | `Stopped` | `10.06 s` |
| `Hybrid+HiGHS(def)` | `2h+1e` | `513 ms` | `23 986.0` | `35 074.0` | `31.6%` | `0` | `4` | `0` | `Stopped` | `10.02 s` |
| `ExactOnly+CBC(1t)` | `0h+1e` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `12.09 s` |
| `ExactOnly+HiGHS(1t)` | `0h+1e` | `478 ms` | `24 266.8` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.21 s` |
| `ExactOnly+HiGHS(4t)` | `0h+4e` | `744 ms` | `24 082.9` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.02 s` |

- **`tight_coupled_33s`** — budget `8 s` — IR (`211 ms`) : `5 214` base, `474` extras, `107 538` contraintes, `0` objectifs, `20` époques — ILP : `5 688 × 113 226`

| Config | `Slots` | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `2h+1e` | `1.92 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.20 s` |
| `Hybrid+HiGHS(1e)` | `2h+1e` | `2.72 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.73 s` |
| `Hybrid+HiGHS(2h+4e)` | `2h+4e` | `2.70 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.71 s` |
| `Hybrid+HiGHS(auto)` | `2h+4e` | `2.71 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.72 s` |
| `Hybrid+HiGHS(def)` | `2h+1e` | `2.73 s` | `0.0` | `0.0` | `0.0% (OPT)` | `0` | `0` | `0` | `Optimal` | `2.75 s` |
| `ExactOnly+CBC(1t)` | `0h+1e` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.06 s` |
| `ExactOnly+HiGHS(1t)` | `0h+1e` | `2.95 s` | `0.0` | `0.0` | `0.0% (OPT)` | `1` | `0` | `1` | `Optimal` | `2.95 s` |
| `ExactOnly+HiGHS(4t)` | `0h+4e` | `2.57 s` | `0.0` | `0.0` | `0.0% (OPT)` | `1` | `0` | `1` | `Optimal` | `2.57 s` |

- **`hogwarts_fixed`** — budget `10 s` — IR (`109 ms`) : `3 498` base, `12 692` extras, `27 274` contraintes, `12 231` objectifs, `22` époques — ILP : `16 190 × 55 694`

| Config | `Slots` | `t_dual` | `dual` | `primal` | `gap%` | `nodes` | `inj` | `exact_acc` | `status` | `t_tot` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `Hybrid+CBC(clean)` | `2h+1e` | `-` | `-` | `32 849.8` | `-` | `0` | `0` | `0` | `Stopped` | `12.08 s` |
| `Hybrid+HiGHS(1e)` | `2h+1e` | `2.99 s` | `0.0` | `33 076.2` | `100.0%` | `0` | `1` | `0` | `Stopped` | `10.06 s` |
| `Hybrid+HiGHS(2h+4e)` | `2h+4e` | `2.98 s` | `2.8` | `32 803.6` | `100.0%` | `0` | `1` | `0` | `Stopped` | `10.06 s` |
| `Hybrid+HiGHS(auto)` | `2h+4e` | `2.99 s` | `2.8` | `32 518.5` | `100.0%` | `0` | `1` | `0` | `Stopped` | `10.06 s` |
| `Hybrid+HiGHS(def)` | `2h+1e` | `2.99 s` | `2.8` | `33 243.1` | `100.0%` | `0` | `1` | `0` | `Stopped` | `10.05 s` |
| `ExactOnly+CBC(1t)` | `0h+1e` | `-` | `-` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `12.06 s` |
| `ExactOnly+HiGHS(1t)` | `0h+1e` | `3.53 s` | `2.8` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.05 s` |
| `ExactOnly+HiGHS(4t)` | `0h+4e` | `3.51 s` | `2.8` | `-` | `-` | `0` | `0` | `0` | `Stopped` | `10.04 s` |

- **Bilan objectif (`1e` vs `2h+4e` / `auto`)** :
  - **Réactivité & qualité duale en hybride multicoeur** : sur `soft_4w_2s`, `2h+4e` et `auto` publient la 1ʳᵉ borne duale **~1,55× plus vite** (`154–157 ms` vs `242 ms` en `1e`) et atteignent une borne plus serrée (`6 943–7 000`, écart `17,8–18,5 %` vs `6 882`, `19,2 %`) ; sur `hogwarts_fixed`, `2h+4e` / `auto` atteignent `dual = 2.8` et un meilleur primal (`32 518.5`–`32 803.6` vs `33 076.2` en `1e`, resté à `dual = 0.0`) ; sur `tight_coupled_33s`, `2h+4e` / `auto` prouvent `Optimal` en `2,71–2,72 s` (`ExactOnly+HiGHS(4t)` descend de `2,95 s` à `2,57 s`).
  - **Stabilité & budget temps** : sur les 4 fixtures (dont `soft_8w_3s` où la racine reste dominée par les coupes séquentielles à ~`500 ms` / `24 130`), le mode hybride multicoeur conserve un respect strict du budget (`+0,01–0,06 s`), des injections à chaud fonctionnelles (`inj = 1..3`) et une stabilité complète des callbacks concurrents `Mutex<CallbackInner>` sans blocage ni sur-allocation CPU (budget plafonné aux cœurs physiques).

---

### Plan 7a — Bascule complète & suppression de l'ancien moteur de résolution — ✅ Terminé

*Plan détaillé : `docs/plans/plan7a_solver_cutover_cleanup.md`.*

- **Bascule GTK4 (`7a.1`)** : promotion du solveur coopératif IR + HiGHS en bouton principal **Générer automatiquement** dans `editor/colloscope.rs`, renommage des titres (`"Configuration de la résolution"` et `"Résolution du colloscope"`), suppression complète de `colloscopes/gtk4/src/editor/run_solver.rs`, de `editor/run_solver/*` (12 fichiers) et de `editor/build_model/loading_dialog.rs`, et retrait des dépendances `collomatique-strategies` et `collomatique-ilp-modeler` de `colloscopes/gtk4`.
- **Vocabulaire `ui-text` & bascule Python *in-process* (`7a.2`)** : retrait de `collomatique-strategies` dans `colloscopes/ui-text` (`ui-text::solver` expose désormais `SolveVerdict`, `SolverWarning` et les libellés partagés entre GTK4 et Python) ; bascule de `colloscopes/python` sur `ir-coop` + **HiGHS *in-process*** (`SolverOptions` avec `.optimize()` / `.search()` / `.warnings()`, `SolverWarning`, `SolveStatus` enrichi de `INFEASIBLE`, `SolveRun` sur thread natif avec `Drop` sans deadlock GIL) ; suppression de `legacy_model`, `ConductorStrategy`, `engine.rs`, `NoEngine`, `COLLOMATIQUE_ENGINE` et `--python-no-engine` dans `python`, `python-runner`, `rpc-engine-colloscopes`, `gtk4` CLI et les tests `e2e`.
- **Suppression de `generic/strategies` & nettoyage RPC (`7a.3`)** : suppression du crate `generic/strategies` et des dépendances devenues orphelines (`async-trait`, `futures`) dans `Cargo.toml` racine (et synchronisation de `pkgs/flatpak/cargo-sources.json` avec `Cargo.lock` suite au retrait des crates orphelins) ; retrait de `strategy_msg.rs` / `InitMsg::RunStrategy` / `CmdMsg::Strategy` / `ResultMsg::StrategyControl` dans `generic/rpc`, de `strategy_solver.rs` / `subprocess_solve_backend.rs` dans `generic/subprocesses`, et de `run_strategy` / `tokio` dans `generic/rpc-engine` (la moitié ILP `SolveIlp` / `SolverSubprocess` et `Worker` / `--rpc-engine` restant intacts).
- **Migration des tests hors `ilp-modeler` (`7a.4`)** : migration intégrale des 13 fichiers de `colloscopes/constraints-colloscopes/tests/` et des 2 property tests (`property_ir_equivalence.rs`, `property_build_colloscopes.rs`) sur l'IR natif (`IrModel`, `lower_to_ilp_problem(&ir.without_objectives())`, `CompiledEvaluator`, `ConfiguredColloscopeEvaluator`, `build_ir_epoch_plan`).
- **Coupure définitive d'`ilp-modeler` (`7a.5`)** : rapatriement direct de `ViolationImplication` et `MinimalBlame` dans `generic/model-ir/src/violation_implication.rs` ; suppression de `lower_to_modeler_model*` dans `generic/model-ir`, de `SolveConfig::build_model`, `src/incremental.rs` et `ColloscopeModel` / `ConfiguredColloscopeModel` dans `colloscopes/constraints-colloscopes`, et retrait de la dépendance `collomatique-ilp-modeler` des deux crates (tout en laissant `generic/ilp-modeler*` et `rooms/*` strictement intacts et verts).
- **Validation globale & synchronisation (`7a.6`)** : audit complet du graphe de dépendances (`cargo tree`, `grep`), `cargo fmt`, `cargo clippy --workspace --all-targets --all-features`, `cargo test --workspace`, `cargo e2e`, property tests `fuzz`, vérification `wasm32-unknown-unknown` de `model-ir` et `ir-solver`, et mise à jour de cette feuille de route.

---

### Plan 7b — Retrait complet de CoinCBC & adaptation des chaînes de build/packaging — ✅ Terminé

*Plan détaillé : `docs/plans/plan7b_remove_coincbc_and_packaging.md`.*

- **`ColloHighsSolver` par défaut dans `generic/ilp` & bascule des tests/oracles (`7b.1`)** : création de `generic/ilp/src/solvers/collo_highs.rs` (+ tests dédiés couvrant bornes inversées `lb > ub`, accord `obj_constant != 0` en min/max, warm-start, callbacks, injection à chaud et limites de temps), ajout de la borne `+ Send` sur `CallbackSolverModel`/`IncumbentTimeLimitSolverModel`, passage de `default = ["collo_highs"]` (avec `default-features = false` dans `constraints-colloscopes` et `gtk4`), et bascule de tous les tests, property tests, oracles et de `rooms/rooms` hors de `ColloCbcSolver` (zéro autre changement dans `rooms/*`).
- **Retrait de CoinCBC dans `ir-coop` & nettoyage HiGHS-only (`7b.2`)** : suppression de `ExactBackend`, `cbc_worker.rs`, `tests/subprocess_coop.rs` et du paramètre `EngineExe` dans `generic/ir-coop` (retrait des dépendances `collomatique-subprocesses`, `collomatique-time` et `collomatique-rpc*`) ; conversion de `ir_coop_real.rs` en tests `#[test]` standard 100 % HiGHS + `bench_highs_cooperative` ; renommage `cbc_console.rs → exact_console.rs` (`ExactConsoleView`) et `CbcWorkerUi → ExactWorkerUi` (et nettoyage complet de `colloscopes/gtk4/src/editor/ir_solver/*`, `python` et `ir-solver`).
- **Retrait de la moitié ILP de `rpc*`/`subprocesses` (`7b.3`)** : suppression de `generic/rpc/src/solver_msg.rs` (`InitMsg::SolveIlp`, `CmdMsg::Solver`, `ResultMsg::SolverControl*`), `generic/subprocesses/src/ilp_solver.rs` (`SolverSubprocess`, `SolverControl`, `IlpSolverConfig`) et `solve_ilp` / `ProgressThrottle` dans `generic/rpc-engine` (retrait des dépendances `collomatique-ilp`, `collomatique-time`, `ordered-float`), tout en conservant intact le transport générique `--rpc-engine` / `Worker` / `Process` / `AppProtocol` et `colloscopes/rpc*` pour le REPL et les scripts Python hébergés dans GTK4 (validé par `cargo e2e`).
- **Suppression définitive de `generic/collo-cbc` et des backends hérités (`7b.4`)** : suppression du crate `generic/collo-cbc` et des 3 anciens adaptateurs de `generic/ilp` (`collo_cbc`, `coin_cbc`, `good_lp`), élimination complète de `coin_cbc`, `coin_cbc_sys`, `good_lp`, `lp-solvers` et `gag` de `Cargo.lock`, et synchronisation de `pkgs/flatpak/cargo-sources.json`.
- **Chaînes de build, packaging, CI & documentation (`7b.5`)** : retrait complet de CoinCBC et ajout des prérequis `highs-sys` (`cmake` + `libclang`/`bindgen`) dans `pkgs/nix/{collomatique,collomatique-python}.nix` (retrait de `cbc` et `COLLOMATIQUE_DEFAULT_ENGINE`, ajout de `cmake` + `dontUseCmakeConfigure = true`), `pkgs/flatpak/fr.collomatique.Collomatique.yml` (retrait des 5 modules COIN-OR et ajout de `org.freedesktop.Sdk.Extension.llvm21` + `LIBCLANG_PATH`), `pkgs/windows/{bootstrap.ps1,build.ps1,triplets/x64-collomatique.cmake}`, `.github/workflows/{tests,flatpak,windows}.yml`, et mise à jour de `README.md`.
- **Validation globale & audit zéro-CoinCBC (`7b.6`)** : audit exhaustif zéro-CoinCBC (`grep`, `Cargo.lock`, `cargo-sources.json`, `cargo tree`), `cargo fmt --all --check`, `cargo clippy --all-targets --all-features`, `cargo check -p collomatique-ilp --no-default-features`, `cargo test --workspace --all-features` (incluant `e2e` et `fuzz`), vérification `wasm32-unknown-unknown` (`model-ir`, `ir-solver`, `constraints-colloscopes`), et clôture de cette feuille de route.

---

### Plan 8 — Archive multi-critères passive (Front de Pareto / Profils par `ObjectiveTag`) — ✅ Terminé

*Plan détaillé : `docs/plans/plan8_pareto_archive.md`.*

- **Évaluation vectorielle mono-passe (`8.1`, `generic/model-ir`)** : ajout de `ObjectiveAxisMap`, `CompiledEvaluator::eval_objective_with_axes` et de la primitive fusionnée `CompiledEvaluator::check_and_eval_objective_with_axes` (faisabilité + score scalaire + cumul par axes en un seul parcours DAG, 0 allocation, 0 `HashMap`, 100 % Rust / `wasm32`).
- **Front de Pareto générique & pré-filtre (`8.2`, `generic/ir-solver`)** : module `pareto.rs` exposant `ParetoConfig`, `ParetoPlan`, `ParetoRole`, `ParetoSolution`, `ParetoArchive` et `IrSolverEvent::ParetoArchive`, avec front interne borné `ParetoFront` (insertion ε-dominance en 3 passes sans clonage sur rejet, éviction crowding protégée à terminaison garantie, curation en 3 étapes : `GlobalBest` épinglé en Slot 0, champions d'axes dédupliqués, compromis max-min espacés avec garde outlier) et pré-filtre thread-local sans verrou `ParetoFilter` (désactivation automatique à coût zéro en `FirstSolution` ou `< 2` axes actifs).
- **Capture passive multi-moteurs (`8.3`, `generic/ir-solver` & `generic/ir-coop`)** : branchement sur `SearchEngine` (constructif + LNS), `SharedEliteHub` / `CooperativeHub` (streaming bridé `IrSolverEvent::ParetoArchive` sans auto-deadlock, émission finale garantie avant `Finished`) et `highs_worker.rs` (capture des solutions exactes validées, y compris non-incumbents), plus façades `*_with_pareto_*`.
- **4 macro-axes métier & auto-étiquetage français (`8.4`, `colloscopes/constraints-colloscopes/src/pareto.rs`)** : partition exhaustive des 10 `ConfiguredObjectiveTag` en 4 `ColloscopeParetoAxis::{ProximityContinuity, Rotations, ComfortCosts, Pairings}`, construction automatique via `build_colloscope_pareto_plan` dans toutes les façades `solve_configured_ir*`, génération déterministe des libellés français (`label_pareto_archive`) et extraction des faits saillants par axe (`format_pareto_axis_highlights`).
- **Intégration Tableau de bord GTK4 (`8.5`, `colloscopes/gtk4/src/editor/ir_solver/*`)** : carte `"Solutions retenues (N)"` (`ParetoCandidatesCard` dans `pareto_list.rs`, masquée si `<= 1` candidate) sous `ConvergenceChart`, décodage off-thread avec cache borné par `ParetoSolution::id`, préservation de sélection à 6 niveaux dans `CandidateStore::replace_from_pareto` (`candidates.rs`), deltas par famille `ScoreBreakdownDelta` (`score_breakdown.rs`), `Dialog::best_objective()` ancré sur `global_best()` (`dialog.rs`), et ciblage dynamique du bouton **Importer / Accepter** avec garde post-`Closed`.
- **Validation bout-en-bout (`8.6`)** : tests headless `run_worker` (`run_worker_continuous_streams_pareto_archive_and_preserves_selection` et `run_worker_first_solution_emits_zero_pareto_archive`), non-régression complète du workspace (y compris `colloscopes/python` et les cibles `wasm32-unknown-unknown`), zéro nouvelle dépendance Cargo et zéro bouton console.
- *(Ouvertures ultérieures, hors Plan 8 : diversification active des poids par tag entre workers du portefeuille pour peupler un front de Pareto encore plus large — articulation directe avec `todo_soft_constraint_weights.md` — et exposition de `ParetoArchive` dans l'API `colloscopes/python`.)*

---

### Pistes annexes & chantiers futurs (hors chemin critique)

Ces sujets sont volontairement **sortis de la feuille de route principale** afin de garder des plans courts et ciblés. Ils pourront être explorés indépendamment si le besoin s'en fait sentir :

- **Évaluateur incrémental (*dirty-DAG*) & recuit simulé à très haute fréquence** :
  - Le LNS post-incumbent est désormais intégré à la feuille de route principale (**Plan 4c**).
  - L'évaluation UI est déjà instantanée (~2 ms avec `CompiledEvaluator`) ; un évaluateur incrémental (*dirty-DAG*) ne sera envisagé ultérieurement que si le profilage du LNS révèle que `CompiledEvaluator::eval_extras` limite le débit, ou si l'on ajoute un recuit simulé à très haute fréquence.
- **Backends de résolution annexes (CP / ILP alternatifs)** :
  - **Pumpkin** (`ConSol-Lab/Pumpkin`, CP/LCG pur Rust, compatible WASM) : piste intéressante plus tard pour un éventuel portage Web/WASM ou un solveur CP sans C++.
  - **CP-SAT** (OR-Tools) : puissant mais packaging C++ lourd et hors WASM ; uniquement si un besoin concret se présente face à Heuristique + HiGHS.
  - **HiGHS** : ✅ **Intégré aux Plans 6b–7b** (`docs/plans/plan6b_highs_backend.md`, `docs/plans/plan7b_remove_coincbc_and_packaging.md`) comme unique backend exact *in-process* coopératif via `generic/collo-highs` (`highs-sys`, warm-start, injection à chaud, `mip_heuristic_effort = 0.0`, multi-thread en `ExactOnly` & `HybridCooperative`, prêt `wasm32-unknown-emscripten`) et comme solveur par défaut `ColloHighsSolver` de `generic/ilp`.
- **Sort de `rooms/` et retrait éventuel de `generic/ilp-modeler` du workspace** :
  - `rooms/` est un code prototype/référence gelé sur lequel on ne passe pas de temps pour l'instant (`rooms/rooms` a simplement basculé sur `ColloHighsSolver` au Plan 7b). On ne touchera à `rooms/constraints-rooms` (pour supprimer les crates `generic/ilp-modeler` et `generic/ilp-modeler-derive` du workspace) que si/quand ce sera utile.
- **Chantiers métier orthogonaux (débloqués par l'IR, planifiables librement)** :
  - **Qualité des groupes de colle** (chantier de réflexion métier + unification dans `IrModel`, voir §5.4).
  - **Unification de l'équilibrage (`better_balancing`)** : `docs/plans/balancing_unification_design.md`.
  - **Refonte de la périodicité** : nouvelles contraintes dans `ir_builder/periodicity.rs`.
  - **Personnalisation des poids des contraintes soft** (`todo_soft_constraint_weights.md`), via `ObjectiveTag`.
