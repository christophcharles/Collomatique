# Rapport d'architecture et feuille de route post-Plan 1 (`solver_revamp`)

*Date : 26 décembre 2026 — État de référence : branche `solver_revamp` (commit `2f0ac611`, rebasée sur `dev` `6a7dac7d`).*

Ce document dresse :

1. **L'état des lieux exact** du code après l'achèvement du Plan 1 (`docs/plans/solver_revamp.md`) : où vit encore l'ancienne architecture ILP, ce qui est pérenne, ce qui est transitoire et ce qui est déjà caduc.
2. **L'analyse détaillée de chaque pipeline actuel** (vérification GTK4, vérification Python, évaluation de score, résolution, export MPS) et de ses goulots d'étranglement.
3. **Le bilan des points ouverts du Plan 1** et leur articulation avec la nouvelle vision (solveur heuristique/LNS/recuit simulé, piste **Pumpkin** pure Rust/WASM, ILP CoinCBC direct, CP-SAT, portfolio avec warm-start, unification future des groupes de colle dans l'IR, et visualisation miniature en temps réel).
4. **L'architecture cible** et un **plan d'action découpé en phases et étapes autonomes** (Plans 2 à 5+), en privilégiant d'abord un **grand ménage pur** (Plan 2) puis une migration en parallèle de type **Strangler** pour le moteur de résolution.

---

## 1. Réponse rapide à la question : « Où reste-t-il de l'ancien ILP ? »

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
| `generic/model-ir` (noyau, arène CSR, DFS, bornes, `specialize`, `specialize_filtered`) | IR déclarative générique, source unique de vérité | **Pérenne** — à enrichir (`DependencyGraph`, `filter`, `objectify`, sérialisation `IrModelDesc`, évaluation incrémentale) |
| `generic/model-ir/src/eval.rs` (`CompiledEvaluator`, `EvalScratch`) | Évaluateur exact en `i64` : contraintes, `MinimalBlame`, `reconstruct_extras`, `eval_objective`, `eval_objective_by_tag` | **Pérenne** — déjà fonctionnel et validé par oracles |
| `generic/model-ir/src/ilp.rs` (`lower_to_ilp_problem`) + `polarity.rs` | Compilateur pur `IrModel → collomatique_ilp::Problem` avec analyse de polarité complète (0 binaire sur `MaxZero`/`Abs`/`IntMin`/`IntMax` monotones) | **Pérenne** — prêt mais pas encore branché sur le chemin de résolution de production |
| `colloscopes/constraints-colloscopes/src/ir_builder.rs` + `ir_builder/*` | Traduction canonique `Parameters → ColloscopeIrModel` (toutes contraintes + `ObjectiveTag`) | **Pérenne** — source unique de vérité métier |
| `colloscopes/constraints-colloscopes/src/evaluator.rs` (`ColloscopeEvaluator`, `GroupListsCore`) | Vérification complète + listes de groupes + calcul du score/tags sans reconstruction d'IR sur édition | **Pérenne** — prêt, mais pas encore branché dans GTK4 ni Python |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | Façade historique de vérification des groupes (délègue à `GroupListsCore`) | **Pérenne / simplifiable** (déjà unifié sur l'IR) |
| `generic/ilp` + `generic/collo-cbc` | Représentation matricielle ILP et binding CoinCBC | **Pérenne** (backend ILP de référence ; CoinCBC reste prioritaire devant HiGHS au vu des résultats terrain) |
| `generic/mps` | Sérialisation d'un `collomatique_ilp::Problem` vers `.mps` | **Pérenne** (outil de diagnostic/benchmark externe) |
| `colloscopes/greedy-groups` | Heuristique gloutonne autonome de remplissage des listes de groupes | **Existant à conserver en l'état** — l'objectif métier d'un « bon découpage » reste un sujet de réflexion ouvert ; à terme unifiable dans `IrModel` (voir §5.4) |

### 2.2 Éléments caducs — à supprimer ou simplifier dès le Plan 2

