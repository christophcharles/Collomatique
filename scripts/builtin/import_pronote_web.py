#!/usr/bin/env python3
# name: Import Pronote Web
"""Script d'importation Collomatique — Import Pronote Web."""

import argparse
import itertools
from pathlib import Path

import collomatique as clm

DEFAULT_ENCODING = "UTF-8"
DEFAULT_DELIMITER = ";"
DEFAULT_HEADER_ROW = 1
TRANSACTION_LABEL = "Import Pronote Web"

def _read_text(row, key):
    cell = row.get(key)
    return cell.to_text() if cell is not None else None


def _split_full_name(text, part, mode, separator=","):
    if text is None:
        return None
    text = text.strip()
    if not text:
        return None
    if mode == "uppercase_prefix":
        tokens = text.split()
        i = 0
        while i < len(tokens) and tokens[i].isupper():
            i += 1
        surname = " ".join(tokens[:i])
        firstname = " ".join(tokens[i:])
    elif mode == "uppercase_suffix":
        tokens = text.split()
        i = len(tokens)
        while i > 0 and tokens[i - 1].isupper():
            i -= 1
        firstname = " ".join(tokens[:i])
        surname = " ".join(tokens[i:])
    elif mode == "separator_surname_first":
        if separator not in text:
            return None
        left, right = text.split(separator, 1)
        surname = left.strip()
        firstname = right.strip()
    elif mode == "separator_firstname_first":
        if separator not in text:
            return None
        left, right = text.split(separator, 1)
        firstname = left.strip()
        surname = right.strip()
    else:
        raise ValueError(f"Mode de découpage nom/prénom inconnu : {mode!r}")
    result = surname if part == "surname" else firstname
    return result or None


def _lookup_student(doc, firstname, surname, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [
            s
            for s in doc.students
            if s.firstname == firstname and s.surname == surname
        ]
    else:
        fn = firstname.casefold()
        sn = surname.casefold()
        matches = [
            s
            for s in doc.students
            if s.firstname.casefold() == fn and s.surname.casefold() == sn
        ]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs élèves correspondent à "
            f"« {firstname} {surname} » ({len(matches)} trouvés) ; ignoré."
        )
    return None


def _create_student(doc, firstname, surname, line=None):
    fn = firstname.casefold()
    sn = surname.casefold()
    if any(
        s.firstname.casefold() == fn and s.surname.casefold() == sn
        for s in doc.students
    ):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : l'élève « {firstname} {surname} » existe déjà ; "
            f"création ignorée."
        )
        return None
    return doc.students.add(clm.StudentData(firstname, surname)).created


def _lookup_subject(doc, name, case_sensitive=False, line=None):
    if case_sensitive:
        matches = [s for s in doc.subjects if s.name == name]
    else:
        key = name.casefold()
        matches = [s for s in doc.subjects if s.name.casefold() == key]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : plusieurs matières correspondent à "
            f"« {name} » ({len(matches)} trouvées) ; ignoré."
        )
    return None


def _create_subject(doc, name, with_interrogation=True, line=None):
    key = name.casefold()
    if any(s.name.casefold() == key for s in doc.subjects):
        prefix = f"Ligne {line} : " if line is not None else ""
        print(
            f"{prefix}Attention : la matière « {name} » existe déjà ; "
            f"création ignorée."
        )
        return None
    data = (
        clm.SubjectData(name)
        if with_interrogation
        else clm.SubjectData(name, interrogation=None)
    )
    return doc.subjects.add(data).created


