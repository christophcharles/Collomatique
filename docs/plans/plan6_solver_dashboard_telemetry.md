# Plan 6 — Refonte du Tableau de Bord GTK4 & Télémétrie Multi-Moteurs

*Date : 28 décembre 2026 — Suite directe de [`docs/plans/plan5_direct_cbc_cooperative.md`](plan5_direct_cbc_cooperative.md) (terminé). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md).*

---

## 1. Objectif & Architecture Cible

À l'issue du Plan 5, Collomatique dispose d'un moteur de résolution coopératif complet combinant un portefeuille multi-graines heuristique/LNS/ILS (`generic/ir-solver`) et un backend exact CoinCBC isolé en sous-processus (`generic/ir-coop` + `generic/subprocesses` + `generic/rpc-engine`). Cependant, la fenêtre GTK4 `ir_solver::Dialog` (`colloscopes/gtk4/src/editor/ir_solver/dialog.rs`) date encore du Plan 4 (mono-thread) :

1. Seul le fil heuristique « leader » émet ses `VisualSnapshot`s ; les autres workers sont invisibles en direct.
2. Le cycle de vie de CoinCBC (`WaitingWarmStart`, `LoweringIlp`, `Starting`, `Running`, `Done`, `Skipped`, `Failed`), ses dimensions ILP, ses métriques de coopération (warm-start, injections à chaud, incumbents échangés) et sa **console en direct** sont masqués (`cbc_disable_logging: true`, callback `|_| {}` dans `cbc_worker.rs`).
3. La vue principale impose une bascule manuelle *Exploration en direct / Meilleure solution*, ne montre aucune courbe de convergence ni décomposition du score par famille (`ConfiguredObjectiveTag`), et exhibe un bouton console/debug (`utilities-terminal-symbolic`, `ToggleDebug`) qui encombre la barre avec des compteurs bas niveau (`Nœuds`, `Backtracks`, `Rollbacks`, `Restarts`).
4. L'état du `Dialog` stocke un unique `best_solution`/`best_colloscope`, sans structure de sélection de candidate prête pour l'archive multi-critères du Plan 8.

Le Plan 6 refond de bout en bout la télémétrie multi-moteurs et le tableau de bord GTK4 selon cinq axes :

### Architecture cible

```
                         ConfiguredIrModel (source unique de vérité)
                        /                        |                  \
       N threads `ir-solver`            Coordinateur CoinCBC         CompiledEvaluator
       (tous émettent leurs             (`generic/ir-coop` +         (eval_objective_by_tag
        VisualSnapshot bridés            SolverSubprocess IPC,        sur nouvel incumbent,
        avec worker_id +                 CbcPhase, CbcTelemetry,      ~2 ms hors thread UI)
        worker_stats)                    logs console par lots)                 │
                \                                |                              │
                 ▼                               ▼                              ▼
           Flux `CooperativeEvent` (Solver(IrSolverEvent) | CbcStatus | CbcLogLines)
                                                 │
                                                 ▼
                       `run_worker` (hors thread UI GTK4) -> `WorkerMsg`
                                                 │
                                                 ▼
     ┌─────────────────────────────────────────────────────────────────────────────┐
     │  `ir_solver::Dialog` — `adw::ViewStack` + `adw::ViewSwitcher` (0 bouton     │
     │  console de bascule !)                                                      │
     │                                                                             │
     │  • Onglet « Tableau de bord » :                                             │
     │      - KPIs synthétiques permanents (score, borne/écart, temps, t_1st,      │
     │        solutions/améliorations, moteurs)                                    │
     │      - Grande `ColloscopeMinimap` de la solution sélectionnée (`Candidate`  │
     │        prêt Plan 8) + décomposition par famille (`ConfiguredObjectiveTag`)  │
     │      - `ConvergenceChart` vectoriel (primal + borne duale depuis t=0,       │
     │        bascule Échelle globale / Échelle locale)                            │
     │      - Bandeau vivant de mini-cartes cliquables (1 par fil + 1 CoinCBC)     │
     │  • Onglets « Heuristique 1..N » :                                           │
     │      - Grande `ColloscopeMinimap` en direct du fil + stats techniques       │
     │        complètes (Nœuds, Backtracks, Propagations, Rollbacks, Restarts,     │
     │        LNS iter/impr, Époque, Contraintes)                                  │
     │  • Onglet « CoinCBC » (si CBC activé) :                                     │
     │      - Phase, taille ILP, métriques de coopération, avancement exact        │
     │      - Console CoinCBC complète scrollable (tampon borné, auto-scroll       │
     │        intelligent) directement intégrée                                    │
     └─────────────────────────────────────────────────────────────────────────────┘
```

### Invariants stricts du Plan 6

1. **CoinCBC EXCLUSIVEMENT en sous-processus** via `generic/subprocesses` (`SolverSubprocess`) + `generic/rpc` + `generic/rpc-engine` — jamais *in-process*.
2. **`generic/ir-solver` 100 % pur Rust et `wasm32`-compatible** : `generic/ir-solver/Cargo.toml` conserve exactement ses dépendances actuelles (`collomatique-model-ir`, `thiserror`, `serde` optionnel) ; zéro dépendance native/CBC/ILP/GTK ; tout le code multi-thread reste confiné dans `portfolio.rs` sous `#[cfg(not(target_arch = "wasm32"))]`.
3. **Zéro nouvelle dépendance Cargo** dans tout le workspace (GTK4 0.11 / Libadwaita 0.9 / Relm4 0.11 fournissent déjà `gtk::Widget` + `gtk::Snapshot` + `gtk::cairo` + Pango, `adw::ViewStack`, `adw::ViewSwitcher`, `gtk::TextView`). Les nouveaux types de `generic/ir-coop` sont réexportés via `colloscopes/constraints-colloscopes/src/lib.rs` sans même modifier `colloscopes/gtk4/Cargo.toml`.
4. **Rétrocompatibilité totale jusqu'au Plan 7** : `Conductor`, `generic/strategies`, `SubprocessSolveBackend`, `lower_to_modeler_model`, `colloscopes/gtk4/src/editor/run_solver.rs`, l'ancien bouton *Générer le colloscope* dans `colloscopes/gtk4/src/editor/colloscope.rs`, et `rooms/` restent **strictement intacts**.
5. **AUCUN bouton « console » de bascule nulle part dans l'UI** : le bouton `debug_toggle` (`utilities-terminal-symbolic` / `DialogInput::ToggleDebug`) et le pied de page debug sont **complètement supprimés** ; aucun bouton permettant de masquer ou afficher une console n'est ajouté. La console CoinCBC est directement intégrée à l'onglet CoinCBC et résumée en direct sur sa carte miniature du tableau de bord.
6. **Conformité `AGENTS.md`** : aucune nouvelle modale, aucune mutation directe de document hors flux existant (`DialogOutput::NewColloscope` / `DialogOutput::NewIncumbent`), zéro modification de `collomatique-ops`. `colloscopes/gtk4/src/editor/colloscope.rs` n'a même pas besoin d'être modifié (`Dialog::Init`, `DialogInput::Start`, `DialogOutput` restent strictement inchangés).
7. **Rétrocompatibilité `serde`** : tous les champs ajoutés aux types publics de `generic/ir-solver` et `generic/ir-coop` portent `#[cfg_attr(feature = "serde", serde(default))]`.

---

## 2. Découpage en 6 étapes atomiques

Chaque étape se termine par `cargo test --workspace` vert (y compris `cargo test -p collomatique-gtk4 --lib`) et un commit atomique propre.

| Étape | Fichiers principaux | Contenu |
|---|---|---|
| **6.1** | `generic/ir-solver/src/{types.rs, search.rs, portfolio.rs, lib.rs}` | Télémétrie multi-fils pure Rust / `wasm32` : `IncumbentSource`, `SolverStats::first_solution_ms`, `VisualSnapshot::{worker_id, worker_stats, local_stats()}`, streaming bridé de **tous** les workers heuristiques dans `SharedEliteHub::relay_snapshot` et `finalize`, rétrocompatibilité `serde`, tests unitaires |
| **6.2** | `generic/ir-coop/src/{telemetry.rs, cbc_worker.rs, lib.rs}`, `generic/ir-coop/tests/subprocess_coop.rs`, `colloscopes/constraints-colloscopes/src/{ir_solve.rs, lib.rs}` | Cycle de vie CoinCBC (`CbcPhase`), métriques ILP & coopération (`CbcTelemetry`), flux de logs console normalisés et regroupés par lots (`CooperativeEvent::CbcLogLines`), tampon borné sans blocage du reader PTY/pipe, hiérarchie de verrous sans deadlock, façades `solve_ir_cooperative_with_telemetry` et `solve_configured_ir_cooperative_with_telemetry`, tests unitaires & sous-processus réel |
| **6.3** | `colloscopes/gtk4/src/editor/ir_solver/{score_breakdown.rs, candidates.rs, minimap.rs, config_extension.rs, mod.rs}` | Décomposition du score par `ConfiguredObjectiveTag` (10 familles, libellés français canoniques, calcul via `CompiledEvaluator::eval_objective_by_tag`), stockage `CandidateSolution` / `CandidateStore` prêt pour le Plan 8, mode compact sur `ColloscopeMinimap` (`new_compact()` pour les mini-cartes du bandeau), activation des logs CoinCBC côté GTK4 (`cbc_disable_logging: false` dans `IrSolveOptions::to_cooperative_config`), tests unitaires headless |
| **6.4** | `colloscopes/gtk4/src/editor/ir_solver/{convergence_chart.rs, mod.rs}` | Widget vectoriel léger `ConvergenceChart` (`gtk::Widget` + `gtk::Snapshot::append_cairo` + `create_pango_layout`, zéro nouvelle dépendance) : courbe en escalier du meilleur score depuis `t = 0`, trou `[0, t_1st]`, superposition borne duale CoinCBC (filtrage sentinelles `±1e50`), décimation bornée (`≤ 2048` points, conservation exacte de `t_1st` et de la queue récente), bascule **Échelle globale** / **Échelle locale**, infobulle au survol, couche mathématique 100 % testée headless |
| **6.5** | `colloscopes/gtk4/src/editor/ir_solver/{cbc_console.rs, worker_views.rs, dialog.rs, mod.rs}` | Refonte complète de `ir_solver::Dialog` : `adw::ViewStack` + `adw::ViewSwitcher`, suppression définitive de `ToggleDebug` et de la barre debug, vue principale épurée (KPIs permanents, grande minimap de la solution sélectionnée, décomposition par famille, `ConvergenceChart`, bandeau vivant de mini-cartes cliquables), onglets dynamiques par fil heuristique (`Heuristique 1..N`), onglet `CoinCBC` avec console scrollable (`ConsoleRingBuffer` borné + auto-scroll intelligent), gestion propre du cycle de vie des onglets dynamiques entre lancements |
| **6.6** | `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`, `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`, `docs/plans/solver_architecture_roadmap.md` | Tests headless complets de `run_worker` (multi-fils, décomposition par tag, cycle de vie CoinCBC + logs, tous les `EngineMode`, `FirstSolution`, `Infeasible`, `Optimal`), vérification `wasm32` de `generic/ir-solver`, validation `--workspace` complète et mise à jour de `solver_architecture_roadmap.md` |

