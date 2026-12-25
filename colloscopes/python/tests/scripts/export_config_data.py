import dataclasses

import collomatique

# `source` is a document written by the test: an export configuration away
# from the default on every field — switched-off sheets, non-default name
# formats, hidden periods, an auto-detected orientation. The values are
# compared against the model on the rust side; what this script pins is the
# api's own shape.
doc = collomatique.load(source)

config = doc.export_config

# The whole tree, detached. It is a real tree of values: the nested sections
# are mutable objects of their own, so this is a genuine mutation of a
# detached builder — and one the document cannot see.
tree = config.to_data()
assert isinstance(tree, collomatique.ExportConfigData)
assert isinstance(tree.global_config, collomatique.ExportGlobalConfigData)
assert isinstance(tree.colloscope_config, collomatique.ExportColloscopeConfigData)
assert isinstance(tree.all_groups_config, collomatique.ExportStudentGroupsConfigData)
assert isinstance(tree.per_group_list_config, collomatique.ExportGroupListConfigData)
assert tree.colloscope_enabled is False
assert tree.all_groups_enabled is False
assert tree.per_group_list_enabled is False
assert tree.colloscope_config.display_periods is False

# The auto-detected orientation of the all-groups sheet reads as `None`, the
# model's own spelling for "chosen from the group count when the sheet is
# written".
assert tree.all_groups_config.orientation is None
assert tree.colloscope_config.orientation == collomatique.Orientation.PORTRAIT
assert tree.per_group_list_config.orientation == collomatique.Orientation.LANDSCAPE

# Mutating a detached value is a real mutation — the point of the dataclasses
# — and the document does not see it.
mutated = config.to_data()
mutated.global_config.teacher_name_format = collomatique.TeacherNameFormat.FIRSTNAME_ONLY
mutated.colloscope_config.display_periods = True
assert (
    config.global_config.teacher_name_format
    != mutated.global_config.teacher_name_format
)
assert config.colloscope_config.display_periods is False

# A fresh object every call. Two of them are equal and share nothing.
fresh = config.to_data()
assert fresh == tree
assert fresh is not tree
assert fresh.global_config is not tree.global_config

# A value has no identity: an id names a place in a document, and a value has
# none.
assert not hasattr(tree, "id")

# Each section, detached on its own — what a script that wants one section
# calls instead of the whole tree.
global_value = config.global_config.to_data()
assert isinstance(global_value, collomatique.ExportGlobalConfigData)
assert global_value == tree.global_config
colloscope_value = config.colloscope_config.to_data()
assert isinstance(colloscope_value, collomatique.ExportColloscopeConfigData)
assert colloscope_value == tree.colloscope_config
all_groups_value = config.all_groups_config.to_data()
assert isinstance(all_groups_value, collomatique.ExportStudentGroupsConfigData)
assert all_groups_value == tree.all_groups_config
group_list_value = config.per_group_list_config.to_data()
assert isinstance(group_list_value, collomatique.ExportGroupListConfigData)
assert group_list_value == tree.per_group_list_config

# The all-groups sheet defaults to « Tous les groupes ».
assert collomatique.ExportStudentGroupsConfigData().sheet_name == "Tous les groupes"
assert collomatique.ExportStudentGroupsConfigData() == (
    collomatique.ExportStudentGroupsConfigData("Tous les groupes")
)

# The field order, which is what a positional call depends on: the shared
# settings and the three enabled flags first, then the three per-sheet configs.
assert [f.name for f in dataclasses.fields(collomatique.ExportConfigData)] == [
    "global_config",
    "colloscope_enabled",
    "all_groups_enabled",
    "per_group_list_enabled",
    "colloscope_config",
    "all_groups_config",
    "per_group_list_config",
]

# The class is the module's, not a private submodule's, whichever door a
# script comes in through.
from collomatique._data import ExportConfigData as _same_class  # noqa: E402

assert _same_class is collomatique.ExportConfigData
assert collomatique.ExportConfigData.__module__ == "collomatique"

# The defaults: every field the model's own. Rust pins each of them against
# the model's own builders.
defaults_global = collomatique.ExportGlobalConfigData()
assert defaults_global.teacher_name_format == collomatique.TeacherNameFormat.SURNAME_ONLY
assert (
    defaults_global.student_name_format
    == collomatique.StudentNameFormat.SURNAME_AND_FIRSTNAME
)
defaults_colloscope = collomatique.ExportColloscopeConfigData()
assert defaults_colloscope.display_periods is True
defaults_student_all = collomatique.ExportStudentGroupsConfigData()
defaults_group_list = collomatique.ExportGroupListConfigData()
defaults_tree = collomatique.ExportConfigData()
assert defaults_tree.global_config == defaults_global
assert defaults_tree.colloscope_config == defaults_colloscope
assert defaults_tree.all_groups_config == defaults_student_all
assert defaults_tree.per_group_list_config == defaults_group_list

# A value is dumb: no `__post_init__`, no property setters, nothing refused at
# birth. All of these are answered for when the value is used, not here.
bad_teacher_format = collomatique.ExportGlobalConfigData(teacher_name_format="nom")
bad_student_format = collomatique.ExportGlobalConfigData(student_name_format="nom")
bad_orientation = collomatique.ExportColloscopeConfigData(orientation="auto")
bad_display_periods = collomatique.ExportColloscopeConfigData(display_periods="oui")
bad_student_orientation = collomatique.ExportStudentGroupsConfigData("Tous", orientation="auto")
