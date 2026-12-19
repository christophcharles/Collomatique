# Assistant d'importation — design v2

> **Statut : design stabilisé (prêt pour implémentation).** Ce document remplace
> `docs/plans/import_assistant_design.md` (devenu partiellement caduc). Il pose
> l'architecture retenue pour la v1 de l'assistant d'importation et le plan
> d'implémentation par étapes.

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
   - **En bas (pleine largeur)** : deux sections empilées utilisant le même
     composant de **liste ordonnée d'étapes** :
     - **Avant la boucle** (optionnelle) : étapes exécutées une seule fois avant
       de parcourir le tableau (sans accès aux colonnes du tableau). Utile pour
       créer une période par défaut, figer les matières déjà existantes avant
       d'en créer de nouvelles, ou résoudre des constantes.
     - **Pour chaque ligne** : étapes exécutées dans `for row in sheet:`, avec
       accès aux colonnes du tableau et aux variables définies dans *Avant la
       boucle*.
     Chaque section distingue visuellement deux sortes de lignes :
     - des **Variables** (nommées, typées `Option<T>` ou `List<T>`, avec chaîne
       de repli `[f1, f2, …]`) ;
     - des **Actions** (sans nom, sans type de sortie, sans chaîne de repli :
       uniquement des modifications du colloscope).
3. **Script Python généré** : lecture du script, « Enregistrer le script » et
   « Exécuter ».

Dans le script Python généré, l'exécution reflète exactement ces deux sections
sans remontage implicite (les effets de bord d'une ligne pouvant modifier les
résultats de `tous les <Type>` ou de `create` sur les lignes suivantes) :
d'abord les étapes *Avant la boucle*, puis **une seule boucle** `for row in sheet:`.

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

- **Convention CLI (`argparse`) du script généré** :
  - **Positionnel** : `fichier` (obligatoire ; sans argument, le script échoue
    proprement en indiquant qu'aucun fichier n'a été spécifié).
  - **Options de lecture** (avec comme valeurs par défaut celles choisies lors
    de la création du script) :
    - `--encoding`, `--delimiter`, `--sheet`, `--header-row` / `--no-header` ;
    - `--rows` : filtrage des lignes avec syntaxe compacte 1-based (ex.
      `--rows 2-50` ou `--rows 2,5,8-12`). **Jamais** figé par défaut dans le
      script enregistré (qui traite toujours toutes les lignes par défaut, une
      sélection de lignes étant spécifique à un fichier donné).
  - **Autres options** :
    - `--doc` (optionnel, par défaut `None`, transmis à
      `clm.default_document(args.doc)` pour le mode batch standalone ; ignoré
      quand lancé depuis Collomatique qui fournit déjà `current_document()`) ;
    - `-v` / `--verbose` (traces de progression).
- **En CLI / batch** :
  - Depuis Collomatique : transmission d'arguments supplémentaires au script via
    `--`, ex. `collomatique fichier.collomatique --python-file import.py -- eleves.csv -v`.
  - En standalone : `python3 import.py eleves.csv --doc fichier.collomatique -v`.
- **Côté GUI (importation)** : la boîte de dialogue `sheet_params` vit côté GUI
  *avant* le lancement de Python. Le flux d'importation pourra proposer deux
  entrées :
  1. **Créer un nouveau script d'importation** (l'assistant complet). À l'étape
     3, le bouton **« Exécuter »** lance le script généré exactement comme
     ci-dessous, en lui passant les arguments CLI issus de l'étape 1 (y compris
     `--rows` si une plage ou sélection a été choisie).
  2. **Importer avec un script existant** : la GUI ouvre d'abord le sélecteur de
     fichier et `sheet_params` (avec ses défauts habituels : `guess_encoding`,
     `;`, en-tête actif et aperçu live), puis lance le script choisi en lui
     passant le fichier et les paramètres effectivement retenus via `sys.argv`.
