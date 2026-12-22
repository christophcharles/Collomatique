//! The sentence a load caveat is shown as
//!
//! One function renders a [`collomatique_storage::Caveat`] the way the
//! application speaks about it — the sentences the gtk4 caveat dialog writes
//! (`colloscopes/gtk4/src/dialogs/file_caveats.rs`), kept here so the python module's
//! `str()` on a caveat says the same thing the dialog does. The dialog's `- `
//! bullet and its line breaks are its own layout; the sentence itself is flat
//! here, so a script printing one gets a single line.

/// The sentence a caveat is shown as
///
/// `L'entrée « … » n'a pas pu être décodée …` for a skipped block,
/// `Fichier généré avec la version … de Collomatique…` for a newer writer, and
/// a migration explanation for legacy data ignored or merged on load.
pub fn caveat_text(caveat: &collomatique_storage::Caveat) -> String {
    match caveat {
        collomatique_storage::Caveat::UnknownEntry {
            block_name,
            minimum_spec_version,
        } => format!(
            "L'entrée « {block_name} » n'a pas pu être décodée \
             (elle demande la version {minimum_spec_version} du format)"
        ),
        collomatique_storage::Caveat::CreatedWithNewerVersion { version } => format!(
            "Fichier généré avec la version {} de Collomatique. Il est préférable \
             d'utiliser une version plus récente de Collomatique.",
            version
        ),
        collomatique_storage::Caveat::LegacyDataIgnored(legacy) => match legacy {
            collomatique_storage::LegacyDataIgnored::GroupListExcludedStudents {
                group_list_name,
            } => {
                if group_list_name.trim().is_empty() {
                    "Les exclusions manuelles d'élèves d'une liste de groupes sans nom ont été \
                     ignorées (les élèves concernés sont désormais déterminés automatiquement à \
                     partir des matières associées)."
                        .to_string()
                } else {
                    format!(
                        "Les exclusions manuelles d'élèves de la liste de groupes \
                         « {group_list_name} » ont été ignorées (les élèves concernés sont \
                         désormais déterminés automatiquement à partir des matières associées)."
                    )
                }
            }
            collomatique_storage::LegacyDataIgnored::SplitGroupExportSheets => {
                "Les feuilles d'export séparées « Groupes automatiques » et « Groupes préremplis » \
                 ont été fusionnées dans la feuille « Tous les groupes »."
                    .to_string()
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::caveat_text;
    use collomatique_storage::{Caveat, LegacyDataIgnored};

    #[test]
    fn unknown_entry_names_the_block_and_the_spec_version() {
        let text = caveat_text(&Caveat::UnknownEntry {
            block_name: "colloscope".to_string(),
            minimum_spec_version: 3,
        });
        assert!(text.contains("« colloscope »"), "names the block: {text}");
        assert!(text.contains("version 3"), "names the spec version: {text}");
        assert!(!text.contains('\n'), "a single line: {text}");
    }

    #[test]
    fn created_with_newer_version_names_the_version() {
        let version = collomatique_storage::Version::new(9, 0, 0);
        let text = caveat_text(&Caveat::CreatedWithNewerVersion {
            version: version.clone(),
        });
        assert!(
            text.contains(&version.to_string()),
            "names the version: {text}"
        );
        assert!(!text.contains('\n'), "a single line: {text}");
    }

    #[test]
    fn legacy_group_list_excluded_students_named_and_unnamed() {
        let named = caveat_text(&Caveat::LegacyDataIgnored(
            LegacyDataIgnored::GroupListExcludedStudents {
                group_list_name: "Groupes de maths".to_string(),
            },
        ));
        assert!(
            named.contains("« Groupes de maths »"),
            "names the group list: {named}"
        );
        assert!(!named.contains('\n'), "a single line: {named}");
        assert!(!named.contains('—') && !named.contains('―'));

        let unnamed = caveat_text(&Caveat::LegacyDataIgnored(
            LegacyDataIgnored::GroupListExcludedStudents {
                group_list_name: "   ".to_string(),
            },
        ));
        assert!(
            unnamed.contains("sans nom"),
            "handles unnamed list cleanly: {unnamed}"
        );
        assert!(!unnamed.contains("«"), "no empty guillemets: {unnamed}");
        assert!(!unnamed.contains('\n'), "a single line: {unnamed}");
        assert!(!unnamed.contains('—') && !unnamed.contains('―'));
    }

    #[test]
    fn legacy_split_group_export_sheets_is_single_line() {
        let text = caveat_text(&Caveat::LegacyDataIgnored(
            LegacyDataIgnored::SplitGroupExportSheets,
        ));
        assert!(
            text.contains("Tous les groupes"),
            "mentions target sheet: {text}"
        );
        assert!(!text.contains('\n'), "a single line: {text}");
        assert!(!text.contains('—') && !text.contains('―'));
    }
}
