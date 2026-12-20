# Retouches et évolutions — Assistant d'importation

Document de travail listant les points structurels, ergonomiques et fonctionnels à reprendre après la première implémentation de l'assistant d'importation (fusionnée sur `import_assistant`).

## Ordre d'exécution retenu

1. **Chantier 2** — Ergonomie du panneau 2 et des dialogues d'édition
2. **Chantier 1** — Panneau dédié « Importer » et recueil local de scripts *(sans la réouverture d'un script existant dans l'assistant)*
3. **Chantier 3** — Sauvegarde de l'état intermédiaire en commentaire dans le `.py` + intégration de *« Repartir du modèle dans l'assistant »* dans le panneau « Importer »
4. **Chantier 4** — Macros et motifs récurrents *(avec mise à jour au fil de l'eau de la sérialisation)*
5. **Chantier 5** — Diagnostics actionnables (corrections rapides, appuyées sur les macros)

---

## Chantier 1 — Panneau dédié « Importer » et recueil local de scripts

### Constat
- Le bouton déroulant « Importer » dans la barre d'en-tête charge inutilement la HeaderBar et impose un `RelmActionGroup` local (`EditorActionGroup`) dans `editor.rs`, en décalage avec le reste de l'application où les `RelmAction` sont réservées aux actions globales (`AppActionGroup` dans `lib.rs`).
- Il manque un endroit naturel pour retrouver les scripts d'importation déjà créés ou utilisés, ainsi que des scripts modèles fournis avec Collomatique.

### Direction retenue
1. **Retirer le bouton « Importer » de la barre d'en-tête** ainsi que `EditorActionGroup`, `ImportAssistantAction` et `ImportWithScriptAction` dans `colloscopes/gtk4/src/editor.rs`.
2. **Ajouter un panneau dédié « Importer »** dans la barre latérale de l'éditeur (en symétrie avec le panneau « Exporter »).
   - *Perspective ultérieure (hors de ce chantier) :* la découvrabilité d'un panneau placé en bas de barre latérale sera résolue plus tard par un premier panneau « Vue globale » contenant une checklist d'avancement du document, un bouton vers la prochaine étape manquante, et un raccourci direct vers le panneau « Importer ». Ce panneau « Vue globale » n'est pas un prérequis pour migrer l'importation.
3. **Structure du panneau « Importer » :**
   - **Créer un nouveau script** : lance l'assistant d'importation.
   - **Scripts fournis avec Collomatique (embarqués)** : scripts prêts à l'emploi intégrés au logiciel (ex. import Pronote Web), exécutables directement (et idéalement visualisables / exportables pour servir de base).
   - **Scripts locaux (recueil géré par Collomatique)** : stockés dans le répertoire local de Collomatique (via la crate `collomatique-settings`), alimentés de deux façons :
     - **Enregistrement automatique à l'exécution** depuis l'assistant : dès qu'on clique sur « Exécuter », le script généré est enregistré dans le recueil local (nommé automatiquement, par exemple à partir du libellé d'action de l'importation, avec un suffixe numérique en cas de collision).
     - **Bouton « Importer un script… »** : copie un fichier `.py` extérieur dans le recueil local (permet le cycle *exporter → modifier dans un éditeur externe → réimporter*, sans avoir besoin d'éditeur de code intégré dans Collomatique).
     - **Actions sur chaque script local :** exécuter, voir le code, renommer, exporter (`.py`), supprimer.
   - **Scripts extérieurs (disque) :**
     - Bouton « Exécuter un script extérieur… » (sélection sur disque).
     - **Liste des scripts extérieurs récemment utilisés** : réutilise le même modèle que `collomatique_settings::recent_files` (vérification de l'existence/accessibilité du fichier à chaque rafraîchissement, affichage grisé si indisponible, prise en charge sandbox/portail, effacement de la liste).
4. **Simplification de l'assistant (panneau 3) :**
   - Retirer le bouton « Enregistrer » de la fenêtre de l'assistant : l'exécution suffit à conserver le script dans le recueil local, et l'export en `.py` se fait ensuite depuis la liste du panneau « Importer ».

### Points à préciser avant implémentation
- **Emplacement dans la barre latérale** : juste avant « Exporter » (symétrie Importer / Exporter / Outils avancés) ou ailleurs ?
- **Tri des scripts locaux** : ordre alphabétique ou par date de dernière utilisation (les plus récents en haut) ?
- **Dédoublonnage / mise à jour lors de l'auto-sauvegarde** : si le contenu exact existe déjà dans le recueil, met-on juste à jour sa date d'utilisation au lieu de créer un doublon numéroté ?
- **Modification d'un script local existant** : pour la V1, uniquement *voir le code* + *exporter / réimporter*, pas d'édition en place dans Collomatique.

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
- **Sérialisation du plan (`ImportPlan`) :** sérialisation/désérialisation JSON directe (`serde_json`) du plan intermédiaire, sans aucun système de versionnage pour l'instant.
  - **Politique de compatibilité :** tant que la fonctionnalité n'est pas stabilisée, la seule garantie est qu'une **même version de Collomatique** sait recharger ce qu'elle a produit. Si la désérialisation échoue, on indique simplement que le modèle embarqué n'est pas rechargeable (le script Python lui-même reste bien sûr exécutable).
  - *Plus tard (une fois la fonctionnalité stabilisée) :* conception d'un vrai format versionné avec garantie de rétrocompatibilité (ouverture des anciens modèles dans les versions suivantes).
- **Embarquement en commentaire dans le script `.py` généré :** inclure le JSON du plan dans un bloc de commentaires délimité au sein du script Python généré.
  - Le fichier `.py` reste unique, autonome et exécutable tel quel.
  - Depuis le panneau « Importer » (Chantier 1), tout script contenant un bloc de plan valide peut être rouvert dans l'assistant (« Modifier / dupliquer dans l'assistant »).
  - **Modèles intégrés éditables :** les scripts fournis avec Collomatique (ex. Pronote Web) bénéficient automatiquement du même mécanisme et deviennent des modèles modifiables dans l'assistant.

### Points à préciser avant implémentation
- **Détection de divergence avec le Python :** si l'utilisateur a modifié le code Python à la main après coup sans toucher au bloc commentaire, il n'y a pas de risque d'écrasement (repartir du modèle dans l'assistant crée un **nouveau** script), mais une empreinte/hash du code généré permet de détecter la divergence et d'informer l'utilisateur au moment de repartir du modèle (« Le code Python de ce script a été modifié manuellement : le modèle embarqué ne reflète plus exactement son comportement actuel »).
- **Lisibilité du `.py` :** placer le bloc JSON en fin de fichier (ou compacté/pliable) pour ne pas polluer le début du script que l'utilisateur lit en premier.

---

## Chantier 4 — Macros et motifs récurrents

### Constat
Certains motifs très fréquents demandent aujourd'hui trop d'étapes manuelles et de variables intermédiaires :
1. **S'assurer qu'il existe au moins une période** (actuellement : variable factice avec repli `Chercher période 1` → `Créer période`).
2. **Rechercher ou créer une entité** (`Élève`, `Matière`, `Colleur`, `Liste de groupes`, etc.) — motif quasi systématique dans tout import.
3. **Extraire nom/prénom et trouver/créer un élève ou un colleur** :
   - depuis 2 colonnes (`Nom`, `Prénom`),
   - ou depuis 1 seule colonne combinée (`Nom Prénom`), ce qui oblige actuellement à créer 2 variables intermédiaires (`nom`, `prénom`) puis une 3e variable avec 2 replis.

### Direction à explorer
- Introduire une notion de **macro** strictement interne au modèle logique (`ImportPlan`) : une macro ne génère **pas** de Python directement, elle **se développe (expansion) en étapes élémentaires** (variables + actions), et c'est le générateur Python existant qui traduit ensuite ces étapes élémentaires.
  - S'affiche comme **une seule ligne** lisible dans la liste d'étapes, avec un libellé dynamique reflétant ses paramètres (ex. *« Élève `eleve` ← chercher ou créer depuis colonne « Nom complet » »*, *« S'assurer qu'il existe au moins une période »*) ;
  - Dispose d'un **éditeur dédié simple** exposant uniquement les paramètres utiles du motif ;
  - Expose 0 ou 1 variable (ou plus si pertinent) aux étapes suivantes dans la portée ; la macro ne stocke **pas** ses éventuelles variables internes — celles-ci ne sont allouées dynamiquement qu'au moment de `expand(&plan)` (validation, génération Python ou clic sur « Déplier ») avec des noms lisibles dérivés du nom de sortie et dédupliqués contre *tous* les noms déjà présents dans le plan (zéro collision et zéro synchronisation pendant l'édition) ;
  - Peut être **« dépliée »** en un clic dans l'interface : la ligne macro est alors remplacée sur place par les étapes élémentaires issues de son expansion, permettant à l'utilisateur de personnaliser librement la suite avec garantie d'équivalence exacte.
  - *Note sur le motif 1 colonne « Nom Prénom » :* cette macro doit restreindre son entrée à un scalaire (colonne ou `?Texte`), car découper une liste `[Texte]` en deux listes séparées produirait un produit cartésien `N×N` au lieu de coupler nom et prénom élément par élément.
  - *Avantage architectural :* zéro duplication dans le générateur Python (`codegen.rs`) ; validation et génération s'appuient sur la même expansion.

### Points à préciser avant implémentation
- **Rattachement des diagnostics :** lors de la validation d'un plan développé, ramener les diagnostics des étapes issues d'une macro sur l'étape macro d'origine dans l'interface.
- **Liste exacte des macros V1 :** à arbitrer (a priori : *S'assurer qu'il existe une période*, *Chercher ou créer une entité* — avec variante 1 colonne / 2 colonnes pour Élève et Colleur).

---

## Chantier 5 — Diagnostics actionnables (corrections rapides)

*Reporté après le Chantier 4 afin que les corrections rapides puissent s'appuyer directement sur les macros.*

### Direction retenue
- Permettre d'associer une action de correction rapide déclarative (`QuickFix`) à certains diagnostics affichés dans le panneau 2.
- **Cas d'usage prioritaire :** si une étape utilise une période alors que rien avant la boucle ne garantit l'existence d'une période, afficher un avertissement clair accompagné d'un bouton (ex. *« S'assurer qu'une période existe »*) qui insère directement la macro correspondante avant la boucle (et déplie la section « Avant la boucle »).
- **Autres pistes naturelles :** bascule en un clic vers la référence par numéro de colonne en cas d'en-tête manquant ou ambigu.


