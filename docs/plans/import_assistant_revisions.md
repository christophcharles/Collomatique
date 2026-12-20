# Retouches et évolutions — Assistant d'importation

Document de travail listant les points structurels, ergonomiques et fonctionnels à reprendre après la première implémentation de l'assistant d'importation (branche `import_assistant_impl`).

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
- **Direction :** la replier / masquer par défaut lorsqu'elle est vide (ex. `GtkExpander` replié ou bouton « Ajouter des étapes avant la boucle… »), et l'afficher automatiquement dès qu'elle contient au moins une étape.

### 2.2. Diagnostics actionnables (corrections rapides)
- Permettre d'associer une action de correction rapide à certains avertissements affichés dans le panneau 2.
- **Cas d'usage prioritaire :** si une étape utilise une période alors que rien avant la boucle ne garantit l'existence d'une période, afficher un avertissement clair accompagné d'un bouton (ex. « S'assurer qu'une période existe ») qui ajoute directement l'étape correspondante avant la boucle.

### 2.3. Boîte de dialogue « Variable » : type, chaîne de replis et validation
- **Pilule de type (`?T` / `[T]`) :** placée juste à côté du sélecteur `Type : Élève`, elle paraît redondante et peu compréhensible. Il faut clarifier son rôle (ex. la déplacer en résumé de sortie après la chaîne de replis ou l'accompagner d'un libellé explicite) — ou revoir le modèle de sélection du type.
- **Mélange Liste / Option dans une chaîne de replis :** aujourd'hui, rien n'empêche d'enchaîner `Toutes les entités` (`[Élève]`) et `Rechercher un élève` (`?Élève`) dans la même variable ; le moteur promeut silencieusement le tout en `[Élève]`, ce qui est obscur pour l'utilisateur.
  - *À trancher :* faut-il choisir explicitement la cardinalité (`?T` vs `[T]`) et filtrer les fonctions compatibles, interdire de mélanger fonctions « liste » et fonctions « scalaire » dans une même chaîne, ou conserver la promotion automatique mais l'expliquer clairement dans l'UI ?
- **Raison de désactivation du bouton « Valider » :** indiquer explicitement ce qui manque (ex. « Saisissez un nom de variable ») au lieu de simplement griser le bouton sans explication.
- **Résultat non nommé (optionnel) :** permettre d'exécuter une expression sans stocker sa valeur dans une variable (utile typiquement pour « S'assurer qu'il existe une période »), avec un peu de friction (ex. case explicite) pour éviter que cela arrive par erreur.

### 2.4. Supprimer « — Non défini — » des sélecteurs d'entrée (`InputPickerRow`)
- **Constat :** dans le modèle actuel, **tous** les paramètres de fonctions et d'actions sont obligatoires (`ValueInput::Unset` n'est jamais une valeur valide à l'exécution, uniquement un état initial non renseigné). Proposer `— Non défini —` comme choix dans le menu de type de source (`Colonne` / `Variable` / `Constante`) est donc déroutant — particulièrement sur les paramètres d'entité où seule `Variable` a un sens.
- **Direction :**
  - Ne plus proposer `— Non défini —` comme nature de source.
  - Pour un paramètre d'entité : afficher directement un unique sélecteur de variable (avec un texte d'invite tant qu'aucune variable n'est choisie, ou un message s'il n'existe pas encore de variable compatible en portée).
  - Pour un paramètre scalaire : proposer uniquement les natures valides (`Colonne`, `Variable`, `Constante` dans la boucle ; `Variable`, `Constante` avant la boucle), en sélectionnant un mode par défaut raisonnable (`Colonne` dans la boucle, `Constante` avant la boucle) et un placeholder dans le sélecteur secondaire si rien n'est encore choisi.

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

