# Retouches et évolutions — Assistant d'importation

Document de travail listant les points structurels, ergonomiques et fonctionnels à reprendre après la première implémentation de l'assistant d'importation (fusionnée sur `import_assistant`).

## Ordre d'exécution retenu

1. **Chantier 2** — Ergonomie du panneau 2 et des dialogues d'édition *(terminé)*
2. **Chantier 1** — Panneau dédié « Importer » et recueil local de scripts *(terminé)*
3. **Chantier 3** — Sauvegarde de l'état intermédiaire en commentaire dans le `.py` + intégration de *« Repartir du modèle dans l'assistant »* dans le panneau « Importer » *(terminé)*
4. **Chantier 4** — Colonnes absentes tolérées, macros et motifs récurrents + premier script intégré `Import Pronote Web` *(terminé)*
5. **Chantier 5** — Diagnostics actionnables (corrections rapides) *(écarté — non retenu pour la V1, probablement abandonné)*

---

## Chantier 1 — Panneau dédié « Importer » et recueil local de scripts

### Constat
- Le bouton déroulant « Importer » dans la barre d'en-tête charge inutilement la HeaderBar et impose un `RelmActionGroup` local (`EditorActionGroup`) dans `editor.rs`, en décalage avec le reste de l'application où les `RelmAction` sont réservées aux actions globales (`AppActionGroup` dans `lib.rs`).
- Il manque un endroit naturel pour retrouver les scripts d'importation déjà créés ou utilisés, ainsi que des scripts modèles fournis avec Collomatique.

### Direction retenue
1. **Retirer le bouton « Importer » de la barre d'en-tête** ainsi que `EditorActionGroup`, `ImportAssistantAction` et `ImportWithScriptAction` dans `colloscopes/gtk4/src/editor.rs`.
2. **Ajouter un panneau dédié « Importer »** dans la barre latérale de l'éditeur, placé juste avant « Exporter » (`Colloscope` → `Importer` → `Exporter` → `Outils avancés`).
   - *Perspective ultérieure (hors de ce chantier) :* la découvrabilité d'un panneau placé en bas de barre latérale sera résolue plus tard par un premier panneau « Vue globale » contenant une checklist d'avancement du document, un bouton vers la prochaine étape manquante, et un raccourci direct vers le panneau « Importer ». Ce panneau « Vue globale » n'est pas un prérequis pour migrer l'importation.
