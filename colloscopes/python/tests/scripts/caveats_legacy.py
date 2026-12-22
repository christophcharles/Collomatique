import collomatique

# `source` is a spec-2 file carrying both legacy caveats: an automatic group
# list whose explicit excluded_students disagrees with the students concerned
# by its associations, and an ExportConfig with split group sheets enabled.
doc = collomatique.load(source)

expected = frozenset(
    {
        collomatique.LegacyGroupListExcludedStudents(group_list_name),
        collomatique.LegacySplitGroupExportSheets(),
    }
)
assert doc.caveats == expected
assert collomatique.LegacyGroupListExcludedStudents(group_list_name) in doc.caveats
assert collomatique.LegacySplitGroupExportSheets() in doc.caveats
assert collomatique.LegacyGroupListExcludedStudents("Autre liste") not in doc.caveats

# Equality & hashing across distinct instances.
a = collomatique.LegacyGroupListExcludedStudents(group_list_name)
b = collomatique.LegacyGroupListExcludedStudents(group_list_name)
c = collomatique.LegacyGroupListExcludedStudents("Autre")
assert a == b
assert hash(a) == hash(b)
assert a != c
assert collomatique.LegacySplitGroupExportSheets() == collomatique.LegacySplitGroupExportSheets()
assert hash(collomatique.LegacySplitGroupExportSheets()) == hash(
    collomatique.LegacySplitGroupExportSheets()
)
assert a != collomatique.LegacySplitGroupExportSheets()

# Hierarchy: both are subclasses of LegacyDataIgnored and of Caveat.
for caveat in doc.caveats:
    assert isinstance(caveat, collomatique.LegacyDataIgnored)
    assert isinstance(caveat, collomatique.Caveat)
    assert str(caveat) != ""
    assert repr(caveat) != ""

# LegacyDataIgnored is abstract and not directly constructible.
try:
    collomatique.LegacyDataIgnored()
except TypeError:
    pass
else:
    raise AssertionError("LegacyDataIgnored() must not be constructible")

# Structural pattern matching via `__match_args__`.
seen = set()
for caveat in doc.caveats:
    match caveat:
        case collomatique.LegacyGroupListExcludedStudents(name):
            assert name == group_list_name
            assert caveat.group_list_name == group_list_name
            assert name in str(caveat)
            assert name in repr(caveat)
            seen.add("excluded")
        case collomatique.LegacySplitGroupExportSheets():
            assert "LegacySplitGroupExportSheets()" == repr(caveat)
            seen.add("sheets")
        case _:
            raise AssertionError(f"unexpected caveat {caveat!r}")
assert seen == {"excluded", "sheets"}

# Bare save() over a legacy-caveated origin is refused with CaveatedOverwrite.
try:
    doc.save()
except collomatique.CaveatedOverwrite as error:
    msg = str(error)
    assert "obsolete data" in msg
    assert group_list_name in msg
    assert "ignore_caveats" in msg
else:
    raise AssertionError("save() over a legacy-caveated origin must raise")

# Writing elsewhere, naming the path, or passing ignore_caveats=True succeeds.
doc.save(target)
doc.save(doc.source_path)
doc.save(ignore_caveats=True)

# Origin caveats on the existing document handle stay unchanged.
assert doc.caveats == expected

# Reloading the rewritten spec-3 file produces zero caveats.
reloaded = collomatique.load(target)
assert reloaded.caveats == frozenset()
