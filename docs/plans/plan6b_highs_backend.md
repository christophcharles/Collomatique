# Plan 6b — Intégration du backend exact HiGHS (*in-process* via `highs-sys`)

*Date : 29 décembre 2026 — Branche cible : `new_solver` (suite du Plan 6 et du correctif « CBC nettoyé » `36d5c74a`).*

---

## 1. Contexte et objectifs

Depuis les Plans 4–6, notre moteur heuristique (`generic/ir-solver`, 100 % Rust / `wasm32`) trouve très rapidement des solutions de haute qualité. Le rôle du solveur ILP exact a donc profondément changé : il ne sert plus à trouver une première solution par des heuristiques primales coûteuses, mais à :
1. **Produire rapidement une borne duale serrée** (relaxation LP + presolve + plans coupants) ;
2. **Prouver l'optimalité ou l'infaisabilité** par Branch & Cut à partir du *warm-start* et des injections à chaud de `ir-solver` ;
3. Éventuellement **découvrir de meilleurs incumbents** globaux réinjectés dans `SharedEliteHub`.

Dans ce rôle centré sur le dual et le Branch & Cut, **HiGHS** présente trois atouts majeurs par rapport à CoinCBC :
- **Zéro C++ glue maison** : la crate `highs-sys` (v1.16) embarque les sources C++ de HiGHS, gère la compilation CMake (y compris `wasm32-unknown-emscripten` en CI amont), et expose une API C officielle propre (`Highs_passMip`, `Highs_setSolution`, `Highs_setCallback`).
- **Exécution *in-process* sûre** : contrairement à CoinCBC (variables globales, écriture sauvage sur `stdout`, crashs multi-threads → sous-processus obligatoire), HiGHS est *thread-safe*, redirige tous ses logs via callback (`output_flag = false` + `kHighsCallbackLogging`), et s'interrompt proprement (`user_interrupt = 1`).
- **Parallélisme natif** (`threads`) et contrôle natif des heuristiques primales (`mip_heuristic_effort = 0.0`, équivalent exact de « CBC nettoyé »).

### Objectifs du Plan 6b

1. Intégrer **HiGHS en mode *in-process*** via une fine couche Rust sûre maison (`generic/collo-highs`) autour de `highs-sys` (sources embarquées + `cmake` dans Nix).
2. Exposer un **choix simple du moteur exact** (**CoinCBC** ou **HiGHS**, Option A — un seul moteur exact actif à la fois) dans `generic/ir-coop`, `colloscopes/constraints-colloscopes` et le dialogue de configuration GTK4.
3. Adapter le tableau de bord GTK4 (carte, onglet, console, titres) pour afficher dynamiquement **CoinCBC** ou **HiGHS**.
4. Réaliser un **benchmark comparatif A/B objectif** (CoinCBC nettoyé vs HiGHS, hybride & exact seul) afin de décider ultérieurement (au Plan 7 ou juste après) si HiGHS peut remplacer et permettre de retirer CoinCBC.

### Décisions d'architecture actées

| Sujet | Décision |
|---|---|
| **Sélection de moteur (UI & config)** | **Option A** : choix exclusif entre `CoinCBC` et `HiGHS` (pas de lancement simultané des deux). `CoinCBC` reste la valeur par défaut pendant la phase de benchmark. |
| **Mode d'exécution HiGHS** | ***In-process*** dans un thread dédié de `generic/ir-coop` (zéro sous-processus, zéro sérialisation RPC, `EngineExe` jamais sollicité quand `HiGHS` est sélectionné). CoinCBC reste strictement en sous-processus (`SolverSubprocess`). |
| **Packaging & compilation** | Sources C++ embarquées via `highs-sys` (`features = ["build", "highs_release"]`) + ajout de `cmake` dans `pkgs/nix/collomatique.nix` (cohérent entre Linux/Nix, Flatpak, Windows/macOS et futur Emscripten). |
| **Binding Rust** | Glue Rust pur maison dans un crate dédié `generic/collo-highs` directement au-dessus de `highs-sys` (zéro crate `highs` haut-niveau, zéro code C++ maison). |