- **Plomberie nécessaire** :
  - Exposer `generic/sheets` dans le module Python `collomatique`.
  - Faire remonter les paramètres de lecture retenus par `sheet_params` en plus
    de `Sheet`.
  - Permettre à `run_python_script` (`colloscopes/python-runner` et
    `AppInitMsg::RunPythonScript`) ainsi qu'à `collomatique --python-file` (via
    `--`) de transmettre des arguments dans `sys.argv`.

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
- **Entités du colloscope (Variables `lookup` / `create` / `tous les <Type>` + Actions ciblées)** :
  Chaque type d'entité dispose d'une primitive **`tous les <Type>`** (`List<T>`,
  ex. `toutes_les_périodes`, `toutes_les_matières`, `tous_les_élèves`, …),
  utile notamment dans *Avant la boucle* (ex. figer les matières du tronc commun
  existantes avant de créer les options, ou inscrire sur toutes les périodes).
  - **Élèves (`Student`)** : `lookup`, `create(prénom, nom)`, `tous` ; actions
    `Définir email`, `Définir téléphone`, `Exclure / inclure`,
    `Inscrire / désinscrire(élève, matière, période)`.
  - **Matières (`Subject`)** : `lookup`, `create(nom)` (avec choix statique :
    interrogation par défaut ou sans interrogation), `toutes` ; actions
    `Associer liste de groupes(période, matière, liste)` (+ paramétrage
    d'interrogation).
  - **Colleurs (`Teacher`)** : `lookup`, `create(prénom, nom)`, `tous` ; actions
    `Définir email`, `Définir téléphone`, `Rattacher à une matière(colleur, matière)`.
  - **Créneaux (`Slot`)** : `create(matière, colleur, jour, heure)`, `tous` ;
    actions `Définir salle/info`, `Définir motif de semaines`, `Définir coût`.
  - **Incompatibilités (`Incompat`)** : `lookup(nom, matière)`,
    `create(nom, matière)`, `toutes` ; actions `Ajouter un créneau horaire`,
    `Définir motif de semaines`, `Définir nb créneaux libres min`.
  - **Listes de groupes (`GroupList`)** : `lookup(nom)`, `create(nom)`,
    `toutes` ; action `Ajouter élève au groupe(liste, nom_groupe, élève)`.
  - **Motifs de semaines (`WeekPattern`)** : `lookup(nom)`, `create(nom)`, `tous`.
  - **Périodes (`Period`)** : `lookup(rang)` (1re, 2e… période),
    `create(nb_semaines)`, `toutes`. Pour garantir au moins une période sur un
    document neuf avant d'inscrire sur toutes les périodes (cas Pronote Web), on
    enchaîne simplement dans *Avant la boucle* :
    `p1 = [lookup_period(1), create_period(10)]` puis
    `périodes = toutes_les_périodes()`.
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

## 5. Conception détaillée de l'UI (panneaux 2 et 3)

### Navigation et bouton d'annulation

- **Panneau 1 (`sheet_params`)** : `[Annuler]` à gauche — `[Suivant]` à droite.
- **Panneau 2 (Configuration)** : `[Précédent] [✕]` à gauche — `[Suivant]` à
  droite (`Précédent` tout au bord gauche pour éviter les clics accidentels sur
  `✕`, qui porte un tooltip « Annuler »).
- **Panneau 3 (Script Python)** : `[Précédent] [✕]` à gauche — `[Exécuter]`
  (accentué) à droite, et `[Enregistrer le script]` en bas du panneau.
- **Confirmation d'annulation** : déclenchée dès qu'au moins une étape a été
  configurée (via `✕` ou fermeture fenêtre / Échap).
- **Navigation bidirectionnelle** : revenir au panneau 1 conserve autant que
  possible la configuration du panneau 2 (grâce aux `ColId` stables).

### Édition des étapes (panneau 2)

- **Style retenu en v1 : liste résumée + dialogue modal d'édition** (cohérent
  avec le reste des éditeurs GTK4 de Collomatique).
  - Chaque étape de *Avant la boucle* et *Pour chaque ligne* s'affiche sur une
    ligne compacte et lisible (avec boutons Monter / Descendre / Modifier /
    Supprimer).
  - Cliquer sur « Modifier » ou sur `+ Variable` / `+ Action` ouvre un dialogue
    modal dédié.
- **Notations de types compactes** (évite le jargon `Option<T>` / `List<T>`) :
  - **`?Élève`** pour une valeur optionnelle (avec tooltip explicatif),
  - **`[Élève]`** pour une liste d'éléments non-`None`.
