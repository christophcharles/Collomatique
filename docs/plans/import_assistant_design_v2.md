# Assistant d'importation — nouveau design (en cours de rédaction)

> **Statut : brouillon vivant.** Ce document remplace progressivement
> `docs/plans/import_assistant_design.md` (devenu partiellement caduc).
> Il distingue explicitement ce qui est acquis, les décisions arrêtées pour
> le nouveau modèle, et les points qui restent à trancher avant l'implémentation.

---

## 1. Objectif et acquis conservés

L'assistant d'importation part d'un fichier tabulaire (CSV, ODS, XLSX, XLS) et
permet de construire **un script Python réutilisable** qui importe des données dans
un document Collomatique. Générer du Python (plutôt qu'importer en boîte noire)
reste le cœur du design : le script est lisible, modifiable à la main pour les cas
tordus, et réutilisable sur d'autres fichiers ou d'autres années.

**Critère minimal de référence (« minimum syndical ») :** l'assistant doit
permettre de reproduire (et à terme de remplacer) le script
`scripts/import_pronote_web_2026_08_31.py` (élèves + matières/options +
inscriptions), et couvrir proprement les autres imports usuels (colleurs,
créneaux, incompatibilités, listes de groupes).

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
- **Exécution du script** : via le mécanisme existant d'exécution de script Python
  (sous-processus worker, résultat validé en un seul créneau d'annulation,
  `clm.default_document()` + `with doc.transaction(...)` + `doc.save()`).

---

## 2. Structure générale de l'assistant (3 panneaux)

L'assistant abandonne la découpe en 4 panneaux (« 2 passes » séparées + aperçu
temps réel des variables) au profit de **3 panneaux** :

1. **Chargement du fichier** (`sheet_params`, déjà implémenté) : choix du
   fichier, paramètres CSV/Calc, en-têtes, sélection des lignes.
2. **Configuration de l'import** (un seul panneau) :
   - **En haut** : aperçu en lecture seule du tableau chargé (en-têtes, numéros
     de colonnes et lignes retenues), pour garder les données brutes sous les
     yeux pendant toute la configuration. Pas d'aperçu temps réel des variables
     (inutilement complexe avec les créations ; la vérification se fait via le
     script généré et une transaction annulable en un `Ctrl+Z`).
   - **En bas (pleine largeur)** : une **liste ordonnée d'étapes** exécutées
     ligne par ligne, distinguant visuellement deux sortes de lignes :
     - des **Variables** (nommées, typées `Option<T>` ou `List<T>`, avec chaîne
       de repli `[f1, f2, …]`) ;
     - des **Actions** (sans nom, sans type de sortie, sans chaîne de repli :
       uniquement des modifications du colloscope).
3. **Script Python généré** : lecture du script, « Enregistrer le script » et
   « Exécuter ».

Dans le script Python généré, l'exécution se fait en **une seule boucle**
`for row in sheet:` (les éventuelles valeurs qui ne dépendent d'aucune colonne
pouvant être calculées une fois avant la boucle). L'ordre des étapes de haut en
bas correspond exactement à l'ordre d'exécution dans le corps de boucle.

*(Si un cas très rare nécessite réellement deux boucles sur le fichier — par ex.
une référence avant de la ligne 1 vers la ligne 8 — l'utilisateur peut éditer le
script Python généré.)*

---

## 3. Chargement du tableau et invocation des scripts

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
  de lecture par options CLI (et activer les traces de progression via
  `-v` / `--verbose`).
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

## 4. Modèle de données et d'exécution (Variables et Actions)

### Types et règle unique (sans exception)

On abandonne les **tuples hétérogènes** en sortie de transformeur ainsi que
l'imbrication d'adaptateurs à l'intérieur d'un transformeur unique (pour extraire
nom et prénom d'une même colonne, on crée deux variables distinctes).

- **Ensemble fermé de types de base fortement typés** :
  - scalaires : texte, nombre, booléen, date, heure, durée, jour… ;
  - objets du colloscope : matière (`Subject`), élève (`Student`), colleur
    (`Teacher`), créneau (`Slot`), incompatibilité (`Incompat`), liste de
    groupes (`GroupList`), motif de semaines (`WeekPattern`), période (`Period`).
- **Exactement deux formes de type** (jamais de `List<Option<T>>` ni de
  `List<List<T>>`) :
  - **`Option<T>`** (`Some(x)` ou `None`),
  - **`List<T>`** (liste d'éléments `T` non-`None` ; une liste vide `[]` est
    distincte de `None`).
- **Règle unique appliquée partout (Variables comme Actions, sans exception) :**
  - **`None` est toujours ignoré** (saute l'évaluation de la fonction ou
    l'exécution de l'action).
  - **`List<T>` déclenche toujours le produit cartésien** sur les entrées de
    type liste distinctes qui apparaissent dans l'étape.
- **Pas de code Python libre dans l'assistant en v1** (ni en Variable, ni en
  Action) : garde le modèle et l'UI simples ; pour tout cas hors norme, on édite
  le script Python généré à l'étape 3.

