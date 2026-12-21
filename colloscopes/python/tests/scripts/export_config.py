import collomatique

# `source` is a document written by the test: an export configuration away
# from the default on every field — switched-off sheets, non-default name
# formats, hidden periods, an auto-detected orientation.
doc = collomatique.load(source)

config = doc.export_config
assert isinstance(config, collomatique.ExportConfig)
assert repr(config) == "<collomatique.ExportConfig>"

# The five flags, sitting beside the sections they gate — the model's memory
# of what was chosen before a section was switched off.
flags = (
    config.colloscope_enabled,
    config.all_groups_enabled,
    config.automatic_groups_enabled,
    config.prefilled_groups_enabled,
    config.per_group_list_enabled,
)

# The global section.
global_config = config.global_config
assert isinstance(global_config, collomatique.ExportGlobalConfig)
assert repr(global_config) == "<collomatique.ExportGlobalConfig>"
assert global_config == config.global_config
assert hash(global_config) == hash(config.global_config)
global_reading = (
    repr(global_config.teacher_name_format),
    repr(global_config.student_name_format),
)
assert global_config.teacher_name_format == collomatique.TeacherNameFormat.INITIAL_SURNAME
assert global_config.student_name_format == collomatique.StudentNameFormat.SURNAME_ONLY

# TeacherNameFormat & StudentNameFormat enums: repr echoes identifier, str is French label.
assert repr(collomatique.TeacherNameFormat.SURNAME_ONLY) == "TeacherNameFormat.SURNAME_ONLY"
assert str(collomatique.TeacherNameFormat.SURNAME_ONLY) == "Nom"
assert repr(collomatique.TeacherNameFormat.FIRSTNAME_ONLY) == "TeacherNameFormat.FIRSTNAME_ONLY"
assert str(collomatique.TeacherNameFormat.FIRSTNAME_ONLY) == "Prénom"
assert (
    repr(collomatique.TeacherNameFormat.SURNAME_FIRSTNAME)
    == "TeacherNameFormat.SURNAME_FIRSTNAME"
)
assert str(collomatique.TeacherNameFormat.SURNAME_FIRSTNAME) == "Nom Prénom"
assert (
    repr(collomatique.TeacherNameFormat.FIRSTNAME_SURNAME)
    == "TeacherNameFormat.FIRSTNAME_SURNAME"
)
assert str(collomatique.TeacherNameFormat.FIRSTNAME_SURNAME) == "Prénom Nom"
assert (
    repr(collomatique.TeacherNameFormat.INITIAL_SURNAME)
    == "TeacherNameFormat.INITIAL_SURNAME"
)
assert str(collomatique.TeacherNameFormat.INITIAL_SURNAME) == "P. Nom"

assert (
    repr(collomatique.StudentNameFormat.SURNAME_AND_FIRSTNAME)
    == "StudentNameFormat.SURNAME_AND_FIRSTNAME"
)
assert str(collomatique.StudentNameFormat.SURNAME_AND_FIRSTNAME) == "Nom et prénom"
assert repr(collomatique.StudentNameFormat.SURNAME_ONLY) == "StudentNameFormat.SURNAME_ONLY"
assert str(collomatique.StudentNameFormat.SURNAME_ONLY) == "Nom uniquement"
assert (
    repr(collomatique.StudentNameFormat.FIRSTNAME_ONLY)
    == "StudentNameFormat.FIRSTNAME_ONLY"
)
assert str(collomatique.StudentNameFormat.FIRSTNAME_ONLY) == "Prénom uniquement"

# The colloscope section, field by field. The orientations compare as the
# class attributes themselves, and spell their repr like the other enums.
colloscope_config = config.colloscope_config
assert isinstance(colloscope_config, collomatique.ExportColloscopeConfig)
assert repr(colloscope_config) == "<collomatique.ExportColloscopeConfig>"
assert colloscope_config == config.colloscope_config
colloscope_reading = (
    (
        colloscope_config.sheet_name,
        colloscope_config.extra_info_column_enabled,
        colloscope_config.extra_info_column_name,
    ),
    (
        colloscope_config.teacher_email_enabled,
        colloscope_config.teacher_email,
        colloscope_config.teacher_tel_enabled,
        colloscope_config.teacher_tel,
    ),
    (
        repr(colloscope_config.orientation),
        colloscope_config.display_periods,
        colloscope_config.display_week_dates,
        colloscope_config.display_annotations,
    ),
)
assert colloscope_config.orientation == collomatique.Orientation.PORTRAIT
assert colloscope_config.orientation is not collomatique.Orientation.LANDSCAPE

# The orientation is an enum of its own: `repr` echoes the member's
# identifier, `str` is the gui's own french word.
assert repr(collomatique.Orientation.PORTRAIT) == "Orientation.PORTRAIT"
assert repr(collomatique.Orientation.LANDSCAPE) == "Orientation.LANDSCAPE"
assert str(collomatique.Orientation.PORTRAIT) == "Portrait"
assert str(collomatique.Orientation.LANDSCAPE) == "Paysage"
assert collomatique.Orientation.PORTRAIT != collomatique.Orientation.LANDSCAPE
assert collomatique.Orientation.PORTRAIT == collomatique.Orientation.PORTRAIT

# The three per-student-groups sections: one class, three instances, told
# apart by the kind — and the auto-detected orientation reads as `None`, not
# as an orientation of its own.
def reading(section):
    orientation = section.orientation
    return (
        section.sheet_name,
        None if orientation is None else repr(orientation),
        section.show_emails,
        section.show_tel,
    )


all_groups = config.all_groups_config
automatic = config.automatic_groups_config
prefilled = config.prefilled_groups_config
for section in (all_groups, automatic, prefilled):
    assert isinstance(section, collomatique.ExportStudentGroupsConfig)
assert repr(all_groups) == "<collomatique.ExportStudentGroupsConfig all_groups>"
assert repr(automatic) == "<collomatique.ExportStudentGroupsConfig automatic_groups>"
assert repr(prefilled) == "<collomatique.ExportStudentGroupsConfig prefilled_groups>"
assert all_groups == config.all_groups_config
assert automatic == config.automatic_groups_config
assert prefilled == config.prefilled_groups_config
assert all_groups != automatic
assert automatic != prefilled
student_groups_readings = (
    reading(all_groups),
    reading(automatic),
    reading(prefilled),
)

# The per-group-list section.
group_list_config = config.per_group_list_config
assert isinstance(group_list_config, collomatique.ExportGroupListConfig)
assert repr(group_list_config) == "<collomatique.ExportGroupListConfig>"
assert group_list_config == config.per_group_list_config
group_list_reading = (
    repr(group_list_config.orientation),
    group_list_config.show_emails,
    group_list_config.show_tel,
    group_list_config.center_vertically,
)
