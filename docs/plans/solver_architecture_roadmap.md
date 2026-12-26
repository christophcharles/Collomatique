# Rapport d'architecture et feuille de route post-Plan 1 (`solver_revamp`)

*Date : 26 décembre 2026 — État de référence : branche `solver_revamp` (commit `2f0ac611`, rebasée sur `dev` `6a7dac7d`).*

Ce document dresse :

1. **L'état des lieux exact** du code après l'achèvement du Plan 1 (`docs/plans/solver_revamp.md`) : où vit encore l'ancienne architecture ILP, ce qui est pérenne, ce qui est transitoire et ce qui est déjà caduc.
2. **L'analyse détaillée de chaque pipeline actuel** (vérification GTK4, vérification Python, évaluation de score, résolution, export MPS) et de ses goulots d'étranglement.
3. **Le bilan des points ouverts du Plan 1** et leur articulation avec la nouvelle vision (solveur heuristique/DLX-CSP + LNS/recuit simulé, ILP direct, CP-SAT, portfolio avec warm-start, et visualisation miniature en temps réel).
4. **L'architecture cible** et un **plan d'action découpé en phases et étapes autonomes** (Plans 2 à 5+).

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
| `generic/ilp` + `generic/collo-cbc` | Représentation matricielle ILP et binding CoinCBC | **Pérenne** (un des backends de résolution, aux côtés de futurs HiGHS / CP-SAT) |
| `generic/mps` | Sérialisation d'un `collomatique_ilp::Problem` vers `.mps` | **Pérenne** (outil de diagnostic/benchmark externe) |
| `colloscopes/greedy-groups` | Heuristique gloutonne autonome de remplissage des listes de groupes | **Pérenne** (complémentaire de la résolution) |

### 2.2 Éléments caducs — à supprimer ou simplifier dès le Plan 2

| Emplacement | Élément | Pourquoi il est caduc |
|---|---|---|
| `colloscopes/gtk4/src/editor/colloscope.rs` | `DEBOUNCE_DURATION` (500 ms), `IlpProblem`, `IlpRepr`, `ReprControl`, `ComputationArtifact`, `InflightComputation::{IlpProblem, IlpRepr}`, `launch_ilp_problem`, `launch_ilp_repr`, `kill_inflight_repr` | Tout cet échafaudage n'existait que parce que la vérification prenait ~2 s et lançait un sous-processus CoinCBC non interruptible. `ColloscopeEvaluator` vérifie Hogwarts en **~2 ms** en mémoire (0 ms de build IR sur édition de colloscope/groupes ; ~30 ms de build IR uniquement quand `Parameters` change). |
| `colloscopes/gtk4/src/editor/colloscope/blame_dialog.rs` | Bouton terminal + `DebugView` de 10 000 lignes + états `Debouncing` / `ComputingConstraints` / `RecomputingWarnings` | Le log CBC par édition n'a plus de sens sans solveur de vérification. (Si souhaité, on peut garder un petit résumé discret de timing/taille IR ou simplement supprimer la vue debug de ce dialogue.) |
| `colloscopes/gtk4/src/editor.rs` & `advanced_tools.rs` | `ColloscopeOutput::UpdateIlpProblem`, `EditorInput::UpdateIlpProblem`, `IlpProblemInfo` (`Variables ILP` / `Contraintes ILP`), condition `model.ilp_info.is_some()` sur le bouton *Exporter MPS* | Aucune raison de construire un problème ILP en tâche de fond juste pour 2 compteurs dans *Outils avancés*. On peut remplacer ces compteurs par des statistiques IR légères (issues du `ColloscopeEvaluator` caché) — ou les calculer uniquement à la demande — et rendre *Exporter MPS* toujours actif dès qu'un document est ouvert. |
| `colloscopes/python/src/model.rs` | `SolverSubprocess` + boucle `recv_timeout(100ms)` + `check_signals` + `engine=` dans `ColloscopeModel::blame` | Plus besoin d'un processus externe ni de CoinCBC pour vérifier un colloscope. (`engine` et `on_log` peuvent être dépréciés ou gardés en no-op le temps d'une transition si l'on tient à la rétrocompatibilité des scripts.) |
| `colloscopes/constraints-colloscopes/src/group_list_checker.rs` | `merge_minimal_blame` | N'existait que pour fusionner le blâme ILP (sans les listes de groupes fixées) avec le blâme séparé des groupes. `ColloscopeEvaluator::check` produit directement le `MinimalBlame` complet unifié. |
| `colloscopes/gtk4/src/editor/advanced_tools/mps/checker_extension.rs` | À arbitrer : l'option `Vérification seule` (`checker=True`) de l'export MPS (et `checker=True` en Python) | **Nuance** : le nom « Vérification seule » vient de l'ancien `checker_problem`, mais exporter le problème de **faisabilité pure sans objectif** reste utile pour déboguer une infaisabilité avec un solveur externe (CBC, HiGHS, Gurobi…). À renommer éventuellement en « Faisabilité seule (sans objectif) » plutôt que de le supprimer aveuglément. |