---

## 3. Détail technique des étapes

---

### Étape 6.1 — Télémétrie multi-fils & provenance des incumbents dans `generic/ir-solver`

**Objectif** : attribuer chaque `VisualSnapshot` à son fil heuristique (`worker_id`), exposer à la fois les statistiques globales agrégées (`stats`) et les statistiques locales du fil (`worker_stats`), streamer les snapshots bridés de **tous** les workers (et non plus uniquement du leader), et tracer `first_solution_ms` ainsi que la provenance (`IncumbentSource`) de chaque incumbent — tout en conservant `generic/ir-solver` 100 % pur Rust, compatible `wasm32`, sans nouvelle dépendance et sans contention en boucle chaude.

#### 1. Contrats publics dans `generic/ir-solver/src/types.rs` et `src/lib.rs`

1. **Provenance d'un incumbent (`IncumbentSource`)** :
   ```rust
   /// Origin engine that produced an [`IncumbentSolution`].
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
   #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
   pub enum IncumbentSource {
       /// Legacy or unspecified source.
       #[default]
       Unknown,
       /// Heuristic/LNS worker thread `worker_id` (`0..heuristic_workers`).
       HeuristicWorker(usize),
       /// Cooperative external exact backend (e.g. CoinCBC).
       ExternalExact,
   }
   ```
   Réexporter `IncumbentSource` dans `generic/ir-solver/src/lib.rs`.

2. **Temps de 1re solution sur `SolverStats`** :
   - Ajouter dans `SolverStats` (`generic/ir-solver/src/types.rs`) :
     ```rust
     /// Wall-clock time (ms) elapsed before the first feasible solution was found, if any.
     #[cfg_attr(feature = "serde", serde(default))]
     pub first_solution_ms: Option<u64>,
     ```
   - `Default` reste `None`, rétrocompatible `serde`.

3. **Attribution par fil sur `VisualSnapshot`** :
   - Étendre `VisualSnapshot` (`generic/ir-solver/src/types.rs`) de façon additive et rétrocompatible :
     ```rust
     pub struct VisualSnapshot {
         pub base_states: Vec<BaseVarVisualState>,
         pub current_epoch: usize,
         pub num_epochs: usize,
         pub current_visual_week: Option<usize>,
         pub current_epoch_label: String,
         pub conflict_vars: Vec<BaseVarId>,
         #[cfg_attr(feature = "serde", serde(default))]
         pub phase: SolverPhase,
         /// Portfolio-wide aggregated statistics (equal to worker 0's local stats in single-thread mode).
         pub stats: SolverStats,
         /// Heuristic worker index (`0..heuristic_workers`) that produced this snapshot,
         /// or `None` for synthesized hub snapshots (e.g. `CbcOnly` mode).
         #[cfg_attr(feature = "serde", serde(default))]
         pub worker_id: Option<usize>,
         /// Local statistics of `worker_id` when running in multi-worker portfolio mode
         /// (`None` in single-thread mode or synthesized snapshots; use [`Self::local_stats`]).
         #[cfg_attr(feature = "serde", serde(default))]
         pub worker_stats: Option<SolverStats>,
     }

     impl VisualSnapshot {
         /// Per-worker local statistics (falls back to `self.stats` in single-thread or synthesized snapshots).
         #[inline]
         pub fn local_stats(&self) -> &SolverStats {
             self.worker_stats.as_ref().unwrap_or(&self.stats)
         }
     }
     ```
   - Étendre `IncumbentSolution` avec :
     ```rust
     #[cfg_attr(feature = "serde", serde(default))]
     pub source: IncumbentSource,
     ```

#### 2. Émission par fil dans `generic/ir-solver/src/search.rs`

1. Ajouter un accesseur interne `fn worker_id(&self) -> usize` :
   - Sur `wasm32` ou `self.portfolio.is_none()` → `0`.
   - En mode portefeuille → `port.worker_id`.
2. Enregistrer `self.stats.first_solution_ms.get_or_insert(self.stats.elapsed_ms)` immédiatement après `self.sync_stats()` aux **deux sites exacts** où `self.stats.solutions_found += 1` est exécuté :
   - recherche constructive (`search.rs:611-619`, juste après `self.sync_stats()` à la ligne 613 et avant `self.record_incumbent(...)` à la ligne 619) ;
   - réparation LNS (`search.rs:1290-1294`, juste après `self.sync_stats()` à la ligne 1293 et avant `self.record_incumbent(...)` à la ligne 1317).
3. Renseigner `source: IncumbentSource::HeuristicWorker(self.worker_id())` dans `record_incumbent` (`search.rs:740-755`) lors de la construction de `IncumbentSolution`.
4. Dans `build_snapshot(&mut self)` :
   - Renseigner `worker_id: Some(self.worker_id())` et `worker_stats: None` (en mode mono-thread `local_stats()` renvoie `&self.stats` sans duplication).
5. Dans `emit_snapshot` (`generic/ir-solver/src/search.rs:2716-2739`) :
   - En mode portefeuille (`self.portfolio.is_some()`), **supprimer le branchement `if is_leader`** : chaque worker (déjà bridé par son propre `elapsed.saturating_sub(self.last_snapshot_ms) >= self.config.snapshot_interval_ms`, donc ~15 Hz hors boucle chaude !) construit son snapshot et appelle `port.relay_snapshot(snap, &self.stats)`.
   - Coût vérifié : `emit_snapshot` n'est appelé qu'une fois toutes les `snapshot_interval_ms` (66 ms par défaut, soit ~15 fois/s par worker) ; la boucle interne de branchement/propagation/LNS ne fait aucun appel supplémentaire et ne prend aucun verrou.
6. Dans `finish` (`generic/ir-solver/src/search.rs:2741-2784`) :
   - En mode portefeuille, **chaque worker** passe `Some(self.build_snapshot())` à `port.finish_worker(&self.stats, final_snap)` (et non plus uniquement le leader) afin que chaque onglet de fil dispose de ses compteurs finaux exacts à l'arrêt.

#### 3. Relais multi-fils et finalisation dans `generic/ir-solver/src/portfolio.rs`

1. Dans `HubState` :
   - Ajouter `first_solution_ms: Option<u64>` (renseigné une seule fois, via `.get_or_insert(elapsed_ms)`, dès la première transition `best_solution: None -> Some(_)` dans `publish_incumbent` **ou** `submit_external_incumbent`).
   - Recopier `first_solution_ms: self.first_solution_ms` dans `aggregated_stats(elapsed_ms)`.
   - Remplacer `final_leader_snapshot: Option<VisualSnapshot>` par `final_worker_snapshots: Vec<Option<VisualSnapshot>>` (taille `num_workers`) et `last_worker_snapshots: Vec<Option<VisualSnapshot>>` (tout en conservant `last_relayed_snapshot` pour le fallback `heuristic_workers == 0`).
   - Dans `synthesize_snapshot` (`CbcOnly` / fallback), poser `worker_id: None`, `worker_stats: None`.
2. Dans `SharedEliteHub::relay_snapshot(worker_id, mut snap, stats)` (`portfolio.rs:854-878`) :
   - Conserver strictement la hiérarchie de verrous `emitter -> state -> drop(state) -> (emitter.on_event)(...)`.
   - Mettre à jour `state.worker_stats[worker_id] = stats.clone()`.
   - Poser :
     - `snap.worker_id = Some(worker_id);`
     - `snap.worker_stats = Some(stats.clone());`
     - `snap.stats = state.aggregated_stats(self.start_clock.elapsed_ms());`
   - Mettre à jour `state.last_worker_snapshots[worker_id] = Some(snap.clone())` (et `state.last_relayed_snapshot` si `worker_id == state.leader_worker`).
   - Relâcher `state`, puis émettre `(emitter.on_event)(IrSolverEvent::Snapshot(snap))` pour **tous** les `worker_id` !
3. Dans `SharedEliteHub::publish_incumbent`, `CooperativeHub::submit_external_incumbent` et `SharedEliteHub::sync_elites_into` :
   - Renseigner `source: IncumbentSource::HeuristicWorker(worker_id)` dans `publish_incumbent` et `source: IncumbentSource::ExternalExact` dans `submit_external_incumbent`.
   - Dans `SharedEliteHub::sync_elites_into` (`portfolio.rs:926-939`), **propager explicitement `source: peer_best.source`** dans les deux branches (`Some(best)` → `best.source = peer_best.source;`, et `None` → `source: peer_best.source`).
   - Renseigner `state.first_solution_ms.get_or_insert(elapsed_ms)` avant de construire `agg_stats`.
4. **Nettoyage dead-code (`clippy --workspace --all-targets`)** :
   - Une fois `if is_leader` retiré de `emit_snapshot` et `finish`, `PortfolioHub::{is_leader, report_stats}` et `PortfolioWorker::{is_leader, report_stats}` ne sont plus appelés en production : les **retirer** (ou les annoter `#[cfg(test)]` si les tests existants de `portfolio.rs` autour des lignes 2230–2252 les exercent encore) pour garantir zéro avertissement `dead_code` sous `cargo clippy --workspace --all-targets`.
5. Dans `SharedEliteHub::finish_worker` et `finalize` :
   - `finish_worker` enregistre `state.final_worker_snapshots[worker_id] = final_snap`.
   - Dans `finalize`, préparer la liste des snapshots finaux :
     - Si `heuristic_workers == 0` : émettre 1 snapshot synthétisé (`worker_id: None`, `stats: final_stats`), identique au Plan 5.
     - Si `heuristic_workers >= 1` : pour chaque worker `w` dans l'ordre `[autres workers..., leader_worker]` (le leader en **dernier** pour préserver l'invariant que le dernier `Snapshot` avant `Finished` porte l'état du leader et `final_stats`), prendre `final_worker_snapshots[w]` (ou `last_worker_snapshots[w]`), stamper `snap.worker_id = Some(w)`, `snap.worker_stats = Some(state.worker_stats[w].clone())`, `snap.stats = final_stats.clone()`, et les émettre avant `IrSolverEvent::Finished(final_outcome)`.
   - Mettre à jour les littéraux `VisualSnapshot { .. }` et `IncumbentSolution { .. }` existants dans les tests (`types.rs`, `search.rs`, `portfolio.rs`, et temporairement `minimap.rs`/`dialog.rs` dans le workspace pour garder la compilation verte).

#### 4. Tests & vérification (Étape 6.1)