### Invariants non négociables

- **CoinCBC reste strictement isolé en sous-processus** (`SolverSubprocess` / `--rpc-engine`).
- **`generic/ir-solver` reste 100 % Rust pur / `wasm32-unknown-unknown`** (zéro nouvelle dépendance).
- **`generic/collo-highs` ne dépend d'aucun mécanisme OS natif** (pas de `libc`, pas de PTY, pas de signaux POSIX) pour préserver la compatibilité `wasm32-unknown-emscripten`.
- **Modèle d'interaction GTK4 (`AGENTS.md`)** : la sélection du moteur exact dans `ConfigExtension` ne mute que l'état local de la modale et s'applique sur **Valider** ; aucun bouton de bascule console dans le tableau de bord.
- **Confidentialité** : aucune référence à des fichiers `.collomatique` privés dans le code, les tests ou les commits.

---

## 2. Architecture cible

```
generic/model-ir (lower_to_ilp_problem_with_desc)
  └─▶ IlpLoweringResult { problem_desc: ProblemDesc, column_map: IlpColumnMap }
        │
        ├─ ExactBackend::CoinCbc  ──▶ generic/ir-coop/src/cbc_worker.rs
        │                               └─▶ SolverSubprocess (--rpc-engine) ──▶ collo-cbc (C++ glue)
        │
        └─ ExactBackend::Highs    ──▶ generic/ir-coop/src/highs_worker.rs (in-process thread)
                                        └─▶ generic/collo-highs (Rust FFI glue) ──▶ highs-sys (C API)
```

Les deux workers partagent toute la logique de coordination dans `generic/ir-coop/src/exact_common.rs` :
- **Phase A** : fenêtre d'attente warm-start (`CooperativeHub::wait_for_first_incumbent`) et court-circuit `FirstSolution` ;
- **Phase B** : lowering ILP différé (`lower_to_ilp_problem_with_desc`), budget temps résiduel, reconstruction exacte du MIP start (`IlpColumnMap::reconstruct_full_solution`) et résolution de la politique `exact_disable_heuristics` ;
- **Synchronisation & anti-écho** : `ExactSyncState` (ex-`CbcSyncState`), validation systématique par `CompiledEvaluator` (`try_accept_exact_solution`), gestion de la borne duale monotone et filtrage des sentinelles (`|b| >= 1e30`) ;
- **Phase D** : validation finale, preuve `Optimal` / `Infeasible`, drain final des logs, et résilience d'erreur (`HybridCooperative` dégradé vs `ExactOnly` fatal).

---

## 3. Découpage en 5 étapes

Chaque étape est autonome, testable et commitable selon le workflow habituel (*Planification → Implémentation → Relecture → Commit*).

---

### Étape 6b.1 — Nix (`cmake`) et crate `generic/collo-highs`

**Objectif** : disposer d'un wrapper Rust sûr, autonome et entièrement testé autour de `highs-sys`, offrant exactement les primitives nécessaires à la coopération bidirectionnelle.

**Fichiers créés / modifiés** :
- `pkgs/nix/collomatique.nix` : ajout de `cmake` dans `nativeBuildInputs` (vérifier également le `devShell` / disponibilité de `cmake` en local).
- `Cargo.toml` (workspace) :
  - ajout de `"generic/collo-highs"` dans `members` ;
  - ajout de `[profile.dev.package.collo-highs] opt-level = 2`.
