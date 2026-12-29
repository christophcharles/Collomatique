# Plan 6c — Répartition des cœurs par affinité, HiGHS multicoeur & refonte UX du nouveau solveur

*Branche cible : `new_solver` — Prérequis : Plan 6b terminé (`490deb68`).*

## 1. Objectif et périmètre

À la suite des tests réels de **HiGHS** (Plan 6b) sur de gros colloscopes, le nouveau solveur coopératif (`ir-solver` + HiGHS *in-process*) surclasse nettement CoinCBC sur la réactivité et la montée en charge de la borne duale. En revanche, trois points d'ergonomie et d'allocation CPU méritent d'être consolidés avant la bascule définitive du Plan 7 :

1. **Allocation générale des cœurs par affinité (*weighted water-filling*) et HiGHS multicoeur en mode hybride** :
   - Remplacer la règle figée `exact_threads = 1` en mode `HybridCooperative` par un allocateur générique fondé sur des descripteurs `TaskAffinity { min_threads, max_threads, weight }` facilement extensible à de futures tâches (ex. exploration Pareto, autre backend exact).
   - Monter le budget automatique de `available_cpus / 2` plafonné à `4` vers `available_cpus / 2` plafonné à **`8`** (soit les cœurs physiques sur machine SMT/Hyper-Threading, dans la zone de meilleur rendement MIP de HiGHS).
   - Avec `Heuristic(min=1, cap=Some(2), w=1)` puis `HiGHS(min=1, cap=None, w=1)` (priorité `Heuristique > HiGHS`), obtenir automatiquement `1+1` (`B ≤ 2`), `2+1` (`B = 3`), `2+2` (`B = 4`), `2+4` (`B = 6`), `2+6` (`B = 8`), et exposer un override par tâche `exact_threads_override` symétrique de `heuristic_workers_override`.
   - Faire de `ExactBackend::Highs` le backend exact par défaut de `generic/ir-coop` (tout en conservant `ExactBackend::CoinCbc` dans le crate jusqu'au Plan 7 pour les tests/benchmarks).

2. **Refonte complète de la configuration du nouveau solveur (alignement sur l'ergonomie de l'ancien solveur)** :
   - Remplacer le `MenuButton` / `Popover` et le sélecteur de durée en ligne de `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs` par le même schéma épuré que `run_solver/strategy_extension.rs` :
     - Deux boutons liés : **Optimisation complète** (hybride auto Heuristique + HiGHS multicoeur, sans limite de temps) et **Recherche simple** (1 fil heuristique, arrêt dès la 1ʳᵉ solution, sans HiGHS ni limite de temps).
     - Indicateur discret `Personnalisée` si les options diffèrent des deux préréglages.
     - Bouton **Personnalisée** ouvrant une vraie fenêtre modale transactionnelle (`solver_config_dialog.rs`, `adw::Window` avec `adw::PreferencesGroup`, `Annuler` / `Valider` / `Escape`), conservée dans la session (`self.ir_solve_options`).
   - Retirer de l'UI du nouveau solveur :
     - **CoinCBC** (le nouveau solveur utilise uniquement HiGHS ; l'ancien solveur garde CoinCBC jusqu'au Plan 7),
     - le menu déroulant **Moteur** (`Hybride` / `Heuristique` / `Exact`) — désormais entièrement déduit des nombres de fils par tâche (`0` désactive la tâche),
     - le **Budget de retours / époque** (trop technique, reste à sa valeur par défaut dans `HeuristicConfig`).
   - Déplacer la **Limite de temps** dans la fenêtre personnalisée (interrupteur + `SpinRow` en secondes, désactivée par défaut) et regrouper la **Graine déterministe** dans les paramètres avancés avec sous-titre explicatif.

3. **Retouches ciblées du tableau de bord de résolution (`colloscopes/gtk4/src/editor/ir_solver/dialog.rs`)** :
   - Supprimer le sous-titre global du `HeaderBar` (`Amélioration locale (LNS) · HH:MM:SS` n'a pas de sens en multi-moteurs ; le statut + temps sont déjà dans la barre KPI et la phase par fil reste dans les cartes/onglets heuristiques).
   - Remplacer le bouton rond icône-seule d'arrêt par un bouton explicite avec **icône `media-playback-stop-symbolic` + texte `"Arrêter"`** (`adw::ButtonContent`), conservé à droite de la barre KPI.
   - Remplacer `"Échelle locale (5 min)"` par `"Afficher les 5 dernières minutes"`.
   - Afficher le nombre de fils HiGHS dans le KPI **Moteurs** en mode hybride (ex. `2 IR + 4 HiGHS`) et dans l'en-tête de l'onglet HiGHS.

### Hors périmètre (invariants conservés)

- `rooms/*` : strictement intouché.
- L'ancien solveur (`colloscopes/gtk4/src/editor/run_solver*`, `generic/strategies`) : strictement intouché (bascule et suppression au Plan 7).
- `generic/ir-solver` : reste 100 % Rust pur / `wasm32-unknown-unknown`.
- `generic/collo-highs` : reste OS-agnostique / prêt `wasm32-unknown-emscripten`.
- Zéro bouton console dans l'UI GTK4 (`AGENTS.md` + invariant Plan 6).
- Modale de configuration strictement transactionnelle (`AGENTS.md`).
- **Confidentialité** : aucune référence à un fichier privé externe dans le code, les tests, les docs ou les commits.

---

## 2. Découpage en étapes (workflow Plan → Implémentation → Relecture → Commit)

### Étape 6c.1 — Allocateur de cœurs par affinité (*weighted water-filling*) & HiGHS multicoeur dans `generic/ir-coop`

**Fichiers concernés :**
- `generic/ir-coop/src/config.rs`
- `generic/ir-coop/src/lib.rs`
- `generic/ir-coop/tests/highs_coop.rs`
- `generic/ir-coop/tests/subprocess_coop.rs` (mise à jour explicite `exact_backend: ExactBackend::CoinCbc` si `Default` bascule sur `Highs`)
- `colloscopes/constraints-colloscopes/src/lib.rs`
- `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs` (mise à jour des appels à `resolve_engine_slots` / `ExactBackend::default()` si nécessaire)

**Spécification technique :**

1. **Budget auto & descripteur d'affinité (`generic/ir-coop/src/config.rs`)** :
   - Monter `DEFAULT_AUTO_MAX_SLOTS` de `4` à **`8`** (`resolve_auto_total_slots(cpus) = (cpus / 2).clamp(1, 8)`).
   - Ajouter la structure publique `TaskAffinity` et les constantes par défaut :
     ```rust
     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
     #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
     pub struct TaskAffinity {
         /// Nombre minimal de fils attribués tant que la tâche est active (typiquement `1`).
         pub min_threads: usize,
         /// Plafond utile au-delà duquel ajouter des fils n'apporte plus assez de gain
         /// (`None` = absorbe le reste du budget disponible).
         pub max_threads: Option<usize>,
         /// Poids de partage relatif tant que la tâche reste sous `max_threads` (clampé à `>= 1`).
         pub weight: u32,
     }

     pub const DEFAULT_HEURISTIC_AFFINITY: TaskAffinity = TaskAffinity {
         min_threads: 1,
         max_threads: Some(2),
         weight: 1,
     };

     pub const DEFAULT_HIGHS_AFFINITY: TaskAffinity = TaskAffinity {
         min_threads: 1,
         max_threads: None,
         weight: 1,
     };
     ```
   - Ajouter la fonction pure `pub fn allocate_threads_by_affinity(budget: usize, tasks: &[TaskAffinity]) -> Vec<usize>` :
     1. Pour chaque tâche active `t`, initialiser `alloc[i] = t.min_threads` (même si `sum(min) > budget` : chaque tâche active tourne au moins sur son plancher).
     2. `let mut remaining = budget.saturating_sub(alloc.iter().copied().sum::<usize>());`
     3. Tant que `remaining > 0` :
        - Parmi les indices `i` tels que `tasks[i].max_threads.is_none_or(|cap| alloc[i] < cap)`, choisir le premier indice (l'ordre du slice sert de tie-breaker déterministe) minimisant le ratio exact `alloc[i] / tasks[i].weight.max(1)` par produit en croix `u128` (`(alloc[i] as u128) * (best_w as u128) < (best_alloc as u128) * (w_i as u128)`).
        - Si aucune tâche n'est éligible (toutes saturées à leur plafond), sortir de la boucle.
        - Incrémenter `alloc[best_idx] += 1; remaining -= 1;`.
     4. Retourner `alloc`.

2. **Extension de `CooperativeConfig` & `resolve_engine_slots`** :
   - Basculer `#[default]` de `ExactBackend` sur `ExactBackend::Highs` (avec `serde` conservant la rétrocompatibilité : noter explicitement dans les tests que `ExactBackend::default() == ExactBackend::Highs`).
   - Ajouter `#[cfg_attr(feature = "serde", serde(default))] pub exact_threads_override: Option<usize>` dans `CooperativeConfig` (symétrique de `heuristic_workers_override`, rejetant `Some(0)` dans `validate()`).
   - Étendre `resolve_engine_slots` pour accepter `exact_threads_override: Option<usize>` :
     - **`EngineMode::HeuristicOnly`** : `run_exact = false`, `exact_threads = 0`, `heuristic_workers = heuristic_workers_override.unwrap_or(effective_total).max(1)`.
     - **`EngineMode::ExactOnly`** : `heuristic_workers = 0`, `run_exact = true`, `exact_threads = match backend { CoinCbc => 1, Highs => exact_threads_override.unwrap_or(effective_total).max(1) }`.
     - **`EngineMode::HybridCooperative`** :
       - Pour `ExactBackend::CoinCbc` : `exact_threads = 1` (CoinCBC mono-thread). Si `heuristic_workers_override` est `Some(h)`, `heuristic_workers = h.max(1)` ; sinon on utilise `allocate_threads_by_affinity(effective_total, &[DEFAULT_HEURISTIC_AFFINITY, TaskAffinity { min_threads: 1, max_threads: Some(1), weight: 1 }])` (soit `1+1` pour `B ≤ 2`, `2+1` pour `B ≥ 3` — évite de gaspiller 5+ fils LNS face à un CBC mono-thread).
       - Pour `ExactBackend::Highs` :
         - `(None, None)` → `allocate_threads_by_affinity(effective_total, &[DEFAULT_HEURISTIC_AFFINITY, DEFAULT_HIGHS_AFFINITY])` :
           - `B = 1` ou `2` → `1 heur + 1 HiGHS`
           - `B = 3` → `2 heur + 1 HiGHS`
           - `B = 4` → `2 heur + 2 HiGHS`
           - `B = 5` → `2 heur + 3 HiGHS`
           - `B = 6` → `2 heur + 4 HiGHS`
           - `B = 8` → `2 heur + 6 HiGHS`
         - `(Some(h), Some(e))` → `(h.max(1), e.max(1))`
         - `(Some(h), None)` → `(h.max(1), effective_total.saturating_sub(h.max(1)).max(1))`
         - `(None, Some(e))` → `(effective_total.saturating_sub(e.max(1)).max(1), e.max(1))`
   - Mettre à jour `CooperativeConfig::resolve_slots(&self)` pour passer `self.exact_threads_override`.
   - Réexporter `TaskAffinity`, `DEFAULT_HEURISTIC_AFFINITY`, `DEFAULT_HIGHS_AFFINITY`, `allocate_threads_by_affinity` dans `generic/ir-coop/src/lib.rs` et `colloscopes/constraints-colloscopes/src/lib.rs`.

3. **Tests & validation Étape 6c.1** :
   - Tests unitaires exhaustifs dans `generic/ir-coop/src/config.rs` :
     - Table `allocate_threads_by_affinity` à 2 tâches (`B = 1..=10`),
     - Table à 3 tâches simulant Pareto (`cap = Some(1)`) pour `B = 1..=10`,
     - Cas d'une tâche `cap = Some(4)` en concurrence avec `cap = None` (prouve l'absence de famine),
     - Poids asymétriques (`weight = 2`), sur-allocation (`B < sum(min)`), slice vide, `weight = 0` défensif,
     - Matrice complète de `resolve_engine_slots` (auto + overrides partiels et complets, `CoinCbc` & `Highs`),
     - Validation `exact_threads_override: Some(0)` rejetée + round-trip `serde`.
   - Nouveau test d'intégration dans `generic/ir-coop/tests/highs_coop.rs` : `hybrid_highs_multicore_with_live_injection_and_logs` (`heuristic_workers_override: Some(2)`, `exact_threads_override: Some(4)`, `exact_disable_logging: false`, `EngineExe` inexistant) vérifiant l'absence de blocage / race sous callbacks multithreads HiGHS, l'émission de logs, la borne duale et `Finished` en dernier.
   - Vérification que `subprocess_coop.rs` et `ir_coop_real.rs` compilent et passent (en passant explicitement `ExactBackend::CoinCbc` là où CoinCBC est testé).

---

### Étape 6c.2 — Modèle `IrSolveOptions`, fenêtre modale personnalisée (`solver_config_dialog.rs`) & refonte de `config_extension.rs`

**Fichiers concernés :**
- `colloscopes/gtk4/src/editor/ir_solver/solver_config_dialog.rs` *(nouveau)*
- `colloscopes/gtk4/src/editor/ir_solver/config_extension.rs` *(refonte)*
- `colloscopes/gtk4/src/editor/ir_solver/mod.rs`
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs` *(mise à jour mécanique des champs `IrSolveOptions` dans `Start` et dans les tests)*

**Spécification technique :**

1. **Modèle `IrSolveOptions` simplifié et expressif** :
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
   pub enum ThreadAllocation {
       /// Répartition automatique par affinité selon le nombre de fils logiques de la machine.
       #[default]
       Auto,
       /// Nombre explicite de fils par tâche (`heuristic_threads + highs_threads >= 1`).
       Manual {
           heuristic_threads: usize,
           highs_threads: usize,
       },
   }

   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub struct IrSolveOptions {
       pub thread_allocation: ThreadAllocation,
       pub stop_mode: IrSolveStopMode,
       /// Limite de temps optionnelle en secondes (`None` = sans limite).
       pub time_limit_secs: Option<u64>,
       /// Graine PRNG déterministe optionnelle (`None` = graine aléatoire à chaque lancement).
       pub fixed_seed: Option<u64>,
   }
   ```
   - Deux préréglages canoniques :
     - `IrSolveOptions::complete_optimization()` (égal à `Default::default()`) :
       - `thread_allocation: ThreadAllocation::Auto`
       - `stop_mode: IrSolveStopMode::Continuous`
       - `time_limit_secs: None`
       - `fixed_seed: None`
     - `IrSolveOptions::simple_search()` :
       - `thread_allocation: ThreadAllocation::Manual { heuristic_threads: 1, highs_threads: 0 }`
       - `stop_mode: IrSolveStopMode::FirstSolution`
       - `time_limit_secs: None`
       - `fixed_seed: None`
   - Méthodes pures sur `IrSolveOptions` :
     - `is_complete_optimization(&self) -> bool`, `is_simple_search(&self) -> bool`, `is_custom(&self) -> bool`.
     - `is_valid(&self) -> bool` : `true` si `Auto` ou si `heuristic_threads + highs_threads >= 1`.
     - `resolved_engine_mode(&self) -> EngineMode` et `resolve_slots(&self, available_cpus: usize) -> EngineSlotPlan` :
       - `Auto` + `Continuous` → `HybridCooperative` avec `resolve_engine_slots(..., ExactBackend::Highs, None, None, None, available_cpus)`.
       - `Auto` + `FirstSolution` → `HeuristicOnly` avec `1` fil heuristique (`0` HiGHS).
       - `Manual { heuristic_threads: h, highs_threads: e }` :
         - `h > 0 && e > 0` → `HybridCooperative`, `heuristic_workers: h`, `exact_threads: e`.
         - `h > 0 && e == 0` → `HeuristicOnly`, `heuristic_workers: h`, `exact_threads: 0`.
         - `h == 0 && e > 0` → `ExactOnly`, `heuristic_workers: 0`, `exact_threads: e`.
         - `h == 0 && e == 0` (défensif si construit manuellement hors UI) → repli sur `HeuristicOnly` (`1` fil).
     - `to_cooperative_config(&self, fallback_seed: u64) -> CooperativeConfig` :
       - Fixe systématiquement `exact_backend: ExactBackend::Highs` et `exact_disable_logging: false` (console HiGHS active dans le tableau de bord).
       - Renseigne `engine_mode`, `heuristic_workers_override`, `exact_threads_override`, `heuristic.stop_on_first_solution`, `heuristic.time_limit_ms` (appliqué dès que `time_limit_secs` est `Some`, y compris en mode personnalisé 1ʳᵉ solution comme garde-fou), et `heuristic.seed`.
       - Laisse `heuristic.epoch_backtrack_budget` à `HeuristicConfig::default().epoch_backtrack_budget`.
     - `warnings(&self, available_cpus: usize) -> Vec<SolverConfigWarning>` (avertissements purs, testables sans GTK) :
       - `NoActiveThreads` (bloquant : `heuristic_threads == 0 && highs_threads == 0` → désactive le bouton **Valider**).
       - `FirstSolutionWithExactOnly` (informatif : HiGHS seul ne s'arrête pas à la 1ʳᵉ solution heuristique et cherche l'optimalité).
       - `SeedIgnoredWithoutHeuristic` (informatif : une graine déterministe n'a pas d'effet quand `heuristic_threads == 0`).
       - `ExceedsAvailableCpus { requested, available }` (informatif : le total manuel dépasse le nombre de fils logiques de la machine).

2. **Fenêtre modale transactionnelle `solver_config_dialog.rs`** :
   - Calquée sur `run_solver/conductor_config.rs` (`adw::Window`, `modal: true`, `transient_for(&window)`, `Annuler` / `Valider` / `Escape` / `close_request`, `DialogOutput::{Accepted(IrSolveOptions), Cancelled, PresentParent}`).
   - Strictement conforme `AGENTS.md` : les widgets ne mutent que l'état brouillon local ; **Annuler** / `Escape` / fermeture jette tout ; **Valider** (désactivé si `!model.options.is_valid()`) émet `Accepted(options)` puis `PresentParent`.
   - Contenu organisé en `adw::PreferencesGroup` dans un `gtk::ScrolledWindow` :
     - **Parallélisme** :
       - Description dynamique : ex. `Répartition recommandée pour cet ordinateur : 2 fils heuristiques + 4 fils HiGHS (6 sur 12 fils logiques)` (ou `1 fil heuristique` si `S'arrêter à la première solution` est actif).
       - `adw::SwitchRow` **Répartition automatique** (quand on le désactive, pré-remplit les deux `SpinRow` avec les valeurs automatiques actuelles pour un point de départ naturel ; quand on le réactive, mémorise les dernières valeurs manuelles).
       - `adw::SpinRow` **Fils heuristiques (IR)** (`0..=64`, sensible uniquement hors mode auto).
       - `adw::SpinRow` **Fils solveur exact (HiGHS)** (`0..=64`, sous-titre `"0 désactive le solveur exact (pas de borne duale ni preuve d'optimalité)"`, sensible uniquement hors mode auto).
     - **Critères d'arrêt** :
       - `adw::SwitchRow` **S'arrêter à la première solution** (sous-titre `"S'arrête dès qu'un premier colloscope valide est trouvé"`).
       - `adw::SwitchRow` **Limite de temps** (désactivée par défaut).
       - `adw::SpinRow` **Durée maximale (secondes)** (`1..=86_400`, pas `10` / page `60`, défaut mémorisé `60`, sensible uniquement quand `Limite de temps` est actif).
     - **Paramètres avancés** :
       - `adw::SwitchRow` **Graine déterministe** (sous-titre `"Permet de reproduire exactement la même recherche heuristique"`, sensible quand au moins 1 fil heuristique est actif).
       - `adw::SpinRow` **Graine** (`1..=999_999`, sensible quand activée, défaut mémorisé `42`).
     - **Bandeau d'avertissements** (`FactoryVecDeque` en bas, masqué quand vide, même présentation que `conductor_config.rs`).
     - Bouton discret **Réinitialiser par défaut** (ou via `HeaderBar`/bas de page) rétablissant `IrSolveOptions::complete_optimization()` dans le brouillon local.

3. **Refonte de `config_extension.rs`** :
   - Calquée sur `run_solver/strategy_extension.rs` :
     - Label `"Configuration du résolveur :"`
     - Deux `gtk::ToggleButton` liés (`add_css_class: "linked"`) :
       - **Optimisation complète** → `IrSolveOptions::complete_optimization()`
       - **Recherche simple** → `IrSolveOptions::simple_search()`
     - Caption grisée `"Personnalisée"` (visible uniquement si `model.options.is_custom()`)
     - Spacer `hexpand`
     - `gtk::Button` `"Personnalisée"` ouvrant `solver_config_dialog::Dialog` (en lui transmettant `self.options`), forwardant `Accepted` → `ExtensionOutput::ValueChanged` et `PresentParent` → `ExtensionOutput::Present`.
   - Plus aucun `MenuButton`, `Popover`, sélecteur de durée inline, `CoinCBC`, `Moteur` ou `Budget de retours / époque`.
   - Conserver `ConfigExtension::WINDOW_TITLE = "Configuration du solveur (IR)"` (changera en `"Configuration de la résolution"` au Plan 7 lors du retrait de l'ancien bouton).

4. **Tests unitaires purs Étape 6c.2** :
   - Préréglages (`complete_optimization`, `simple_search`, `is_custom`), conversions `to_cooperative_config` (toujours `ExactBackend::Highs`, `exact_disable_logging: false`), `resolve_slots` sur toutes les combinaisons `Auto` / `Manual`, warnings (`NoActiveThreads`, `FirstSolutionWithExactOnly`, `SeedIgnoredWithoutHeuristic`, `ExceedsAvailableCpus`), et transitions d'état transactionnelles pures (sans ouvrir GTK) dans `config_extension.rs` et `solver_config_dialog.rs`.

---

### Étape 6c.3 — Retouches du tableau de bord de résolution (`dialog.rs` & `worker_views.rs`)

**Fichiers concernés :**
- `colloscopes/gtk4/src/editor/ir_solver/dialog.rs`
- `colloscopes/gtk4/src/editor/ir_solver/worker_views.rs`

**Spécification technique :**

1. **Suppression du sous-titre dans le `HeaderBar` (`dialog.rs`)** :
   - Retirer `set_subtitle: &model.header_subtitle()` de l'`adw::WindowTitle`.
   - Supprimer le code mort associé (`header_subtitle`, `format_header_subtitle`, `leader_solver_phase`, champ `stop_mode` s'il n'est plus lu ailleurs dans `Dialog`).
   - Vérifier que chaque carte et onglet `Heuristique 1..N` continue d'afficher sa propre phase (`Construction` / `Amélioration locale (LNS)`).

2. **Bouton Arrêter explicite avec icône stop (`dialog.rs`)** :
   - Au même emplacement (à droite de la barre KPI, visible uniquement pendant `model.is_running()`), remplacer le bouton `circular` icône-seule par un `gtk::Button` avec `adw::ButtonContent` :
     ```rust
     gtk::Button {
         set_tooltip_text: Some("Arrêter la recherche"),
         set_valign: gtk::Align::Center,
         set_margin_end: 10,
         #[watch]
         set_visible: model.is_running(),
         connect_clicked => DialogInput::StopSolve,

         #[wrap(Some)]
         set_child = &adw::ButtonContent {
             set_icon_name: "media-playback-stop-symbolic",
             set_label: "Arrêter",
         },
     }
     ```

3. **Libellé clair pour la fenêtre glissante du graphique (`dialog.rs`)** :
   - Remplacer `"Échelle locale (5 min)"` par `"Afficher les 5 dernières minutes"` sur `local_scale_check`.

4. **Affichage multi-fils HiGHS & source unique pour `slot_plan` (`dialog.rs` & `worker_views.rs`)** :
   - Dans `Dialog::init` et `DialogInput::Start`, dériver `self.engine_mode`, `self.exact_backend` et `self.slot_plan` directement depuis `options.to_cooperative_config(0)` + `coop_cfg.resolve_slots()` (source unique de vérité entre l'UI et l'orchestrateur).
   - Mettre à jour `format_engine_mode_summary` :
     - `EngineMode::HybridCooperative` :
       - si `exact_threads > 1` → `format!("Hybride ({} IR + {} {backend_name})", slot_plan.heuristic_workers, slot_plan.exact_threads)` (ex. `Hybride (2 IR + 4 HiGHS)`),
       - sinon → `format!("Hybride ({} IR + {backend_name})", slot_plan.heuristic_workers)`.
     - `EngineMode::ExactOnly` / `EngineMode::HeuristicOnly` : inchangés (déjà multi-fils).
   - Dans `worker_views.rs` (`CbcWorkerUi::new` / en-tête de l'onglet exact), passer `exact_threads: usize` afin d'afficher le nombre de fils dans le titre de l'onglet de détail lorsque `exact_threads > 1` (ex. `"Solveur exact HiGHS (intégré · 4 fils)"`, et `"Solveur exact HiGHS (intégré)"` pour 1 fil) — et éventuellement dans le titre ou badge de la carte si utile.
   - Mettre à jour tous les tests unitaires et le test headless `run_worker_hybrid_highs_streams_telemetry_logs_and_finishes_cleanly` dans `dialog.rs` et `worker_views.rs`.

---

### Étape 6c.4 — Validation bout-en-bout, benchmark multicoeur HiGHS `--release` & mise à jour de la roadmap

**Fichiers concernés :**
- `colloscopes/constraints-colloscopes/tests/ir_coop_real.rs`
- `docs/plans/solver_architecture_roadmap.md`

**Spécification technique :**

1. **Benchmark reproductible HiGHS multicoeur en mode hybride (`ir_coop_real.rs`)** :
   - Ajouter dans `bench_highs_vs_cbc` une entrée `Hybrid+HiGHS(2h+4e)` (et/ou la configuration auto par affinité) à côté de `Hybrid+HiGHS(1e)` afin de mesurer concrètement le gain (et la stabilité des callbacks `Mutex<CallbackInner>`) sur `soft_4w_2s`, `soft_8w_3s`, `tight_coupled_33s` et `hogwarts_fixed` en `--release`.
   - Ajouter un test d'intégration par défaut (rapide) validant le préréglage auto multi-fils HiGHS (`CooperativeConfig::default()` avec `EngineExe` inexistant) sur `hogwarts_fixed` ou une fixture réelle.
2. **Suite complète de vérification** :
   - `cargo fmt --all --check`
   - `cargo clippy -p collo-highs -p collomatique-ir-coop -p collomatique-constraints-colloscopes --no-deps --all-targets --all-features -- -D warnings`
   - `cargo clippy -p collomatique-gtk4 --no-deps --lib` (0 warning sur `editor/ir_solver/*`)
   - `cargo test -p collo-highs`
   - `cargo test -p collomatique-ir-coop --all-features`
   - `cargo test -p collomatique-constraints-colloscopes --test ir_coop_real -- --nocapture`
   - `cargo test -p collomatique-gtk4 --lib`
   - `cargo check -p collomatique-ir-solver --target wasm32-unknown-unknown --all-features`
3. **Synchronisation de la roadmap** :
   - Consigner les résultats `--release` HiGHS hybride mono-fil vs multicoeur dans `docs/plans/solver_architecture_roadmap.md` et marquer le Plan 6c `✅ Terminé`.