3. **Organisation du répertoire `scripts/` et scripts embarqués :**
   - Déplacer les scripts existants dans `scripts/examples/`.
   - Créer un dossier `scripts/builtin/` (laissé vide de `.py` pour l'instant, avec un `README.md` documentant la convention).
   - Découverte à la compilation via un `build.rs` dans `collomatique-settings` qui scanne `scripts/builtin/*.py` et intègre automatiquement chaque script dans le binaire (nom affiché issu d'une directive `# name: ...` en tête de fichier, ou du nom de fichier par défaut).
4. **Structure du panneau « Importer » :**
   - **Bouton principal « Créer un nouveau script »** : lance l'assistant d'importation.
   - **Recueil unifié de scripts (`boxed-list` libadwaita)** regroupant dans une seule liste les scripts locaux (créés par l'assistant ou importés) et les scripts intégrés fournis avec Collomatique :
     - **Distinction visuelle :** badge discret *« Intégré »* sur les scripts fournis avec Collomatique.
     - **Bouton « Importer un script… »** : copie un fichier `.py` extérieur dans le recueil local (permet le cycle *exporter → modifier dans un éditeur externe → réimporter*, sans éditeur de code intégré dans Collomatique).
     - **Tri et filtre :** sélecteur de tri compact (*« Récents »* par défaut / *« Nom (A → Z) »*) et sélecteur de filtre (*« Tous » / « Personnels » / « Intégrés »*, masqué automatiquement s'il n'y a aucun script intégré).
     - **Dates et ordre par récence :** chaque script local stocke `created_at` (date de création/importation) et `last_used_at: Option<u64>`. Le tri par récence utilise `last_used_at.unwrap_or(created_at)` en ordre décroissant : un script tout juste importé apparaît donc immédiatement en haut (avec le sous-titre *« Jamais exécuté »*) puis descend naturellement au fil des autres exécutions. Les scripts intégrés mémorisent également leur `last_used_at` dans l'index (jamais utilisés ils apparaissent en bas triés par nom, et remontent automatiquement dès qu'on les exécute).
     - **Actions par ligne :**
       - scripts locaux : *Exécuter*, *Voir le code*, *Renommer*, *Exporter (`.py`)*, *Supprimer* ;
       - scripts intégrés : *Exécuter*, *Voir le code*, *Exporter (`.py`)* (pas de renommage ni de suppression).
   - **Scripts extérieurs (disque) :**
     - Bouton « Exécuter un script extérieur… » (sélection du `.py` sur disque puis choix du tableur).
     - **Liste des scripts extérieurs récemment utilisés** : section dédiée en dessous, calquée sur `collomatique_settings::recent_files` (double chemin `access`/`display` pour le portail XDG, vérification de l'existence/accessibilité à chaque rafraîchissement, affichage grisé si indisponible, bouton d'effacement de la liste).
5. **Deux chemins bien distincts entre création et exécution :**
   - **Exécution d'un script existant** (intégré, local ou extérieur) :
     - Ne crée **jamais** de nouvelle entrée dans le recueil local ; met uniquement à jour `last_used_at` (recueil) ou l'historique des scripts extérieurs récents.
     - Flux uniforme : *choix du fichier tableur (CSV/ODS/XLSX)* → *`sheet_params_dialog`* → **confirmation de sécurité (`check_script_dialog`) systématique** pour tous les scripts lancés depuis le panneau → exécution.
   - **Création d'un nouveau script dans l'assistant (panneau 3) :**
     - Retirer le bouton « Enregistrer » de l'assistant et afficher une courte mention discrète indiquant que l'exécution enregistrera automatiquement le script dans le recueil local.
     - À l'exécution depuis l'étape 3 (sans passer par `check_script_dialog` puisque l'utilisateur vient de lire le script généré), enregistrer le nouveau script dans le recueil local sous le libellé d'action (`action_desc`, suffixé ` (2)`, ` (3)`… en cas de collision de nom), **sans dédoublonnage par contenu**, avec `created_at = last_used_at = now`.
6. **Stockage dans `collomatique-settings` (zéro dépendance GTK/GLib) :**
   - Dans `config_dir()` (même emplacement que `recent-files.json`) :
     - sous-dossier `import-scripts/` avec un `index.json` (métadonnées des scripts locaux + map `last_used_at` des scripts intégrés) et un fichier `<id>.py` par script local (évite tout problème d'encodage, de caractères spéciaux ou de casse dans les noms de fichiers) ;
     - fichier séparé `recent-import-scripts.json` utilisant le même mécanisme verrouillé/atomique que `recent_files`.
   - Horodatages stockés en secondes Unix (`u64`) dans `collomatique-settings` ; formatage des dates côté UI en Rust pur via `chrono` (déjà dépendance du workspace et de `collomatique-gtk4`), sans dépendance à `glib`.

---

## Chantier 2 — Ergonomie du panneau 2 et des dialogues d'édition

### 2.1. Masquer / replier « Avant la boucle » par défaut
- La section « Avant la boucle » occupe trop de place à l'écran alors que la plupart des imports ne s'en servent pas (ou uniquement pour s'assurer qu'il existe une période).
- **Direction retenue :** `gtk::Expander` replié par défaut lorsqu'elle est vide (titre discret avec compteur d'étapes), et déplié automatiquement dès qu'elle contient au moins une étape (avec icône de diagnostic sur le titre si l'utilisateur la replie alors qu'elle contient une erreur ou un avertissement).

### 2.2. Boîte de dialogue « Variable » : type inféré, explication explicite, validation et résultat anonyme
- **Pilule de type (`?T` / `[T]`) et mélange Liste / Option (Option B retenue) :**
  - Conserver l'inférence automatique de cardinalité (`?T` vs `[T]`, qui gère naturellement le produit cartésien lorsqu'une variable liste est passée en entrée).
  - Retirer la pilule de la barre du haut (`Nom` / `Type`) et la placer sur **une ligne dédiée juste en dessous**, accompagnée d'une explication claire et explicite de la sémantique active :
    - `?T` : *les fonctions sont essayées dans l'ordre jusqu'à obtenir une valeur* ;
    - `[T]` par produit cartésien : *la chaîne est appliquée à chaque élément de « … »* ;
    - `[T]` par producteur de liste : *les fonctions sont essayées dans l'ordre jusqu'à obtenir une liste non vide* ;
    - `[T]` avec mélange producteur de liste + fonction scalaire : indiquer **explicitement** que les fonctions renvoyant une valeur unique sont promues en liste à 1 élément.
  - Afficher également un petit badge discret (`?T` / `[T]`) sur chaque carte de repli pour voir immédiatement quelle fonction renvoie une liste.
- **Raison de désactivation du bouton « Valider » :** ajouter un tooltip explicite sur le bouton « Valider » lorsqu'il est désactivé (et un court rappel discret si le nom est vide ou déjà utilisé).
- **Résultat non nommé (effets de bord uniquement) :**
  - Introduire `FunctionCall::has_side_effect(&self) -> bool` (vrai uniquement pour les fonctions `Create*`) et rendre `VariableStep.name` optionnel (`Option<String>`).
  - Proposer une case à cocher *« Ne pas stocker le résultat dans une variable (effets de bord uniquement) »*, décochée par défaut :
    - **grisée** avec tooltip explicatif tant qu'aucune fonction de la chaîne n'a d'effet de bord **ou** tant qu'un nom de variable est saisi (il faut effacer le nom avant de pouvoir cocher la case) ;
    - décochée automatiquement si l'utilisateur retire la dernière fonction à effet de bord ;
    - lorsque cochée, le champ Nom est désactivé et l'étape n'expose aucune variable en portée (émise avec une variable temporaire dans `codegen.rs`).

### 2.3. Supprimer « — Non défini — » des sélecteurs d'entrée (`InputPickerRow`)
- **Constat :** dans le modèle actuel, **tous** les paramètres de fonctions et d'actions sont obligatoires (`ValueInput::Unset` n'est jamais une valeur valide à l'exécution). Proposer `— Non défini —` comme choix dans le menu de type de source (`Colonne` / `Variable` / `Constante`) est déroutant — particulièrement sur les paramètres d'entité où seule `Variable` a un sens.
- **Direction retenue (simple, sans élément sentinelle) :**
  - Ne plus proposer `— Non défini —` comme nature de source.
  - Pour un paramètre d'entité : supprimer le menu de nature de source et afficher directement le sélecteur de variable (pré-sélectionnant la variable compatible la plus récente s'il en existe une), ou le label grisé *« Aucune variable « … » disponible »* s'il n'en existe aucune.
  - Pour un paramètre scalaire : proposer uniquement les natures valides (`Colonne`, `Variable`, `Constante` dans la boucle ; `Variable`, `Constante` avant la boucle) et **pré-sélectionner directement une valeur valide** (1re colonne disponible dans la boucle, constante par défaut avant la boucle ou si la feuille n'a aucune colonne, ou variable la plus récente quand on bascule sur `Variable`), en gardant le modèle strictement synchronisé avec la sélection affichée.

---

## Chantier 3 — Sauvegarde de l'état intermédiaire et modèles éditables

### Constat
- Aujourd'hui, une fois le script Python généré, la configuration visuelle (`ImportPlan`) est perdue : on ne peut ni revenir modifier un script créé avec l'assistant, ni repartir d'un script existant comme point de départ.

### Direction retenue
1. **Séparation entre identifiant interne de colonne (`PlanColId`) et référence portable (`ColumnRef`) :**
   - Dans les règles (`ImportPlan`), `ValueInput::Column(PlanColId)` référence un identifiant interne (`PlanColId(u64)`) afin que les règles soient identiques en mémoire, à l'export et à l'import (zéro duplication de types).
   - **En mémoire pendant l'édition :** `ImportPlan` maintient une table `PlanColId -> LiveColumn` où `LiveColumn` vaut :
     - `Bound(ColId)` (colonne physique de la feuille ouverte — préserve intégralement les allers-retours Panneau 1 ↔ Panneau 2, la bascule `ByHeader` ↔ `ByIndex` et le futur masquage de colonnes) ;
     - `Unresolved(ColumnRef)` (colonne attendue par un modèle rechargé mais introuvable ou ambiguë dans le nouveau tableur).
     - Au passage Panneau 1 → Panneau 2, toute colonne de la feuille non encore présente reçoit un `PlanColId` à la volée, et les entrées `Unresolved` sont re-tentées contre la nouvelle feuille (pas de nettoyage d'orphelins pendant l'édition).
   - **À l'export (JSON) :** on sérialise `{ "plan": ..., "columns": { ... } }` où `columns` ne contient **que les `PlanColId` effectivement référencés** par les règles, traduits selon `column_ref_mode` en `ColumnRef::ByHeader(String)` ou `ColumnRef::ByIndex(usize)`. Le JSON embarqué est ainsi **100 % autonome** (aucun `ColId`, aucune trace du fichier d'origine ni des colonnes non utilisées).
   - **À l'import :**
     - la désérialisation de `{ plan, columns }` fonctionne **sans tableur ouvert** (permettant au panneau « Importer » de déterminer l'état du modèle immédiatement) ;
     - au passage Panneau 1 → Panneau 2 sur le nouveau tableur, chaque entrée de `columns` est associée au `ColId` correspondant (`Bound(col_id)`) ou marquée `Unresolved(col_ref)` (introuvable ou ambiguë).
   - **Comportement en cas d'erreur de colonne dans les dialogues (`InputPickerRow`) :**
     - jamais de remplacement silencieux par la 1re colonne ;
     - une entrée en erreur est conservée sélectionnée en fin de menu déroulant avec un libellé explicite (*« « Élèves » (introuvable) »*, *« « Option » (ambiguë) »*, *« Col. 6 (introuvable) »*, *« Colonne absente (#3) »*) et disparaît dès que l'utilisateur choisit une colonne valide ;
     - en Panneau 2, l'étape affiche le diagnostic d'erreur rouge correspondant et bloque « Suivant » jusqu'à correction.

2. **Sérialisation JSON directe sans versionnage (pour l'instant) :**
   - Sérialisation/désérialisation JSON directe (`serde` + `serde_json`), sans aucun numéro de version du format tant que la fonctionnalité n'est pas stabilisée.
   - **Politique de compatibilité :** seule une **même version de Collomatique** garantit le rechargement de ce qu'elle a produit. En cas d'échec de désérialisation, on signale que le modèle embarqué n'est pas compatible avec cette version (le script Python reste exécutable).
   - *Plus tard (une fois la fonctionnalité stabilisée) :* conception d'un vrai format versionné avec garantie de rétrocompatibilité.

3. **Embarquement en commentaire en fin de `.py` + empreinte SHA-256 :**
   - Bloc de commentaires délimité en toute fin de fichier généré :
     - `# === COLLOMATIQUE IMPORT PLAN ===`
     - `# sha256: <hex>` (calculé via la crate standard `sha2` sur le code Python précédant le bloc, avec fins de lignes normalisées `\n` pour tolérer CRLF/LF)
     - JSON compact découpé sur des lignes `# …` (~100 caractères) pour ne pas alourdir la fin du fichier ni créer une ligne kilométrique
     - `# === END COLLOMATIQUE IMPORT PLAN ===`
   - Si l'empreinte SHA-256 diffère à la réouverture (code Python modifié manuellement après coup), afficher un **bandeau d'avertissement non bloquant** dans l'assistant (*« Le code Python de ce script a été modifié manuellement : le modèle embarqué ne reflète plus exactement son comportement actuel »*).

4. **Intégration dans le panneau « Importer » et l'assistant :**
   - Sur chaque ligne du **recueil** (scripts locaux **et** scripts intégrés, pas sur les scripts extérieurs récents), ajouter un bouton *« Repartir de ce modèle dans l'assistant »* avec **3 états visuels** :
     - **Modèle valide :** actif (`document-edit-symbolic`), tooltip *« Repartir de ce modèle dans l'assistant »* ;
     - **Aucun modèle embarqué :** grisé (`document-edit-symbolic`), tooltip *« Ce script n'a pas été généré par l'assistant »* ;
     - **Modèle présent mais illisible / incompatible :** grisé avec style d'avertissement (`warning` / `dialog-warning-symbolic`), tooltip *« Le modèle embarqué n'est pas compatible avec cette version de Collomatique »*.
   - **Parcours à l'ouverture :** clic → sélection du fichier tableur → ouverture de l'assistant à l'étape 1 (détection auto des paramètres sur ce fichier) → étape 2 pré-remplie avec le `ImportPlan` rechargé (+ bandeau d'avertissement éventuel si le Python avait divergé) → étape 3 enregistrant toujours un **nouveau** script dans le recueil à l'exécution (aucun écrasement du script d'origine).
   - **Modèles intégrés (`scripts/builtin/`) :** on attend le **Chantier 4** (macros) avant d'y ajouter le premier modèle Pronote Web afin qu'il embarque directement un plan propre avec macros.

---

## Chantier 4 — Colonnes absentes tolérées, macros et motifs récurrents

### Constat
1. **Colonnes absentes dans des exports à géométrie variable (ex. Pronote Web) :**
   - Certains exports adaptent leur nombre de colonnes selon les données (ex. `Option 1`, `Option 2`, `Option 3`, `Autres options`). Aujourd'hui, le code Python généré accède aux colonnes via `row[...]` et plante sur `KeyError` dès qu'une colonne attendue est absente, et le panneau 2 bloque toute colonne absente comme une erreur.
2. **Motifs répétitifs :**
   - Certains motifs très fréquents demandent aujourd'hui trop d'étapes manuelles et de variables intermédiaires :
     - **S'assurer qu'il existe au moins une période** et récupérer la liste des périodes ;
     - **Rechercher ou créer une entité** (`Élève`, `Matière`, `Colleur`, `Liste de groupes`, `Motif de semaines`, `Incompatibilité`) ;
     - **Extraire nom/prénom depuis 1 colonne combinée (`Nom complet`) et trouver/créer un élève ou un colleur**.

### Direction retenue

#### 4.1. Colonnes absentes tolérées et indicateur « Obligatoire » par usage
- **Modèle (`ValueInput::Column { id: PlanColId, required: bool }`) :**
  - L'indicateur `required` (`false` par défaut = colonne tolérée) est porté **par chaque usage de colonne** (et non globalement sur le `PlanColId`) afin que le modèle interne corresponde exactement au modèle visuel : décocher *« Obligatoire »* dans une étape n'affecte jamais une autre étape qui exige cette colonne.
  - Format JSON mis à jour immédiatement (toujours sans versionnage).
- **Interface (`InputPickerRow`) :**
  - Lorsque la source sélectionnée est `Colonne`, afficher une petite case à cocher discrète *« Obligatoire »* (décochée par défaut) à côté du menu déroulant de colonne, avec tooltip explicatif.
- **Validation (Panneau 2) :**
  - **En-tête ambiguë** (plusieurs colonnes portant le même nom) → toujours une **Erreur bloquante** (même si `required = false`, car `row.get(...)` lève également `ValueError`).
  - **Colonne absente** (`NotFound` ou indice hors bornes) + `required = true` → **Erreur bloquante** sur l'étape concernée.
  - **Colonne absente** + `required = false` → **Avertissement non bloquant** : l'utilisateur peut continuer et régénérer le script sans perdre la référence de colonne (utile lors de la réouverture d'un modèle sur un fichier partiel).
- **Génération Python (`codegen.rs`) :**
  - Autoriser la génération depuis `LiveColumn::Unresolved(ColumnRef)` pour les colonnes absentes non bloquantes.
  - Décider **statiquement à la génération** (pas de flag dynamique côté Python) quelles colonnes référencées sont obligatoires (au moins un usage `required = true`) et lesquelles sont facultatives (tous les usages à `required = false`) :
    - **Colonnes obligatoires :** émettre avant la transaction une vérification dédiée qui lève `ValueError` si la colonne manque, accompagnée d'un commentaire indiquant les étapes qui l'exigent.
    - **Colonnes facultatives :** émettre avant la boucle une vérification unique qui affiche un seul `print("Avertissement : ...")` par colonne absente, puis lire les cellules via des helpers `_read_*(row, key)` appuyés sur `row.get(key)` (qui renvoie `None` si la colonne n'existe pas).

#### 4.2. Macros internes au modèle logique (`ImportPlan`)
- **Principe d'expansion :**
  - Une macro est une étape (`Step::Macro(MacroStep)`) strictement interne à `ImportPlan`, sérialisée directement en JSON avec le reste.
  - Elle ne génère **jamais** de Python directement : `expand_with_mapping(&plan)` la développe en étapes élémentaires (`Step::Variable` / `Step::Action`), et la validation comme `codegen.rs` travaillent sur le plan développé.
  - Une macro qui expose une variable porte un `VarId` stable ; lors de l'expansion, l'étape élémentaire finale **réutilise ce même `VarId`**, de sorte qu'aucune étape suivante n'a besoin d'être réécrite (ni à la génération, ni lors du dépliage).
  - Les éventuelles variables internes intermédiaires (ex. `nom` / `prénom` lors d'une découpe 1 colonne) ne sont **pas stockées** dans la macro : elles sont allouées dynamiquement lors de l'expansion avec des noms lisibles dérivés du nom de sortie et dédupliqués contre *tous* les noms déjà présents dans le plan.
  - **Rattachement des diagnostics :** la validation remappe les diagnostics du plan développé sur l'étape macro d'origine dans l'interface, en dédoublonnant les messages identiques.
- **Catalogue des macros V1 :**
  1. **`EnsurePeriods` — « Périodes » (`[Période]`) :**
     - Renvoie la liste des périodes existantes, ou crée une première période de `week_count` semaines (défaut `10`) si le document n'en contient aucune, et renvoie `[p1]`.
     - Variable de sortie nommée (défaut `periodes`).
     - Se développe en une seule étape `VariableStep` : `[AllEntities(Period), CreatePeriod(week_count)]`.
  2. **`LookupOrCreate` — « Chercher ou créer » (`?Entité` ou `[Entité]`) :**
     - Disponible pour les **6 entités** disposant d'un couple `Lookup*` + `Create*` :
       - **Élève** (`Student`) et **Colleur** (`Teacher`) : choix entre **2 entrées** (`Prénom` + `Nom`) ou **1 entrée combinée** (`Nom complet` + mode de découpe + séparateur, restreinte à une entrée scalaire colonne / `?Texte` pour éviter un produit cartésien `N×N`) + `case_sensitive`.
       - **Matière** (`Subject`) : `Nom` + `case_sensitive` + `with_interrogation` (défaut `true`).
       - **Incompatibilité** (`Incompat`) : `Nom` + `Matière` + `case_sensitive` + `default_minimum_free_slots`.
       - **Liste de groupes** (`GroupList`) : `Nom` + `case_sensitive` + paramètres de création (`min/max`, `group_count`, `prefilled`).
       - **Motif de semaines** (`WeekPattern`) : `Nom` + `case_sensitive`.
     - Accepte naturellement les entrées listes via le produit cartésien existant (sauf le mode 1 colonne « Nom complet »).

#### 4.3. Ergonomie dans le Panneau 2 (`StepList`, `MacroDialog`, `ConfigPanel`)
- **Barre d'ajout uniforme dans les deux sections** (*Avant la boucle* et *Pour chaque ligne*, même ordre partout) :
  - **À gauche (production de données / variables) :** 3 boutons directs sans menu déroulant superflu en V1 : **`+ Chercher ou créer`**, **`+ Périodes`**, et un bouton compact **`+`** (tooltip : *« Ajouter une autre variable »*).
  - **À droite (modifications du document) :** **`+ Action`** comme actuellement.
- **Affichage d'une ligne macro dans `StepList` :**
  - Même ensemble de 4 actions que les autres étapes (`↑ ↓ ✎ 🗑`, pas de bouton « Déplier » piégeux sur la ligne).
  - Badge de type produit (`?Élève`, `[Matière]`, `[Période]`…) accompagné d'une mention discrète *« Macro »* et d'un résumé lisible reflétant ses paramètres.
- **Éditeur dédié (`MacroDialog`) et dépliage :**
  - Formulaire dédié simple exposant uniquement les paramètres utiles de la macro choisie.
  - En mode édition, bouton discret **« Déplier en étapes élémentaires »** en bas à gauche du dialogue : remplace la macro sur place dans le plan par les étapes élémentaires exactes issues de son expansion (en appliquant les réglages courants du dialogue).
- **Script intégré Pronote Web (`scripts/builtin/`) :**
  - Sera généré et ajouté **après** la fin du Chantier 4, une fois les macros et les colonnes absentes tolérées validées.

---

## Chantier 5 — Diagnostics actionnables (corrections rapides) *(écarté)*

*Écarté pour la V1 (et probablement abandonné) : le bouton direct `+ Périodes`, les colonnes facultatives tolérées et le script intégré `Import Pronote Web` rendent les corrections rapides automatiques superflues au regard de la complexité ajoutée.*

### Pistes initialement envisagées (archive)
- Permettre d'associer une action de correction rapide déclarative (`QuickFix`) à certains diagnostics affichés dans le panneau 2.
- **Cas d'usage prioritaire :** si une étape utilise une période alors que rien avant la boucle ne garantit l'existence d'une période, afficher un avertissement clair accompagné d'un bouton (ex. *« S'assurer qu'une période existe »*) qui insère directement la macro correspondante avant la boucle (et déplie la section « Avant la boucle »).
- **Autres pistes naturelles :** bascule en un clic vers la référence par numéro de colonne en cas d'en-tête manquant ou ambigu.