- `types.rs` : round-trip `serde` de `IncumbentSource`, `SolverStats::first_solution_ms`, `VisualSnapshot::{worker_id, worker_stats}` + test `serde_backward_compat_*` vérifiant qu'un JSON legacy sans ces champs désérialise proprement (`worker_id == None`, `worker_stats == None`, `first_solution_ms == None`, `source == IncumbentSource::Unknown`).
- `search.rs` : test mono-thread vérifiant `worker_id == Some(0)`, `worker_stats == None`, `local_stats() == &snap.stats`, `first_solution_ms.is_some()` après 1re solution, `source == IncumbentSource::HeuristicWorker(0)`.
- `portfolio.rs` :
  - Test multi-thread (`workers = 3`, `snapshot_interval_ms = 5`) vérifiant que **tous** les `worker_id ∈ {0, 1, 2}` émettent des `VisualSnapshot`s avec `worker_stats.is_some()`, que `snap.stats.nodes >= snap.local_stats().nodes`, que `snap.stats.first_solution_ms` est monotone et cohérent entre `Incumbent` et `Finished`.
  - Test `run_cooperative_portfolio` vérifiant `source == IncumbentSource::ExternalExact` sur incumbent externe et `worker_id == None` en mode `heuristic_workers == 0`.
- Commandes : `cargo test -p collomatique-ir-solver --all-features` et `cargo test --workspace`.

---

### Étape 6.2 — Cycle de vie CoinCBC, métriques de coopération & flux console (`generic/ir-coop` + `colloscopes/constraints-colloscopes`)

**Objectif** : exposer de façon structurée et non bloquante tout ce qui se passe côté CoinCBC (phases explicites, dimensions ILP, compteurs de coopération, et lignes console en direct lorsque `cbc_disable_logging == false`), tout en gardant les tests existants silencieux par défaut (`CooperativeConfig::default().cbc_disable_logging == true`) et 100 % rétrocompatibles.

#### 1. Nouveau module `generic/ir-coop/src/telemetry.rs`

Définir et réexporter dans `generic/ir-coop/src/lib.rs` (puis dans `colloscopes/constraints-colloscopes/src/lib.rs`) :

```rust
/// Explicit lifecycle phase of the isolated CoinCBC subprocess coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CbcPhase {
    /// Waiting on `CooperativeHub::wait_for_first_incumbent` during the warm-start grace window.
    #[default]
    WaitingWarmStart,
    /// Lowering the `IrModel` into an ILP `ProblemDesc` + `IlpColumnMap`.
    LoweringIlp,
    /// Spawning the isolated CoinCBC subprocess and transmitting the ILP + optional MIP start.
    Starting,
    /// CoinCBC branch-and-cut is running in the subprocess.
    Running,
    /// CoinCBC terminated cleanly (Optimal, Infeasible, Stopped, or time limit).
    Done,
    /// CoinCBC was skipped (e.g. fast `FirstSolution`, root infeasibility, or time budget exhausted).
    Skipped,
    /// CoinCBC subprocess failed or disconnected (fatal in `CbcOnly`, non-fatal fallback in `HybridCooperative`).
    Failed,
}

/// Snapshot of CoinCBC lifecycle, ILP dimensions, and bidirectional cooperation metrics.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct CbcTelemetry {
    pub phase: CbcPhase,
    /// Number of ILP columns (`problem_desc.variables.len()`), once lowering finishes.
    pub ilp_cols: Option<usize>,
    /// Number of ILP constraints (`problem_desc.constraints.len()`), once lowering finishes.
    pub ilp_rows: Option<usize>,
    /// Whether an initial heuristic MIP start was sent to CoinCBC at spawn.
    pub warm_start_sent: bool,
    /// Exact objective of the initial MIP start sent to CoinCBC, if any.
    pub warm_start_objective: Option<f64>,
    /// Number of strictly better hub incumbents injected live into CoinCBC via RPC control.
    pub live_injections_sent: u64,
    /// Number of feasible incumbents received from CoinCBC and validated by `CompiledEvaluator`.
    pub cbc_incumbents_received: u64,
    /// Number of validated CBC incumbents that strictly improved the global hub incumbent.
    pub cbc_incumbents_accepted: u64,
    /// Monotone best valid dual (lower) bound reported by CoinCBC (`|b| < 1e30` and finite).
    pub dual_bound: Option<f64>,
    /// Best verified primal objective reported by CoinCBC (or raw finite CBC `best_obj`).
    pub cbc_best_objective: Option<f64>,
    /// Number of branch-and-bound nodes explored by CoinCBC.
    pub nodes: u64,
    /// Wall-clock elapsed time since the cooperative solve started (ms).
    pub elapsed_ms: u64,
    /// Optional human-readable detail (e.g. terminal proof, skip reason, or error message).
    pub status_detail: Option<String>,
}

/// Unified cooperative telemetry stream combining `ir-solver` events and CoinCBC events.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CooperativeEvent {
    /// Standard IR solver event (`Snapshot`, `Incumbent`, `Finished`).
    Solver(IrSolverEvent),
    /// Updated CoinCBC lifecycle state and cooperation metrics.
    CbcStatus(CbcTelemetry),
    /// Batched, normalized console log lines from the CoinCBC subprocess
    /// (emitted only when `CooperativeConfig::cbc_disable_logging == false`).
    CbcLogLines(Vec<String>),
}
```

#### 2. Normalisation et tampon borné des logs CoinCBC (`generic/ir-coop/src/telemetry.rs`)

