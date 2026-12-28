# Plan 4d — ILS (*Large Ruin* + Pool Élite) & Portefeuille Multi-Graines Coopératif

*Date : 28 décembre 2026 — Suite directe de [`docs/plans/plan4c_ir_solver_lns.md`](plan4c_ir_solver_lns.md) (terminé). Feuille de route parente : [`docs/plans/solver_architecture_roadmap.md`](solver_architecture_roadmap.md).*

---

## 1. Objectif & Constat post-Plan 4c

Le Plan 4c a démontré l'efficacité du LNS local sur `IrModel` (`-1 460` pts sur Hogwarts en 3 s), mais l'usage réel met en évidence deux limites de l'enchaînement *anytime* actuel :

1. **Échappement constructif trop impatient (`LNS_STAGNANT_ESCAPE_THRESHOLD = 24`)** : après 24 itérations LNS sans nouveau record global, le solveur jette 100 % de la grille et relance une recherche constructive complète depuis l'époque 0. Sur une instance serrée où la construction prend 1–3 s, on perd du temps à re-prouver la faisabilité pour souvent atterrir dans un bassin initialement moins bon que `best_solution`.
2. **Exécution mono-graine** : une seule graine subit à la fois la variance du temps à la 1re solution sur les instances difficiles et le dilemme exploration/exploitation (polir le meilleur vs explorer un autre bassin).

### Architecture cible (2 piliers complémentaires)

1. **Pilier A — ILS (*Iterated Local Search*) avec Pool Élite + *Large Ruin*** *(100 % pur Rust, mono-thread, WASM-safe)* :
   - Conserver un **pool élite** des $K = 5$ meilleures solutions suffisamment distinctes (distance de Hamming minimale pour préserver la diversité).
   - Remplacer le restart brutal à 24 itérations par une **hiérarchie progressive à 3 niveaux** :
     1. **LNS local** (`EpochWindow`, `HotspotCluster`, `DistantEpochPair`) autour de `working_values` ;
     2. ***Large Ruin* depuis le pool élite** (après ~20 itérations sans progrès local) : repartir du meilleur (60 %) ou d'un autre membre du pool élite (40 %), détruire **25–35 % des époques** (grosse fenêtre chaude ou 2–3 blocs chauds disjoints) et réparer avec un budget élargi (`4×`) et du bruit modéré — sans jamais reconstruire 100 % depuis l'époque 0 ;
     3. **Échappement constructif complet** seulement après **4 *Large Ruin* consécutifs sans progrès global** (~80–100 itérations LNS) pour garder une porte de sortie si la structure globale est verrouillée.
2. **Pilier B — Portefeuille Multi-Graines Coopératif** *(natif multi-cœur via `std::thread::scope`, zéro nouvelle dépendance, `wasm32` intact)* :
   - Compiler `CompiledProblem`, `ObjectiveIndex` et `CompiledEvaluator` **une seule fois** et les partager en lecture seule entre $W$ workers (défaut `Auto = available_parallelism().clamp(1, 4)`).
   - Chaque worker explore avec sa propre graine et un léger profil de diversité (bruit / agressivité LNS).
   - **En mode 1re solution (`stop_on_first_solution: true`)** : le premier worker qui trouve une solution annule immédiatement les autres via le `CancelToken` partagé (lisse radicalement la variance sur les cas durs).
   - **En mode *anytime*** : un petit `SharedEliteHub` (`Arc<Mutex<...>>`) publie un unique flux d'`IrSolverEvent::Incumbent` strictement décroissant et permet aux workers en stagnation d'importer la meilleure solution d'un pair lors d'un *Large Ruin* (*Cooperative Portfolio LNS*).
   - **Miniature GTK4** : suit les snapshots du **worker leader** (celui ayant trouvé le dernier record, ou le worker 0 avant la 1re solution), avec stats agrégées et indication discrète du nombre de threads.

