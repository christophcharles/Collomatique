# Plan : Étiquetage générique des opérations (`better_ops_tagging`)

## 1. Contexte et objectif

Aujourd'hui, `collomatique-ops` définit un `enum OpCategory` et `pub type Desc = (OpCategory, String)`, et chaque `UpdateOp` choisit sa propre catégorie par défaut dans `get_desc()`.

Ce couplage pose plusieurs problèmes :

1. **`collomatique-ops` connaît des concepts purement GUI** : `OpCategory::IncompatExceptions` n'existe que pour distinguer dans `incompatibilities.rs` deux panneaux GTK4 distincts qui émettent tous les deux des `IncompatibilitiesUpdateOp`.
2. **Contourner le défaut oblige à des rustines** : quand un panneau édite des données d'un autre domaine (par exemple annoter une semaine depuis le panneau `Colloscope`), il a fallu ajouter `dry_apply_with_category` et `EditorInput::UpdateOpWithCategory`.
3. **Les appelants sans GUI subissent `OpCategory`** : `collomatique-python` (`SessionStack<Data, Desc>`) et `property_update_ops.rs` transportent un `OpCategory` qu'ils ignorent systématiquement.

### Objectif

- Supprimer toute notion de catégorie d'opération dans `collomatique-ops` (`OpCategory` et `Desc` disparaissent).
- Chaque `UpdateOp` ne fournit plus que son libellé français (`get_desc(&self) -> String`).
- `collomatique-ops` devient générique sur le type de description stocké dans l'historique (`T::Desc`), permettant à chaque consommateur d'attacher son propre type d'étiquette au moment de l'exécution — avec vérification à la compilation qu'aucune étiquette n'est oubliée.
- L'éditeur GTK4 utilise directement `Option<PanelNumbers>` comme étiquette d'historique, et chaque panneau fournit explicitement son `PanelNumbers` lorsqu'il émet une opération.

---

## 2. Conception cible

### 2.1. `collomatique-ops`

#### `CascadeSession` et `CascadeResult` (`colloscopes/ops/src/cascade.rs`)

