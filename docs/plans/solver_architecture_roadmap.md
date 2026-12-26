# Rapport d'architecture et feuille de route (`solver_revamp`)

*Date : 26 décembre 2026 — État de référence : branche `solver_revamp` (commit `4bbc5a54`, rebasée sur `dev` `6a7dac7d`).*

### État d'avancement global

| Phase | Document détaillé | Statut |
|---|---|---|
| **Plan 1** — Socle `generic/model-ir`, `CompiledEvaluator`, `lower_to_ilp_problem`, `ir_builder`, `group_list_checker` | `docs/plans/solver_revamp.md` | ✅ Terminé |
| **Plan 2** — Grand ménage & vérification instantanée en mémoire dans GTK4 (~2 ms) & Python | `docs/plans/plan2_instant_verification_cleanup.md` | ✅ Terminé |
| **Plan 3** — `SolveConfig::build_ir`, `DependencyGraph`/`filter`/`objectify`/`IrModelDesc`, Export MPS direct, frontière `ConfiguredIrModel` | `docs/plans/plan3_solve_config_ir.md` | ✅ Terminé |
| **Plan 4** — Solveur heuristique incrémental (par époques) + Miniature temps réel (nouveau bouton dédié) | *À rédiger* | ⏳ Prochaine étape |
| **Plan 5** — Backend CoinCBC direct sur `IrModel` (+ warm-start) | *À rédiger* | 📋 Planifié |
| **Plan 6** — Bascule complète & suppression de l'ancien moteur (`strategies`, `lower_to_modeler_model`) | *À rédiger* | 📋 Planifié |

Ce document conserve l'analyse d'origine post-Plan 1 (sections 1 à 4, annotées de ce qui a été réglé aux Plans 2 et 3), puis présente l'architecture cible (section 5) et la feuille de route à jour (section 6).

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
| `generic/model-ir` (noyau, arène CSR, DFS, bornes, `specialize`, `DependencyGraph`, `filter`, `objectify`, `IrModelDesc`) | IR déclarative générique, source unique de vérité | **Pérenne** — complet (Plans 1 & 3 ✅) |
| `generic/model-ir/src/eval.rs` (`CompiledEvaluator`, `EvalScratch`) | Évaluateur exact en `i64` : contraintes, `MinimalBlame`, `reconstruct_extras`, `eval_objective`, `eval_objective_by_tag` | **Pérenne** — en production dans GTK4 & Python (~2 ms sur Hogwarts) |
| `generic/model-ir/src/ilp.rs` (`lower_to_ilp_problem`) + `polarity.rs` | Compilateur pur `IrModel → collomatique_ilp::Problem` avec analyse de polarité complète (0 binaire sur `MaxZero`/`Abs`/`IntMin`/`IntMax` monotones) | **Pérenne** — en production sur l'export MPS (Plan 3 ✅) ; prêt pour le backend CoinCBC direct (Plan 5) |
| `colloscopes/constraints-colloscopes/src/ir_builder.rs` + `ir_builder/*` + `config.rs` (`SolveConfig::build_ir`) | Traduction canonique `Parameters → ColloscopeIrModel → ConfiguredIrModel` | **Pérenne** — source unique de vérité métier (Plans 1 & 3 ✅) |
| `colloscopes/constraints-colloscopes/src/evaluator.rs` (`ColloscopeEvaluator`, `ConfiguredColloscopeEvaluator`, `GroupListsCore`) | Vérification complète + listes de groupes + calcul du score/tags sans reconstruction d'IR sur édition | **Pérenne** — en production dans GTK4 & Python (Plans 2 & 3 ✅) |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | Façade historique de vérification des groupes (délègue à `GroupListsCore`) | **Pérenne / simplifiable** (déjà unifié sur l'IR) |
| `generic/ilp` + `generic/collo-cbc` | Représentation matricielle ILP et binding CoinCBC | **Pérenne** (backend ILP de référence ; CoinCBC reste prioritaire devant HiGHS au vu des résultats terrain) |
| `generic/mps` | Sérialisation d'un `collomatique_ilp::Problem` vers `.mps` | **Pérenne** (outil de diagnostic/benchmark externe) |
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