### Étapes « Variable » : chaîne de repli et produit cartésien

Chaque Variable est nommée, typée, et peut prendre en entrée des **colonnes** du
tableau, des **valeurs constantes** saisies à la main, ou des **variables
définies plus haut** (référencées par identité stable pour supporter le
réordonnancement).

Elle porte une **liste ordonnée de fonctions** (`f1`, `f2`, …) de même type de
base de sortie `R`, essayées les unes après les autres jusqu'au premier résultat
non-`None` :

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
    écarté (`filter_map` → pas de `None` dans une `List<R>`).
  - Si une fonction est elle-même productrice de liste (ex. `split`), ses
    résultats sont aplatis dans la liste de sortie (`extend` → pas de
    `List<List<R>>`).

Ce mécanisme sépare **`lookup` et `create`** comme primitives indépendantes tout
en offrant naturellement :
- `[lookup]` seul → recherche uniquement ;
- `[lookup, create]` → *lookup-or-create* **idempotent** (y compris élément par
  élément sur une liste) ;
- `[create]` seul → création sans recherche préalable ;
- `[lookup_1, lookup_2, constante]` → replis en cascade sans concept supplémentaire.

### Étapes « Action » et création minimale

Pour que la règle « `None` est toujours ignoré » reste **sans exception** même
face aux champs facultatifs du modèle Collomatique :

- **`create_*` minimal + valeurs par défaut statiques** : chaque primitive de
  création ne prend en entrée variable que ses **champs obligatoires** (ex.
  `create_student(prénom, nom)`, `create_subject(nom)`,
  `create_slot(matière, colleur, jour, heure)`, `create_incompat(nom, matière)`),
  et initialise les autres champs à des valeurs par défaut configurables sur le
  bloc (y compris `None`, par ex. `week_pattern = None`, `extra_info = ""`,
  `cost = 0`).
- **Actions ciblées** : les propriétés facultatives issues de colonnes du CSV
  sont renseignées ensuite par des actions unitaires (`Définir l'email`,
  `Définir le téléphone`, `Définir le motif de semaines`, `Définir la salle`,
  `Définir le coût`…). Si la colonne est vide (`None`), l'action est ignorée —
  ce qui laisse la valeur par défaut (ou la valeur existante) intacte sans
  jamais rien écraser par erreur.
- **Intercalage naturel** : grâce à la liste unique ordonnée d'étapes, une action
  préalable requise par un invariant Collomatique peut s'exécuter avant une
  création qui en dépend (par ex. `Rattacher colleur à matière(colleur, matière)`
  avant `créneau = [create_slot(matière, colleur, jour, heure)]`, puis
  `Définir motif de semaines(créneau, semaines)`).

### Cases vides, `lookup`, `create`, avertissements et erreurs (v1)

- **Case vide = `None` (y compris en texte)** : cohérent avec `generic/sheets`
  (`Cell::Empty` pour une chaîne vide en CSV comme en Calc) et les autres
  accesseurs typés. Si on souhaite explicitement une chaîne vide `""`, utiliser
  le repli `[read_text(col), constante("")]`.
- **`None` ignoré** : silencieux par défaut (fonctionnement normal).
- **`lookup` (v1)** : renvoie l'objet uniquement sur **match unique** ; si 0
  match, renvoie `None` silencieusement ; si **plusieurs matchs**, renvoie `None`
  et affiche un `print` d'avertissement. *(Évolution v2 : option « prendre le
  premier match ».)*
- **`create` (v1)** : échoue, renvoie `None` et affiche un `print`
  d'avertissement si un objet correspondant existe déjà (évite notamment de
  créer un 3e doublon quand `lookup` a renvoyé `None` par ambiguïté).
  *(Évolution v2 : option « autoriser les doublons ».)*