- **`normalize_cbc_log_line(raw: &str) -> String`** :
  - `WorkerEvent::LogLine(String)` (`generic/subprocesses/src/process.rs:431`) lit jusqu'à `\n` sur PTY Unix ou pipe Windows, et contient donc typiquement `\r\n` ou `\n` en fin de ligne, et potentiellement des séquences ANSI CSI (`\x1b[...<0x40..=0x7E>`) sur PTY.
  - Supprimer `\r`/`\n` finaux, remplacer tout `\r` interne isolé (s'il y a réécriture de ligne, garder le segment final non vide), et filtrer les séquences d'échappement ANSI CSI (`\x1b[...`).
- **`BoundedLogQueue`** (interne `pub(crate)`, protégé par `Mutex`, verrou feuille) :
  - Capacité maximale en attente : `MAX_PENDING_LOG_LINES = 2_048`, taille de lot de vidage : `LOG_BATCH_LIMIT = 128`.
  - `push(&mut self, line: String)` : $O(1)$ amorti ; si plein, supprime la plus ancienne ligne et incrémente `dropped_count: u64`.
  - `drain_batch(&mut self) -> Vec<String>` : extrait jusqu'à `LOG_BATCH_LIMIT` lignes (et préfixe une ligne synthétique `"[… N lignes omises]"` si `dropped_count > 0` avant de le remettre à `0`).
  - **Invariant critique** : le callback `log_callback: impl Fn(&str) + Send + 'static` passé à `SolverSubprocess::spawn_with_control` fait **uniquement** `queue.lock().push(normalize_cbc_log_line(line))` — zéro I/O, zéro blocage du thread lecteur PTY/pipe, zéro appel direct à `on_event` !

#### 3. Enrichissement de `generic/ir-coop/src/cbc_worker.rs`

1. Faire évoluer `try_accept_cbc_solution` pour retourner :
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq)]
   pub(crate) struct CbcSolutionAcceptance {
       pub(crate) verified: bool,
       pub(crate) improved_global: bool,
       pub(crate) exact_objective: Option<f64>,
   }
   ```
   afin de disposer à la fois de la garde de sûreté `verified`, de l'amélioration globale `improved_global`, et de l'objectif exact vérifié `exact_objective` (toujours fini et préféré à la valeur flottante brute de CBC).
2. Introduire un émetteur léger `CbcTelemetrySink` (`&dyn Fn(CooperativeEvent) + Sync`, appelé hors de tout verrou `CooperativeHub`) dans `run_cbc_coordinator` et émettre `CbcStatus` aux transitions clés :
   - **Début Phase A** (`HybridCooperative` avec `cbc_warm_start_wait_ms > 0`) : `phase = WaitingWarmStart`.
   - **Sortie anticipée après Phase A** (annulé, `FirstSolution` déjà terminé, ou budget temps épuisé) : `phase = Skipped` (+ `status_detail` clair) → émet `CbcStatus` et retourne `Ok(())`.
   - **Début Phase B** : `phase = LoweringIlp` → émet `CbcStatus`.
   - **Fin Phase B** (après `lower_to_ilp_problem_with_desc`) : renseigne `ilp_cols = Some(problem_desc.variables.len())`, `ilp_rows = Some(problem_desc.constraints.len())`, `warm_start_sent`, `warm_start_objective`, `phase = Starting` → émet `CbcStatus`. (Si annulé ou temps épuisé juste après lowering → `phase = Skipped`.)
   - **Phase C (après `SolverSubprocess::spawn_with_control`)** :
     - Brancher le `log_callback` sur `BoundedLogQueue` (uniquement si `!config.cbc_disable_logging`, sinon no-op zéro coût).
     - Passer `phase = Running` → émet `CbcStatus`.
     - À chaque itération de la boucle `event_rx.recv_timeout(POLL_INTERVAL)` (50 ms) :
       - Vider `BoundedLogQueue::drain_batch()` et émettre `CooperativeEvent::CbcLogLines(batch)` si non vide.
       - Sur `CbcEvent::Progress` :
         - Mettre à jour `nodes`, `dual_bound` (filtré `b.is_finite() && b.abs() < 1e30`, monotone croissant).
         - **Filtrage strict des sentinelles sur `cbc_best_objective`** : filtrer tout `progress.best_obj` avec `v.is_finite() && v.abs() < 1e30`, et préférer `acc.exact_objective` issu de `try_accept_cbc_solution` dès qu'un incumbent frais est vérifié (`cbc_best_objective = Some(prev.min(obj))`).
         - Sur `progress.incumbent_is_fresh` : noter `let prev_cbc_known = sync.last_cbc_known_obj;` avant `try_accept_cbc_solution` ; incrémenter `cbc_incumbents_received` uniquement si `acc.verified` et (`acc.improved_global` ou `acc.exact_objective` améliore strictement `prev_cbc_known` — évitant de compter un écho du warm-start heuristique !), et `cbc_incumbents_accepted` si `acc.improved_global`.
         - Mettre à jour `live_injections_sent`, `elapsed_ms`, et émettre `CbcStatus` (bridé à ~10 Hz ou immédiatement sur événement marquant : nouvel incumbent ou nouvelle injection).
     - **Drain propre des logs PTY/pipe en fin de résolution rapide (`CbcEvent::Result`)** :
       - Parce que `Worker::spawn` lit `stdout`/`stderr` sur un thread séparé et que `Process::drop` tue le processus enfant sans joindre les threads lecteurs, lorsque `!config.cbc_disable_logging` et qu'un `CbcEvent::Result` vient d'arriver :
         1. `drop(event_rx);` (toujours avant `drop(subprocess)` : invariant anti-deadlock préservé).
         2. Avant `drop(subprocess)`, exécuter une **fenêtre courte et bornée de vidage calme** : sonder `BoundedLogQueue` toutes les `5 ms` en émettant les lots reçus jusqu'à observer `~25 ms` de silence consécutif, plafonné à `100 ms` maximum (`QUIET_DRAIN_POLL = 5 ms`, `QUIET_DRAIN_IDLE = 25 ms`, `QUIET_DRAIN_MAX = 100 ms`).
         3. `drop(subprocess);`
         4. Exécuter un ultime vidage borné de `BoundedLogQueue` (plafonné à `MAX_PENDING_LOG_LINES / LOG_BATCH_LIMIT + 1` itérations afin qu'aucune boucle infinie ne soit possible).
   - **Phase D (`apply_final_cbc_result`)** :
     - **Zéro double-comptage d'incumbent tout en préservant la garde de sûreté `ExactProof::Optimal`** :
       - Capturer `let prev_cbc_known = sync.last_cbc_known_obj;` **avant** d'appeler `try_accept_cbc_solution` sur `result.solution` (appelé inconditionnellement pour vérifier `final_solution_verified` avant tout `hub.report_exact_proof(ExactProof::Optimal)`).
       - N'incrémenter `cbc_incumbents_received` en Phase D **que si** `acc.verified` **et** que la solution finale est réellement nouvelle (`acc.improved_global` ou `acc.exact_objective.is_some_and(|o| prev_cbc_known.is_none_or(|p| o < p - OBJECTIVE_IMPROVEMENT_EPS))`) — évitant ainsi de recompter un incumbent déjà comptabilisé en Phase C ou un écho de warm-start heuristique !
       - Incrémenter `cbc_incumbents_accepted` uniquement si `acc.improved_global`.
       - Mettre à jour `cbc_best_objective` avec `acc.exact_objective` ou `result.obj_value` filtré strictement par `v.is_finite() && v.abs() < 1e30`.
     - Mettre à jour `nodes`, `dual_bound` (filtré `b.is_finite() && b.abs() < 1e30`), `elapsed_ms`.
     - Poser `phase = CbcPhase::Done` (pour `Optimal`, `Infeasible`, `Stopped`, ou arrêt attendu) ou `phase = CbcPhase::Failed` (avec `status_detail = Some(reason)` en cas d'erreur/déconnexion inattendue) et émettre le `CbcStatus` final **avant** le retour de `run_cbc_coordinator`.
     - En cas d'erreur `IlpLoweringError` ou `WorkerSpawnError` : émettre `CbcStatus { phase: Failed, status_detail: Some(...) }` avant de propager l'erreur !
   - **Note sur `HeuristicOnly` ou `root_infeasible`** :
     - En `HeuristicOnly`, `run_cbc` est `false` : aucun événement `CbcStatus` ni `CbcLogLines` n'est émis.
     - En `HybridCooperative` si `propagate_root` prouve `root_infeasible` immédiatement avant de lancer `run_external`, le `Dialog` reçoit `Finished(Infeasible)` et peut basculer l'état CBC local de `WaitingWarmStart` vers `Skipped` si aucun `CbcStatus` terminal n'a été reçu.

#### 4. API & hiérarchie de verrous dans `generic/ir-coop/src/lib.rs` et `colloscopes/constraints-colloscopes/src/{ir_solve.rs, lib.rs}`

1. Dans `generic/ir-coop/src/lib.rs` :
   - Ajouter `solve_ir_cooperative_with_telemetry<B, E, C, O, F>(model, plan, engine, config, cancel, mut on_event: F)` où `F: FnMut(CooperativeEvent) + Send`.
   - **Chemin rapide `!slots.run_cbc` (`HeuristicOnly`)** : déléguer directement à `HeuristicSolver::solve_portfolio_with_events(..., |ev| on_event(CooperativeEvent::Solver(ev)))` **sans allouer ni acquérir de `Mutex`** autour de `on_event` (zéro surcoût en mode heuristique seul).
   - **Chemin coopératif (`slots.run_cbc == true`)** : envelopper `on_event` dans `let emit_lock = Mutex::new(on_event);` et utiliser `if let Ok(mut cb) = emit_lock.lock() { cb(ev); }` (aligné sur `SharedEliteHub::emitter`, sans jamais ré-entrer dans un `Mutex` empoisonné après panique du callback) dans les deux closures empruntant `&emit_lock` :
     - `|ev: IrSolverEvent| { if let Ok(mut cb) = emit_lock.lock() { cb(CooperativeEvent::Solver(ev)); } }`
     - `|ev: CooperativeEvent| { if let Ok(mut cb) = emit_lock.lock() { cb(ev); } }`
   - **Preuve d'absence de deadlock (ordre strict de verrous)** :
     1. `SharedEliteHub::emitter` → `SharedEliteHub::state` (toujours relâché avant callback).
     2. `SharedEliteHub::emitter` → `emit_lock` (feuille : `on_event` ne rappelle jamais `hub`).
     3. `run_cbc_coordinator` → `emit_lock` (sans jamais détenir `hub.emitter` ni `hub.state`).
     4. `SolverSubprocess` log thread → `BoundedLogQueue` mutex (feuille strictement isolée).
     5. `run_cbc_coordinator` rejoint le scope **avant** `hub.finalize()`, garantissant que `CooperativeEvent::Solver(IrSolverEvent::Finished(_))` est toujours l'ultime événement émis !
   - Conserver `solve_ir_cooperative_with_events` strictement rétrocompatible (simple délégation filtrant `CooperativeEvent::Solver(ev)`).
2. Dans `colloscopes/constraints-colloscopes/src/ir_solve.rs` et `src/lib.rs` :
   - Ajouter `solve_configured_ir_cooperative_with_telemetry` (sous `#[cfg(not(target_arch = "wasm32"))]`).
   - Réexporter `CbcPhase`, `CbcTelemetry`, `CooperativeEvent`, et `solve_configured_ir_cooperative_with_telemetry` dans `colloscopes/constraints-colloscopes/src/lib.rs`.

#### 5. Tests & vérification (Étape 6.2)

- `generic/ir-coop/src/telemetry.rs` : tests unitaires de `normalize_cbc_log_line` (`\r\n`, `\r`, ANSI CSI, UTF-8), `BoundedLogQueue` (FIFO, débordement borné + compteur de lignes omises, vidage par lots), et round-trip `serde` de `CbcPhase`/`CbcTelemetry`/`CooperativeEvent`.
- `generic/ir-coop/src/cbc_worker.rs` : tests unitaires vérifiant `CbcSolutionAcceptance` (`received` vs `accepted`), transition `WaitingWarmStart -> Skipped` sur `FirstSolution`, et transition `Failed` sur `IlpStatus::Error` sans arrêt demandé.
- `generic/ir-coop/tests/subprocess_coop.rs` : ajouter un 5e test réel sous-processus (`cooperative_telemetry_and_cbc_console_logs`) exécutant `solve_ir_cooperative_with_telemetry` avec `cbc_disable_logging: false` et vérifiant :
  - séquence de phases cohérente (`WaitingWarmStart` → `LoweringIlp` → `Starting` → `Running` → `Done`),
  - `ilp_cols.is_some()` & `ilp_rows.is_some()`,
  - `warm_start_sent == true` ou `cbc_incumbents_received >= 1`,
  - réception effective de lignes de logs CoinCBC non vides (`CbcLogLines`),
  - `CooperativeEvent::Solver(IrSolverEvent::Finished(_))` strictement en dernier,
  - et vérification qu'avec `cbc_disable_logging: true` (défaut), `0` événement `CbcLogLines` n'est émis.
- Commandes : `cargo test -p collomatique-ir-coop --all-features` et `cargo test --workspace`.

---

### Étape 6.3 — Décomposition par `ConfiguredObjectiveTag`, `CandidateStore` (prêt Plan 8) & `ColloscopeMinimap` compacte

**Objectif** : construire les briques de données métier et l'extension de `ColloscopeMinimap` nécessaires au tableau de bord — toutes 100 % testables sans serveur d'affichage GTK (headless) — et activer les logs CoinCBC dans `IrSolveOptions::to_cooperative_config`.

#### 1. Décomposition du score par famille (`colloscopes/gtk4/src/editor/ir_solver/score_breakdown.rs`)

- Exploiter `CompiledEvaluator::eval_objective_by_tag(&base_values, &mut scratch)` (`generic/model-ir/src/eval.rs:365`), qui renvoie `Result<HashMap<ConfiguredObjectiveTag, f64>, EvalError>` en ~2 ms et garantit que **chaque tag présent dans les objectifs du modèle figure dans la map** (même si sa contribution vaut `0.0`).
- Définir les libellés français canoniques et l'ordre fixe pour les 10 variantes de `ConfiguredObjectiveTag` (`colloscopes/constraints-colloscopes/src/config.rs:61`, `ir_builder.rs:56`) :

| Variante `ConfiguredObjectiveTag` | Libellé français affiché | Ordre |
|---|---|---|
| `L1Anchor` | `"Proximité du colloscope actuel"` | 0 |
| `CrossPeriod` | `"Continuité inter-périodes"` | 1 |
| `Inner(ObjectiveTag::Incompat)` | `"Incompatibilités souples"` | 2 |
| `Inner(ObjectiveTag::Limits)` | `"Limites d'interrogations"` | 3 |
| `Inner(ObjectiveTag::SubjectPairing)` | `"Appariements de matières"` | 4 |
| `Inner(ObjectiveTag::SlotPairing)` | `"Appariements de créneaux"` | 5 |
| `Inner(ObjectiveTag::AvoidTwiceInARow)` | `"Deux colles consécutives"` | 6 |
| `Inner(ObjectiveTag::TeacherRotation)` | `"Rotation des colleurs"` | 7 |
| `Inner(ObjectiveTag::SlotRotation)` | `"Rotation des créneaux"` | 8 |
| `Inner(ObjectiveTag::InterrogationCost)` | `"Coût des créneaux"` | 9 |

- Structures publiques du module :
  ```rust
  #[derive(Debug, Clone, PartialEq)]
  pub struct ScoreBreakdownItem {
      pub tag: ConfiguredObjectiveTag,
      pub label: &'static str,
      pub score: f64,
      /// Relative share of positive penalties in `[0.0, 1.0]` (0.0 if sum <= 1e-9).
      pub share: f64,
  }

  #[derive(Debug, Clone, Default, PartialEq)]
  pub struct ScoreBreakdown {
      pub total: f64,
      pub items: Vec<ScoreBreakdownItem>,
  }
  ```