### 2.3 Éléments transitoires — approche *Strangler* (Plans 3 → 6)

Plutôt que de migrer tout l'ancien `generic/strategies` (et ses 7 panneaux GTK4) sur l'IR *pour ensuite le remplacer*, on adopte une **stratégie Strangler** :
- Au **Plan 3** (✅ terminé), `SolveConfig::build_ir` a posé la frontière unique `ConfiguredIrModel` devant l'ancien moteur de résolution (qui reste intact via un unique pont `SolveConfig::build_model` / `ColloscopeModel::legacy_model`).
- Aux **Plans 4 et 5**, le nouveau moteur natif IR (heuristique + miniature, puis CoinCBC direct) est construit **en parallèle**, déclenché par un petit bouton dédié à côté de *Générer le colloscope*.
- Au **Plan 6**, l'ancien bouton et tout le bloc `strategies` sont retirés d'un seul coup, et le nouveau bouton devient le bouton principal.

| Emplacement | Élément | Rôle transitoire & moment de retrait |
|---|---|---|
| `colloscopes/constraints-colloscopes/src/builder.rs` & `config.rs` | `build_model`, `build_model_with_log`, double build `ilp-modeler` dans `SolveConfig::build_model` | ✅ **Fait au Plan 3** (`SolveConfig::build_ir` + export MPS direct via `lower_to_ilp_problem` ; il ne reste que le pont unique `SolveConfig::build_model`). |
| `generic/model-ir/src/ilp.rs` | `lower_to_modeler_model` / `lower_to_modeler_model_with_log` + dépendance `generic/model-ir → collomatique-ilp-modeler` | Point de couture conservé jusqu'au **Plan 6** uniquement pour alimenter l'ancien `Conductor`/`strategies` sans y toucher. |
| `generic/strategies` | `ConductorStrategy`, ses 6 sous-stratégies ILP (`Incremental`, `NoObjective`, `FindClosest`, `Fuzzy`, etc.), `ModelDesc`, passes `reconstruction_problem` | Laissé **intact** pendant les Plans 4–5 pour servir de référence/fallback ; remplacé puis supprimé au **Plan 6** une fois le nouveau moteur IR validé. |
| `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` | `InitMsg::RunStrategy` portant `ModelDesc`, `InitMsg::SolveIlp` | Le nouveau moteur IR introduira son propre canal (`IrModelDesc` + snapshots visuels) en parallèle au **Plan 4**, puis les anciens messages `ModelDesc` seront retirés au **Plan 6**. |
| `generic/ilp-modeler` + `generic/ilp-modeler-derive` + `rooms/*` | Ancien modeleur ILP et projet annexe `rooms/` | **Hors périmètre** : `rooms/` est un code de référence/prototype gelé sur lequel on ne passe pas de temps. Collomatique n'en dépendra plus du tout au **Plan 6** ; le retrait éventuel d'`ilp-modeler` du workspace est relégué en piste annexe. |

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

**Pipeline cible (Plans 4 → 6, via transition *Strangler*) :**

