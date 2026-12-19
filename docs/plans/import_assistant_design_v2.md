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

### Principe général

On abandonne les **tuples hétérogènes** en sortie de transformeur (ex. une seule
fonction renvoyant `(prénom, nom)`). À la place :

- La Passe 1 définit une **liste de variables nommées** (une ligne = une variable
  = un transformeur).
- Chaque transformeur prend des **entrées** (colonnes du tableau et/ou valeurs
  constantes saisies à la main) et produit **une valeur fortement typée** (ou
  une liste de valeurs d'un même type — voir §4.1).
- Si on veut extraire le nom et le prénom d'une même colonne, on ajoute
  simplement deux variables avec deux transformeurs distincts.
- Les **types de sortie autorisés** (y compris pour les transformeurs en code
  Python libre) appartiennent à un ensemble fermé et fortement typé :
  - types scalaires : texte, nombre, booléen, date, heure, durée, jour… ;
  - objets du colloscope (typés fortement) : matière (`Subject`), élève
    (`Student`), colleur (`Teacher`), liste de groupes (`GroupList`), motif de
    semaines (`WeekPattern`), période (`Period`), incompatibilité (`Incompat`)…
- Une fois la Passe 1 parcourue, chaque ligne du tableau dispose implicitement de
  cet ensemble de variables typées, qui alimente les menus déroulants de la
  Passe 2.

### Transformeurs de base envisagés

- Lire une chaîne, un nombre, un booléen, une date, une heure, une durée, un jour.
- Utiliser une colonne comme nom d'objet (`Subject`, `Incompat`, `GroupList`,
  `WeekPattern`, etc., avec options comme la sensibilité à la casse).
- Utiliser une paire de colonnes `(nom, prénom)` pour `Student` / `Teacher`.
- Utiliser une colonne unique `nom prénom` pour `Student` / `Teacher`.
- **Table de correspondance (n-uplets → entité existante)** : prendre plusieurs
  colonnes et associer à chaque n-uplet distinct rencontré dans le fichier
  importé une entité existante du colloscope actuel (cas vécu : noms de matières
  bizarres ou incohérents dans Pronote à traduire vers les vraies matières du
  colloscope).
- **Transformeur en code Python libre** : permet de gérer les cas non couverts
  par les préréglages tout en déclarant un type de sortie dans l'ensemble fermé.

### Entrées constantes (0 colonne ou mixte)

Dans la Passe 1, une entrée de transformeur ne doit pas forcément venir d'une
colonne du tableau : on doit pouvoir fournir une **valeur saisie à la main**
(constante). Cela permet à la fois :
- de déclarer des variables constantes disponibles à chaque ligne en Passe 2
  (ex. une période fixe ou une matière fixe absente du CSV) ;
- de mixer colonnes du fichier et valeurs constantes dans un même transformeur.

### Structure interne pressentie à deux niveaux (dans la Passe 1)

Sans en faire deux étapes séparées pour l'utilisateur, la Passe 1 semble se
décomposer naturellement en briques composables :

1. **Recherche (*lookup*)** par type d'objet : à partir de données d'entrée
   (un nom, un couple nom/prénom, etc.), retrouver l'entité dans le document ou
   renvoyer « non trouvé ».
2. **Politique en cas de *no match*** (commune à tous les transformeurs d'entités) :
   - **ignorer** (renvoie vide / `None`) ;
   - **valeur par défaut** (renvoyer une entité existante de repli) ;
   - **créer** une nouvelle entité (avec des valeurs par défaut pour ses champs
     et l'injection des données d'entrée aux bons endroits — de façon idempotente
     en cas de doublons dans le fichier ou de ré-exécution) ;
   - *(éventuellement : erreur / signalement)*.
3. **Composition au-dessus des entrées** (colonnes / constantes) : enchaîne
   lecture des entrées → *lookup* → politique de *no match*.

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

### 4.1 Listes et valeurs optionnelles (`None`) — deux modèles en balance

Pour traiter aussi bien les exports à colonnes multiples (`Option 1`..`Option 4`)
que les colonnes uniques à nombre variable d'éléments (ex. une colonne Pronote
`"Options"` contenant plusieurs matières), le modèle doit gérer les **listes**
(`list[T]`) ainsi que les valeurs potentiellement absentes (`Option<T>` / `None`).

Deux approches s'opposent, avec un vrai compromis simplicité / garde-fous :