| Emplacement | Élément | Pourquoi il est caduc |
|---|---|---|
| `colloscopes/gtk4/src/editor/colloscope.rs` | `DEBOUNCE_DURATION` (500 ms), `IlpProblem`, `IlpRepr`, `ReprControl`, `ComputationArtifact`, `InflightComputation::{IlpProblem, IlpRepr}`, `launch_ilp_problem`, `launch_ilp_repr`, `kill_inflight_repr` | Tout cet échafaudage n'existait que parce que la vérification prenait ~2 s et lançait un sous-processus CoinCBC non interruptible. `ColloscopeEvaluator` vérifie Hogwarts en **~2 ms** en mémoire (0 ms de build IR sur édition de colloscope/groupes ; ~30 ms de build IR uniquement quand `Parameters` change). |
| `colloscopes/gtk4/src/editor/colloscope/blame_dialog.rs` | Bouton terminal + `DebugView` de 10 000 lignes + états `Debouncing` / `ComputingConstraints` / `RecomputingWarnings` | Le log CBC par édition n'a plus de sens sans solveur de vérification. (Si souhaité, on peut garder un petit résumé discret de timing/taille IR ou simplement supprimer la vue debug de ce dialogue.) |
| `colloscopes/gtk4/src/editor.rs` & `advanced_tools.rs` | `ColloscopeOutput::UpdateIlpProblem`, `EditorInput::UpdateIlpProblem`, `IlpProblemInfo` (`Variables ILP` / `Contraintes ILP`), condition `model.ilp_info.is_some()` sur le bouton *Exporter MPS* | Aucune raison de construire un problème ILP en tâche de fond juste pour 2 compteurs dans *Outils avancés*. On peut remplacer ces compteurs par des statistiques IR légères (issues du `ColloscopeEvaluator` caché) — ou les calculer uniquement à la demande — et rendre *Exporter MPS* toujours actif dès qu'un document est ouvert. |
| `colloscopes/python/src/model.rs` | `SolverSubprocess` + boucle `recv_timeout(100ms)` + `check_signals` + `engine=` dans `ColloscopeModel::blame` | Plus besoin d'un processus externe ni de CoinCBC pour vérifier un colloscope. (`engine` et `on_log` peuvent être dépréciés ou gardés en no-op le temps d'une transition si l'on tient à la rétrocompatibilité des scripts.) |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | `merge_minimal_blame` | N'existait que pour fusionner le blâme ILP (sans les listes de groupes fixées) avec le blâme séparé des groupes. `ColloscopeEvaluator::check` produit directement le `MinimalBlame` complet unifié. |
| `colloscopes/gtk4/src/editor/advanced_tools/mps/checker_extension.rs` | À arbitrer : l'option `Vérification seule` (`checker=True`) de l'export MPS (et `checker=True` en Python) | **Nuance** : le nom « Vérification seule » vient de l'ancien `checker_problem`, mais exporter le problème de **faisabilité pure sans objectif** reste utile pour déboguer une infaisabilité avec un solveur externe (CBC, HiGHS, Gurobi…). À renommer éventuellement en « Faisabilité seule (sans objectif) » plutôt que de le supprimer aveuglément. |

### 2.3 Éléments transitoires — à conserver temporairement (approche *Strangler*) puis supprimer aux Plans 3–5

Plutôt que de migrer tout l'ancien `generic/strategies` (et ses 7 panneaux GTK4) sur l'IR *pour ensuite le remplacer*, on adopte une **stratégie Strangler** : au Plan 3, `SolveConfig` passe sur l'IR avec un unique adaptateur vers l'ancien moteur de résolution (qui reste intact) ; au Plan 4, le nouveau moteur natif IR est construit **en parallèle** ; au Plan 5, l'ancien bloc est retiré d'un seul coup.