```
Parameters + Colloscope + SolveConfig
  └─▶ SolveConfig::build_ir(...)                              [~115 ms sur Hogwarts, 100 % en IR — ✅ Plan 3]
        ├─ [Transitoire Plans 3-5] ──▶ lower_to_modeler_model (1 seul build) ──▶ ancien Conductor intact
        ├─ [Export MPS ✅ Plan 3]  ──▶ lower_to_ilp_problem (polarité complète) ──▶ .mps
        └─ [Nouveau moteur IR, Plans 4-5] ──▶ IrModelDesc (construit en parallèle)
              ├─ Plan 4 : Moteur Heuristique incrémental (par époques, Rust pur sur IR)
              │     ├─ émet des snapshots visuels (10-20 Hz) → miniature colloscope temps réel
              │     └─ émet les solutions valides trouvées
              ├─ Plan 5 : Backend ILP direct (`lower_to_ilp_problem` → CoinCBC)
              │     ├─ warm-starté dès qu'un incumbent arrive (zéro `ilp-modeler`)
              │     └─ fournit incumbents + borne duale (preuve d'optimalité)
              └─ Pistes annexes (plus tard, hors chemin critique) :
                    ├─ Amélioration locale (LNS / Recuit simulé + dirty-DAG si besoin mesuré)
                    └─ Backends CP/ILP additionnels : Pumpkin (Rust/WASM), CP-SAT, HiGHS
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
| **Retraite d'`ilp-modeler` et sort de `rooms/`** | `rooms/` hors périmètre (code de référence gelé) | Au **Plan 6**, Collomatique et `generic/model-ir` n'auront plus aucune dépendance envers `ilp-modeler`. On ne touche pas à `rooms/` pour l'instant (piste annexe). |
| **Petits polishs Step 5b** | ✅ **Terminé (Plan 2)** | `concerned_by_gl` factorisé et `debug_assert!` ajouté dans `GroupListsCore::new`. |

---

## 5. Conception de l'architecture idéale du solveur

### 5.1 Le contrat unique : le solveur consomme `IrModel`

Au lieu que la couche application construise une matrice ILP (`ilp-modeler::Model`), la couche application (`constraints-colloscopes`) ne produit plus qu'un **`IrModel` configuré** (plus des métadonnées légères de structure : découpage en époques par semaine / liste de groupes, et éventuellement groupement des variables exclusives).

Chaque moteur de résolution consomme cet `IrModel` selon ses forces :

- **Vérificateur** → `CompiledEvaluator` (✅ déjà fait et instantané en production ~2 ms).
- **Export MPS** → `lower_to_ilp_problem` → `collomatique_mps::generate_mps` (✅ déjà fait).
- **Solveur Heuristique incrémental par époques** (Plan 4) → directement sur `IrModel` (100 % Rust, compatible WASM), observé en direct via la miniature temps réel.
- **Solveur ILP direct — CoinCBC** (Plan 5) → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
- **Pistes annexes / futures (hors chemin critique)** : amélioration locale (LNS / recuit simulé, avec évaluateur incrémental *dirty-DAG* uniquement si le profilage le justifie), **Pumpkin** (CP/LCG pur Rust / WASM), **CP-SAT** (OR-Tools), **HiGHS**.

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

#### Extensions ultérieures possibles (hors Plan 4 — à n'envisager qu'après retour terrain)

- **Amélioration locale (LNS *Ruin & Recreate* / Recuit Simulé) + évaluateur incrémental (*dirty-DAG*)** :
  - L'UI n'a **aucun** besoin d'un évaluateur incrémental (`CompiledEvaluator` à ~2 ms est déjà instantané).
  - Un `IncrementalEvaluator` (*dirty-DAG* recalculant un delta-score en quelques microsecondes au lieu de 2 ms) ne deviendra pertinent que **si** l'on ajoute plus tard du recuit simulé / recherche locale effectuant des dizaines de milliers de petits mouvements par seconde (ou si le profilage du moteur heuristique en montre le besoin).
  - De même, le LNS (libérer 1–2 semaines ou matières pénalisées et ré-optimiser) pourra venir en prolongement une fois la recherche par époques validée visuellement.

> **Point de vigilance anti-divergence** : parce que le moteur heuristique lit directement les structures de `IrModel`, il n'y a **aucune règle métier dupliquée**. Toute nouvelle contrainte ajoutée dans `ir_builder` (`better_balancing`, nouvelle périodicité, nouvelle règle d'appariement) est immédiatement comprise et respectée !

### 5.3 CoinCBC direct (Plan 5) & pistes de solveurs annexes (Pumpkin, CP-SAT, HiGHS)

Une fois le moteur heuristique incrémental validé et observé grâce à la miniature, le **Plan 5** branche **CoinCBC directement sur `lower_to_ilp_problem`** (zéro `ilp-modeler`, polarité complète, warm-start à partir des solutions heuristiques, plus aucune passe CBC de reconstruction d'extras). Le rôle de CoinCBC devient alors beaucoup plus simple : il n'a plus besoin des 6 stratégies historiques (`NoObjective`, `Fuzzy`, `FindClosest`, `Incremental` ILP…) pour trouver une première solution, et se concentre sur l'optimisation globale et la preuve d'optimalité / d'infaisabilité.

| Moteur | Horizon | Force principale & rôle |
|---|---|---|
| **1. Heuristique incrémentale par époques** (Rust pur sur `IrModel`) | **Plan 4** (cœur) | 1re solution rapide, 100 % Rust / compatible WASM, visualisation live dans la miniature ; alimente CoinCBC en warm-start |
| **2. ILP direct — CoinCBC** (`lower_to_ilp_problem` → `collo-cbc`) | **Plan 5** (cœur) | Backend exact de référence (meilleures heuristiques primales que HiGHS sur les problèmes Collomatique) ; bornes duales et preuve d'optimalité / d'infaisabilité |
| **3. Pumpkin** (CP/LCG pur Rust, `ConSol-Lab/Pumpkin`) | **Annexe (plus tard)** | 100 % Rust, WASM natif, `Brancher` custom ; intéressant à explorer plus tard pour un portage Web/WASM ou comme réparateur CP, mais hors périmètre immédiat (API `0.5.x`, domaines `i32`, pas de relaxation LP) |
| **4. CP-SAT** (OR-Tools) & **HiGHS** | **Annexe (optionnel)** | **CP-SAT** : très puissant mais packaging C++ lourd et hors WASM. **HiGHS** : systématiquement plus lent que CoinCBC sur les essais terrain ; basse priorité (à reconsidérer uniquement avec warm-start ou pour un besoin Emscripten/WASM) |

*Note sur la preuve d'infaisabilité et d'optimalité* : un solveur heuristique ne peut pas prouver qu'une solution est `OPTIMAL` ni qu'un problème est `INFEASIBLE` (au sens global). Garder CoinCBC dans le moteur cible (Plan 5) reste donc indispensable pour ces deux garanties.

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

### Plan 4 — Solveur heuristique incrémental (par époques) & Miniature temps réel

**Objectif** : construire et expérimenter un premier moteur de résolution heuristique incrémental directement sur `IrModel` **en parallèle** de l'ancien solveur, accompagné dès le départ d'une **miniature temps réel** (et d'infos de debug) pour observer son exploration sur des documents réels et juger de la pertinence de la piste avant d'aller plus loin.

- **Étape 4.1 — Noyau du moteur heuristique incrémental sur `IrModel`** :
  - Créer la nouvelle crate dédiée consommant `IrModel` / `IrModelDesc` (100 % Rust pur, zéro dépendance à `generic/strategies` ou `ilp-modeler`).
  - Implémenter la recherche constructive par époques (semaine par semaine) avec propagation légère + undo trail, choix heuristique des branches (variables + valeurs guidées par l'objectif de l'époque) et backtracking / retours arrière entre époques.
  - Valider l'exactitude des solutions produites contre `ConfiguredColloscopeEvaluator` et tester en CLI / tests d'intégration sur `examples/hogwarts.collomatique` et les exemples du dépôt.
- **Étape 4.2 — Câblage GTK4 (petit bouton dédié) & Miniature temps réel** :
  - Ajouter un **petit bouton dédié à côté de « Générer le colloscope »** dans l'interface GTK4, ouvrant le panneau de configuration et d'exécution du nouveau solveur (sans toucher au bouton ni aux panneaux de l'ancien solveur).
  - Transporter des snapshots visuels compacts throttlés (10–20 Hz : valeurs de base + époque courante, violations, score, nœuds explorés / backtracks) depuis le worker vers GTK4.
  - Implémenter le widget `colloscope_minimap` (`gtk::DrawingArea` / `gtk::Snapshot`) + un bandeau léger de debug dans la fenêtre du nouveau solveur, avec bascule « Exploration en direct » / « Meilleure solution » et possibilité d'appliquer la solution trouvée au document.

---

### Plan 5 — Backend CoinCBC direct sur `IrModel` & Warm-start

**Objectif** : une fois la piste heuristique observée et validée via la miniature, ajouter le backend exact CoinCBC natif IR dans le nouveau solveur, sans plus jamais passer par `ilp-modeler`.

- **Étape 5.1 — Worker CoinCBC direct via `lower_to_ilp_problem`** :
  - Brancher CoinCBC directement sur `ConfiguredIrModel → lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`, aucune passe CBC de reconstruction d'extras puisque `CompiledEvaluator` évalue le score en ~2 ms).
  - Alimenter la miniature et la fenêtre du nouveau solveur avec les incumbents et la borne duale de CoinCBC.
- **Étape 5.2 — Couplage Heuristique → CoinCBC (warm-start) & comparatif** :
  - Transmettre les incumbents trouvés par le moteur heuristique en *warm-start* à CoinCBC (et permettre de choisir dans le panneau : Heuristique seule, CoinCBC seul, ou les deux ensemble).
  - Comparer systématiquement le nouveau moteur à l'ancien `Conductor` sur les documents réels (temps à la 1re solution, qualité du score à 2 s / 10 s / 60 s, preuve d'optimalité).

---

### Plan 6 — Bascule complète & suppression de l'ancien moteur de résolution

**Objectif** : remplacer définitivement l'ancien solveur dans Collomatique et nettoyer toute la dette transitoire.

- **Étape 6.1 — Bascule GTK4 & Python** :
  - Dans GTK4 : retirer l'ancien bouton *Générer le colloscope* et les anciens panneaux des 6 stratégies ILP ; promouvoir le bouton du nouveau solveur en bouton principal.
  - Dans Python (`colloscopes/python`) : basculer `ColloscopeModel::solve` sur le nouveau moteur IR et retirer `legacy_model`.
- **Étape 6.2 — Suppression de l'ancien moteur dans Collomatique** :
  - Supprimer d'un bloc `generic/strategies`, les anciens messages `ModelDesc` de `generic/rpc` / `generic/subprocesses` / `generic/rpc-engine`, `SolveConfig::build_model`, et `lower_to_modeler_model` (ainsi que la dépendance `generic/model-ir → collomatique-ilp-modeler`).
  - À l'issue du Plan 6, aucun composant de `colloscopes/*` ni `generic/model-ir` ne dépend plus de `generic/ilp-modeler`.

---

### Pistes annexes & chantiers futurs (hors chemin critique)

Ces sujets sont volontairement **sortis de la feuille de route principale** afin de garder des plans courts et ciblés. Ils pourront être explorés indépendamment si le besoin s'en fait sentir :

- **Amélioration locale (LNS / Recuit simulé) & évaluateur incrémental (*dirty-DAG*)** :
  - L'évaluation UI est déjà instantanée (~2 ms avec `CompiledEvaluator`) ; un évaluateur incrémental (*dirty-DAG*) n'a d'intérêt que si l'on décide ultérieurement d'ajouter une recherche locale / recuit simulé à très haute fréquence (ou si le profilage du solveur heuristique révèle un goulot).
- **Backends de résolution annexes (CP / ILP alternatifs)** :
  - **Pumpkin** (`ConSol-Lab/Pumpkin`, CP/LCG pur Rust, compatible WASM) : piste intéressante plus tard pour un éventuel portage Web/WASM ou un solveur CP sans C++.
  - **CP-SAT** (OR-Tools) : puissant mais packaging C++ lourd et hors WASM ; uniquement si un besoin concret se présente face à Heuristique + CoinCBC.
  - **HiGHS** : basse priorité au vu des résultats terrain (plus lent que CoinCBC sans warm-start) ; à reconsidérer uniquement avec warm-start ou pour un besoin Emscripten/WASM.
- **Sort de `rooms/` et retrait éventuel de `generic/ilp-modeler` du workspace** :
  - `rooms/` est un code prototype/référence gelé sur lequel on ne passe pas de temps pour l'instant. On ne touchera à `rooms/constraints-rooms` (pour supprimer les crates `generic/ilp-modeler` et `generic/ilp-modeler-derive` du workspace) que si/quand ce sera utile.
- **Chantiers métier orthogonaux (débloqués par l'IR, planifiables librement)** :
  - **Qualité des groupes de colle** (chantier de réflexion métier + unification dans `IrModel`, voir §5.4).
  - **Unification de l'équilibrage (`better_balancing`)** : `docs/plans/balancing_unification_design.md`.
  - **Refonte de la périodicité** : nouvelles contraintes dans `ir_builder/periodicity.rs`.
  - **Personnalisation des poids des contraintes soft** (`todo_soft_constraint_weights.md`), via `ObjectiveTag`.