- Constructeur pur `ScoreBreakdown::from_tag_map(by_tag: &HashMap<ConfiguredObjectiveTag, f64>, total: f64) -> Self` :
  - Ne retient que les tags présents dans `by_tag` (les familles absentes du modèle ne polluent pas l'affichage), dans l'ordre fixe ci-dessus pour éviter tout saut visuel en direct.
  - Nettoie `-0.0` → `0.0` et valeurs non finies.
  - Calcule `share` sur la somme des contributions positives (`item.score.max(0.0) / positive_sum`), sans `NaN`.
- Fonction utilitaire `compute_score_breakdown(evaluator: &CompiledEvaluator<Var, ConfiguredConstraintDesc, ConfiguredObjectiveTag>, base_values: &[i64], total_objective: f64, scratch: &mut EvalScratch) -> ScoreBreakdown` appelée dans `run_worker` sur chaque nouvel `IrSolverEvent::Incumbent` (hors thread UI, hors boucle chaude du solveur).

#### 2. État des solutions candidates prêt pour le Plan 8 (`colloscopes/gtk4/src/editor/ir_solver/candidates.rs`)

- Structurer les solutions affichables/importables autour d'une liste + index sélectionné afin que le Plan 8 (archive Pareto passive) n'ait qu'à peupler plusieurs entrées et ajouter un sélecteur de profil, sans toucher à l'architecture du `Dialog` :
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum CandidateOrigin {
      HeuristicWorker(usize),
      CoinCbc,
      Unknown,
  }

  impl From<IncumbentSource> for CandidateOrigin { /* mapping 1-à-1 */ }

  impl CandidateOrigin {
      pub fn short_label(self) -> String {
          match self {
              Self::HeuristicWorker(id) => format!("Heuristique {}", id + 1),
              Self::CoinCbc => "CoinCBC".to_string(),
              Self::Unknown => "Solveur".to_string(),
          }
      }
  }

  #[derive(Debug, Clone)]
  pub struct CandidateSolution {
      pub id: u64,
      pub label: String,
      pub solution: IncumbentSolution,
      pub colloscope: Colloscope,
      pub breakdown: ScoreBreakdown,
      pub found_at_ms: u64,
      pub origin: CandidateOrigin,
  }

  #[derive(Debug, Clone, Default)]
  pub struct CandidateStore {
      candidates: Vec<CandidateSolution>,
      selected_index: usize,
      next_id: u64,
  }
  ```
- Méthodes : `clear()`, `upsert_global_best(...)` (Plan 6 : maintient l'entrée `0` intitulée `"Meilleure solution"` et garde `selected_index = 0`), `selected() -> Option<&CandidateSolution>`, `selected_index() -> usize`, `select(index: usize) -> bool`, `as_slice() -> &[CandidateSolution]`, `is_empty()`, `len()`.

#### 3. Mode compact de `ColloscopeMinimap` (`colloscopes/gtk4/src/editor/ir_solver/minimap.rs`)

- Actuellement `ColloscopeMinimap::measure` (`minimap.rs:955-961`) impose une taille minimale de `280×160 px` et `draw_snapshot` (`minimap.rs:1062, 1085`) réutilise en dur les constantes globales `MINIMAP_PADDING = 6.0`, `MINIMAP_BAND_W = 6.0`, `MINIMAP_TOP_ACCENT_H = 3.0`, ce qui rendrait les mini-cartes du bandeau illisibles ou décalées.
- Introduire `MinimapDensity { Standard, Compact }` (avec `density: Cell<MinimapDensity>` dans `imp::ColloscopeMinimap`) et une structure `MinimapMetrics` (ou champs dédiés stockés directement dans `MinimapGeometry` : `padding: f32`, `band_w: f32`, `top_accent_h: f32`) :
  - `ColloscopeMinimap::new()` → `Standard` (`measure`: `H(260, 520)`, `V(160, 260)`, tooltips actifs, `padding = 6.0`, `band_w = 6.0`, `band_gap = 4.0`, `top_accent_h = 3.0`, `subject_gap = 3.0`, `period_gap = 4.0`).
  - `ColloscopeMinimap::new_compact()` → `Compact` (`measure`: `H(110, 170)`, `V(52, 72)`, `set_has_tooltip(false)`, `padding = 2.0`, `band_w = 3.0`, `band_gap = 2.0`, `top_accent_h = 2.0`, `subject_gap = 1.5`, `period_gap = 2.0`).
- Ajouter `MinimapGeometry::compute_with_density(width, height, layout, density)` (en conservant `MinimapGeometry::compute` comme alias sur `Standard` pour 100 % de compatibilité avec les tests existants).
- Mettre à jour **`draw_snapshot`** ET **`handle_query_tooltip` / `hit_test_with_density`** pour lire `self.imp().density.get()` et consommer systématiquement `geom.padding`, `geom.band_w` et `geom.top_accent_h` (zéro constante `Standard` codée en dur dans `draw_snapshot`).

#### 4. Activation des logs CoinCBC côté GTK4 (`colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`)

- Dans `IrSolveOptions::to_cooperative_config` (`config_extension.rs:101-110`), poser explicitement `cbc_disable_logging: false` afin que le tableau de bord GTK4 reçoive le flux console CoinCBC en direct (tandis que `CooperativeConfig::default()` conserve `cbc_disable_logging: true` pour les appels bibliothèque et tests silencieux).

#### 5. Tests & vérification (Étape 6.3)

- `score_breakdown.rs` :
  - Test unitaire sur toutes les 10 variantes de `ConfiguredObjectiveTag` (ordre fixe, libellés non vides, calcul `share`, nettoyage `-0.0` / `NaN`, cas map vide).
  - Test d'intégration léger sur `examples/hogwarts.collomatique` : construire `ConfiguredIrModel`, évaluer une solution avec `CompiledEvaluator::eval_objective_by_tag`, vérifier que la somme des items de `ScoreBreakdown` correspond à `eval_objective` à `1e-6` près !
- `candidates.rs` : tests de `CandidateStore` (`upsert_global_best`, mise à jour sur place, sélection bornée, `clear`, `CandidateOrigin::short_label`).
- `minimap.rs` : tests headless de `MinimapGeometry::compute_with_density(..., MinimapDensity::Compact)` sur petites tailles (`120×56 px`, `150×68 px`) vérifiant que les cellules ont toutes une largeur/hauteur strictement positive et que la grille occupe bien la surface disponible.
- `config_extension.rs` : vérifier `to_cooperative_config` pose `cbc_disable_logging == false` tout en validant tous les modes.
- Commande : `cargo test --workspace`.

---

### Étape 6.4 — Widget vectoriel `ConvergenceChart` (`colloscopes/gtk4/src/editor/ir_solver/convergence_chart.rs`)

**Objectif** : créer un widget vectoriel léger, fluide et thémé (clair/sombre via `adw::StyleManager`), sans aucune nouvelle dépendance Cargo, montrant l'évolution temporelle du meilleur score primal et de la borne duale CoinCBC depuis `t = 0`, avec bascule **Échelle globale** / **Échelle locale**.

#### 1. Couche mathématique pure (100 % testable headless)

1. **Modes d'échelle et points temporels** :
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
   pub enum ScaleMode {
       /// Y axis auto-scaled across all points since `t = 0`.
       #[default]
       Global,
       /// Y axis auto-scaled to the active recent improvement window so late fine-grained
       /// improvements are not crushed by the initial high-score spike.
       Local,
   }

   #[derive(Debug, Clone, Copy, PartialEq)]
   pub struct TimePoint {
       pub t_ms: u64,
       pub value: f64,
   }
   ```

2. **`ConvergenceSeries` (mémoire strictement bornée)** :
   - Constantes :
     - `MAX_POINTS_PER_SERIES: usize = 2_048`
     - `RECENT_TAIL_PRESERVE: usize = 256`
     - `DUAL_BOUND_SENTINEL_LIMIT: f64 = 1e30`
   - Champs :
     - `primal: Vec<TimePoint>` (monotone non croissant, valeurs finies)
     - `dual: Vec<TimePoint>` (monotone non décroissant, filtré `is_finite() && abs() < 1e30`)
     - `elapsed_ms: u64` (`t_now`, toujours `>= max(t_ms)` des points)
     - `first_solution_ms: Option<u64>`
     - `proven_optimal: bool`
   - Méthodes :
     - `clear(&mut self)`
     - `set_elapsed_ms(&mut self, t_ms: u64)` (`self.elapsed_ms = self.elapsed_ms.max(t_ms)`)
     - `push_primal(&mut self, t_ms: u64, score: f64)` :
       - Ignore `!score.is_finite()`.
       - Enregistre `first_solution_ms.get_or_insert(t_ms)`.
       - Enforce `t_ms = t_ms.max(last.t_ms)`. Si même `t_ms`, remplace `last.value = last.value.min(score)`. Si amélioration négligeable (`score >= last.value - 1e-9`), ignore.
       - Si `primal.len() > MAX_POINTS_PER_SERIES`, compacte le tronçon médian `1..(len - RECENT_TAIL_PRESERVE)` par paires (en conservant le min de chaque paire et son timestamp), préservant **exactement** le point `0` (`t_1st`, score initial) et les `256` derniers points !
     - `push_dual(&mut self, t_ms: u64, bound: f64)` :
       - Filtre `!bound.is_finite() || bound.abs() >= DUAL_BOUND_SENTINEL_LIMIT`.
       - Monotone non décroissant ; si même `t_ms`, remplace `last.value = last.value.max(bound)`.
       - Même décimation bornée (en conservant le max de chaque paire dans le tronçon médian, plus index `0` et `256` derniers points).
     - `mark_optimal(&mut self, t_ms: u64)` : pose `proven_optimal = true` et aligne `dual` sur le dernier `primal` à `t_ms` si présent.
     - `value_at(points: &[TimePoint], t_ms: u64) -> Option<f64>` : évaluation en escalier $O(\log N)$ par `partition_point(|p| p.t_ms <= t_ms)`.

3. **Calcul des bornes d'axes & graduations (`ChartViewport`, `compute_viewport`)** :
   - **Axe X (temps)** : toujours `[0.0, x_max_ms]` où `x_max_ms = self.elapsed_ms.max(1_000)` (en ms), afin que `t = 0` et l'intervalle vide `[0, t_1st]` soient **toujours** visibles !
   - **Axe Y (score)** :
     - **`ScaleMode::Global`** : prend `min` et `max` sur **tous** les points de `primal` et `dual`.
     - **`ScaleMode::Local`** :
       - Définit la fenêtre temporelle récente : si `first_t = earliest(primal[0], dual[0])`, `t_window_start = first_t + (elapsed_ms.saturating_sub(first_t)) / 2` (seconde moitié de la plage active depuis la 1re donnée ; si `primal.len() <= 2` et aucun pic initial, se comporte comme `Global`).
       - Collecte les valeurs actives sur `[t_window_start, elapsed_ms]` :
         - la valeur en escalier `primal(t_window_start)` (si définie) + tous les points `primal` avec `t_ms >= t_window_start` + toujours le dernier `primal` ;
         - la valeur en escalier `dual(t_window_start)` (si définie) + tous les points `dual` avec `t_ms >= t_window_start` + toujours le dernier `dual`.
       - Ainsi, un pic initial de `35 000` suivi d'une descente fine `4 000 → 3 850 → 3 790` avec borne duale `3 500 → 3 620` cadre automatiquement l'axe Y sur `[3 500 .. 4 000]` au lieu de `[3 500 .. 35 000]`, tout en conservant `t = 0..t_now` en abscisse et en découpant proprement le pic initial en haut du cadre (`cr.clip()`) !
     - **Marge verticale et garde anti-dégénérescence** :
       - Si `y_max - y_min < 1e-6` (courbe plate / 1 seul point) : `pad = (y_min.abs() * 0.08).max(1.0)`, `y_lo = y_min - pad`, `y_hi = y_max + pad`.
       - Sinon : `pad = (y_max - y_min) * 0.08`, `y_lo = y_min - pad` (clampé à `0.0` si `y_min >= 0.0` et `y_lo < 0.0` pour ne pas afficher de négatifs inutiles sur des pénalités positives !), `y_hi = y_max + pad`.
   - **Graduations propres (`compute_nice_ticks`, `compute_time_ticks`)** :
     - `compute_nice_ticks(lo, hi, target_count: usize) -> Vec<f64>` : pas dans `{1, 2, 5} × 10^k`, renvoie 3 à 6 graduations lisibles.
     - `compute_time_ticks(max_ms: u64, target_count: usize) -> Vec<u64>` : pas dans `{500 ms, 1 s, 2 s, 5 s, 10 s, 15 s, 30 s, 1 min, 2 min, 5 min, 10 min, 30 min, 1 h}` avec formatage court français (`0 s`, `0,5 s`, `5 s`, `1 min 30`).
   - **Formatage infobulle (`format_chart_tooltip`)** :
     - Convertit un pixel `x` dans le rectangle de tracé en `t_hover_ms`, évalue `primal(t_hover_ms)` et `dual(t_hover_ms)` en $O(\log N)$, et retourne un texte français clair (`"t = 4,2 s\nMeilleur score : 3 850,0\nBorne duale : 3 620,0 (écart 6,0 %)"` ou `"t = 0,1 s\nAucune solution"`).

#### 2. Widget GTK4 `ConvergenceChart` (`glib::object_subclass`, parent `gtk::Widget`)

- Même modèle éprouvé que `ColloscopeMinimap` (`minimap.rs:896-1009`) et les canvases de `colloscopes/gtk4` :
  - État interne dans `imp::ConvergenceChart` : `series: RefCell<ConvergenceSeries>`, `scale_mode: Cell<ScaleMode>`, `style_handlers: RefCell<Vec<glib::SignalHandlerId>>`.
  - Abonnement à `adw::StyleManager::default()` (`dark_notify`, `accent_color_notify`) avec déconnexion propre dans `dispose()`.
  - `measure` : `Horizontal (280, 420)`, `Vertical (170, 230)`.
  - API publique :
    - `ConvergenceChart::new() -> Self`
    - `set_scale_mode(&self, mode: ScaleMode)` (redraw immédiat)
    - `update_series(&self, update: impl FnOnce(&mut ConvergenceSeries))` ou `set_series(&self, series: ConvergenceSeries)` (redraw immédiat)
    - `clear(&self)`
  - Rendu dans `WidgetImpl::snapshot` :
    1. Fond de carte thémé (`snapshot.append_color`) + grille horizontale/verticale subtile (`append_cairo`).
    2. Étiquettes d'axes X et Y via `self.create_pango_layout` + `snapshot.append_layout` (police système nette, HiDPI natif, espaces fines insécables `\u{202f}`).
    3. Si aucune donnée (`primal.is_empty() && dual.is_empty()`) : affiche un message centré discret (`"En attente de la première solution…"` ou `"Aucune solution trouvée"`).
    4. Sinon, dans le rectangle de tracé découpé (`cr.rectangle(...); cr.clip();`) :
       - Zone d'attente `[0, t_1st]` très légèrement hachurée ou grisée + repère vertical discret à `t_1st` avec point d'entrée sur `(t_1st, primal[0])`.
       - Si `primal` et `dual` coexistent : léger remplissage translucide entre les deux courbes en escalier (visualisation intuitive du *gap* qui se referme !).
       - Courbe **borne duale CoinCBC** en escalier pointillée (couleur secondaire contrastée, ex. émeraude/vert Adwaita), prolongée horizontalement jusqu'à `t_now`.
       - Courbe **meilleur score primal** en escalier trait plein 2 px (couleur accent Adwaita), prolongée horizontalement jusqu'à `t_now`, avec point final net.
       - Si en mode `ScaleMode::Local` la courbe primale dépasse `y_hi` au début : petit indicateur fléché discret en bord supérieur (`▲ pic initial hors échelle`) signalant clairement la coupure volontaire.
       - Si `proven_optimal` : pastille verte `"Optimal"` au point de convergence.
    5. Légende discrète en haut à droite (Meilleur score / Borne duale).
    6. `connect_query_tooltip` branché sur `format_chart_tooltip`.

#### 3. Tests & vérification (Étape 6.4)

- Suite complète de tests unitaires headless dans `convergence_chart.rs` :
  - Série vide (`elapsed_ms = 0` et `elapsed_ms = 5_000`) → pas de panique, axe X `[0, 5_000]`.
  - 1 seul point primal à `t = 1_200 ms` → `first_solution_ms == Some(1_200)`, intervalle Y non dégénéré, `value_at(500) == None`, `value_at(1_200) == Some(v)`, `value_at(9_000) == Some(v)`.
  - Filtrage des sentinelles CoinCBC (`±1e50`, `NaN`, `±inf`) et monotonicité stricte (`primal` décroissant, `dual` croissant).
  - Stress test décimation : insertion de `35_000` améliorations → `primal.len() <= MAX_POINTS_PER_SERIES`, `primal[0]` exact (`t_1st` + score initial), derniers `256` points exacts, dernier score exact.
  - Comparaison `ScaleMode::Global` vs `ScaleMode::Local` sur une courbe avec pic initial (`35_000` → `4_000` → `3_850` → `3_790`, borne duale `3_500` → `3_620`) : `Global` englobe `35_000`, `Local` cadre serré autour de `[3_500 .. 4_000]`.
  - Cas `CbcOnly` avant 1re solution (uniquement `dual` présent) et cas `score <= 0.0` (valeurs nulles ou négatives).
  - Tests de `compute_nice_ticks`, `compute_time_ticks`, `format_chart_tooltip`.
- Commande : `cargo test --workspace`.

---

### Étape 6.5 — Refonte du Tableau de Bord GTK4 & Vues Détaillées (`ir_solver::Dialog`)

**Objectif** : refondre `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` autour de `adw::ViewStack` + `adw::ViewSwitcher`, supprimer définitivement le bouton `ToggleDebug` et toute logique de console escamotable, intégrer la grande minimap + décomposition par famille + `ConvergenceChart` + bandeau vivant de mini-cartes cliquables + onglets par fil heuristique + onglet CoinCBC avec console scrollable bornée.

#### 1. Console CoinCBC bornée (`colloscopes/gtk4/src/editor/ir_solver/cbc_console.rs`)

- **Couche pure testable (`ConsoleRingBuffer`)** :
  ```rust
  pub const MAX_CBC_CONSOLE_LINES: usize = 3_000;

  #[derive(Debug, Clone)]
  pub struct ConsoleRingBuffer {
      lines: VecDeque<String>,
      max_lines: usize,
      total_received: u64,
  }
  ```
  - `push_batch(&mut self, batch: impl IntoIterator<Item = String>) -> usize` (retourne le nombre de lignes ajoutées ; supprime les plus anciennes au-delà de `max_lines`).
  - `last_n_lines(&self, n: usize) -> Vec<&str>` : utilisé pour alimenter l'aperçu en direct (4 dernières lignes) de la mini-carte CoinCBC sur le tableau de bord !
  - `clear(&mut self)`, `len(&self) -> usize`, `total_received(&self) -> u64`.
- **Widget GTK4 (`CbcConsoleView`)** :
  - Encapsule un `gtk::ScrolledWindow` (`PolicyType::Automatic`, `PolicyType::Automatic`, `hexpand + vexpand`) contenant un `gtk::TextView` (`editable = false`, `monospace = true`, `cursor_visible = false`, `wrap_mode = gtk::WrapMode::None` ou `WordChar`, marges 8 px, classes CSS `card` / `monospace`).
  - **Auto-scroll intelligent** :
    - Avant d'insérer un lot de lignes dans le `gtk::TextBuffer`, teste `let at_bottom = vadj.value() + vadj.page_size() >= vadj.upper() - 24.0;`.
    - Insère tout le lot en une seule opération `buffer.insert(&mut end_iter, &joined)` (coût minimal même sur 128 lignes !).
    - Tronque les premières lignes du `gtk::TextBuffer` au-delà de `MAX_CBC_CONSOLE_LINES` (même principe éprouvé que `colloscopes/gtk4/src/widgets/debug_view.rs:96-109`).
    - Si `at_bottom`, scrolle en bas via `glib::idle_add_local_once` sur le `vadjustment` (après le recalcul de hauteur du `TextView`). Si l'utilisateur a remonté l'ascenseur pour inspecter le prétraitement, la position est strictement respectée !
  - **Rappel invariant** : **aucun bouton de bascule afficher/masquer la console** — la console est toujours visible dans l'onglet CoinCBC.

#### 2. Composants de cartes et vues moteurs (`colloscopes/gtk4/src/editor/ir_solver/worker_views.rs`)

Regrouper les helpers propres de construction et mise à jour des widgets dynamiques (pour garder `dialog.rs` concis, lisible et modulaire) :

1. **`HeuristicWorkerState`** (état pur, headless-testable, un par `worker_id ∈ 0..slot_plan.heuristic_workers`) :
   - `worker_id: usize`
   - `latest_snapshot: Option<VisualSnapshot>`
   - `is_leader: bool`
   - Helpers purs de formatage :
     - `card_status_line(&self) -> String` (ex. `"LNS · S14/30"` ou `"Constr. · S8/30"` ou `"Initialisation…"`)
     - `detail_header_line(&self) -> String` (phase, époque complète, objectif courant & meilleur local)
     - `detail_metrics(&self) -> WorkerDetailMetrics` (struct pure avec chaînes formatées : `nodes_and_rate`, `backtracks`, `propagations`, `rollbacks`, `restarts`, `solutions_found`, `lns_summary`, `max_epoch`, `constraints_ratio`).
2. **`HeuristicWorkerUi`** (widgets GTK4 créés dynamiquement au `Start` et retirés proprement au `Start` suivant) :
   - `page_name: String` (`format!("worker-{worker_id}")`)
   - **Mini-carte du bandeau** : `card_button: gtk::Button` (style `card`, clique → `DialogInput::SelectTab(page_name)`), `card_title_label`, `card_badge_label` (phase + `★` si leader), `card_status_label`, `card_minimap: ColloscopeMinimap::new_compact()`.
   - **Page détaillée du `adw::ViewStack`** : `page_root: gtk::Box`, `detail_phase_label`, `detail_epoch_label`, `detail_obj_label`, `detail_minimap: ColloscopeMinimap::new()`, et labels de la grille de stats techniques complètes.
3. **`CbcWorkerUi`** (créé dynamiquement au `Start` ssi `slot_plan.run_cbc == true`) :
   - `page_name = "cbc"`
   - **Mini-carte du bandeau** : `card_button: gtk::Button` (style `card`, clique → `DialogInput::SelectTab("cbc")`), `card_phase_label` (badge court), `card_bound_label` (borne duale courte), `card_log_preview_label` (`4` dernières lignes monospace, `ellipsize: End`, `lines: 4`).
   - **Page détaillée du `adw::ViewStack`** : `page_root: gtk::Box`, bandeau de métriques ILP & coopération (Phase + détail, Taille ILP `vars / contraintes`, Warm-start initial, Injections à chaud envoyées, Solutions CBC reçues / acceptées, Borne duale, Meilleur primal CBC, Nœuds B&B), et `console: CbcConsoleView` occupant tout l'espace vertical restant (`vexpand: true`).

#### 3. Architecture visuelle et maquette de `ir_solver::Dialog` (`colloscopes/gtk4/src/editor/ir_solver/dialog.rs`)

```
┌──────────────────────────────────────────────────────────────────────────────────┐
│ [Fermer]            Solveur coopératif                     [Arrêter] [Importer] │
│                     Optimisation en cours · 00:00:12                             │
├──────────────────────────────────────────────────────────────────────────────────┤
│      [ Tableau de bord ] [ Heuristique 1 ] [ Heuristique 2 ] [ CoinCBC ]         │
├──────────────────────────────────────────────────────────────────────────────────┤
│  ● En cours │ Score : 3 790,0 │ Borne : 3 620,0 (4,5 %) │ 1re sol : 0,2 s       │
│             │ Solutions : 142 (18 amél.)                │ Moteurs : 2 IR + CBC   │
├──────────────────────────────────────────┬───────────────────────────────────────┤
│  Meilleure solution (Source : CoinCBC)   │  Convergence   [Globale | Locale]     │
│  ┌────────────────────────────────────┐  │  ┌─────────────────────────────────┐  │
│  │                                    │  │  │ 35k ─┐                          │  │
│  │       Grande ColloscopeMinimap     │  │  │      └─┐                        │  │
│  │     (solution sélectionnée, Plan 8)│  │  │  4k    └───┐───┐___  primal     │  │
│  │                                    │  │  │  3,6k     - - - - -  borne      │  │
│  └────────────────────────────────────┘  │  └─0s─────t1──────6s──────────12s──┘  │
│  Décomposition du score :                │                                       │
│   Rotation colleurs : 1 850,0  Coût : …  │                                       │
│   Rotation créneaux : 1 420,0  Incomp: 0 │                                       │
├──────────────────────────────────────────┴───────────────────────────────────────┤
│  Activité des moteurs (cliquer pour détailler)                                   │
│  ┌───────────────────┐ ┌───────────────────┐ ┌────────────────────────────────┐  │
│  │ Heuristique 1  ★  │ │ Heuristique 2     │ │ CoinCBC · En cours   B: 3620   │  │
│  │ LNS · S14/30      │ │ LNS · S22/30      │ │ Cbc0010I After 400 nodes, ...  │  │
│  │ [mini minimap]    │ │ [mini minimap]    │ │ Cbc0010I After 500 nodes, ...  │  │
│  └───────────────────┘ └───────────────────┘ └────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────────────────────────┘
```

#### 4. Points techniques critiques dans `dialog.rs`

1. **Taille de fenêtre par défaut** : passer de `(780, 540)` à `(1020, 700)` (`set_resizable: true`) pour offrir une lecture confortable des 2 colonnes centrales + du bandeau de mini-cartes sans défilement vertical forcé.
2. **Suppression complète du code obsolète** :
   - Supprimer `ViewMode`, `show_debug`, `DialogInput::SetViewMode`, `DialogInput::ToggleDebug`, `debug_toggle` (`utilities-terminal-symbolic`), `live_toggle`, `best_toggle`, `format_debug_line_primary`, `format_debug_line_secondary`.
3. **Propriété Relm4 (`#[local_ref]`), icônes `adw::ViewStack` & reconstruction dynamique sans boucle de signaux** :
   - Stocker explicitement sur la struct `Dialog` tous les conteneurs impératifs/dynamiques — `view_stack: adw::ViewStack`, `cards_strip_box: gtk::Box`, `breakdown_grid: gtk::Grid`, `minimap: ColloscopeMinimap`, `chart: ConvergenceChart` — et les monter dans `view!` via `#[local_ref]` (permettant à `update` / `update_cmd` de muter directement les onglets, mini-cartes, grille de décomposition et graphique sans jamais nécessiter `widgets` hors `view_output!`).
   - Enregistrer **toutes** les pages de `adw::ViewStack` via `add_titled_with_icon` avec des icônes symboliques standards (et **JAMAIS** `utilities-terminal-symbolic` !) afin que `adw::ViewSwitcher` s'affiche proprement en politique `Wide` comme en `Narrow`/`Auto` :
     - `"dashboard"` : `"Tableau de bord"`, icône `"view-grid-symbolic"` ;
     - `"worker-{id}"` : `"Heuristique {id + 1}"`, icône `"system-run-symbolic"` ;
     - `"cbc"` : `"CoinCBC"`, icône `"accessories-calculator-symbolic"`.
   - Séparer strictement les deux messages d'onglet pour éliminer toute boucle synchrone d'écho de signal :
     - `DialogInput::SelectTab(String)` : déclenché par le clic sur une mini-carte du bandeau ; appelle `self.view_stack.set_visible_child_name(&name)` si différent de `self.active_tab`.
     - `DialogInput::ActiveTabChanged(String)` : déclenché par `view_stack.connect_visible_child_name_notify(...)` ; garde immédiate `if name == self.active_tab { return; }`, puis met à jour `self.active_tab` et rafraîchit immédiatement la grande minimap / les stats de l'onglet nouvellement affiché.
   - Stocker `active_tab: String` (`"dashboard"` par défaut), `leader_worker_id: usize` (défaut `0`, mis à jour dès qu'un `WorkerMsg::Incumbent` arrive avec `CandidateOrigin::HeuristicWorker(id)`), `incumbent_count: u64` (compteur global des `WorkerMsg::Incumbent` reçus — heuristique + CoinCBC — alimentant le KPI `améliorations` du tableau de bord), `worker_states: Vec<HeuristicWorkerState>`, `worker_uis: Vec<HeuristicWorkerUi>`, `cbc_telemetry: Option<CbcTelemetry>`, `cbc_console_buf: ConsoleRingBuffer`, `cbc_ui: Option<CbcWorkerUi>`.
   - Méthode `rebuild_engine_views(&mut self, sender: &ComponentSender<Self>)` appelée dans `DialogInput::Start` :
     1. Basculer **d'abord** `self.active_tab = "dashboard".to_string(); self.view_stack.set_visible_child_name("dashboard");` **avant** de retirer les anciennes pages dynamiques (évite que GTK bascule involontairement vers une page voisine en cours de suppression et émette des `notify::visible-child-name` parasites).
     2. Retirer proprement toutes les anciennes pages dynamiques du `adw::ViewStack` et toutes les anciennes cartes du `cards_strip_box`, puis créer les nouvelles (`slot_plan.heuristic_workers` + `slot_plan.run_cbc`), garantissant zéro fuite de widgets et zéro onglet fantôme entre deux résolutions de configurations différentes.
   - Optimisation de rendu par visibilité d'onglet :
     - Quand `active_tab == "dashboard"` : met à jour les compact minimaps des mini-cartes (sur chaque snapshot de worker) et la mini-preview CBC (sur chaque `CbcLogBatch`/`CbcStatus`), **sans** pousser de `set_frame` sur les grandes minimaps des onglets `worker-k` masqués.
     - Quand `active_tab == "worker-k"` : met à jour la grande minimap et les stats détaillées de `worker_uis[k]` (et lors d'un changement vers `"worker-k"`, projette immédiatement `worker_states[k].latest_snapshot` pour un affichage instantané).
     - La grande minimap de `"dashboard"` n'est rafraîchie que sur : `Ready`, nouvel `Incumbent` / changement de `candidates.selected()`, ou snapshot du worker leader tant qu'aucune solution n'est encore trouvée (`candidates.is_empty()`).
4. **Câblage de `run_worker` (`dialog.rs`)** :
   - Construire `let breakdown_evaluator = CompiledEvaluator::from_model(&ir);` + `let mut breakdown_scratch = breakdown_evaluator.new_scratch();` une fois après `build_ir`.
   - Appeler `solve_configured_ir_cooperative_with_telemetry(&params, &ir, &engine, &coop_cfg, &cancel, |ev| ...)` :
     - `CooperativeEvent::Solver(IrSolverEvent::Snapshot(snap))` : mémoriser le dernier snapshot par `worker_id` (ou synthétisé) dans `last_worker_snapshots`, puis `let _ = tx.try_send(WorkerMsg::Snapshot(Box::new(snap)));` (jamais bloquant).
     - `CooperativeEvent::Solver(IrSolverEvent::Incumbent(sol))` : décoder `Colloscope`, calculer `ScoreBreakdown` via `compute_score_breakdown`, déduire `CandidateOrigin::from(sol.source)`, envoyer en `blocking_send(WorkerMsg::Incumbent { .. })` (avec `cancel.cancel()` en cas de `Err(_)`).
     - `CooperativeEvent::Solver(IrSolverEvent::Finished(outcome))` : envoyer `blocking_send(WorkerMsg::Finished { outcome, final_snapshots })`.
     - `CooperativeEvent::CbcStatus(telemetry)` : envoyer en `blocking_send` lors des transitions de phase (`phase != last_phase`) — **en appelant `cancel.cancel()` si `blocking_send` retourne `Err(_)`** (cohérent avec `Incumbent`) — et `try_send` sur les ticks intermédiaires en phase `Running`.
     - `CooperativeEvent::CbcLogLines(lines)` : `let _ = tx.try_send(WorkerMsg::CbcLogBatch(lines));` (non bloquant ; déjà regroupé en lots ~50 ms dans `cbc_worker.rs`).
   - Augmenter `WORKER_CHANNEL_CAPACITY` de `16` à `64`.
5. **Horloge dédiée au solve (`solve_start`) & tick (`REFRESH_INTERVAL = 250 ms`)** :
   - Conserver `run_start: Option<Instant>` pour la durée totale de la fenêtre (`HeaderBar`), mais ajouter un second repère **`solve_start: Option<Instant>`** sur `Dialog` (remis à `None` dans `DialogInput::Start`, initialisé à `Some(Instant::now())` à la réception de `WorkerMsg::Ready` — c'est-à-dire au `t = 0` exact du solveur, **après** `BuildingIr` !).
   - Exposer `solve_elapsed_ms(&self) -> u64` calculé depuis `solve_start` (et `0` tant que `BuildingIr`).
   - Sur `DialogCommandOutput::Tick(run_gen)`, si `self.solve_start.is_some()`, mettre à jour `self.chart.set_elapsed_ms(self.solve_elapsed_ms())` : l'axe X du graphe reste ainsi **strictement aligné** sur l'horloge `start_clock` du solveur (`first_solution_ms`, `Incumbent.stats.elapsed_ms`, `CbcTelemetry.elapsed_ms`), sans décalage dû à la durée de `build_ir`, tout en avançant fluidement en temps réel pendant les plateaux ou avant la 1re solution !
6. **Décomposition du score dans la vue principale** :
   - Widget `gtk::Grid` (ou `gtk::FlowBox` 2 colonnes) mis à jour uniquement sur nouvel incumbent / changement de candidate sélectionnée (donc très peu fréquent), affichant pour chaque `ScoreBreakdownItem` le libellé français (gauche, `caption`) et le score formaté (droite, `caption numeric`, `dimmed` si `== 0.0`).
7. **Cas limites UX gérés proprement** :
   - `BuildingIr` et `Failed` : la barre `adw::ViewSwitcher` est masquée (`set_visible: !matches!(phase, BuildingIr | Failed(_))`) pour afficher les écrans dédiés existants sans onglets vides.
   - `CbcOnly` (`heuristic_workers == 0`) : onglets `Tableau de bord` + `CoinCBC` ; la grande minimap du tableau de bord affiche la meilleure solution dès qu'elle arrive (ou grille vide avant) ; le bandeau affiche la carte CoinCBC.
   - `HeuristicOnly` (1, 2 ou 4 threads) : pas d'onglet CoinCBC, pas de carte CoinCBC ; le KPI « Borne duale » reste masqué proprement.
   - `HybridCooperative` + `FirstSolution` résolu avant la fenêtre warm-start : la carte et l'onglet CoinCBC affichent clairement `Ignoré (solution déjà trouvée)`.
   - `HybridCooperative` + échec sous-processus CoinCBC : la carte et l'onglet CoinCBC affichent badge `Erreur` + message d'erreur tandis que les fils heuristiques continuent et peuvent importer une solution normalement.
   - Fermeture (`CloseRequest`, `ConfirmClose`, `Drop`) : annule `CancelToken`, incrémente `run_gen`, ignore tous les messages tardifs, jamais de `NewIncumbent` après `Closed`.

#### 5. Tests & vérification (Étape 6.5)

- `cbc_console.rs` : tests headless de `ConsoleRingBuffer` (capacité bornée à 3 000 lignes, `last_n_lines(4)` avec 0, 2, 10 et 5 000 lignes, `clear`, `total_received`).
- `worker_views.rs` : tests headless de `HeuristicWorkerState` (formatage Constructive vs LNS, leader badge, tous les compteurs techniques) et formatage de `CbcTelemetry` (toutes les 7 variantes de `CbcPhase`, dimensions ILP, warm-start, injections, borne duale filtrée).
- `dialog.rs` : mise à jour des tests unitaires existants (retrait de `ViewMode`/`format_debug_line_*`, ajout des tests de sélection de frame via `CandidateStore`, formatage des KPIs synthétiques, `run_worker` produisant `Ready`, `Snapshot` multi-worker, `Incumbent` avec `ScoreBreakdown` + `CandidateOrigin`, `Finished`).
- Vérification statique : `grep -rn "ToggleDebug\|utilities-terminal-symbolic" colloscopes/gtk4/src/editor/ir_solver/` renvoie 0 résultat.
- Commande : `cargo test --workspace`.

---

### Étape 6.6 — Validation bout-en-bout, tests sous-processus réel, `wasm32` & mise à jour de la feuille de route

**Objectif** : valider le système complet sur cas réels (`examples/hogwarts.collomatique`, modèles synthétiques, infaisables, optimaux prouvés), vérifier la propreté des frontières de crates et mettre à jour la feuille de route.

#### 1. Tests headless complets dans `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`

1. **`run_worker` en `HeuristicOnly` multi-threads (`threads: Some(2)`) sur `examples/hogwarts.collomatique`** :
   - Vérifie réception de `Ready`, `Snapshot` provenant des deux workers (`worker_id = 0` et `1`) avec `worker_stats.is_some()`, au moins un `Incumbent` avec `ScoreBreakdown` cohérent (`sum(items) ≈ objective`) et `origin = HeuristicWorker(_)`, zéro `CbcStatus`, zéro `CbcLogBatch`, et `Finished` en dernier.
2. **`run_worker` en `HeuristicOnly` mono-thread (`threads: Some(1)`)** :
   - Vérifie `worker_id = Some(0)` et `local_stats() == &snap.stats`.
3. **Scénario d'état complet du tableau de bord (sans boucle GTK)** :
   - Simule un flux complet `Ready -> Snapshots multi-workers -> CbcStatus(WaitingWarmStart -> LoweringIlp -> Starting -> Running) -> CbcLogBatch -> Incumbents (heuristique puis CoinCBC) -> CbcStatus(Done) -> Finished(Optimal)` à travers `CandidateStore`, `ConvergenceSeries`, `ConsoleRingBuffer`, `HeuristicWorkerState` : vérifie cohérence de tous les compteurs, `t_1st`, courbe en escalier + borne duale, `ScaleMode::Local` vs `Global`, et `ScoreBreakdown`.

#### 2. Validation sous-processus réel dans `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`

- Ajouter un test dédié `telemetry_and_cbc_logs_on_hogwarts_and_optimal_fixture` dans `ir_coop_real.rs` exerçant `solve_configured_ir_cooperative_with_telemetry` avec `cbc_disable_logging: false` sur :
  - un modèle solvable à l'optimum prouvé (vérifiant `CbcPhase::Done`, `ilp_cols`/`ilp_rows`, `CbcLogLines` non vides, `IncumbentSource`, `SolveStatus::Optimal`, `first_solution_ms.is_some()`),
  - et `examples/hogwarts.collomatique` en mode hybride (vérifiant snapshots de plusieurs `worker_id`, `CbcPhase::Running`, `warm_start_sent == true`, logs CoinCBC reçus, et arrêt propre par `time_limit_ms`).

#### 3. Vérifications globales & mise à jour documentaire

1. **Vérification `wasm32`** :
   - Vérifier que `generic/ir-solver/Cargo.toml` n'a gagné aucune dépendance.
   - Si la cible `wasm32-unknown-unknown` est installée localement : `cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features` ; sinon audit strict des blocs `#[cfg(not(target_arch = "wasm32"))]`.
2. **Vérification workspace complet** :
   - `cargo test --workspace` (y compris `collomatique-ir-solver`, `collomatique-ir-coop`, `collomatique-constraints-colloscopes`, `collomatique-gtk4 --lib`).
   - `cargo test -p collomatique-ir-coop --test subprocess_coop -- --nocapture`.
   - `cargo test -p collomatique-constraints-colloscopes --test ir_coop_real -- --nocapture`.
   - `cargo clippy --workspace --all-targets`.
3. **Vérification manuelle GTK4 (si environnement graphique disponible)** :
   - Lancer l'application sur `examples/hogwarts.collomatique` dans les 3 modes (`Hybride`, `Heuristique seul`, `CoinCBC seul`) et vérifier :
     - absence totale de tout bouton console,
     - fluidité de la grande minimap + mini-cartes cliquables du bandeau,
     - clic sur chaque mini-carte ouvrant l'onglet correspondant (`Heuristique k` / `CoinCBC`),
     - lisibilité de `ConvergenceChart` en modes clair & sombre et bascule `Échelle globale` / `Échelle locale`,
     - auto-scroll intelligent de la console CoinCBC (suit le bas par défaut, se met en pause quand on remonte),
     - importation de solution en cours de résolution et après arrêt.
4. **Mise à jour de [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md)** :
   - Marquer le Plan 6 comme `✅ Terminé` avec le résumé des réalisations et commits, et pointer vers le Plan 7 comme prochaine étape.

---

## 4. Récapitulatif des risques & garde-fous

| Risque | Garde-fou intégré dans le Plan 6 |
|---|---|
| **Gel de l'UI GTK4 par rafales de logs CoinCBC** | `BoundedLogQueue` dans `cbc_worker.rs` regroupant les lignes par lots (~50 ms, max 128 lignes/lot) + envoi `try_send` sur `WorkerMsg::CbcLogBatch` + insertion groupée unique dans `gtk::TextBuffer` plafonné à `3 000` lignes. |
| **Blocage du thread lecteur PTY/pipe de `SolverSubprocess`** | Le `log_callback` ne prend qu'un verrou feuille $O(1)$ sur `BoundedLogQueue` (drop-oldest au-delà de `2 048` lignes en attente) — jamais de canal bloquant ni d'appel direct au callback utilisateur. |
| **Deadlock / inversion de verrous dans `ir-coop`** | Hiérarchie acyclique stricte : `hub.emitter -> hub.state` (relâché avant callback), `hub.emitter -> emit_lock` (feuille), `cbc_worker -> emit_lock` (sans verrou `hub`), `log_reader -> BoundedLogQueue` (feuille isolée). |
| **Contention multi-thread dans `ir-solver`** | `emit_snapshot` reste hors boucle chaude (~15 Hz par worker, inchangé) ; zéro verrou supplémentaire sur le chemin critique de propagation/branchement/LNS. |
| **Explosion mémoire / lenteur de `ConvergenceChart` sur longs runs** | Déduplication monotone + décimation bornée à `2 048` points par série préservant exactement le point `0` (`t_1st`) et les `256` derniers points. |
| **Fuites ou onglets fantômes lors de lancements successifs** | `rebuild_engine_views` retire explicitement toutes les pages dynamiques du `adw::ViewStack` et les mini-cartes du bandeau avant reconstruction ; `ColloscopeMinimap::dispose` et `ConvergenceChart::dispose` déconnectent tous leurs handlers `adw::StyleManager`. |
| **Rupture `wasm32` ou `serde`** | Aucune nouvelle dépendance dans `generic/ir-solver` ; tous les nouveaux champs publics annotés `#[cfg_attr(feature = "serde", serde(default))]` et couverts par des tests de désérialisation legacy. |
| **Incohérence avec le Plan 8 (archive multi-critères)** | `Dialog` est déjà structuré autour de `CandidateStore` (`candidates: Vec<CandidateSolution>` + `selected_index`), découplant complètement la solution inspectée/importée du flux brut d'événements. |