### Invariants de périmètre
- **100 % générique dans `generic/ir-solver`**, zéro nouvelle dépendance (`Cargo.toml` inchangé), **`wasm32` 100 % préservé** (le module `portfolio.rs` est compilé sous `#[cfg(not(target_arch = "wasm32"))]`).
- **Zéro surcoût en mono-thread (`workers == 1`)** : chemin direct `SearchEngine` strictement conservé ; rétrocompatibilité `serde` préservée.
- **Sûreté absolue des statuts terminaux** : `Infeasible` / `Exhausted` ne sont jamais émis après une recherche incomplète ou LNS ; en mode multi-workers, un statut `Infeasible` / `Exhausted` n'est propagé que si un worker l'a prouvé de manière exacte (`!search_incomplete`).
- **Conformité `AGENTS.md`** : aucune nouvelle modale GTK4, aucune nouvelle opération `collomatique-ops` (seule une option discrète « Threads » s'ajoute à `ConfigExtension` et un compteur discret à la ligne debug de `ir_solver::Dialog`).

---

## 2. Découpage en 4 étapes atomiques

| Étape | Fichiers principaux | Contenu |
|---|---|---|
| **4d.1** | `generic/ir-solver/src/{lns.rs, search.rs}` | `ElitePool` ($K = 5$, filtre Hamming, zéro alloc en boucle chaude), opérateur `LargeRuin` (25–35 % des époques, budget `4×`), hiérarchie d'échappement à 3 niveaux (LNS local → *Large Ruin* → restart constructif rare), tests unitaires dédiés |
| **4d.2** | `generic/ir-solver/src/{portfolio.rs, search.rs, types.rs, lib.rs}` | `SharedEliteHub` + portefeuille coopératif `solve_portfolio_with_events` (`#[cfg(not(target_arch = "wasm32"))]`, `std::thread::scope`, partage en lecture seule de `CompiledProblem`/`ObjectiveIndex`/`CompiledEvaluator`), suivi du worker leader pour les snapshots, tests de sûreté/annulation/coopération |
| **4d.3** | `colloscopes/constraints-colloscopes/src/ir_solve.rs`, `colloscopes/gtk4/src/editor/ir_solver/{config_extension.rs, dialog.rs}` | Façade `solve_configured_ir_portfolio_with_events`, sélecteur discret « Threads » (`Auto` / `1` / `2` / `4`) dans `ConfigExtension`, câblage dans `ir_solver::Dialog` + affichage discret du nombre de threads dans la ligne debug |
| **4d.4** | `generic/ir-solver/src/tests.rs`, `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` | Benchmarks comparatifs `1st / 1s / 3s` (LNS 4c mono-thread vs ILS 4d mono-thread vs Portefeuille 4 threads) sur modèles synthétiques + Hogwarts (fixé & libre) + `synthetic_48s` + `tight_coupled_synthetic_33s`, validation complète du workspace |

---

## 3. Détail succinct des étapes

### Étape 4d.1 — `ElitePool` + *Large Ruin* + échappement progressif (mono-thread / WASM)

1. **`ElitePool` dans `lns.rs`** :
   - Capacité fixe `ELITE_POOL_CAPACITY = 5` (entrées `{ values: Vec<i64>, objective: f64 }`, triées par objectif croissant ; tampons réutilisés par `copy_from_slice` une fois le pool rempli).
   - Distance de diversité : `min_hamming = (total_free_vars / 30).clamp(2, 64)` sur les variables `!root_fixed_mask[i]`.
   - Insertion `try_insert(values, objective, root_fixed_mask)` :
     - Si un membre existant `m` est à distance `< min_hamming` : remplacer `m` uniquement si `objective < m.objective - eps`, puis maintenir le tri (évite de saturer le pool avec des quasi-clones).
     - Sinon, si `len < 5` : ajouter ; sinon si `objective < worst.objective - eps` : remplacer le pire.
   - Sélection `pick_for_large_ruin(rng)` : 60 % `elite[0]` (meilleur global), 40 % tirage pondéré par rang décroissant parmi `elite[1..len]`.
2. **Opérateur `destroy_large_ruin` dans `lns.rs`** :
   - Cible **25–35 %** des `free_epochs` (clamped entre `max(3, window_len + 1)` et `max(4, free_epochs.len() / 2)` ; repli sous-ensemble ~35 % des variables en mono-époque).
   - Alterne deux motifs complémentaires :
     - **Grande fenêtre chaude contiguë** (50 %) : détruit un gros bloc d'époques centré sur les points chauds ;
     - **2–3 blocs chauds disjoints** (50 %, quand `free_epochs.len() >= 6`) : détruit plusieurs zones espacées simultanément pour autoriser des échanges structurels globaux.
   - Réparé par le même `run_single_lns_repair` avec un budget temporairement élargi (`4 * lns_repair_backtrack_budget`, bruit plus marqué `0.25`, `MAX_SOLUTIONS_PER_REPAIR = 2`) et une politique d'acceptation dédiée au saut de bassin : toute solution faisable distincte dans une tolérance raisonnable (ou simplement la meilleure solution distincte trouvée) devient le nouveau `working_values` pour lancer une descente LNS fraîche.
3. **Hiérarchie à 3 niveaux dans `run_lns_round_with`** :
   - `LNS_LARGE_RUIN_STAGNANT_ITERS = 20` (stagnation de `working_objective` avant un *Large Ruin* depuis `ElitePool`).
   - `LNS_LARGE_RUINS_BEFORE_ESCAPE = 4` (*Large Ruin* consécutifs sans battre `best_solution` avant un `global_restart` constructif complet).
   - Conservation stricte de `LNS_MAX_ITERS_PER_BOUNDED_ROUND = 64` lorsque `config.max_restarts.is_some()` afin de ne jamais casser la terminaison des tests bornés par `max_restarts`.

### Étape 4d.2 — Portefeuille multi-graines coopératif (`generic/ir-solver/src/portfolio.rs`)

1. **Configuration (`types.rs`)** :
   - Option `PortfolioConfig` (ou champ `#[cfg_attr(feature = "serde", serde(default))] pub threads: Option<usize>` : `None` = auto `1..=4`, `Some(1)` = mono-thread exact).
   - Dérivation déterministe des graines des workers : `seed_w = base_seed ^ (w as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)`.
   - Légère diversification par worker `w` :
     - `w == 0` : profil de référence ;
     - `w % 4 == 1` : `initial_noise` un peu plus élevé (`+0.03`) pour diversifier la construction ;
     - `w % 4 == 2` : `lns_repair_backtrack_budget` élargi (`×1.5`) pour des réparations plus profondes ;
     - `w % 4 == 3` : `epoch_backtrack_budget` plus serré (`×0.75`) pour des redémarrages plus nerveux.
2. **Partage zéro-copie & `SharedEliteHub`** :
   - `CompiledProblem`, `ObjectiveIndex`, `CompiledEvaluator` sont construits **une seule fois** dans `solve_portfolio_with_events` puis empruntés par tous les threads via `std::thread::scope` (aucune duplication de l'IR ni des CSR).
   - `SharedEliteHub` (`Mutex<HubState>`) maintient :
     - `best_objective: Option<f64>`, `best_values: Option<Vec<i64>>`, `best_revision: u64`, `leader_worker: usize` ;
     - Un `ElitePool` partagé ($K = 5$) alimenté par tous les workers ;
     - Agrégation légère des `SolverStats` (somme de `nodes`, `backtracks`, `propagations`, `solutions_found`, `restarts`, `lns_iterations`, `lns_improvements`, max de `max_epoch_reached`).
   - **Coopération sans verrou dans la boucle chaude** : chaque worker ne consulte `SharedEliteHub` (en vérifiant un simple `AtomicU64` `best_revision`) qu'au moment d'un *Large Ruin* ou d'un nouvel incumbent (quelques dizaines de fois par seconde, zéro contention).
   - **Flux d'événements propre** :
     - Un seul `IrSolverEvent::Incumbent` émis vers `on_event` uniquement lorsque le record **global** baisse strictement ;
     - Les `IrSolverEvent::Snapshot` ne sont relayés que depuis `leader_worker` (évite tout clignotement entre grilles de workers différents sur la miniature !) avec les statistiques agrégées du portefeuille ;
     - En `stop_on_first_solution: true`, le premier worker gagnant déclenche `internal_cancel.cancel()` pour stopper instantanément ses pairs.

### Étape 4d.3 — Intégration `constraints-colloscopes` & GTK4

1. **`colloscopes/constraints-colloscopes/src/ir_solve.rs`** :
   - Ajouter `solve_configured_ir_portfolio_with_events(..., threads: usize, ...)` (qui délègue directement à `HeuristicSolver::solve_with_events` si `threads <= 1`).
2. **`colloscopes/gtk4/src/editor/ir_solver/config_extension.rs`** :
   - Ajouter `threads: Option<usize>` dans `IrSolveOptions` (`None` = Auto `min(cpus, 4)`), exposé sous forme d'un petit `DropDown` discret (`Auto`, `1`, `2`, `4`) dans la ligne avancée de `ConfigExtension` (transactional, zéro modale ajoutée).
3. **`colloscopes/gtk4/src/editor/ir_solver/dialog.rs`** :
   - Appeler `solve_configured_ir_portfolio_with_events` dans `run_worker` et afficher discrètement le nombre de threads actifs (`· 4 threads`) dans la ligne debug secondaire quand `threads > 1`.

### Étape 4d.4 — Benchmarks comparatifs & validation globale

- Tests unitaires dans `generic/ir-solver/src/tests.rs` :
  - `elite_pool_preserves_diversity_and_large_ruin_escapes_local_minimum` ;
  - `portfolio_stops_all_workers_on_first_solution_and_maintains_monotone_incumbents` ;
  - `portfolio_cancel_and_exact_infeasible_soundness`.
- Benchmark dans `colloscopes/constraints-colloscopes/tests/ir_solver_real.rs` comparant côte à côte en `--release` sur les 4 scénarios :
  - **Mono-thread (1 thread, ILS 4d)** vs **Portefeuille (4 threads, ILS 4d)** : temps à la 1re solution + courbe `1st / 1s / 3s` + 0 violation.
- Validation finale : `cargo fmt --all -- --check`, `cargo clippy` ciblé `-D warnings`, `cargo test --workspace`.