- `generic/collo-highs/Cargo.toml` :
  - dépendance `highs-sys = { version = "1.16", default-features = false, features = ["build", "highs_release"] }` (à confirmer exactement lors de la planification d'étape selon les features publiées de `highs-sys 1.16.x`, en veillant à ce que HiGHS C++ soit compilé en Release même sous `cargo test`) ;
  - dépendance `thiserror.workspace = true`.
- `generic/collo-highs/src/lib.rs` (et sous-modules si pertinent : `model.rs`, `callback.rs`, `error.rs`) :
  - **RAII & sécurité mémoire** : `HighsModel { ptr: *mut c_void, num_cols: usize, obj_constant: f64, sense: ObjSense }` implémentant `Drop` (`Highs_destroy`) et `Send` (`!Sync`).
  - **Chargement performant CSR en un appel** : `HighsModel::from_csr(...)` appelant `Highs_passMip` (`kHighsMatrixFormatRowwise`) avec :
    - types de variables (`kHighsVarTypeContinuous` / `kHighsVarTypeInteger`), bornes `[lb, ub]` via `Highs_getInfinity(ptr)` ;
    - bornes de contraintes (`Eq`, `Leq`, `Geq`) ;
    - sens d'objectif (`Minimize` / `Maximize`) et gestion rigoureuse de `obj_constant` (via `Highs_changeObjectiveOffset` ou décalage explicite côté Rust — *vérifié par test unitaire sur primal ET dual !*).
  - **Options de résolution (`HighsOptions`)** :
    - `time_limit_secs: Option<f64>` (`time_limit`) ;
    - `threads: Option<usize>` (`threads`, `>= 1`) ;
    - `disable_heuristics: bool` (`mip_heuristic_effort = 0.0` quand `true`, défaut HiGHS `0.05` quand `false`) ;
    - `disable_logging: bool` (`output_flag = false`, `log_to_console = false` dans tous les cas ; activation de `kHighsCallbackLogging` uniquement quand `disable_logging == false`) ;
    - `random_seed: Option<i32>` (`random_seed`, pour tests déterministes).
  - **Warm-start** : `set_initial_solution(&mut self, col_values: &[f64])` via `Highs_setSolution` (valeurs primales complètes, `row_value = null`, duaux `null`).
  - **Callbacks FFI sécurisés (`solve_with_control`)** :
    - Trampoline `unsafe extern "C" fn` protégé par `std::panic::catch_unwind` (en cas de panique Rust : stocke le payload, met `data_in.user_interrupt = 1`, et appelle `resume_unwind` après retour de `Highs_run`).
    - Gestion des 4 types d'événements :
      - `kHighsCallbackLogging` → découpe en lignes propres et appelle `on_log(&str)` ;
      - `kHighsCallbackMipImprovingSolution` → extrait `mip_solution`, `mip_primal_bound`, `mip_dual_bound`, `mip_node_count`, appelle `on_progress(HighsProgress { incumbent_is_fresh: true, ... })` ;
      - `kHighsCallbackMipInterrupt` → extrait `mip_dual_bound`, `mip_primal_bound`, `mip_node_count`, appelle `on_progress(HighsProgress { incumbent_is_fresh: false, ... })` ;
      - `kHighsCallbackMipUserSolution` → si un incumbent externe est en attente dans l'état du trampoline (alimenté par `ControlResponse::inject_incumbent` ou par un hook de poll), appelle `Highs_setCallbackSolution(data_in, num_cols, ptr)` (et vérifie l'état de `data_in.user_has_solution`).
    - Mapping exact des statuts terminaux (`HighsStatus::{Optimal, Infeasible, Stopped(StopReason), Error}`) + extraction finale de `solution` (uniquement si `primal_solution_status == kHighsSolutionStatusFeasible`), `best_bound`, `obj_value` et `node_count`.

