# Assistant d'importation — nouveau design (en cours de rédaction)

> **Statut : brouillon vivant.** Ce document remplace progressivement
> `docs/plans/import_assistant_design.md` (devenu partiellement caduc).
> Il distingue explicitement ce qui est acquis, les pistes retenues pour la suite,
> et les points encore en discussion avant de passer à la Passe 2 et à l'UI.

---

## 1. Objectif et acquis conservés

L'assistant d'importation part d'un fichier tabulaire (CSV, ODS, XLSX, XLS) et
permet de construire **un script Python réutilisable** qui importe des données dans
un document Collomatique. Générer du Python (plutôt qu'importer en boîte noire)
reste le cœur du design : le script est lisible, modifiable à la main pour les cas
tordus, et réutilisable sur d'autres fichiers ou d'autres années.

Ce qui est **déjà implémenté et conservé** de la première version :

- **Couche de lecture (`generic/sheets`)** : table générique `Sheet`, cellules
  typées `Cell` avec accesseurs convertisseurs (`to_int`, `to_float`, `to_bool`,
  `to_date`, `to_time`, `to_datetime`, `to_duration`) unifiant CSV et tableurs
  (formats FR/ISO), identités stables `RowId`/`ColId`, `guess_encoding`,
  extraction de sous-table `subtable`.
- **Widget `sheet_params`** (`colloscopes/gtk4/src/widgets/sheet_params.rs`) :
  widget GTK4 réutilisable configurant CSV (encodage pré-rempli, séparateur,
  tabulation) ou Calc (choix de la feuille), ligne d'en-têtes, aperçu en direct,
  numéros de lignes, et sélection des lignes à importer (tout / plage / sélection).
- **Architecture en deux passes** :
  1. **Passe 1** : extraction et typage des données du tableau (y compris mise en
     correspondance / création d'entités du colloscope).
  2. **Passe 2** : exécution ligne par ligne des actions sur le document à partir
     des variables produites en Passe 1.
- **Exécution du script** : via le mécanisme existant d'exécution de script Python
  (sous-processus worker, résultat validé en un seul créneau d'annulation,
  `clm.default_document()` + `with doc.transaction(...)` + `doc.save()`).

---

## 2. Chargement du tableau et invocation des scripts

### Choix écartés

Pour éviter d'accumuler de la dette technique ou des dépendances lourdes, les
pistes suivantes sont **écartées** :

- **Pas de GTK4 dans le module Python** (`colloscopes/python`).
- **Pas de sous-processus / mode exécutable supplémentaire** dédié à l'affichage
  d'une boîte de dialogue depuis Python.
- **Pas de nouveau RPC GUI synchrone** entre le worker Python et l'application
  mère pour ouvrir la boîte de dialogue d'importation.
- **Pas de double exécution du script** (un premier tour qui renverrait un JSON
  de paramètres par défaut avant le vrai lancement) : trop fragile et risqué
  d'exécuter du Python avant validation utilisateur.

### Direction retenue : paramètres CLI + dialogue côté GUI en amont

Le script généré est **autonome** et reçoit son fichier (et d'éventuelles
surcharges de paramètres de lecture) par la **ligne de commande (`sys.argv`)** :

- **Valeurs par défaut dans le script** : le script embarque comme valeurs par
  défaut les paramètres de lecture choisis lors de sa création (encodage,
  séparateur, feuille, ligne d'en-tête…).
- **En CLI / batch** : passer simplement le chemin du fichier suffit tant que le
  format correspond à celui d'origine ; on peut aussi surcharger les paramètres
  de lecture par options CLI.
- **Sans fichier fourni** (par ex. si le script est lancé tel quel par
  « Exécuter un script » sans argument) : le script échoue proprement en
  indiquant qu'aucun fichier n'a été spécifié.
- **Côté GUI (importation)** : la boîte de dialogue `sheet_params` vit côté GUI
  *avant* le lancement de Python. Le flux d'importation pourra proposer deux
  entrées :
  1. **Créer un nouveau script d'importation** (l'assistant complet).
  2. **Importer avec un script existant** : la GUI ouvre d'abord le sélecteur de
     fichier et `sheet_params` (avec ses défauts habituels : `guess_encoding`,
     `;`, en-tête actif et aperçu live), puis lance le script choisi en lui
     passant le fichier et les paramètres effectivement retenus via `sys.argv`.
- **Plomberie nécessaire** :
  - Exposer `generic/sheets` dans le module Python `collomatique`.
  - Permettre à `run_python_script` (`colloscopes/python-runner` et
    `AppInitMsg::RunPythonScript`) ainsi qu'à `collomatique --python-file` de
    transmettre des arguments dans `sys.argv`.

---

## 3. Passe 1 : variables typées et transformeurs

### Principe général : séquence plate de variables chaînables

On abandonne les **tuples hétérogènes** en sortie de transformeur ainsi que
l'imbrication d'adaptateurs à l'intérieur d'un transformeur unique. À la place :

- La Passe 1 est une **séquence ordonnée de variables nommées** (une ligne =
  une variable).
- Une variable peut prendre en entrée :
  - des **colonnes** du tableau,
  - des **valeurs constantes** saisies à la main (0 colonne ou mixte),
  - des **variables définies plus haut** dans la Passe 1 (d'où la nécessité de
    pouvoir réordonner les lignes et de référencer les variables par identité
    stable).
- Si on veut extraire le nom et le prénom d'une même colonne, on ajoute
  simplement deux variables distinctes.
- **Types de sortie autorisés** (y compris pour le Python libre) : un ensemble
  fermé de types de base fortement typés :
  - scalaires : texte, nombre, booléen, date, heure, durée, jour… ;
  - objets du colloscope : matière (`Subject`), élève (`Student`), colleur
    (`Teacher`), liste de groupes (`GroupList`), motif de semaines
    (`WeekPattern`), période (`Period`), incompatibilité (`Incompat`)…
- Chaque variable a exactement l'une de ces **deux formes de type** (jamais de
  `List<Option<T>>` ni de `List<List<T>>`) :
  - **`Option<T>`** (`Some(x)` ou `None`),
  - **`List<T>`** (liste d'éléments `T` non-`None` ; une liste vide `[]` est
    distincte de `None`).

### Chaîne de fonctions et produit cartésien sur une variable

Chaque variable de Passe 1 porte une **liste ordonnée de fonctions** (`f1`,
`f2`, …) de même type de base de sortie `R`, essayées les unes après les autres
jusqu'au premier résultat non-`None` :

- **Domaine d'itération déduit automatiquement :** l'assistant collecte
  l'ensemble des **variables de type `List`** distinctes qui apparaissent dans
  les entrées de `f1`, `f2`, … (l'utilisateur n'a rien à déclarer à part).
- **Cas 0 liste en entrée** (et aucune fonction productrice de liste) :
  - Type de sortie : **`Option<R>`**.
  - On évalue `f1` (si une de ses entrées scalaires vaut `None`, `f1` renvoie
    `None`) ; si `f1` renvoie `None`, on essaie `f2`, et ainsi de suite.
- **Cas ≥ 1 liste en entrée (`L1`, …, `Lk`) :**
  - Type de sortie : **`List<R>`**.
  - On parcourt le **produit cartésien** `L1 × … × Lk`.
  - Pour chaque élément / n-uplet, on déroule `f1`, puis `f2` si `None`, etc.
  - Si toutes les fonctions renvoient `None` pour un élément, cet élément est
    simplement écarté (`filter_map` → pas de `None` dans une `List<R>`).
  - Si une fonction est elle-même productrice de liste (ex. `split`), ses
    résultats sont aplatis dans la liste de sortie (`extend` → pas de
    `List<List<R>>`).

Ce mécanisme permet de **séparer `lookup` et `create`** comme primitives
indépendantes tout en conservant :
- `[lookup]` seul → recherche uniquement (`None` si absent, filtré dans une liste) ;
- `[lookup, create]` → *lookup-or-create* **naturellement idempotent** (y compris
  élément par élément sur une liste : ce qui existe est retrouvé, ce qui manque
  est créé, et la ligne suivante retrouve ce qui vient d'être créé) ;
- `[create]` seul → toujours créer (utile si on souhaite autoriser des homonymes) ;
- `[lookup_1, lookup_2, constante]` → replis en cascade sans concept supplémentaire.

### Comportement sur les cases vides, `lookup` et `create` (v1)

- **Case vide = `None` (y compris en texte)** : cohérent avec `generic/sheets`
  (qui produit déjà `Cell::Empty` pour une chaîne vide en CSV comme en Calc) et
  avec les autres accesseurs typés (`to_int`, `to_date`, `to_time`…). Si on
  souhaite explicitement une chaîne vide `""` (ex. pour une propriété texte en
  Passe 2), il suffit d'ajouter le repli `[read_text(col), constante("")]`.
- **`lookup` (v1)** : renvoie l'objet uniquement s'il y a un **match unique** ;
  si 0 ou plusieurs matchs, renvoie `None` (avec un avertissement dans les logs
  en cas de matchs multiples). *Évolution v2 possible :* option « prendre le
  premier match ».
- **`create` (v1)** : échoue et renvoie `None` si un objet correspondant existe
  déjà (évite de multiplier les doublons, notamment si `lookup` a renvoyé `None`
  à cause d'une ambiguïté). *Évolution v2 possible :* option « autoriser les
  doublons » (ex. élèves homonymes).

### Catalogue de primitives envisagé

L'objectif est de rester **volontairement limité** (éviter de reconstruire un
langage visuel Turing-complet : le code Python libre ou l'édition du script
final sert de soupape pour les cas hors norme).

- **Lecture / conversions simples** : texte, nombre, booléen, date, heure, durée, jour.
- **Transformations de chaînes / listes** :
  - découpage nom / prénom **paramétrable** (nom en premier vs prénom en premier,
    détection des majuscules, séparateur… pour couvrir `DUPONT Jean`,
    `Jean DUPONT`, etc., tout en restant lisible dans le script généré) ;
  - découpage d'une chaîne en liste (`split` par séparateur) ;
  - regroupement de plusieurs colonnes en liste (ex. `Option 1..4` → `List<str>`) ;
  - **traduction (table de correspondance simple)** : associe une liste de
    valeurs d'entrée à des valeurs de sortie (ex. noms de matières Pronote
    bizarres → noms de matières du colloscope), renvoie `None` si la valeur
    n'est pas dans la table. Grâce à la chaîne de repli de Passe 1, on obtient
    sans mécanisme supplémentaire :
    - `[traduire(x)]` seul → ignore ce qui n'est pas listé ;
    - `[traduire(x), x]` → traduit les exceptions et conserve le reste tel quel ;
    - `[traduire(x), constante("Autre")]` → valeur par défaut ;
    - fonctionne aussi élément par élément sur une `List<str>`, et le Python
      généré est un simple `dict.get(x)`.
- **Entités du colloscope** :
  - **`lookup`** par type d'objet (nom, nom+prénom, avec options de casse…) ;
  - **`create`** par type d'objet (avec valeurs par défaut des champs et
    injection des entrées) ;
  - **`constante`** (valeur scalaire saisie à la main ou entité choisie dans le
    colloscope courant).
