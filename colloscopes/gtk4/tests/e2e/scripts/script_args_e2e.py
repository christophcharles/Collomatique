"""Script arguments passed after `--` on the command line.

Started as `collomatique --python-file <this> <fixture> --out <target> -- --firstname <f> --surname <s>`
or with `-- --help` / invalid flags to exercise `argparse` and `SystemExit`
handling through the real binary.
"""

import argparse
import os
import sys

import collomatique as clm

parser = argparse.ArgumentParser(
    description="Ajoute un élève nommé par les arguments de ligne de commande."
)
parser.add_argument("--firstname", required=True, help="Prénom de l'élève à ajouter")
parser.add_argument("--surname", required=True, help="Nom de l'élève à ajouter")
args = parser.parse_args()

assert os.path.basename(sys.argv[0]) == "script_args_e2e.py", sys.argv[0]

doc = clm.current_document()
assert doc is not None, "the hosted document should be available alongside script args"

added = doc.students.add(clm.StudentData(args.firstname, args.surname))
assert added.warnings == []
doc.save()
print(f"added {args.firstname} {args.surname}")