- **Erreur API Collomatique** (ex. violation d'invariant) : on laisse
  l'exception remonter et stopper le script (la transaction annule tout).
- **Progression** : `print` de progression piloté par un flag CLI
  `-v` / `--verbose`.

### Catalogue envisagé (v1)

Volontairement limité (le script Python généré sert de soupape pour les cas
hors norme) :

- **Lecture / conversions simples** : texte, nombre, booléen, date, heure, durée, jour.
- **Transformations de chaînes / listes** :
  - découpage nom / prénom **paramétrable** (nom en premier vs prénom en premier,
    détection des majuscules, séparateur… pour couvrir `DUPONT Jean`,
    `Jean DUPONT`, etc., tout en restant lisible dans le script généré) ;
  - découpage d'une chaîne en liste (`split` par séparateur) ;
  - regroupement de plusieurs colonnes en liste (ex. `Option 1..4` → `List<str>`) ;
  - **traduction (table de correspondance simple)** : associe des valeurs
    d'entrée à des valeurs de sortie, renvoie `None` si absent. Composée avec la
    chaîne de repli, elle donne `[traduire(x)]` (ignore le reste),
    `[traduire(x), x]` (traduit les exceptions), `[traduire(x), constante("Autre")]`
    (valeur par défaut), marche sur `List<str>`, et génère un simple `dict.get(x)`.
- **Entités du colloscope (Variables `lookup` / `create` + Actions ciblées)** :
  - **Élèves (`Student`)** : `lookup`, `create(prénom, nom)` ; actions
    `Définir email`, `Définir téléphone`, `Exclure / inclure`,
    `Inscrire / désinscrire(élève, matière, période)`.
  - **Matières (`Subject`)** : `lookup`, `create(nom)` (avec choix statique :
    interrogation par défaut ou sans interrogation) ; actions
    `Associer liste de groupes(période, matière, liste)` (+ paramétrage
    d'interrogation).
  - **Colleurs (`Teacher`)** : `lookup`, `create(prénom, nom)` ; actions
    `Définir email`, `Définir téléphone`, `Rattacher à une matière(colleur, matière)`.
  - **Créneaux (`Slot`)** : `create(matière, colleur, jour, heure)` ; actions
    `Définir salle/info`, `Définir motif de semaines`, `Définir coût`.
  - **Incompatibilités (`Incompat`)** : `lookup(nom, matière)`,
    `create(nom, matière)` ; actions `Ajouter un créneau horaire`,
    `Définir motif de semaines`, `Définir nb créneaux libres min`.
  - **Listes de groupes (`GroupList`)** : `lookup(nom)`, `create(nom)` ; action
    `Ajouter élève au groupe(liste, nom_groupe, élève)`.
  - **Motifs de semaines (`WeekPattern`)** : `lookup(nom)`, `create(nom)`.
  - **Périodes (`Period`)** : *(modélisation précise encore en discussion, voir §5.1)*.
- **Constantes** : valeur scalaire saisie à la main (ou entité choisie).
- *(Piste ouverte)* : certaines briques génériques peuvent vivre dans le module
  `collomatique` lui-même pour alléger le script généré et servir aussi aux
  scripts écrits à la main.

### Référence aux colonnes dans le script généré

- **Option globale du panneau 2** : choisir si le script généré référence les
  colonnes **par nom d'en-tête** ou **par numéro de colonne** (sans mélanger les
  deux dans l'UI).
- Dans l'assistant, les références restent liées au fichier exemple via `ColId`
  et se traduisent dans l'un ou l'autre schéma à la génération du script.

---

## 5. Points restant à trancher

### 5.1 Gestion des périodes (`Period`)

Comment sélectionner/créer la ou les périodes cibles (ex. pour `Inscrire` ou
`Associer liste de groupes`) alors que les périodes n'ont pas de nom dans
Collomatique (uniquement leur ordre) et qu'un nouveau document peut n'en contenir
aucune. *(En cours de discussion.)*

### 5.2 Détails de l'interface CLI des scripts générés

- Convention exacte des arguments CLI (`sys.argv` / `argparse`) : chemin du
  fichier, encodage, séparateur, feuille, en-têtes, `-v` / `--verbose`, et
  **filtrage des lignes** (plage de lignes ou sélection manuelle issue de
  `sheet_params`).
- Interaction exacte avec `collomatique --python-file` (transmission des
  arguments supplémentaires au script).

### 5.3 Conception détaillée de l'UI (panneaux 2 et 3)

- Présentation et édition d'une étape Variable vs une étape Action dans la liste
  ordonnée sous le tableau.
- Placement du bouton d'annulation (avec confirmation) et navigation
  Précédent / Suivant entre les 3 panneaux.
- Forme exacte du script Python généré (lisibilité, commentaires, helpers).