| Emplacement | Élément | Rôle transitoire & moment de retrait |
|---|---|---|
| `colloscopes/constraints-colloscopes/src/builder.rs` & `config.rs` | `build_model`, `build_model_with_log`, double build `ilp-modeler` dans `SolveConfig::build_model` | Remplacé au **Plan 3** par `SolveConfig::build_ir` (un seul lowering transitoire vers `ilp-modeler::Model` à la frontière de l'ancien solveur ; export MPS direct via `lower_to_ilp_problem`). |
| `generic/model-ir/src/ilp.rs` | `lower_to_modeler_model` / `lower_to_modeler_model_with_log` + dépendance `generic/model-ir → collomatique-ilp-modeler` | Point de couture conservé jusqu'au **Plan 5** uniquement pour alimenter l'ancien `Conductor`/`strategies` sans y toucher. |
| `generic/strategies` | `ConductorStrategy`, ses 6 sous-stratégies ILP (`Incremental`, `NoObjective`, `FindClosest`, `Fuzzy`, etc.), `ModelDesc`, passes `reconstruction_problem` | Laissé **intact** pendant les Plans 2–4 pour servir de référence/fallback ; remplacé puis supprimé au **Plan 5** une fois le nouveau moteur IR validé. |
| `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` | `InitMsg::RunStrategy` portant `ModelDesc`, `InitMsg::SolveIlp` | Le nouveau moteur IR introduira son propre message d'init (`IrModelDesc`) en parallèle au **Plan 4**, puis les anciens messages `ModelDesc` seront retirés au **Plan 5**. |
| `generic/ilp-modeler` + `generic/ilp-modeler-derive` + `rooms/constraints-rooms` | Ancien modeleur ILP et projet annexe `rooms` | Retirés au **Plan 5** une fois `rooms/constraints-rooms` migré sur `generic/model-ir` (très léger : `Bool`, `Linear`, `Reify`, `Abs`, `MaxZero`/`IntMax`). |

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
  - Validé contre la valeur optimale CoinCBC par l'Oracle 4 dans `tests/ir_equivalence.rs`.

**Trois pistes d'évolution (hors Plan 2, qui reste un nettoyage pur) :**

1. **Mode de construction** : `ColloscopeEvaluator::new(params)` construit aujourd'hui en `BuildMode::CheckerOnly` (par performance pour la vérification pure), donc `eval_objective` renvoie `0.0` sauf si l'on appelle `ColloscopeEvaluator::new_with_mode(params, BuildMode::Full)`. Le jour où l'on souhaitera afficher le score en direct dans l'interface, il suffira de mesurer le surcoût réel de `BuildMode::Full`.
2. **Double parcours évitable** : ajouter plus tard une méthode `evaluate_all(&self, base_values, scratch)` dans `CompiledEvaluator` permettra d'obtenir contraintes + objectif + décomposition par tag en **un seul passage DAG**.
3. **Évaluation incrémentale (delta-eval)** : indispensable pour le futur solveur heuristique / recuit simulé / LNS (voir §5.2).

### 3.4 Pipeline de résolution actuel (le plus gros goulot d'étranglement architectural)

**Actuel :**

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

**Pipeline cible (Plans 3 → 5, via transition *Strangler*) :**

```
Parameters + Colloscope + SolveConfig
  └─▶ build_ir(Full) + SolveConfig::build_ir(...)             [~35-50 ms total, 100 % en IR !]
        ├─ [Transitoire Plans 3-4] ──▶ lower_to_modeler_model (1 seul build) ──▶ ancien Conductor intact
        ├─ [Export MPS dès Plan 3] ──▶ lower_to_ilp_problem (polarité complète) ──▶ .mps
        └─ [Nouveau moteur IR, Plan 4+] ──▶ IrModelDesc (binaire compact)
              └─▶ Nouveau Portfolio Natif IR (construit en parallèle)
                    ├─ Worker 1 : Moteur Heuristique / LNS / Recuit (Rust pur sur IR, et/ou Pumpkin LCG)
                    │     ├─ émet des snapshots visuels (10-20 Hz) → miniature colloscope temps réel
                    │     └─ émet les incumbents valides → warm-start pour Workers 2 & 3
                    ├─ Worker 2 : Backend ILP direct (`lower_to_ilp_problem` → CoinCBC)
                    │     ├─ warm-starté dès qu'un incumbent arrive (zéro `ilp-modeler`)
                    │     └─ fournit incumbents + borne duale (preuve d'optimalité)
                    └─ Worker 3 (optionnel / évalué sur benchmarks) : CP-SAT (OR-Tools) ou Pumpkin
                          └─ warm-starté par hints + fournit incumbents + borne duale
```

---

## 4. Points ouverts du Plan 1 et interaction avec la nouvelle vision

| Point ouvert du Plan 1 (`docs/plans/solver_revamp.md`) | État actuel | Interaction avec la nouvelle vision |
|---|---|---|
| **Plan 2 : GTK4 & Python sur `ColloscopeEvaluator`** | Non démarré (hors périmètre Plan 1) | **Priorité immédiate.** Débloque la réactivité instantanée dans l'éditeur et supprime toute la plomberie ILP de vérification. |
| **Option A (`SolveConfig::build_ir`) + `DependencyGraph` / `filter` / `objectify` dans `model-ir`** | Différé au Plan 3 (§5.3) | **Pivot du Plan 3.** Supprime le double build `ilp-modeler`, passe l'export MPS sur `lower_to_ilp_problem`, et pose le contrat unique `IrModel` en entrée du futur moteur de résolution (tout en gardant l'ancien `Conductor` intact via un seul adaptateur). |
| **Soupapes de sécurité §4** (`dirty-DAG` incrémental si `check > 15 ms` ; `WindowedBound` si `build_ir > 50 ms`) | Benchmarks Plan 1 : Hogwarts = 30 ms build / 2,15 ms check (OK) ; grosse classe 48 élèves / 30 sem. `AllWindows` = 745 ms build / 32,2 ms check (au-dessus des seuils) | **Double bénéfice majeur** : le *dirty-DAG* incrémental (et les compteurs incrémentaux sur `LinPred`) ne sert pas qu'au cas extrême de l'UI — il devient le **moteur même** de la recherche locale / recuit simulé / heuristique sur l'IR ! Quant à `WindowedBound`, il reste optionnel sauf si `AllWindows` sur 30+ semaines est courant. |
| **Ouverture `better_balancing`** (`IntMin`/`IntMax`, poids de créneaux entiers, déviations bidirectionnelles) | Primitives déjà prêtes dans `model-ir`, `eval.rs` et `ilp.rs` | Tant que le solveur heuristique s'appuie sur les primitives de `model-ir` (et non sur du code métier recodé en dur), `better_balancing` et la future **refonte de la périodicité** fonctionneront automatiquement sans réécrire le solveur ! |
| **Poids personnalisés (`todo_soft_constraint_weights.md`)** | `ObjectiveTag` et `ObjectiveWeight { num, den }` déjà en place | Permet de repondérer les critères sans reconstruire l'IR et d'afficher le détail du score par famille dans l'UI (vérification ET fenêtre solveur). |
| **Retraite d'`ilp-modeler` et migration de `rooms/constraints-rooms`** | Non démarré | Déplacée au **Plan 5**, en même temps que le retrait en bloc de l'ancien `strategies`/`Conductor` une fois le nouveau moteur IR validé. |
| **Petits polishs Step 5b** | Dédupliquer la boucle `concerned_by_gl` (`evaluator.rs` / `ir_builder.rs`) ; `debug_assert!` dans `GroupListsCore::new` | À inclure sans frais dans le Plan 2. |