### 2.3 Éléments transitoires — à conserver temporairement puis supprimer au Plan 3

| Emplacement | Élément | Rôle transitoire & condition de retrait |
|---|---|---|
| `generic/model-ir/src/ilp.rs` | `lower_to_modeler_model` / `lower_to_modeler_model_with_log` + dépendance `generic/model-ir → collomatique-ilp-modeler` | Point de couture du Plan 1. Oblige à promouvoir les extras atteignables par contraintes en `Polarity::Both` (pour que `checker_reconstruction_problem` d'`ilp-modeler` reste exact). Supprimé dès que `SolveConfig` et `strategies` consomment `IrModel`. |
| `colloscopes/constraints-colloscopes/src/builder.rs` | `build_model`, `build_model_with_log` | Remplacé par `build_ir` + `specialize_for_fixed_group_lists` + `lower_to_ilp_problem` (si besoin d'ILP). |
| `colloscopes/constraints-colloscopes/src/config.rs` | `SolveConfig::build_model`, `ConfiguredColloscopeModel`, `wrap_var`, `wrap_source`, `apply_anchor` via `ilp-modeler` | Remplacé par `SolveConfig::build_ir` (Option A du Plan 1). |
| `generic/strategies` | `Strategy::run_with_callback(&Model)`, `ModelDesc`, `model.reconstruction_problem(...)` dans `Incremental`, `NoObjective`, `FindClosest`, `Fuzzy` | Toute reconstruction d'extras par solveur CBC disparaît au profit de `CompiledEvaluator::reconstruct_extras` + `eval_objective`. Les stratégies elles-mêmes seront ensuite simplifiées au Plan 5. |
| `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` | `InitMsg::RunStrategy` portant `ModelDesc`, `InitMsg::SolveIlp` | `RunStrategy` transportera `IrModelDesc` (et pourra piloter heuristique, ILP, CP-SAT). `SolveIlp` reste utile uniquement si un worker ILP isolé est encore lancé par le conducteur. |
| `generic/ilp-modeler` + `generic/ilp-modeler-derive` + `rooms/constraints-rooms` | Ancien modeleur ILP et projet annexe `rooms` | Retirés une fois `rooms/constraints-rooms` migré sur `generic/model-ir` (très léger : `Bool`, `Linear`, `Reify`, `Abs`, `MaxZero`/`IntMax`). |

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

**Trois améliorations concrètes à prévoir :**

1. **Mode de construction** : `ColloscopeEvaluator::new(params)` construit aujourd'hui en `BuildMode::CheckerOnly` (par performance pour la vérification pure), donc `eval_objective` renvoie `0.0` sauf si l'on appelle `ColloscopeEvaluator::new_with_mode(params, BuildMode::Full)`. Il faut mesurer le surcoût réel de `BuildMode::Full` sur Hogwarts et sur la grosse classe : s'il est minime (quelques millisecondes), afficher le **score du colloscope et sa décomposition par critère** en temps réel dans l'interface devient quasiment gratuit !
2. **Double parcours évitable** : aujourd'hui, appeler `check_with_scratch` puis `eval_objective_with_scratch` ré-encode `Colloscope` et ré-évalue tout le DAG deux fois. Ajouter une méthode `evaluate(&self, base_values, scratch) -> EvalResult { blame / violated, objective, by_tag }` dans `CompiledEvaluator` fait tout en **un seul passage**.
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

**Pipeline cible (Plans 3 à 5) :**

```
Parameters + Colloscope + SolveConfig
  └─▶ build_ir(Full) + SolveConfig::configure_ir(...)         [~35-50 ms total, 100 % en IR !]
        └─▶ IrModelDesc (binaire compact, quelques cent. de Ko)
              └─▶ Sous-processus Moteur de Résolution (Conductor)
                    ├─ Worker 1 : Solveur Heuristique (IR natif : constructif par époques + LNS/Recuit)
                    │     ├─ émet des snapshots visuels (10-20 Hz) → miniature colloscope temps réel
                    │     └─ émet les incumbents valides → warm-start pour Workers 2 & 3
                    ├─ Worker 2 : Backend ILP direct (`lower_to_ilp_problem` → CBC ou HiGHS)
                    │     ├─ warm-starté dès qu'un incumbent arrive
                    │     └─ fournit incumbents + borne duale (preuve d'optimalité)
                    └─ Worker 3 : Backend CP-SAT (`lower_to_cpsat` → OR-Tools, optionnel/selon packaging)
                          └─ warm-starté par hints + fournit incumbents + borne duale
```

---

## 4. Points ouverts du Plan 1 et interaction avec la nouvelle vision

| Point ouvert du Plan 1 (`docs/plans/solver_revamp.md`) | État actuel | Interaction avec la nouvelle vision |
|---|---|---|
| **Plan 2 : GTK4 & Python sur `ColloscopeEvaluator`** | Non démarré (hors périmètre Plan 1) | **Priorité immédiate.** Débloque la réactivité instantanée dans l'éditeur et supprime toute la plomberie ILP de vérification. |
| **Option A (`SolveConfig::build_ir`) + `DependencyGraph` / `filter` / `objectify` dans `model-ir`** | Différé au Plan 3 (§5.3) | **Pivot du Plan 3.** Permet au moteur de résolution de recevoir directement un `IrModel` configuré et de supprimer le double/triple build `ilp-modeler`. |
| **Soupapes de sécurité §4** (`dirty-DAG` incrémental si `check > 15 ms` ; `WindowedBound` si `build_ir > 50 ms`) | Benchmarks Plan 1 : Hogwarts = 30 ms build / 2,15 ms check (OK) ; grosse classe 48 élèves / 30 sem. `AllWindows` = 745 ms build / 32,2 ms check (au-dessus des seuils) | **Double bénéfice majeur** : le *dirty-DAG* incrémental (et les compteurs incrémentaux sur `LinPred`) ne sert pas qu'au cas extrême de l'UI — il devient le **moteur même** de la recherche locale / recuit simulé / heuristique sur l'IR ! Quant à `WindowedBound`, il reste optionnel sauf si `AllWindows` sur 30+ semaines est courant. |
| **Ouverture `better_balancing`** (`IntMin`/`IntMax`, poids de créneaux entiers, déviations bidirectionnelles) | Primitives déjà prêtes dans `model-ir`, `eval.rs` et `ilp.rs` | Tant que le solveur heuristique s'appuie sur les primitives de `model-ir` (et non sur du code métier recodé en dur), `better_balancing` et la future **refonte de la périodicité** fonctionneront automatiquement sans réécrire le solveur ! |
| **Poids personnalisés (`todo_soft_constraint_weights.md`)** | `ObjectiveTag` et `ObjectiveWeight { num, den }` déjà en place | Permet de repondérer les critères sans reconstruire l'IR et d'afficher le détail du score par famille dans l'UI (vérification ET fenêtre solveur). |
| **Retraite d'`ilp-modeler` et migration de `rooms/constraints-rooms`** | Non démarré | Très rapide une fois le Plan 3 fait sur `colloscopes` (`rooms` n'a que ~10 petits builders). Nettoie définitivement le workspace. |
| **Petits polishs Step 5b** | Dédupliquer la boucle `concerned_by_gl` (`evaluator.rs` / `ir_builder.rs`) ; `debug_assert!` dans `GroupListsCore::new` | À inclure sans frais dans le Plan 2. |

---

## 5. Conception de l'architecture idéale du solveur

### 5.1 Le contrat unique : le solveur consomme `IrModel`

Au lieu que la couche application construise une matrice ILP (`ilp-modeler::Model`), la couche application (`constraints-colloscopes`) ne produit plus qu'un **`IrModel` configuré** (plus des métadonnées légères de structure : découpage en époques par semaine / liste de groupes, et éventuellement groupement des variables exclusives).

Chaque moteur de résolution consomme cet `IrModel` selon ses forces :

- **Vérificateur** → `CompiledEvaluator` (déjà fait).
- **Export MPS** → `lower_to_ilp_problem` → `collomatique_mps::generate_mps`.
- **Solveur ILP (CBC / HiGHS)** → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
- **Solveur CP-SAT** → `lower_to_cpsat` (primitives booléennes, `OnlyEnforceIf`, `AddMin/Max/AbsEquality`, scaling entier borné).
- **Solveur Heuristique + Métaheuristique** → directement sur `IrModel` + évaluateur incrémental.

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
   - **Découpage par époques** (hérité de `build_incremental_epochs`, déjà existant !) : groupes d'abord (si libres), puis semaine $0$, semaine $1$, …, semaine $W$.
   - À l'intérieur d'une semaine :
     - **Choix de la prochaine décision (Variable ordering, façon DLX)** : **MRV / Fail-First** (ex. le créneau ou le groupe le plus contraint, pondéré par `dom/wdeg` : les contraintes qui ont causé des conflits récemment montent en priorité).
     - **Choix de la branche à explorer en premier (Value ordering)** : tri des candidats par **coût marginal estimé** (delta d'objectif soft sur la semaine courante : éviter de répéter un colleur, équilibrer les rotations, éviter les incompatibilités soft, minimiser le coût des créneaux).
     - **Backtracking intelligent** : **LDS (*Limited Discrepancy Search*)** ou redémarrages géométriques (*Luby restarts*) avec petit bruit aléatoire. Si la semaine $k$ s'avère bloquée par un choix malheureux de la semaine $k-1$, on peut défaire la semaine $k-1$ (fenêtre glissante de retour arrière) au lieu de rester bloqué indéfiniment.
   - **Propriété clé** : on obtient une première solution 100 % valide en **une fraction de seconde à quelques secondes**, sans jamais lancer CoinCBC !

3. **Amélioration locale rapide : LNS (*Large Neighborhood Search*) + Recuit Simulé (*Simulated Annealing*)** :
   - Une fois une solution initiale trouvée (ou même pendant une phase qui tolère temporairement des violations dures lourdement pénalisées, type *Min-Conflicts / Tabu* si la faisabilité est très serrée) :
     - **Mouvements élémentaires (Recuit simulé / Tabu)** : déplacer une colle d'un groupe vers un autre créneau, échanger deux groupes entre deux créneaux de la même semaine, permuter deux semaines pour un groupe. Avec l'évaluateur incrémental (*dirty-DAG*), chaque mouvement s'évalue en **quelques microsecondes** → des dizaines à centaines de milliers de mouvements/seconde !
     - **LNS (*Ruin & Recreate*)** : geler 85–95 % du colloscope, libérer aléatoirement 1–2 semaines ou 1–2 matières (ou les zones qui concentrent le plus gros score de pénalité grâce aux `ObjectiveTag` !), et ré-optimiser ce petit sous-problème en quelques millisecondes (par le mini-backtracker ou un micro-appel ILP/CP-SAT). En *timetabling*, **LNS guidé par les pénalités** est souvent l'algorithme le plus efficace au monde pour descendre très vite près de l'optimum.

> **Point de vigilance anti-divergence** : parce que le propagateur incrémental et l'évaluateur delta lisent directement les structures de `IrModel`, il n'y a **aucune règle métier dupliquée** dans le solveur heuristique. Toute nouvelle contrainte ajoutée dans `ir_builder` (`better_balancing`, nouvelle périodicité, nouvelle règle d'appariement) est immédiatement comprise et respectée !

### 5.3 ILP standard & CP-SAT : le portfolio cible

Une fois le solveur heuristique opérationnel, le rôle des solveurs exacts change radicalement : ils n'ont plus besoin de « ruser » pendant 5 minutes pour trouver une première solution faisable (raison d'être historique de `NoObjective`, `NoObjectiveStarter`, `Fuzzy`, `FindClosest` et `Incremental` ILP).

Le **portfolio cible** devient simple, lisible et complémentaire :

| Moteur | Force principale | Rôle dans le portfolio |
|---|---|---|
| **1. Heuristique + LNS / Recuit simulé** (Rust natif sur `IrModel`) | Vitesse fulgurante (1re solution en < 1–3 s, descente rapide), zéro dépendance externe, visualisation live riche | Trouve la 1re solution et améliore rapidement l'incumbent ; **alimente en warm-start / hints** les solveurs exacts |
| **2. ILP direct** (`lower_to_ilp_problem` → **CoinCBC** et/ou **HiGHS**) | Très fort sur les objectifs linéaires additifs et les **bornes duales** (prouve l'optimalité) | Part du warm-start heuristique, cherche l'optimum global et fait monter la borne inférieure |
| **3. CP-SAT (OR-Tools)** (`lower_to_cpsat`) | Excellent sur les problèmes combinatoires booléens/entiers, `AddHint` natif, parallélisme interne efficace, prouve aussi l'optimalité et l'infaisabilité | Alternative ou co-worker de l'ILP ; à évaluer sur benchmarks réels (et selon le coût de packaging C++ multiplateforme) |

*Note sur HiGHS vs CoinCBC* : avant même d'affronter le packaging C++ d'OR-Tools (CP-SAT), ajouter **HiGHS** comme backend de `generic/ilp` est souvent un gain considérable (HiGHS est open-source MIT, activement maintenu, multithreadé, et fréquemment 5× à 20× plus rapide que CoinCBC sur les problèmes MIP de planification).

*Note sur la preuve d'infaisabilité et d'optimalité* : un solveur heuristique/recuit ne peut jamais prouver qu'une solution est `OPTIMAL` ni qu'un problème est `INFEASIBLE`. Garder au moins un solveur exact (ILP et/ou CP-SAT) dans le portfolio est donc indispensable pour ces deux garanties.

### 5.4 Visualisation en temps réel : miniature du colloscope pendant la recherche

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

### Plan 2 — Vérification instantanée dans GTK4 & Python + grand ménage (Priorité immédiate)

**Objectif** : récolter immédiatement tout le bénéfice UX du Plan 1 (retour quasi instantané sur chaque clic, 0 sous-processus pour vérifier, suppression du code mort de vérification ILP).

- **Étape 2.1 — Enrichissement léger de `model-ir` & `constraints-colloscopes`** :
  - Ajouter `CompiledEvaluator::evaluate_all` (vérification + `MinimalBlame` + objectif + par tag en **un seul passage DAG**).
  - Factoriser la boucle `concerned_by_gl` dupliquée entre `evaluator.rs` et `ir_builder.rs` + `debug_assert!` dans `GroupListsCore::new`.
  - Mesurer le coût de `ColloscopeEvaluator::new_with_mode(params, BuildMode::Full)` vs `CheckerOnly` sur Hogwarts et la grosse classe pour décider si l'évaluation live calcule aussi le score en continu.
- **Étape 2.2 — Migration de la vérification temps réel dans GTK4** :
  - Dans `colloscopes/gtk4/src/editor/colloscope.rs` :
    - Remplacer `IlpProblem`, `IlpRepr`, `ReprControl`, `ComputationArtifact`, `InflightComputation`, le debounce 500 ms et `SolverSubprocess` par un cache `(Parameters, Arc<ColloscopeEvaluator>)` + `ColloscopeEvalScratch`.
    - Édition du colloscope ou des groupes → ré-évaluation immédiate (~2 ms) sans reconstruire l'IR.
    - Édition de `Parameters` → reconstruction légère de `ColloscopeEvaluator` off-thread (~30 ms sur Hogwarts) avec debounce court (ex. 50–100 ms ou immédiat + génération séquentielle).
  - Dans `blame_dialog.rs` :
    - Supprimer les états obsolètes (`Debouncing`, `RecomputingWarnings`) et le log CBC 10 000 lignes (remplacé éventuellement par un petit bandeau de score / décomposition par `ObjectiveTag` si `BuildMode::Full` est activé).
  - Dans `editor.rs` et `advanced_tools.rs` :
    - Supprimer `ColloscopeOutput::UpdateIlpProblem` et `IlpProblemInfo` (ou remplacer les 2 lignes de stats par des stats IR légères issues du `ColloscopeEvaluator`).
    - Débloquer le bouton **Exporter le problème ILP (MPS)** pour qu'il ne dépende plus d'un build ILP de fond.
- **Étape 2.3 — Migration de la vérification Python (`ColloscopeModel::blame`)** :
  - Remplacer le `SolverSubprocess` dans `colloscopes/python/src/model.rs::blame` par une évaluation en mémoire sur `ColloscopeEvaluator` (et vérifier les `Fixed` pins de `SolveConfig` directement en Rust, en 0 sous-processus).
  - Évaluer l'ajout d'une méthode légère directe sur `Document` (ex. `doc.blame()` / `doc.eval_objective()` si utile — en respectant la parité `collomatique-ops` / Python).
  - Mettre à jour les tests Python (`colloscopes/python/tests/module.rs`).
- **Étape 2.4 — Suppression du code devenu mort** :
  - Retirer `merge_minimal_blame` (et vérifier si `GroupListViolation` peut être simplifié ou gardé pour `config_dialog.rs`).
  - Validation complète `cargo test --workspace`.

---

### Plan 3 — Pipeline de résolution 100 % IR & retraite d'`ilp-modeler`

**Objectif** : éliminer le double/triple build `ilp-modeler`, faire transiter l'`IrModel` jusqu'au moteur de résolution, supprimer les passes CBC de reconstruction d'extras, et retirer définitivement `generic/ilp-modeler`.

- **Étape 3.1 — Transformations manquantes & sérialisation dans `generic/model-ir`** :
  - Implémenter `DependencyGraph` (empreinte des variables de base pour chaque extra et chaque contrainte, calculée en une passe topologique).
  - Implémenter `IrModel::filter` (filtrage de contraintes / objectifs avec élagage des extras morts).
  - Implémenter l'objectification au niveau IR (transformation d'un ensemble de contraintes `Linear` en pénalités `MaxZero`/`Abs` + termes d'objectif, sans jamais passer par `ilp-modeler`).
  - Implémenter `IrModelDesc` (représentation sérialisable compacte, idéalement avec `serde` + encodage binaire léger ou JSON compact, remplaçant `ModelDesc`).
- **Étape 3.2 — `SolveConfig::build_ir` (Option A) & Export MPS direct** :
  - Réécrire `SolveConfig` dans `colloscopes/constraints-colloscopes/src/config.rs` pour produire directement un `ConfiguredIrModel` (un seul passage : `build_ir` → `specialize_for_fixed_group_lists` → `filter` + `specialize(pins)` + anchors L1 + objectification cross-period).
  - Brancher l'export MPS (GTK4 `advanced_tools/mps.rs` et Python `export_mps`) sur `SolveConfig::build_ir` → `lower_to_ilp_problem` (polarité complète, zéro `ilp-modeler`).
  - Supprimer `build_model` / `build_model_with_log` / `lower_to_modeler_model`.
- **Étape 3.3 — Migration de `generic/strategies`, `generic/rpc`, `generic/subprocesses`, `generic/rpc-engine` sur `IrModel`** :
  - Faire accepter `&IrModel` (et `IrModelDesc` sur le fil IPC) par `strategies` et `rpc-engine`.
  - Remplacer **toutes** les passes de `reconstruction_problem` (CBC) dans `Incremental`, `NoObjective`, `FindClosest`, `Fuzzy` par `CompiledEvaluator::reconstruct_extras` + `eval_objective` (~2 ms en mémoire !).
  - Utiliser `lower_to_ilp_problem` directement pour chaque appel ILP dans les workers (gain immédiat de ×2,7 à ×3,8 sur le nombre de variables ILP).
  - Mettre à jour `run_solver.rs`, `loading_dialog.rs`, `colloscope.rs` et `python/src/solve.rs`.
- **Étape 3.4 — Migration de `rooms/constraints-rooms` & suppression d'`ilp-modeler`** :
  - Traduire les ~10 petits builders de `rooms/constraints-rooms` vers `generic/model-ir` (et faire bénéficier `rooms --check` de `CompiledEvaluator`).
  - Supprimer les crates `generic/ilp-modeler` et `generic/ilp-modeler-derive` du workspace.

---

### Plan 4 — Évaluateur incrémental, Solveur heuristique natif sur l'IR & Miniature temps réel

**Objectif** : disposer d'un solveur ultra-réactif qui trouve en quelques secondes une bonne solution valide sur l'IR, l'améliore en continu par LNS / recuit simulé, et anime une miniature du colloscope en direct.

- **Étape 4.1 — Moteur d'évaluation & propagation incrémentale dans `generic/model-ir`** :
  - Ajouter une structure d'évaluation incrémentale (`IncrementalEvaluator` : graphe inversé `NodeId → extras/contraintes/objectifs dépendants`, compteurs incrémentaux sur les sommes linéaires, *dirty propagation*, **delta-score en $O(\text{deg})$**).
  - Ajouter le **propagateur de bornes incrémental avec undo trail** (type mini-CP / DLX : `min_activity`/`max_activity` par contrainte linéaire, propagation sur `BoolOr`/`BoolAnd`/`BoolDot`/`Implies`, `assign`/`backtrack` en $O(1)$ amorti).
  - Tests différentiels stricts : à chaque séquence aléatoire de mutations/backtracks, l'état incrémental doit être bit-pour-bit identique à `CompiledEvaluator`.
- **Étape 4.2 — Solveur heuristique constructif + LNS / Recuit simulé** :
  - Créer une nouvelle crate (ex. `generic/ir-heuristics` ou module dédié dans `generic/strategies`) consommant uniquement `IrModel` + payload d'époques :
    1. **Phase 1 — Constructif par époques** : backtracking avec propagation incrémentale + choix MRV (`dom/wdeg`, esprit DLX) + ordonnancement de valeurs par coût marginal + LDS / redémarrages Luby + fenêtre de retour arrière inter-semaines.
    2. **Phase 2 — Amélioration locale** : Recuit simulé + LNS guidé par les pénalités (détruire 1–2 semaines ou un bloc de variables à fort coût et réparer par recherche locale/backtracking borné).
  - Benchmark comparatif sur `examples/hogwarts.collomatique` et la grosse classe synthétique (temps à la 1re solution, qualité du score à 2 s / 10 s / 30 s vs `IncrementalStrategy` ILP).
- **Étape 4.3 — Streaming de snapshots & Miniature temps réel dans GTK4** :
  - Étendre le protocole de progrès (`generic/rpc`, `generic/strategies`, `run_solver.rs`) pour transporter des snapshots visuels throttlés (10–20 Hz, valeurs de base compactes + métadonnées de phase/semaine/conflits/score).
  - Implémenter le widget `colloscope_minimap` (rendu vectoriel `gtk::DrawingArea` / `Snapshot`) dans la fenêtre de résolution, avec bascule « Exploration en direct » / « Meilleure solution ».

---

### Plan 5 — Multi-solveurs (HiGHS, CP-SAT) & Refonte du `Conductor` en portfolio

**Objectif** : combiner le meilleur des mondes (vitesse heuristique + force combinatoire CP-SAT + bornes duales ILP) derrière une interface simple.

- **Étape 5.1 — Backend ILP HiGHS** :
  - Ajouter `HiGHS` dans `generic/ilp/src/solvers/` (à côté de `collo_cbc`) et benchmarker sur les documents réels (souvent gros gain immédiat sans complexité de packaging).
- **Étape 5.2 — Backend CP-SAT (OR-Tools)** :
  - Évaluer et trancher le mode d'intégration/packaging multiplateforme d'OR-Tools (Linux/Windows/macOS, feature flag / binaire séparé / binding Rust).
  - Implémenter `lower_to_cpsat(&IrModel)` en réutilisant l'analyse de polarité et le scaling rationnel borné sur `i64` déjà spécifiés au Plan 1.
  - Supporter les *solution hints* dynamiques (`AddHint`) depuis l'incumbent du portfolio.
- **Étape 5.3 — Simplification du `Conductor` et de l'UI des stratégies** :
  - Connecter le warm-start continu : dès que le solveur heuristique trouve une solution (ou l'améliore fortement), il la transmet comme warm-start / hint aux workers ILP et CP-SAT.
  - Sur la base des benchmarks réels, simplifier le portfolio par défaut (ex. **Heuristique + LNS** // **ILP (HiGHS/CBC)** // **CP-SAT**) et retirer les anciennes stratégies ILP de contournement devenues obsolètes (`Fuzzy`, `FindClosest`, `NoObjective`, `NoObjectiveStarter`, `Incremental` ILP) de l'UI et de Python.

---

### Chantiers métier orthogonaux (débloqués par l'IR, planifiables librement)

Ces évolutions n'ont pas besoin d'attendre la fin du Plan 5 : dès la fin du Plan 2 ou du Plan 3, elles s'intègrent proprement dans `ir_builder` et profitent automatiquement de l'évaluateur instantané et de tous les solveurs :

- **Unification de l'équilibrage (`better_balancing`)** : implémentation de `docs/plans/balancing_unification_design.md` (primitives `IntMin`/`IntMax` déjà prêtes dans `model-ir`).
- **Refonte de la périodicité** : nouvelles contraintes de fenêtres/espacements dans `ir_builder/periodicity.rs`.
- **Personnalisation des poids des contraintes soft (`todo_soft_constraint_weights.md`)** : exploitation directe des `ObjectiveTag` déjà en place.