Dans `collomatique-state`, `AppSession<T, D>` découple déjà le type de description interne de la session (`D`) du type final `T::Desc` attendu par `AppSession::commit(self, desc: T::Desc) -> T` (les descriptions intermédiaires des opérations élémentaires sont jetées lors de l'agrégation au commit).

On peut donc simplifier et généraliser :

```rust
pub struct CascadeSession<T: Manager<Data = Data>> {
    session: AppSession<T, ()>,
    warnings: Vec<CascadeWarning>,
}

impl<T: Manager<Data = Data>> CascadeSession<T> {
    pub fn new(manager: T) -> Self { ... }
    pub fn get_data(&self) -> &Data { ... }
    pub fn apply(&mut self, op: Op) -> Result<Option<NewId>, Error> { ... }
    pub fn commit(self, desc: T::Desc) -> (T, Vec<CascadeWarning>) { ... }
    pub fn cancel(self) -> T { ... }
}

pub struct CascadeResult<T: Manager<Data = Data>> {
    pub warnings: Vec<CascadeWarning>,
    pub new_id: Option<NewId>,
    pub new_state: T,
}
```

Conséquence : les 17 `apply_to_session` internes deviennent génériques sur `T: Manager<Data = Data>` et n'ont plus à appeler `self.get_desc()` à chaque opération élémentaire.

#### `UpdateOp` (`colloscopes/ops/src/lib.rs`)

- `get_desc(&self) -> String` (sur `UpdateOp` et sur les 17 `*UpdateOp`).
- Deux jeux de méthodes sur `UpdateOp` :

```rust
// Pour les appelants sans étiquette (Desc = String : Python, property-tests, tests de ops)
pub fn dry_apply<T: Manager<Data = Data, Desc = String>>(
    &self,
    data: &T,
) -> Result<CascadeResult<T>, UpdateError>

pub fn apply<T: Manager<Data = Data, Desc = String>>(
    &self,
    data: &mut T,
) -> Result<Option<NewId>, UpdateError>

// Pour les appelants avec étiquette arbitraire (Desc = (Tag, String) : GTK4)
pub fn dry_apply_with_tag<Tag, T: Manager<Data = Data, Desc = (Tag, String)>>(
    &self,
    data: &T,
    tag: Tag,
) -> Result<CascadeResult<T>, UpdateError>

pub fn apply_with_tag<Tag, T: Manager<Data = Data, Desc = (Tag, String)>>(
    &self,
    data: &mut T,
    tag: Tag,
) -> Result<Option<NewId>, UpdateError>
```

#### Garanties statiques (sécurité par les types)

1. Sur un état étiqueté `AppState<Data, (Tag, String)>` (comme celui de GTK4), appeler `op.dry_apply(&state)` ou `op.apply(&mut state)` est une **erreur de compilation** (`(Tag, String) != String`) : il est impossible d'oublier l'étiquette.
2. Sur un état sans étiquette `AppState<Data, String>` ou `SessionStack<Data, String>` (Python, property-tests, tests de `ops`), `op.dry_apply(&state)` fonctionne directement sans aucun tag factice `()`.

### 2.2. Éditeur GTK4 (`colloscopes/gtk4`)

- Définition dans `colloscopes/gtk4/src/editor.rs` :
  ```rust
  pub(crate) type EditorDesc = (Option<PanelNumbers>, String);
  ```
- `EditorPanel.data`, `EditorPanel.state_to_commit`, `EditorInput::CommitUpdateOp`, `EditorInput::NewStateFromSecondInstance`, `DataUpdate::Replace` et `run_python_script::Dialog` passent de `AppState<Data, Desc>` à `AppState<Data, EditorDesc>`.
- `EditorInput::UpdateOp(UpdateOp)` et `EditorInput::UpdateOpWithCategory(UpdateOp, OpCategory)` fusionnent en :
  ```rust
  UpdateOp(collomatique_ops::UpdateOp, PanelNumbers),
  ```
  Le `PanelNumbers` est **non optionnel** : toutes les `UpdateOp` de l'éditeur proviennent d'un panneau, donc impossible d'oublier le panneau ou de passer `None` par erreur.
  - `handle_update_op(..., panel: PanelNumbers)` appelle `op.dry_apply_with_tag(&self.data, Some(panel))`.
  - `InstallSolverColloscope` appelle `op.dry_apply_with_tag(&self.data, Some(PanelNumbers::Colloscope))`.
- Seules les opérations globales hors panneau utilisent `None` :
  - `commit_repl_replace` : `(None, String::from("Console Python"))`.
  - `run_python_script.rs` (`SetData` et `Accept`) : `(None, ...)` (avec reprise de `last_panel` depuis `app_session.get_undo_name()` sur `Accept`, identique au comportement actuel).
- `UndoClicked`, `RedoClicked` et `NewStateFromSecondInstance` lisent directement le `Option<PanelNumbers>` stocké dans l'historique : la fonction `op_cat_to_panel_number` disparaît.

### 2.3. Appelants sans étiquette

- **`colloscopes/python`** :
  - `Document.state` passe à `SessionStack<Data, String>`.
  - `commit_transaction(&mut self, desc: String)`, `replace_all` et `transaction.rs` passent directement le `String`.
  - `undo_name` / `redo_name` deviennent `self.state.get_undo_name().cloned()`.
  - `tests/module.rs` : les appels `.get_desc().1` deviennent `.get_desc()`.
- **`colloscopes/property-tests/tests/property_update_ops.rs`** :
  - Utilise directement `AppState<Data, String>` retourné par `start_points::open` (plus besoin de reconversion vers `Desc`).
- **`colloscopes/ops`** (tests unitaires et d'intégration) :
  - Utilisent `AppState<Data, String>` (avec un test unitaire dédié à `dry_apply_with_tag` / `apply_with_tag` vérifiant un tag personnalisé).

---

## 3. Plan de découpage en 4 commits

Chaque commit laisse le workspace dans un état compilant et passant les tests.

### Commit 1 : `refactor(ops): make CascadeSession, CascadeResult and tagged apply generic`

- `colloscopes/ops/src/cascade.rs` :
  - Retirer la borne `Desc = Desc` sur `CascadeSession<T>` et `CascadeResult<T>`.
  - Remplacer `AppSession<T, Desc>` par `AppSession<T, ()>` en interne.
  - Simplifier `CascadeSession::apply(&mut self, op: Op)` (sans paramètre `desc`) et typer `commit(self, desc: T::Desc)`.
- `colloscopes/ops/src/*.rs` (les 17 familles) :
  - Retirer la borne `Desc = Desc` sur chaque `apply_to_session`.
  - Retirer le second argument (`self.get_desc()`) de chaque `session.apply(...)`.
  - Adapter les tests unitaires qui appellent directement `session.apply(...)`.
- `colloscopes/ops/tests/cascade_session.rs` :
  - Adapter les appels `session.apply(...)`.
- `colloscopes/ops/src/lib.rs` :
  - Ajouter `UpdateOp::dry_apply_with_tag` et `UpdateOp::apply_with_tag` génériques sur `Tag` (`T: Manager<Data = Data, Desc = (Tag, String)>`).
  - Faire déléguer `dry_apply_with_category` à `dry_apply_with_tag` (conservant la compatibilité totale pour les autres crates).
- **Vérification** : `cargo test -p collomatique-ops` et `cargo check --workspace --all-targets`.

### Commit 2 : `refactor(gtk4): explicitly tag all editor ops with OpCategory`

- `colloscopes/gtk4/src/editor.rs` :
  - Fusionner `EditorInput::UpdateOp` et `EditorInput::UpdateOpWithCategory` en `EditorInput::UpdateOp(collomatique_ops::UpdateOp, collomatique_ops::OpCategory)`.
  - Dans `EditorPanel::init`, fournir explicitement la catégorie dans chaque `.forward(...)` :
    - `general_planning` → `OpCategory::GeneralPlanning`
    - `subjects` : `UpdateOp` → `OpCategory::Subjects`, `WeekPatternOp` → `OpCategory::WeekPatterns` (le modèle de périodicité créé/édité via le picker n'est visible que sur le panneau « Modèles de périodicité » une fois la modale fermée)
    - `teachers` → `OpCategory::Teachers`
    - `students` → `OpCategory::Students`
    - `assignments` → `OpCategory::Assignments`
    - `week_patterns` → `OpCategory::WeekPatterns`
    - `slots` : `UpdateOp` → `OpCategory::Slots`, `WeekPatternOp` → `OpCategory::WeekPatterns`
    - `slot_pairings` → `OpCategory::SlotPairings`
    - `incompats` : `UpdateOp` → `OpCategory::Incompatibilities`, `WeekPatternOp` → `OpCategory::WeekPatterns`
    - `incompat_exceptions` → `OpCategory::IncompatExceptions`
    - `group_lists` → `OpCategory::GroupLists`
    - `pairings` → `OpCategory::Pairings`
    - `settings` → `OpCategory::Settings`
    - `balancing` → `OpCategory::Balancing`
    - `colloscope` : `UpdateOp`, `UpdateGeneralPlanning`, `UpdateDisplayConfig` → `OpCategory::Colloscope`
    - `export_panel` → `OpCategory::ExportConfig`
    - `advanced_tools` (`AnonymizeNamesClicked`) → `OpCategory::Anonymize`
  - Dans `InstallSolverColloscope` : appeler `op.dry_apply_with_tag(&self.data, OpCategory::Colloscope)`.
  - Dans `handle_update_op` : prendre `category: collomatique_ops::OpCategory` (non optionnel) et appeler `op.dry_apply_with_tag(&self.data, category)`.
- **Vérification** : `cargo check -p collomatique-gtk4 --all-targets` et `cargo test -p collomatique-gtk4`.

### Commit 3 : `refactor(ops,python,tests): drop category from get_desc and use String desc for untagged callers`

- `colloscopes/ops/src/*.rs` (les 17 familles) et `colloscopes/ops/src/lib.rs` :
  - Passer tous les `get_desc(&self)` de `(OpCategory, String)` à `String`.
  - Supprimer `dry_apply_with_category`.
  - Changer `UpdateOp::dry_apply` et `UpdateOp::apply` pour exiger `T: Manager<Data = Data, Desc = String>`.
  - Basculer `colloscopes/ops/src/test_utils.rs`, les tests unitaires des 17 familles et les 5 fichiers de `colloscopes/ops/tests/` sur `AppState<Data, String>`.
  - Remplacer le test `dry_apply_with_category_overrides_recorded_category` dans `lib.rs` par un test vérifiant `dry_apply` (`Desc = String`) et `dry_apply_with_tag` / `apply_with_tag` avec un type d'étiquette arbitraire.
- `colloscopes/python/` :
  - `src/document.rs` et `src/transaction.rs` : passer `SessionStack<Data, String>` et retirer toute référence à `Desc` / `OpCategory`.
  - `tests/module.rs` : remplacer les `.get_desc().1` par `.get_desc()`.
- `colloscopes/property-tests/tests/property_update_ops.rs` :
  - Passer sur `AppState<Data, String>` et simplifier `open()`.
- *(À ce stade, `OpCategory` et `Desc` restent encore temporairement dans `colloscopes/ops/src/lib.rs` uniquement pour `collomatique-gtk4`, avant d'être supprimés au commit 4.)*
- **Vérification** : `cargo test --workspace` (hors fuzz).

### Commit 4 : `refactor(gtk4,ops): tag history directly with PanelNumbers and remove OpCategory`

- `colloscopes/gtk4/src/editor.rs` :
  - Introduire `pub(crate) type EditorDesc = (Option<PanelNumbers>, String);`.
  - Remplacer `Desc` par `EditorDesc` et `EditorInput::UpdateOp(UpdateOp, OpCategory)` par `EditorInput::UpdateOp(UpdateOp, PanelNumbers)`.
  - Adapter `handle_update_op`, `InstallSolverColloscope`, `commit_repl_replace`, `UndoClicked`, `RedoClicked` et `NewStateFromSecondInstance`.
  - Supprimer `op_cat_to_panel_number`.
- `colloscopes/gtk4/src/editor/run_python_script.rs` :
  - Remplacer `Desc` par `super::EditorDesc` et `OpCategory::None` par `None`.
- `colloscopes/gtk4/src/editor/incompat_exceptions.rs` :
  - Basculer les helpers de tests sur `AppState<Data, String>`.
- `colloscopes/ops/src/lib.rs` :
  - Supprimer `pub enum OpCategory` et `pub type Desc`.
- Nettoyage mineur et documentation :
  - `colloscopes/ui-text/src/rendering.rs` (tests) et `colloscopes/ui-text/Cargo.toml` (commentaire) : supprimer le `enum Category` factice dans les tests de `rendering.rs` (`AppState<Data, String>` suffit).
  - `docs/python/new_api_design.md` : mettre à jour la mention d'`OpCategory::Colloscope` (ligne 1161) pour refléter l'étiquetage par `PanelNumbers::Colloscope`.
- **Vérification finale** :
  - `cargo fmt --all --check`
  - `cargo check --workspace --all-targets`
  - `cargo test`
  - Vérifier par `git grep OpCategory` qu'il ne reste plus aucune référence obsolète dans le code ni dans la documentation.