---

## 5. Conception de l'architecture idéale du solveur

### 5.1 Le contrat unique : le solveur consomme `IrModel`

Au lieu que la couche application construise une matrice ILP (`ilp-modeler::Model`), la couche application (`constraints-colloscopes`) ne produit plus qu'un **`IrModel` configuré** (plus des métadonnées légères de structure : découpage en époques par semaine / liste de groupes, et éventuellement groupement des variables exclusives).

Chaque moteur de résolution consomme cet `IrModel` selon ses forces :

- **Vérificateur** → `CompiledEvaluator` (déjà fait).
- **Export MPS** → `lower_to_ilp_problem` → `collomatique_mps::generate_mps`.
- **Solveur ILP (CoinCBC)** → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
- **Solveur CP / LCG pur Rust (Pumpkin)** → `lower_to_pumpkin` (100 % Rust, compatible WASM, `Brancher` personnalisable).
- **Solveur CP-SAT (OR-Tools, optionnel)** → `lower_to_cpsat` (primitives booléennes, `OnlyEnforceIf`, `AddMin/Max/AbsEquality`, scaling entier borné).
- **Solveur Heuristique + Métaheuristique (glouton / constructif / LNS / Recuit simulé)** → directement sur `IrModel` + évaluateur incrémental (100 % Rust, compatible WASM).

### 5.2 Analyse technique de la méthode heuristique (« DLX modifié » + semaine par semaine + recuit simulé / LNS)

L'intuition proposée — *un DLX modifié où l'on choisit quelle branche non déterministe explorer en premier par heuristique, semaine par semaine, suivi de recuit simulé / amélioration locale* — est **très pertinente**, et correspond à une famille d'algorithmes bien connue en programmation par contraintes (CSP) et en *timetabling* (emplois du temps).

#### Pourquoi pas du DLX « pur », et qu'est-ce qui y ressemble exactement ?