**Point critique à vérifier empiriquement dès l'étape 6b.1** :
- **Bug amont HiGHS C-API #3381** (`user_has_solution` écrasé après `Highs_setCallbackSolution`) : un test dédié `live_inject_updates_incumbent_during_search` construira un MIP lent à optimiser (avec `mip_heuristic_effort = 0.0`), injectera la solution optimale via le callback `kHighsCallbackMipUserSolution`, et **vérifiera que HiGHS adopte effectivement cet incumbent et prouve l'optimalité ou améliore son primal**.
  - Si `highs-sys 1.16` contient déjà le correctif → le test passe directement.
  - Si le bug est présent dans la version embarquée → on vérifie immédiatement si `(*data_in).user_has_solution = 1` fonctionne, sinon on documente proprement la limite et le comportement dégradé propre (warm-start initial seul sans fausse comptabilisation d'injection).

**Tests requis** :
- `generic/collo-highs/tests/` :
  1. `optimal_min_and_max_with_objective_offset` (vérifie `obj_value`, `best_bound` et `solution` avec constante d'objectif non nulle, en minimisation et maximisation) ;
  2. `infeasible_model_reports_infeasible` ;
  3. `warm_start_accepted_on_mip` ;
  4. `callback_progress_streams_dual_bound_and_cancels_cleanly` (`user_interrupt`) ;
  5. `time_limit_stops_with_time_limit_status` ;
  6. `logging_callback_captures_logs_without_stdout` ;
  7. `live_inject_updates_incumbent_during_search` (test anti-régression #3381) ;
  8. `disable_heuristics_keeps_dual_bound_and_proof` (`mip_heuristic_effort = 0.0`) ;
  9. `callback_panic_unwinds_cleanly_without_ub`.

---

### Étape 6b.2 — Généralisation de `generic/ir-coop` (`ExactBackend`, `ExactTelemetry`, `exact_common.rs`)

**Objectif** : préparer `generic/ir-coop` à accueillir un deuxième moteur exact sans aucune duplication de logique et sans changer le comportement de CoinCBC.

**Modifications principales** :
- `generic/ir-coop/src/config.rs` :
  - Ajout de `ExactBackend { #[default] CoinCbc, Highs }` avec méthode `display_name(&self) -> &'static str` (`"CoinCBC"` / `"HiGHS"`).
  - Généralisation de `EngineMode` :
    - `HybridCooperative`, `HeuristicOnly`, `ExactOnly` (avec `#[cfg_attr(feature = "serde", serde(alias = "CbcOnly"))]` pour rétrocompatibilité JSON).
  - `CooperativeConfig` :
    - `exact_backend: ExactBackend` (défaut `CoinCbc`) ;
    - `exact_disable_heuristics: Option<bool>` (avec `#[serde(alias = "cbc_disable_heuristics")]`, même politique auto : `true` en `HybridCooperative` dès qu'un warm-start est présent, `false` sinon) ;
    - conserver ou généraliser proprement les noms de champs (`exact_warm_start_wait_ms`, `exact_live_injection`, `exact_disable_logging` avec alias `serde` sur les anciens noms `cbc_*`, OU garder les anciens noms si l'impact diff est jugé trop grand — à arbitrer proprement en privilégiant la clarté tout en préservant les tests existants).
  - `EngineSlotPlan` :
    - `heuristic_workers: usize` ;
    - `run_exact: bool` ;
    - `exact_threads: usize` :
      - `HeuristicOnly` → `0` ;
      - `HybridCooperative` → `1` (réserve 1 slot au moteur exact, le reste à `ir-solver`) ;
      - `ExactOnly` + `CoinCbc` → `1` (CBC est mono-thread) ;
      - `ExactOnly` + `Highs` → `total_slots` (ex. `1..=4`, HiGHS exploite le multi-threading natif !).
- `generic/ir-coop/src/telemetry.rs` :
  - `ExactPhase` (ex-`CbcPhase`), `ExactTelemetry` (ex-`CbcTelemetry`, enrichi d'un champ `pub backend: ExactBackend`), `CooperativeEvent::{Solver, ExactStatus, ExactLogLines}` (avec alias de type/rétrocompatibilité documentée si utile).
- `generic/ir-coop/src/exact_common.rs` (extrait de `cbc_worker.rs`) :
  - Extraction pure de :
    - Phase A (`run_warm_start_wait`) ;
    - Phase B (`lower_and_prepare_warm_start` : `lower_to_ilp_problem_with_desc`, budget temps résiduel, MIP start reconstruit, `resolve_exact_disable_heuristics`) ;
    - `ExactSyncState` (anti-écho & comptabilisation découvertes) ;
    - `try_accept_exact_solution` (validation `CompiledEvaluator` + soumission `CooperativeHub`) ;
    - Phase D (`finalize_exact_result` : incumbent terminal, borne duale finale, `Optimal`/`Infeasible`, résilience d'erreur) ;
    - helpers de télémétrie & `BoundedLogQueue`.
- `generic/ir-coop/src/cbc_worker.rs` : simplifié pour ne contenir que la Phase C spécifique à `SolverSubprocess`.
- `generic/ir-coop/src/lib.rs` : dispatch propre selon `config.exact_backend` (`ExactBackend::CoinCbc` → `cbc_worker`, `ExactBackend::Highs` → placeholder erreur/dispatch complété à l'étape 6b.3).
- Adaptation mécanique des imports dans `colloscopes/constraints-colloscopes`, `colloscopes/gtk4/src/editor/ir_solver/` et `tests/ir_coop_real.rs`.

**Critère de fin d'étape** : comportement 100 % identique à avant pour CoinCBC ; toute la suite (`ir-coop`, `ir_coop_real`, `collomatique-gtk4 --lib`, `wasm32`) passe au vert.

---

### Étape 6b.3 — Coordinateur *in-process* `highs_worker.rs` dans `generic/ir-coop`

**Objectif** : implémenter l'exécution coopérative bidirectionnelle *in-process* de HiGHS dans `generic/ir-coop`.

**Modifications principales** :
- `generic/ir-coop/Cargo.toml` : ajout de la dépendance `collo-highs = { path = "../collo-highs" }`.
- `generic/ir-coop/src/highs_worker.rs` :
  - Réutilise Phase A, Phase B (`ProblemDesc` + `IlpColumnMap` + `warm_start`), `ExactSyncState`, `try_accept_exact_solution` et Phase D depuis `exact_common.rs`.
  - Construit `collo_highs::HighsModel` directement à partir de `ProblemDesc` (conversion CSR linéaire en $O(\text{nnz})$, zéro `HashMap`, zéro sérialisation JSON).
  - Configure `HighsOptions` :
    - `threads = Some(slots.exact_threads)` ;
    - `disable_heuristics = resolve_exact_disable_heuristics(...)` (`mip_heuristic_effort = 0.0` en mode hybride avec warm-start) ;
    - `time_limit_secs = remaining_ms / 1000.0` (précision sous-seconde native !) ;
    - `disable_logging = config.exact_disable_logging`.
  - Passe le warm-start initial via `model.set_initial_solution(&warm_start)`.
  - Exécute `model.solve_with_control(...)` **directement dans le thread coordinateur** :
    - Callback de logs → pousse dans `BoundedLogQueue` (normalisé via `normalize_exact_log_line`) et draine en lots bornés vers `on_telemetry` (hors verrou, respectant strictement la hiérarchie de verrous acyclique du Plan 6).
    - Callback de progression →
      - vérifie `hub.is_cancelled(cancel)` et la limite de temps → renvoie `stop` (`user_interrupt = 1`) ;
      - met à jour `hub.update_dual_bound(best_bound, nodes)` et `telemetry` ;
      - valide chaque incumbent frais (`incumbent_is_fresh`) via `try_accept_exact_solution` ;
      - si `exact_live_injection` est actif et que `hub` a une révision plus récente strictement meilleure que `sync_state.last_known_obj`, reconstruit le vecteur ILP complet via `IlpColumnMap` et le retourne pour injection à chaud (`kHighsCallbackMipUserSolution`).
  - Phase D : finalisation identique à `cbc_worker.rs`, vidage complet de la file de logs, émission de `ExactPhase::Done` avant le retour de `run_cooperative_portfolio` (garantissant `IrSolverEvent::Finished` toujours en dernier).
- `generic/ir-coop/src/lib.rs` :
  - Brancher `ExactBackend::Highs => highs_worker::run_highs_coordinator(...)`.
  - Documenter que `engine: &EngineExe` n'est pas utilisé quand `exact_backend == ExactBackend::Highs` (ce qui prépare naturellement un futur retrait de `EngineExe` si CoinCBC est abandonné).

**Tests requis** (`generic/ir-coop/tests/highs_coop.rs` + tests unitaires) :
1. `highs_only_proves_optimal_and_infeasible_without_engine_exe` (passe un `EngineExe` factice inexistant et vérifie qu'il n'est jamais touché) ;
2. `hybrid_highs_exchanges_incumbents_streams_dual_bound_and_proves_optimal` ;
3. `hybrid_highs_cancel_stops_promptly_and_emits_finished_last` ;
4. `hybrid_highs_first_solution_skips_highs_when_heuristic_is_fast` ;
5. `hybrid_highs_telemetry_and_console_logs` (vérifie la séquence de phases `WaitingWarmStart -> LoweringIlp -> Starting -> Running -> Done` et la réception de lignes de logs HiGHS).

---

### Étape 6b.4 — Câblage domaine & UI GTK4 (sélecteur CoinCBC / HiGHS + tableau de bord dynamique)

**Objectif** : permettre à l'utilisateur de choisir **CoinCBC** ou **HiGHS** dans le dialogue de configuration du nouveau solveur et d'observer HiGHS dans le tableau de bord existant.

**Modifications principales** :
- `colloscopes/constraints-colloscopes/src/lib.rs` & `ir_solve.rs` :
  - Réexporter `ExactBackend`, `ExactPhase`, `ExactTelemetry` (en mettant à jour les anciens réexports `CbcPhase`/`CbcTelemetry`).
- `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs` :
  - Ajouter `pub exact_backend: ExactBackend` dans `IrSolveOptions` (défaut `ExactBackend::CoinCbc`).
  - Mettre à jour les libellés de mode :
    - `Hybride (Heuristique + Exact)`
    - `Heuristique seule (IR)`
    - `Solveur exact seul`
  - Ajouter une ligne de configuration transactionnelle **Moteur exact** (`gtk::DropDown` : `CoinCBC` / `HiGHS`), sensible/active uniquement lorsque `engine_mode != EngineMode::HeuristicOnly`.
  - Mettre à jour le résumé d'allocation de cœurs pour refléter le moteur choisi (ex. `3 fils heuristiques + HiGHS (1 fil)`, `HiGHS (4 fils)`, `CoinCBC (1 fil)`).
  - Conserver strictement le contrat modal (`AGENTS.md`) : mutations locales jusqu'à **Valider**, réinitialisation propre sur **Annuler** / `Escape`.
- `colloscopes/gtk4/src/editor/ir_solver/{dialog.rs, worker_views.rs, cbc_console.rs}` :
  - Remplacer les chaînes codées en dur `"CoinCBC"` dans les cartes, titres d'onglets, en-tête de console et textes de statut par `backend.display_name()` (`"CoinCBC"` ou `"HiGHS"`).
  - Conserver zéro bouton de bascule console dans toute l'UI.
  - Adapter les tests unitaires headless de `dialog.rs`, `worker_views.rs` et `config_extension.rs` (couvrir aussi un cycle de vie headless avec `ExactBackend::Highs`).

**Critère de fin d'étape** : `cargo test -p collomatique-gtk4 --lib` au vert, lancement manuel possible sur un vrai colloscope en basculant entre CoinCBC et HiGHS.

---

### Étape 6b.5 — Benchmarks comparatifs réels, validation globale & mise à jour de la roadmap

**Objectif** : mesurer objectivement **CoinCBC nettoyé vs HiGHS** sur nos jeux de tests reproductibles et valider la non-régression complète du workspace.

**Actions** :
- `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` :
  - Ajouter les tests d'intégration HiGHS sur les fixtures exactes (`tests/fixtures/*.collomatique` : `Optimal` et `Infeasible`), `hogwarts_fixed` et `tight_coupled_synthetic_33s` (vérifiant la cohérence exacte de la borne duale et de l'objectif avec `CompiledEvaluator`).
  - Exécuter en `--release` un **benchmark comparatif reproductible** (même graine, même budget temps) comparant :
    1. `Hybrid + CoinCBC nettoyé` (`1` fil CBC) ;
    2. `Hybrid + HiGHS nettoyé` (`mip_heuristic_effort = 0.0`, `1` fil HiGHS) ;
    3. `Hybrid + HiGHS défaut` (`mip_heuristic_effort = 0.05`, `1` fil HiGHS) ;
    4. `ExactOnly CoinCBC` (1 fil) vs `ExactOnly HiGHS` (1 fil et 4 fils).
  - Mesurer sur `soft_4w_2s`, `soft_8w_3s`, `tight_coupled_33s` et `hogwarts_fixed` : temps jusqu'à la 1ʳᵉ borne duale, meilleure borne duale finale, écart d'optimalité, nombre de nœuds B&B, injections acceptées, temps de preuve `Optimal`.
- Vérifications finales :
  - `cargo fmt --all --check`
  - `cargo clippy` sur tous les crates modifiés (`-D warnings`)
  - `cargo test -p collo-highs`, `cargo test -p collomatique-ir-coop --all-features`, `cargo test -p collomatique-constraints-colloscopes --test ir_coop_real`, `cargo test -p collomatique-gtk4 --lib`
  - `cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`
- Mettre à jour `docs/plans/solver_architecture_roadmap.md` avec le statut terminé du Plan 6b et les chiffres mesurés.

---

## 4. Risques identifiés et parades

| Risque | Impact | Parade prévue |
|---|---|---|
| **Temps de première compilation de `highs-sys`** (C++ via CMake) | Premier `cargo build` plus long (~30–60 s), compilé en cache Cargo ensuite | Activer `highs_release` + isoler `highs-sys` dans `generic/collo-highs` pour ne jamais recompiler HiGHS lors des modifications de `ir-coop` ou `gtk4`. |
| **Environnement Nix sans `cmake` dans le shell courant** | Impossible de compiler `highs-sys` tant que le devShell n'inclut pas `cmake` | Mettre à jour `pkgs/nix/collomatique.nix` dès le début de l'étape 6b.1 et vérifier la disponibilité de `cmake` (ou recharger le devShell Nix). |
| **Bug HiGHS C-API #3381 sur `Highs_setCallbackSolution`** | Les injections à chaud pendant le B&B pourraient être ignorées silencieusement | Test unitaire dédié dès l'étape 6b.1 qui vérifie l'adoption réelle de l'incumbent injecté ; contournement vérifié (`user_has_solution`) ou journalisation transparente si bloqué en amont. |
| **Sentinelles / décalage `obj_constant` dans HiGHS** | Borne duale ou objectif décalé de la constante ou valeurs `±1e30` / `inf` mal filtrées | Tests unitaires dédiés avec constante d'objectif non nulle (min et max) + filtrage identique des sentinelles (`|v| < 1e30` et `is_finite()`). |
| **Volubilité ou blocage des logs HiGHS** | Saturation UI si HiGHS émet beaucoup de lignes | Même `BoundedLogQueue` (2 048 lignes, lots de 128) + `ConsoleRingBuffer` déjà éprouvés au Plan 6. |

---

## 5. Ouverture vers la suite (Plan 7 et éventuel retrait de CoinCBC)

Si les benchmarks de l'étape 6b.5 et tes tests sur colloscopes réels confirment que **HiGHS égale ou dépasse CoinCBC nettoyé** en mode hybride :
- Au **Plan 7** (bascule et suppression de `strategies`), on pourra passer `ExactBackend::Highs` par défaut — voire supprimer entièrement `generic/collo-cbc`, la dépendance système `cbc` dans Nix, et la plomberie `SolverSubprocess` / `--rpc-engine`, allégeant considérablement le projet et ouvrant directement la voie à un build WebAssembly (`wasm32-unknown-emscripten`) complet !
- À l'inverse, si CoinCBC garde un avantage net sur certains profils, l'abstraction `ExactBackend` restera propre et légère pour conserver les deux moteurs au choix.