- **Code Python libre** : déclare un type de sortie dans l'ensemble fermé.
- *(Piste ouverte)* : certaines briques génériques peuvent vivre dans le module
  `collomatique` lui-même pour alléger le script généré et servir aussi aux
  scripts écrits à la main.

### Référence aux colonnes dans le script généré

Les deux modes ont des cas d'usage légitimes (Pronote peut aussi bien insérer
une colonne que renommer un en-tête d'une année sur l'autre).

- **Option globale de la Passe 1** : choisir si le script généré référence les
  colonnes **par nom d'en-tête** ou **par numéro de colonne**.
- On ne mélange pas les deux dans l'UI de base (pour éviter la confusion ;
  quelqu'un qui a besoin d'un mélange ponctuel édite le script Python généré).
- Dans l'assistant lui-même, les références restent liées au fichier exemple via
  `ColId` et se traduisent dans l'un ou l'autre schéma à la génération du script.

---

## 4. Points ouverts et arbitrages en cours

### 4.1 Consommation des `List<T>` et `Option<T>` en Passe 2

Le typage de Passe 1 distingue désormais clairement `Option<T>` et `List<T>`.
Il reste à trancher comment la **Passe 2** les consomme — deux modèles sont en
balance :

- **Modèle A — Déstructuration explicite (`Pour chaque` + `Si` / `Sinon`)**
  - Blocs **`Pour chaque <x> dans <liste>`** (introduit une variable locale `<x>`
    de type `T` non optionnel) et **`Si <var> est défini [Sinon ...]`**.
  - *Pour* : propre, peu de *footguns*, général, gère `Sinon`, miroir 1-pour-1
    du Python généré.
  - *Contre* : plus lourd dans l'UI pour un débutant.