- **DLX (Algorithm X / Dancing Links de Knuth)** est conçu pour l'**Exact Cover** : une matrice 0/1 où chaque colonne doit être couverte *exactement une fois*. Sa force vient de deux idées :
  1. L'heuristique **MRV / Fail-First** (*Minimum Remaining Values*) : brancher d'abord sur la contrainte ayant le plus petit nombre d'options encore possibles (échec immédiat dès qu'une colonne tombe à 0).
  2. Le **backtracking réversible en $O(1)$** (retirer/restaurer des choix sans copier l'état).
- Dans un colloscope, une partie du cœur structurel ressemble à de l'Exact Cover (chaque groupe doit avoir sa colle de maths dans la période, au plus un créneau simultané), **mais** la majorité des règles sont des **contraintes numériques et logiques générales** :
  - inégalités $\le / \ge$ (bornes jour/semaine, min/max groupes par créneau, rotations dures),
  - implications (`Implies`), `AvoidTwiceInARow`,
  - et surtout des **objectifs soft** (le problème n'est pas que de la faisabilité, il faut minimiser un score).

L'équivalent exact de cette idée pour des contraintes générales (exprimées en `IrModel`) combine **trois briques éprouvées** :

1. **Un propagateur de contraintes incrémental générique sur l'IR (mini-CP / FD avec undo trail)** :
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
   - **Alternative très sérieuse à un propagateur maison — Pumpkin (`ConSol-Lab/Pumpkin`, TU Delft)** : plutôt que de réécrire entièrement un propagateur CP + CDCL à la main, **Pumpkin** (solveur CP/LCG en **100 % Rust pur**, licence MIT/Apache-2.0, compatible **WebAssembly**) expose un trait `Brancher` personnalisable ! On peut ainsi lui brancher un ordonnancement par semaines/heuristique et en extraire des snapshots temps réel, tout en profitant gratuitement d'un propagateur éprouvé, de l'apprentissage de clauses de conflits (CDCL), et d'un sous-solveur de réparation ultra-rapide pour le LNS.
   - **Propriété clé** : on obtient une première solution 100 % valide en **une fraction de seconde à quelques secondes**, sans jamais lancer CoinCBC !

3. **Amélioration locale rapide : LNS (*Large Neighborhood Search*) + Recuit Simulé (*Simulated Annealing*)** :
   - Une fois une solution initiale trouvée (ou même pendant une phase qui tolère temporairement des violations dures lourdement pénalisées, type *Min-Conflicts / Tabu* si la faisabilité est très serrée) :
     - **Mouvements élémentaires (Recuit simulé / Tabu)** : déplacer une colle d'un groupe vers un autre créneau, échanger deux groupes entre deux créneaux de la même semaine, permuter deux semaines pour un groupe. Avec l'évaluateur incrémental (*dirty-DAG*), chaque mouvement s'évalue en **quelques microsecondes** → des dizaines à centaines de milliers de mouvements/seconde !
     - **LNS (*Ruin & Recreate*)** : geler 85–95 % du colloscope, libérer aléatoirement 1–2 semaines ou 1–2 matières (ou les zones qui concentrent le plus gros score de pénalité grâce aux `ObjectiveTag` !), et ré-optimiser ce petit sous-problème en quelques millisecondes (par le mini-backtracker ou un micro-appel ILP/CP-SAT). En *timetabling*, **LNS guidé par les pénalités** est souvent l'algorithme le plus efficace au monde pour descendre très vite près de l'optimum.

> **Point de vigilance anti-divergence** : parce que le propagateur incrémental et l'évaluateur delta lisent directement les structures de `IrModel`, il n'y a **aucune règle métier dupliquée** dans le solveur heuristique. Toute nouvelle contrainte ajoutée dans `ir_builder` (`better_balancing`, nouvelle périodicité, nouvelle règle d'appariement) est immédiatement comprise et respectée !

### 5.3 ILP (CoinCBC), Pumpkin (CP pur Rust) & CP-SAT : le portfolio cible et l'horizon Web/WASM

Une fois le solveur heuristique opérationnel, le rôle des solveurs exacts change radicalement : ils n'ont plus besoin de « ruser » pendant 5 minutes pour trouver une première solution faisable (raison d'être historique de `NoObjective`, `NoObjectiveStarter`, `Fuzzy`, `FindClosest` et `Incremental` ILP).

Le **portfolio cible** devient simple, lisible et complémentaire :

| Moteur | Force principale | Limites & rôle dans le portfolio |
|---|---|---|
| **1. Heuristique + LNS / Recuit simulé** (Rust pur sur `IrModel`, potentiellement couplé à **Pumpkin** pour la réparation LNS / recherche guidée) | Vitesse fulgurante (1re solution rapide, descente rapide), **zéro C++ / 100 % compatible WASM**, visualisation live riche | Trouve la 1re solution et améliore rapidement l'incumbent ; **alimente en warm-start / hints** les solveurs exacts |
| **2. ILP direct — CoinCBC** (`lower_to_ilp_problem` → `collo-cbc`) | Très fort sur les objectifs linéaires additifs, bonnes heuristiques primales intégrées, et **bornes duales** (prouve l'optimalité) | Backend ILP de référence ; part du warm-start heuristique, cherche l'optimum global et fait monter la borne inférieure |
| **3. CP / LCG — Pumpkin (Rust pur) et/ou CP-SAT (OR-Tools)** | Excellent sur les problèmes combinatoires booléens/entiers, prouve aussi l'infaisabilité/optimalité | **Pumpkin** : 100 % Rust, WASM natif, `Brancher` custom, mais API `0.5.x`, domaines `i32` (scaling d'objectif à soigner) et pas de relaxation LP ni de portfolio multithread intégré. **OR-Tools CP-SAT** : très puissant (LP interne + LNS parallèle + `AddHint`), mais packaging C++ lourd et hors WASM. À arbitrer sur benchmarks réels. |

*Note terrain sur HiGHS vs CoinCBC* : malgré sa bonne réputation générale, les tests réels effectués sur des problèmes Collomatique montrent que **HiGHS est systématiquement plus lent que CoinCBC** (les heuristiques primales de CoinCBC concluent beaucoup plus vite là où le branch-and-cut de HiGHS peine à trouver une solution). **HiGHS n'est donc pas prioritaire** : CoinCBC reste le backend ILP par défaut. HiGHS ne sera éventuellement réévalué que beaucoup plus tard, soit *avec warm-start* (là où la faiblesse primale compte moins), soit pour un besoin spécifique de compilation **Web / Emscripten**.

*Horizon Web / WebAssembly* : le duo **moteur heuristique / LNS en Rust pur + Pumpkin en Rust pur** sur `generic/model-ir` présente un avantage stratégique majeur : zéro dépendance C/C++, compilation directe vers `wasm32` dans un Web Worker, donnant dans un futur portage navigateur la vérification instantanée, la résolution rapide et la visualisation miniature en direct.

*Note sur la preuve d'infaisabilité et d'optimalité* : un solveur heuristique/recuit ne peut jamais prouver qu'une solution est `OPTIMAL` ni qu'un problème est `INFEASIBLE`. Garder au moins un solveur exact (CoinCBC et/ou CP-LCG/CP-SAT) dans le portfolio est donc indispensable pour ces deux garanties.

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
   - Il conserve en mémoire l'état courant exploré (ou un *atomic/lock-free* ou simple compteur horodaté) et n'envoie un `VisualSnapshot` sur le canal RPC qu'à **10 à 20 Hz maximum** (toutes les 50–100 ms, sur le même modèle que `ProgressThrottle` déjà présent dans `generic/rpc-engine/src/lib.rs`).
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

### Plan 2 — Grand ménage & vérification instantanée dans GTK4 & Python (Priorité immédiate)

**Objectif** : nettoyer le code existant en retirant l'ILP partout où il n'a plus lieu d'être, **sans ajouter de nouvelles fonctionnalités** — et récolter immédiatement la vérification quasi instantanée dans GTK4 et Python.

- **Étape 2.1 — Petits polishs dans `constraints-colloscopes`** :
  - Factoriser la boucle `concerned_by_gl` dupliquée entre `evaluator.rs` et `ir_builder.rs` + `debug_assert!` dans `GroupListsCore::new`.
- **Étape 2.2 — Migration de la vérification temps réel dans GTK4 (et suppression du code mort)** :
  - Dans `colloscopes/gtk4/src/editor/colloscope.rs` :
    - Supprimer `IlpProblem`, `IlpRepr`, `ReprControl`, `ComputationArtifact`, `InflightComputation`, le debounce 500 ms et `SolverSubprocess`.
    - Remplacer par un cache `(Parameters, Arc<ColloscopeEvaluator>)` + `ColloscopeEvalScratch` (`BuildMode::CheckerOnly`).
    - Édition du colloscope ou des groupes → ré-évaluation immédiate (~2 ms) sans reconstruire l'IR.
    - Édition de `Parameters` → reconstruction légère de `ColloscopeEvaluator` off-thread (~30 ms sur Hogwarts) avec génération séquentielle (ou debounce très court).
  - Dans `blame_dialog.rs` :
    - Supprimer les états obsolètes (`Debouncing`, `RecomputingWarnings`) ainsi que le bouton terminal / log CBC 10 000 lignes.
  - Dans `editor.rs` et `advanced_tools.rs` :
    - Supprimer `ColloscopeOutput::UpdateIlpProblem` et `IlpProblemInfo` (remplacer si souhaité par 2 compteurs IR légers issus du `ColloscopeEvaluator`, ou retirer les lignes ILP).
    - Débloquer le bouton **Exporter le problème ILP (MPS)** pour qu'il ne dépende plus d'un build ILP de fond.
- **Étape 2.3 — Migration de la vérification Python (`ColloscopeModel::blame`)** :
  - Remplacer le `SolverSubprocess` dans `colloscopes/python/src/model.rs::blame` par une évaluation en mémoire via `ColloscopeEvaluator` (plus vérification directe des `Fixed` pins de `SolveConfig`, en 0 sous-processus).
  - Mettre à jour les tests Python (`colloscopes/python/tests/module.rs`).
- **Étape 2.4 — Suppression du code devenu mort** :
  - Retirer `merge_minimal_blame` (et vérifier si `GroupListViolation` peut être simplifié ou gardé tel quel pour `config_dialog.rs`).
  - Validation complète `cargo test --workspace`.

---

### Plan 3 — `SolveConfig::build_ir`, Export MPS direct & frontière propre vers l'ancien solveur

**Objectif** : monter le filtrage et l'objectification au niveau de `generic/model-ir` pour supprimer le double build `ilp-modeler`, passer l'export MPS sur `lower_to_ilp_problem`, et placer une frontière unique (`ConfiguredIrModel`) devant l'ancien `Conductor`/`strategies` **sans réécrire celui-ci** (approche *Strangler*).

- **Étape 3.1 — Transformations manquantes & sérialisation dans `generic/model-ir`** :
  - Implémenter `DependencyGraph` (empreinte des variables de base pour chaque extra et chaque contrainte, calculée en une passe topologique).
  - Implémenter `IrModel::filter` (filtrage de contraintes / objectifs avec élagage des extras morts).
  - Implémenter l'objectification au niveau IR (transformation de contraintes `Linear` en pénalités `MaxZero`/`Abs` + termes d'objectif).
  - Implémenter `IrModelDesc` (sérialisation compacte de `IrModel`, prête pour le Plan 4).
- **Étape 3.2 — `SolveConfig::build_ir` (Option A) & Export MPS direct** :
  - Réécrire `SolveConfig` dans `colloscopes/constraints-colloscopes/src/config.rs` pour produire directement un `ConfiguredIrModel` (`build_ir` → `specialize_for_fixed_group_lists` → `filter` + `specialize(pins)` + anchors L1 + objectification cross-period).
  - Brancher l'export MPS (GTK4 `advanced_tools/mps.rs` et Python `export_mps`) sur `SolveConfig::build_ir` → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
  - Garder un unique pont `SolveConfig::build_model` = `build_ir` → `lower_to_modeler_model` (un seul build `ilp-modeler` au lieu de deux !) pour alimenter l'ancien `Conductor`/`strategies` sans toucher à `generic/strategies`, `run_solver.rs`, ni aux 7 panneaux de stratégies.
  - Supprimer les anciens `build_model` / `build_model_with_log` de `builder.rs` devenus redondants.

---

### Plan 4 — Nouveau moteur de résolution natif IR (construit en parallèle) & Miniature temps réel

**Objectif** : construire le nouveau moteur de résolution directement sur `IrModel` **à côté** de l'ancien `Conductor`, sans hériter de la dette de `generic/strategies`, pour pouvoir benchmarker et valider sur les vrais documents avant de basculer.

- **Étape 4.1 — Évaluateur incrémental dans `generic/model-ir` & prototype **Pumpkin**** :
  - Ajouter `CompiledEvaluator::evaluate_all` et l'évaluation incrémentale (`IncrementalEvaluator` : graphe inversé, compteurs de sommes linéaires, *dirty propagation*, delta-score en $O(\text{deg})$) avec tests différentiels stricts contre `CompiledEvaluator`.
  - Prototyper et benchmarker `IrModel → Pumpkin` (`ConSol-Lab/Pumpkin`, pure Rust / WASM) sur `examples/hogwarts.collomatique` et la grosse classe (faisabilité pure, brancher par époques, réparation LNS de 1–2 semaines, scaling `i32` des `ObjectiveWeight`).
- **Étape 4.2 — Nouveau moteur heuristique + LNS / Recuit simulé + ILP CoinCBC direct** :
  - Construire le nouveau moteur natif IR (nouvelle crate dédiée consommant `IrModelDesc`) combinant :
    1. **Recherche constructive + amélioration locale (LNS / Recuit simulé)** (s'appuyant sur l'évaluateur incrémental et, selon résultats de l'Étape 4.1, soit un propagateur mini-CP/undo-trail maison, soit un `Brancher` / réparateur Pumpkin) — 100 % Rust pur, compatible WASM.
    2. **Worker ILP CoinCBC direct** via `lower_to_ilp_problem` (zéro `ilp-modeler`, polarité complète, warm-starté en continu par les incumbents heuristiques, sans passes CBC de reconstruction d'extras).
  - Comparer systématiquement le nouveau moteur à l'ancien `Conductor` sur les documents réels (temps à la 1re solution, qualité du score à 2 s / 10 s / 60 s, preuve d'optimalité).
- **Étape 4.3 — Streaming de snapshots & Miniature temps réel dans GTK4** :
  - Ajouter un canal de snapshots visuels throttlés (10–20 Hz, valeurs de base compactes + métadonnées de phase/semaine/conflits/score) dans le nouveau protocole RPC.
  - Implémenter le widget `colloscope_minimap` (`gtk::DrawingArea` / `Snapshot`) dans la fenêtre de résolution, avec bascule « Exploration en direct » / « Meilleure solution ».

---

### Plan 5 — Bascule complète, CP-SAT (optionnel) & suppression de l'ancien système

**Objectif** : remplacer définitivement l'ancien moteur de résolution, nettoyer tout l'héritage `ilp-modeler`, et évaluer les backends exacts additionnels.

- **Étape 5.1 — Bascule de GTK4 & Python sur le nouveau moteur IR** :
  - Remplacer les anciens panneaux des 6 stratégies ILP et le `ConductorStrategy` historique par la nouvelle interface de portfolio simple (Heuristique + LNS // CoinCBC // CP optionnel).
  - Supprimer d'un bloc l'ancien `generic/strategies`, les anciens messages `ModelDesc` de `rpc`/`subprocesses`/`rpc-engine`, et `lower_to_modeler_model`.
- **Étape 5.2 — Migration de `rooms/constraints-rooms` & suppression d'`ilp-modeler`** :
  - Traduire les ~10 petits builders de `rooms/constraints-rooms` vers `generic/model-ir` (et faire bénéficier `rooms --check` de `CompiledEvaluator`).
  - Supprimer les crates `generic/ilp-modeler` et `generic/ilp-modeler-derive` du workspace.
- **Étape 5.3 — Backends exacts additionnels (selon besoin et benchmarks)** :
  - **CP-SAT (OR-Tools)** : si les benchmarks montrent qu'un solveur CP-SAT avec LP interne et LNS parallèle apporte un gain décisif face à Pumpkin + CoinCBC, trancher le packaging C++ multiplateforme et implémenter `lower_to_cpsat(&IrModel)` avec `AddHint`.
  - **HiGHS** (basse priorité) : uniquement si réévalué positivement *avec warm-start* ou pour un besoin spécifique de compilation Emscripten/WASM.

---

### Chantiers métier orthogonaux (débloqués par l'IR, planifiables librement)

Ces évolutions s'intègrent directement dans `ir_builder` et profitent automatiquement de l'évaluateur instantané et de tous les solveurs :

- **Qualité des groupes de colle (chantier de réflexion métier + unification dans `IrModel`)** : formaliser un objectif pertinent de découpage en groupes (voir §5.4) et l'intégrer dans `IrModel`, unifiant ainsi génération autonome de groupes (`greedy-groups`), initialisation du solveur heuristique et optimisation globale.
- **Unification de l'équilibrage (`better_balancing`)** : implémentation de `docs/plans/balancing_unification_design.md` (primitives `IntMin`/`IntMax` déjà prêtes dans `model-ir`).
- **Refonte de la périodicité** : nouvelles contraintes de fenêtres/espacements dans `ir_builder/periodicity.rs`.
- **Personnalisation des poids des contraintes soft (`todo_soft_constraint_weights.md`)** : exploitation directe des `ObjectiveTag` déjà en place.
