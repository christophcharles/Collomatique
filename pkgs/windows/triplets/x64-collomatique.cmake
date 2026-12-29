# The triplet the Windows build of Collomatique is compiled with.
#
# It is x64-windows with one change: release only. Used through
# --overlay-triplets, see build.ps1.

set(VCPKG_TARGET_ARCHITECTURE x64)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE dynamic)

# Release only. We ship release, and this halves a build measured in hours.
# A debug cargo build against these libraries is still a consistent link:
# rustc links the release CRT whatever the profile.
set(VCPKG_BUILD_TYPE release)