- **Modèle A — Déstructuration explicite (`Pour chaque` + `Si` / `Sinon`)**
  - En Passe 2, on dispose de blocs explicites :
    - **`Pour chaque <x> dans <liste>`** : parcourt une liste (dont les éléments
      ne sont pas optionnels) et introduit une variable locale `<x>` de type `T`.
    - **`Si <var> est défini [Sinon ...]`** : déstructure une variable optionnelle
      en valeur non optionnelle dans le bloc (et permet éventuellement une
      branche `Sinon`, par ex. pour utiliser une constante de repli).
  - *Pour* : très propre, peu de pièges (*footguns*), général (aucune hypothèse
    sur ce qui est ligne vs liste), gère le cas `Sinon`, correspond 1-pour-1 au
    Python généré.
  - *Contre* : plus lourd à comprendre et à manipuler dans une interface
    graphique pour un utilisateur qui découvre l'outil.

- **Modèle B — Produit cartésien implicite (unification `T` / `Option<T>` / `list[T]`)**
  - Conceptuellement : `T` = liste de longueur 1, `Option<T>` = liste de longueur
    0 ou 1, `list[T]` = liste de longueur N.
  - Une règle s'exécute sur le **produit cartésien** de ses entrées : dès qu'une
    entrée est vide (`None` ou `[]`), le produit est vide et la règle ne s'exécute
    pas.
  - Les cas « que faire s'il n'y a rien ? » sont partiellement déportés en
    Passe 1 (via une politique *no match* → valeur par défaut).
  - *Pour* : modèle et UI beaucoup plus simples pour les cas courants (et
    l'utilisateur peut toujours éditer le Python généré pour les cas complexes).
  - *Contre* : vrais *footguns* (produits cartésiens inattendus si deux listes
    sont passées à la même règle, comportement implicite pas toujours évident),
    et pas de branche `Sinon` en Passe 2.

*Arbitrage à faire :* choisir entre A, B, ou un compromis (par ex. `Pour chaque`
explicite pour les listes + comportement à définir pour `Option<T>`).

### 4.2 Identification des entités dans la table de correspondance (n-uplets)

Quand l'utilisateur associe un n-uplet du CSV à une entité existante du
colloscope actuel, deux pistes restent à trancher pour le script généré :

- **Par clé métier (nom, nom+prénom…)** : la table de correspondance sert de
  table de traduction vers un nom/clé propre, puis le script fait un *lookup*
  par nom dans le document cible. Portable entre fichiers `.collomatique`, mais
  sensible aux renommages ou homonymes.
- **Par identifiant unique / persistant** : attacher plus fortement la référence
  à l'objet exact du fichier (reste à voir comment, sachant que les IDs internes
  ne sont pas garantis stables après compaction et que `WeekId` est renuméroté).

### 4.3 Entités à dépendances multiples (`Incompat`, `Slot`) en Passe 1

Un objet comme `Incompat` (lié à une `Subject`) ou `Slot` (lié à une `Subject`
et un `Teacher`) peut tout à fait être *matché* ou même créé en Passe 1 si les
entités dont il dépend existent déjà (ou viennent d'une autre colonne / constante).
En revanche, couvrir ces créations dans les transformeurs prédéfinis de base
risque de compliquer l'UI : à voir si on limite la création prédéfinie aux
entités simples en réservant les cas dépendants au Python libre / à la Passe 2.

### 4.4 Aperçu en direct de la Passe 1

Sujet jugé **orthogonal** au modèle (on peut concevoir Passe 1 et Passe 2 sans
aperçu), mais très souhaitable pour le confort d'utilisation. Restera à voir
comment prévisualiser les transformeurs — en particulier si du code Python libre
est saisi dès la Passe 1.

### 4.5 Détails de l'interface CLI des scripts générés

- Convention exacte des arguments CLI (`sys.argv` / `argparse`) pour le chemin
  du fichier, l'encodage, le séparateur, la feuille, les en-têtes et surtout le
  **filtrage des lignes** (plage de lignes ou sélection manuelle de `sheet_params`).
- Interaction exacte avec `collomatique --python-file` (passage des arguments
  supplémentaires au script).

### 4.6 Passe 2 et conception détaillée de l'UI

Volontairement mis en attente tant que la Passe 1 (notamment §4.1 à §4.3) n'est
pas stabilisée :
- Catalogue des actions de Passe 2 et gestion des résultats réutilisables.
- Rapport des lignes / actions ignorées et des valeurs non reconnues (*drift*).
- Maquette détaillée des panneaux 2, 3 et 4 (navigation, annulation, édition du
  code généré).