- **Langue : 100 % français dans l'UI, lien discret vers le Python** :
  - Tous les noms de types (`Élève`, `Matière`, `Colleur`, `Créneau`,
    `Incompatibilité`, `Liste de groupes`, `Motif de semaines`, `Période`,
    `Texte`, `Nombre`, `Date`, `Heure`, `Durée`, `Jour`) et de fonctions
    (`Rechercher un élève`, `Créer un élève`, `Inscrire l'élève`, …) sont en
    français, cohérents avec le reste de l'application.
  - Dans le **dialogue d'édition**, un petit commentaire discret précise la
    fonction / l'appel Python correspondant (ex. `doc.students` /
    `doc.assignments.set`) pour faciliter le passage au script généré.
  - Le script Python généré utilise les noms de variables choisis par
    l'utilisateur (normalisés si besoin en identifiants Python valides, sans
    collision avec `doc`/`sheet`/`row`/`clm`) et de courts commentaires en
    français rappelant chaque étape.

---

## 6. API Python pour `generic/sheets`

Pour qu'un même script généré fonctionne indifféremment sur un `.csv` ou un
tableur (`.ods`, `.xlsx`, `.xls`), on expose une **fonction unique** sur le
module `collomatique` :

```python
sheet = clm.open_sheet(
    path,
    *,
    encoding=None,    # CSV uniquement (None -> détection auto via guess_encoding)
    delimiter=None,   # CSV uniquement (None -> ';')
    sheet=None,       # Calc uniquement (None -> 1re feuille)
    header_row=1,     # 1-based (cohérent avec sheet_params et Calc), ou None si pas d'en-tête
    rows=None,        # 1-based : ex. "2-50", "2,5,8-12", ou None (= toutes les lignes)
)
```

- **Détection du format** : automatique d'après l'extension (`.ods`, `.xlsx`,
  `.xls` → Calc ; sinon CSV).
- **Paramètres incompatibles** : `open_sheet` lève `ValueError` si on mélange
  des options CSV et Calc (par ex. `encoding` ou `delimiter` sur un `.ods`, ou
  `sheet` sur un `.csv`, ou les deux à la fois).
- **Gestion des défauts dans le script généré** : si un script a été créé depuis
  un CSV (avec `DEFAULT_ENCODING` / `DEFAULT_DELIMITER`) et qu'il est relancé
  plus tard sur un `.ods`, le script n'applique ses défauts CSV que lorsque le
  fichier cible est un CSV (et `DEFAULT_SHEET` uniquement pour un tableur). Les
  options **explicitement** passées sur la CLI restent transmises telles quelles
  à `open_sheet` (et déclenchent donc bien `ValueError` si incompatibles).

---

## 7. Plan d'implémentation par étapes

1. **Plomberie CLI & `sheets` en Python**
   - Exposer `generic/sheets` dans `colloscopes/python` (`clm.open_sheet`, objet
     `Sheet`, lignes/cellules typées, parseur `rows` 1-based, tests pytest).
   - Transmettre `args: Vec<String>` dans `sys.argv` via
     `colloscopes/python-runner`, `AppInitMsg::RunPythonScript`, et
     `collomatique --python-file <script> -- [args...]`.
2. **Paramètres de lecture en sortie de `sheet_params`**
   - Faire remonter les paramètres de lecture retenus (CSV vs Calc, encodage,
     délimiteur, feuille, `header_row`, sélection de lignes) à côté de `Sheet`
     dans `sheet_params::WidgetOutput::Finished`.
   - Ajouter le flux GUI **« Importer avec un script existant »** (sélecteur de
     fichier + `sheet_params` + choix de script → exécution avec `sys.argv`).
3. **Modèle de données de l'assistant & générateur de script Python**
   - Définir le modèle Rust pur (sans GTK) : sections *Avant la boucle* /
     *Pour chaque ligne*, variables (chaîne de repli, typage `?T` / `[T]`,
     produit cartésien), actions ciblées, catalogue v1, génération du script
     Python (`argparse`, helpers lisibles, commentaires français).
   - Tests bout-en-bout exécutant réellement le script généré sur un CSV exemple
     (notamment un test complet reproduisant `import_pronote_web_2026_08_31.py`
     sur document vide et sur document déjà peuplé).
4. **UI GTK4 des panneaux 2 et 3**
   - Intégrer la navigation 3 panneaux dans `import_assistant/window.rs`
     (`[Précédent] [✕] ... [Suivant]/[Exécuter]`, confirmation d'annulation).
   - Implémenter le panneau 2 (aperçu du tableau en haut, listes *Avant la
     boucle* et *Pour chaque ligne* en bas, dialogues d'édition Variable/Action
     avec notations `?Type`/`[Type]` et indice Python discret).
   - Implémenter le panneau 3 (affichage monospace du script, « Enregistrer le
     script », « Exécuter » via le même chemin `sys.argv`).