def main():
    parser = argparse.ArgumentParser(
        description="Importe des données tabulaires dans un document Collomatique."
    )
    parser.add_argument(
        "fichier",
        help="Chemin du fichier tabulaire (CSV, ODS, XLSX, XLS) à importer.",
    )
    parser.add_argument(
        "--encoding",
        default=None,
        help="Encodage du fichier CSV (ex. UTF-8, windows-1252).",
    )
    parser.add_argument(
        "--delimiter",
        default=None,
        help="Séparateur de colonnes CSV (un caractère ASCII, ex. ';').",
    )
    parser.add_argument(
        "--sheet",
        default=None,
        help="Nom de la feuille à lire (classeur ODS/XLSX/XLS).",
    )
    header_group = parser.add_mutually_exclusive_group()
    header_group.add_argument(
        "--header-row",
        type=int,
        default=None,
        help="Numéro de la ligne d'en-tête (à partir de 1).",
    )
    header_group.add_argument(
        "--no-header",
        action="store_true",
        help="Indique que le fichier ne contient pas de ligne d'en-tête.",
    )
    parser.add_argument(
        "--rows",
        default=None,
        help="Sélection de lignes à importer (ex. '2-10, 15').",
    )
    parser.add_argument(
        "--doc",
        default=None,
        help="Chemin du document Collomatique (si exécuté hors de l'application).",
    )
    parser.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Affiche la progression de l'importation.",
    )
    args = parser.parse_args()

    is_calc = Path(args.fichier).suffix.lower() in {".ods", ".xlsx", ".xls"}
    encoding = (
        args.encoding
        if args.encoding is not None
        else (None if is_calc else DEFAULT_ENCODING)
    )
    delimiter = (
        args.delimiter
        if args.delimiter is not None
        else (None if is_calc else DEFAULT_DELIMITER)
    )
    sheet_name = args.sheet
    if args.no_header:
        header_row = None
    elif args.header_row is not None:
        header_row = args.header_row
    else:
        header_row = DEFAULT_HEADER_ROW

    sheet = clm.open_sheet(
        args.fichier,
        encoding=encoding,
        delimiter=delimiter,
        sheet=sheet_name,
        header_row=header_row,
        rows=args.rows,
    )
    if args.verbose:
        print(f"Fichier ouvert : {len(sheet)} ligne(s) à traiter.")

    # Colonnes obligatoires
    # Exigée par : eleve
    if "Élèves" not in sheet.headers:
        raise ValueError("Colonne obligatoire introuvable dans le fichier : « Élèves ».")
    elif sheet.headers.count("Élèves") > 1:
        raise ValueError("En-tête de colonne « Élèves » ambigu : plusieurs colonnes portent ce nom.")

    # Colonnes facultatives
    if sheet.headers.count("Option 1") > 1:
        raise ValueError("En-tête de colonne « Option 1 » ambigu : plusieurs colonnes portent ce nom.")
    elif "Option 1" not in sheet.headers:
        print("Avertissement : colonne absente dans le fichier (ignorée) : « Option 1 ».")
    if sheet.headers.count("Option 2") > 1:
        raise ValueError("En-tête de colonne « Option 2 » ambigu : plusieurs colonnes portent ce nom.")
    elif "Option 2" not in sheet.headers:
        print("Avertissement : colonne absente dans le fichier (ignorée) : « Option 2 ».")
    if sheet.headers.count("Option 3") > 1:
        raise ValueError("En-tête de colonne « Option 3 » ambigu : plusieurs colonnes portent ce nom.")
    elif "Option 3" not in sheet.headers:
        print("Avertissement : colonne absente dans le fichier (ignorée) : « Option 3 ».")
    if sheet.headers.count("Adresse E-mail") > 1:
        raise ValueError("En-tête de colonne « Adresse E-mail » ambigu : plusieurs colonnes portent ce nom.")
    elif "Adresse E-mail" not in sheet.headers:
        print("Avertissement : colonne absente dans le fichier (ignorée) : « Adresse E-mail ».")

    doc = clm.default_document(args.doc)

    with doc.transaction(TRANSACTION_LABEL):
        # periodes = Toutes les périodes puis Créer période(10 sem.)
        periodes = []
        periodes.extend(doc.periods)
        if not periodes:
            _val = doc.periods.add(10).created
            if _val is not None:
                periodes.append(_val)

        for row in sheet:
            if args.verbose:
                print(f"Traitement de la ligne {row.line_number}...")

            # eleve_prenom = Prénom(col « Élèves » (obligatoire))
            eleve_prenom = _split_full_name(row["Élèves"].to_text(), "firstname", "uppercase_prefix")

            # eleve_nom = Nom(col « Élèves » (obligatoire))
            eleve_nom = _split_full_name(row["Élèves"].to_text(), "surname", "uppercase_prefix")

            # eleve = Rechercher élève(eleve_prenom, eleve_nom) puis Créer élève(eleve_prenom, eleve_nom)
            eleve = None
            if eleve_prenom is not None and eleve_nom is not None:
                eleve = _lookup_student(doc, eleve_prenom, eleve_nom, False, row.line_number)
            if eleve is None and eleve_prenom is not None and eleve_nom is not None:
                eleve = _create_student(doc, eleve_prenom, eleve_nom, row.line_number)

            # noms_matieres = Regrouper(col « Option 1 », col « Option 2 », col « Option 3 »)
            noms_matieres = []
            for _val in (
                _read_text(row, "Option 1"),
                _read_text(row, "Option 2"),
                _read_text(row, "Option 3"),
            ):
                if _val is not None:
                    noms_matieres.append(_val)

            # matieres = Rechercher matière(noms_matieres) puis Créer matière(noms_matieres)
            matieres = []
            for _noms_matieres_item in noms_matieres:
                _val = _lookup_subject(doc, _noms_matieres_item, False, row.line_number)
                if _val is None:
                    _val = _create_subject(doc, _noms_matieres_item, True, row.line_number)
                if _val is not None:
                    matieres.append(_val)

            # E-mail de eleve ← col « Adresse E-mail »
            if eleve is not None:
                _arg1 = _read_text(row, "Adresse E-mail")
                if _arg1 is not None:
                    _data = eleve.to_data()
                    _data.email = _arg1
                    doc.students.update(eleve, _data)

            # Inscrire eleve en matieres (periodes)
            if eleve is not None:
                for _matieres_item, _periodes_item in itertools.product(matieres, periodes):
                    doc.assignments.set(_periodes_item, _matieres_item, eleve, True)

    doc.save()
    if args.verbose:
        print("Importation terminée.")