- **Modèle B — Produit cartésien implicite en Passe 2**
  - Une règle s'exécute sur le produit cartésien de ses entrées obligatoires
    (`Option<T>` = 0 ou 1 élément, `List<T>` = N éléments) ; si une entrée
    obligatoire est vide, la règle ne s'exécute pas.
  - *Attention* : pour les paramètres **optionnels** d'une action (`email`,
    `tel`, `week_pattern` = toutes les semaines), `None` doit être transmis tel
    quel sans annuler l'action.
  - *Pour* : UI plus simple sur les cas courants (et édition Python en secours).
  - *Contre* : *footguns* sur produits cartésiens inattendus, pas de `Sinon`.

*Arbitrage à faire :* choisir entre A, B, ou un compromis (par ex. `Pour chaque`
explicite pour les listes + comportement clair sur `Option<T>`).

### 4.2 Entités à dépendances multiples (`Incompat`, `Slot`) en Passe 1

Un objet comme `Incompat` (lié à une `Subject`) ou `Slot` (lié à une `Subject`
et un `Teacher`) peut tout à fait être *matché* ou même créé en Passe 1 si les
entités dont il dépend existent déjà ou viennent d'une variable définie plus
haut / d'une constante. À voir si on limite la création prédéfinie aux entités
simples en réservant les cas dépendants au Python libre / à la Passe 2.

### 4.3 Aperçu en direct de la Passe 1

Sujet jugé **orthogonal** au modèle (on peut concevoir Passe 1 et Passe 2 sans
aperçu), mais très souhaitable pour le confort d'utilisation. Restera à voir
comment prévisualiser les transformeurs — en particulier si du code Python libre
est saisi dès la Passe 1.

### 4.4 Détails de l'interface CLI des scripts générés

- Convention exacte des arguments CLI (`sys.argv` / `argparse`) pour le chemin
  du fichier, l'encodage, le séparateur, la feuille, les en-têtes et surtout le
  **filtrage des lignes** (plage de lignes ou sélection manuelle de `sheet_params`).
- Interaction exacte avec `collomatique --python-file` (passage des arguments
  supplémentaires au script).

### 4.5 Passe 2 et conception détaillée de l'UI

Volontairement mis en attente jusqu'à stabilisation de §4.1–§4.2 :
- Catalogue des actions de Passe 2 et gestion des résultats réutilisables.
- Rapport des lignes / actions ignorées et des valeurs non reconnues (*drift*).
- Maquette détaillée des panneaux 2, 3 et 4 (navigation, annulation, édition du
  code généré).