if __name__ == "__main__":
    main()

# === COLLOMATIQUE IMPORT PLAN ===
# sha256: cc306ff700cef4d1a646c42bbd8830259a45e52fe7f058645d95a2efbd60e0b8
# {"plan":{"column_ref_mode":"ByHeader","transaction_label":"Import Pronote Web","before_loop":[{"Macr
# o":{"id":1,"name":"periodes","kind":{"EnsurePeriods":{"week_count":10}}}}],"per_row":[{"Macro":{"id"
# :2,"name":"eleve","kind":{"LookupOrCreate":{"target":{"Student":{"name_input":{"FullName":{"input":{
# "Column":{"id":1,"required":true}},"mode":"UppercasePrefixSurname","separator":","}},"case_sensitive
# ":false}}}}}},{"Variable":{"id":3,"name":"noms_matieres","base_type":{"Scalar":"Text"},"fallbacks":[
# {"CombineToList":{"base_type":{"Scalar":"Text"},"items":[{"Column":{"id":3,"required":false}},{"Colu
# mn":{"id":4,"required":false}},{"Column":{"id":5,"required":false}}]}}]}},{"Macro":{"id":4,"name":"m
# atieres","kind":{"LookupOrCreate":{"target":{"Subject":{"name":{"Variable":3},"case_sensitive":false
# ,"with_interrogation":true}}}}}},{"Action":{"action":{"SetStudentEmail":{"student":{"Variable":2},"e
# mail":{"Column":{"id":2,"required":false}}}}}},{"Action":{"action":{"AssignStudentToSubject":{"stude
# nt":{"Variable":2},"subject":{"Variable":4},"period":{"Variable":1},"assigned":{"Constant":{"Bool":t
# rue}}}}}}],"next_var_id":5},"columns":{"1":{"ByHeader":"Élèves"},"2":{"ByHeader":"Adresse E-mail"},"
# 3":{"ByHeader":"Option 1"},"4":{"ByHeader":"Option 2"},"5":{"ByHeader":"Option 3"}}}
# === END COLLOMATIQUE IMPORT PLAN ===
