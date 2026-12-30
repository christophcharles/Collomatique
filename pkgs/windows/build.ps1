# Build Collomatique for Windows.
#
#     powershell -ExecutionPolicy Bypass -File pkgs\windows\build.ps1
#
# Run it from a terminal opened after pkgs\windows\bootstrap.ps1 has finished,
# so that VCPKG_ROOT is in the environment.
#
# What it does is the dependencies, then Collomatique, then the installer. The
# external dependencies come from two places, and each one is the place its own
# upstream blesses: GTK and libadwaita built by gvsbuild, and the Python the
# application embeds (plus pkgconf) built by vcpkg from the manifest next to
# this file. The HiGHS MIP solver is compiled statically from its bundled C++
# sources by `highs-sys` during `cargo build` (using CMake and LLVM's libclang),
# with zero runtime DLLs to ship. The script reports what landed, builds the
# application against both prefixes, stages a directory that runs on a machine
# with no build tools on it, and compiles that directory into a setup.exe with
# Inno Setup.
#
# It is two rather than one because vcpkg cannot serve GTK: libadwaita needs
# appstream, appstream needs libxmlb, and vcpkg's libxmlb port declares
# "supports": "!windows | mingw", so vcpkg refuses it for MSVC before compiling
# anything -- and gtk.org names MSYS2 and gvsbuild for Windows, never vcpkg.
# Python and pkgconf are what vcpkg is left doing, and it does them well.
#
# Expect most of a day on a first run, and a lot of downloading: both prefixes
# build everything from source. Interrupting is safe and re-running resumes --
# vcpkg keeps every package it has already built, and gvsbuild is asked to skip
# projects it has already built.
#
# Nothing is written inside the repository. Everything goes under -OutRoot, which
# is also where the staged application and the installer will be put later.

#Requires -Version 5.1

param(
    # Outside the working tree, like pkgs/flatpak/build.sh does with its own
    # output, and everything this script produces goes under here.
    #
    # Short, and at the root of C:, because both halves of the build nest deeply
    # against a 260-character path limit -- vcpkg's trees and gvsbuild's alike.
    # "collo-build" rather than "collomatique-build" for the seven characters:
    # every source tree underneath inherits them.
    [string]$OutRoot = 'C:\collo-build',

    # See triplets\x64-collomatique.cmake for what this one changes.
    [string]$Triplet = 'x64-collomatique'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Native commands below are checked through $LASTEXITCODE, which does not exist
# until one has run. Strict mode makes reading it before then an error.
$global:LASTEXITCODE = 0

function Write-Step { param([string]$Message) Write-Host "==> $Message" }
function Write-Note { param([string]$Message) Write-Host "    $Message" }
function Write-Fail { param([string]$Message) Write-Host "error: $Message" }

# ---------------------------------------------------------------------------
# Where everything is
# ---------------------------------------------------------------------------

$ManifestDir   = $PSScriptRoot
$TripletDir    = Join-Path $ManifestDir 'triplets'
$InstalledRoot = Join-Path $OutRoot 'vcpkg_installed'
$Prefix        = Join-Path $InstalledRoot $Triplet

# This script lives in pkgs\windows\, so the workspace is two levels up.
$RepoRoot = (Resolve-Path (Join-Path $ManifestDir '..\..')).Path

# cargo would put this in <repo>\target. It goes under -OutRoot instead, for the
# same reason everything else does: the working tree stays clean, and everything
# the build produces sits in one place for the bundle step to harvest from.
$CargoTarget = Join-Path $OutRoot 'target'

# What gvsbuild gets as its --build-dir, and where it installs to. gvsbuild's own
# default is C:\gtk-build; putting it here instead keeps everything this script
# produces under one root.
#
# The prefix below is not a choice: gvsbuild builds the path as
# <build-dir>\gtk\<platform>\<configuration>, and those last two segments are the
# ones passed on its command line further down.
$GtkBuildRoot = Join-Path $OutRoot 'gtk-build'
$GtkPrefix    = Join-Path $GtkBuildRoot 'gtk\x64\release'

# The application icon, in the one format Windows understands. Two things read
# it: colloscopes/gtk4/build.rs compiles it into the executable, and Inno Setup puts it on
# setup.exe. It is generated from the master PNG and committed by
# resources/icons/generate-sizes.sh, which needs image tooling this machine does
# not have -- so it is checked for here rather than produced.
$IconFile = Join-Path $RepoRoot 'resources\icons\collomatique.ico'

# XlsxWriter, which the example export scripts import. Downloaded rather than
# pip-installed, so its version and checksum are pinned here. Pure Python: the
# wheel is a zip of the finished package, and unpacking it into the stage is
# the whole install.
#
# The URL is the file's own address on PyPI rather than the /simple/ page,
# because that address contains the hash of the file and cannot be made to point
# at a different one later.
$XlsxwriterVersion = '3.2.9'
$XlsxwriterWheel   = "xlsxwriter-$XlsxwriterVersion-py3-none-any.whl"
$XlsxwriterUrl     = "https://files.pythonhosted.org/packages/3a/0c/3662f4a66880196a590b202f0db82d919dd2f89e99a27fadef91c4a33d41/$XlsxwriterWheel"
$XlsxwriterSha256  = '9a5db42bc5dff014806c58a20b9eae7322a134abb6fce3c92c181bfb275ec5b3'
$XlsxwriterPath    = Join-Path $OutRoot $XlsxwriterWheel

Write-Step "Collomatique Windows build"
Write-Note "manifest: $ManifestDir"
Write-Note "triplet:  $Triplet"
Write-Note "output:   $OutRoot"
Write-Note "gtk:      $GtkBuildRoot"
Write-Host

# bootstrap.ps1 sets VCPKG_ROOT for the user account, so a terminal opened
# before it ran will not have it. Fall back to the path bootstrap.ps1 clones
# into rather than fail on a variable that is only missing from this session.
$VcpkgRootEnv = [Environment]::GetEnvironmentVariable('VCPKG_ROOT')
$VcpkgRoot    = if ($VcpkgRootEnv) { $VcpkgRootEnv } else { 'C:\vcpkg' }
$VcpkgExe     = Join-Path $VcpkgRoot 'vcpkg.exe'

if (-not (Test-Path $VcpkgExe)) {
    Write-Fail "vcpkg is not at $VcpkgExe."
    if (-not $VcpkgRootEnv) {
        Write-Note "VCPKG_ROOT is not set in this session. If bootstrap.ps1 has already"
        Write-Note "run, open a new terminal and try again -- environment variables are"
        Write-Note "only picked up by processes started afterwards."
    }
    Write-Note "otherwise run pkgs\windows\bootstrap.ps1 first."
    exit 1
}

if (-not (Test-Path $OutRoot)) {
    try {
        $null = New-Item -ItemType Directory -Path $OutRoot
    } catch {
        Write-Fail "could not create $OutRoot."
        Write-Note "Windows reserves the root of C: for administrators. Run this elevated,"
        Write-Note "or pass a path you own: -OutRoot C:\Users\you\collo-build"
        exit 1
    }
}

# Checked here rather than where it is used, which is hours later: the cargo
# build fails without it, and finding that out after gvsbuild has finished is a
# bad way to learn that a file was never committed.
if (-not (Test-Path $IconFile)) {
    Write-Fail "the application icon is missing: $IconFile"
    Write-Note "it is generated from resources/icons/collomatique.png by"
    Write-Note "resources/icons/generate-sizes.sh, and committed. That script needs"
    Write-Note "image tooling that is not installed here, so run it where the rest of"
    Write-Note "the development happens and bring the result over."
    exit 1
}

# ---------------------------------------------------------------------------
# The XlsxWriter wheel
# ---------------------------------------------------------------------------

# Fetched here, unpacked into the stage much further down. Downloading early is
# the point: finding out that PyPI is unreachable after hours of compiling would
# be a poor way to learn it.

if (Test-Path $XlsxwriterPath) {
    Write-Step "XlsxWriter $XlsxwriterVersion is already downloaded"
    Write-Note "at: $XlsxwriterPath"
} else {
    Write-Step "downloading XlsxWriter $XlsxwriterVersion"
    Write-Note $XlsxwriterUrl

    # curl.exe, spelled with the extension because plain "curl" is a PowerShell
    # alias for Invoke-WebRequest. --fail matters: without it an HTTP error page
    # is written to the file and curl still exits 0.
    & curl.exe --fail --location --output $XlsxwriterPath $XlsxwriterUrl

    if ($LASTEXITCODE -ne 0) {
        Remove-Item $XlsxwriterPath -Force -ErrorAction SilentlyContinue
        Write-Fail "could not download XlsxWriter (curl exit code $LASTEXITCODE)."
        Write-Note "the URL above is the file's own address on PyPI; check it is reachable."
        exit 1
    }
}

$XlsxwriterActualSha = (Get-FileHash -Path $XlsxwriterPath -Algorithm SHA256).Hash
if ($XlsxwriterActualSha -ne $XlsxwriterSha256) {
    Write-Fail "the XlsxWriter download does not match its expected checksum."
    Write-Note "expected: $XlsxwriterSha256"
    Write-Note "got:      $XlsxwriterActualSha"
    Write-Note "delete $XlsxwriterPath and run again."
    exit 1
}

Write-Host

# ---------------------------------------------------------------------------
# Python and pkgconf, from vcpkg
# ---------------------------------------------------------------------------

# Run from the manifest directory rather than pass --x-manifest-root: vcpkg
# picks up vcpkg.json from the working directory on its own, and that behaviour
# is not going to be renamed the way an experimental flag might be.
#
# vcpkg is called bare, with no pipeline and no redirection. That is the lesson
# bootstrap.ps1 learned the hard way: a pipeline ends when every handle on its
# input closes, not when the writing process exits, so a build that leaves a
# process behind hangs the script forever. It also gives back vcpkg's real
# progress output, which matters a lot across a build this long.

Write-Step "building Python and pkgconf with vcpkg (from source, on a first run)"
Write-Host

Push-Location $ManifestDir
try {
    & $VcpkgExe install `
        "--triplet=$Triplet" `
        "--overlay-triplets=$TripletDir" `
        "--x-install-root=$InstalledRoot"
} finally {
    Pop-Location
}

if ($LASTEXITCODE -ne 0) {
    Write-Host
    Write-Fail "vcpkg install failed (exit code $LASTEXITCODE)."
    Write-Note "the failing port prints the path of its build log; read that first."
    Write-Note "re-running is cheap: vcpkg keeps every package it already built."
    Write-Note "if a port is refused for the triplet rather than failing to compile,"
    Write-Note "--allow-unsupported turns that refusal into a warning and tries anyway."
    exit 1
}

Write-Host

# ---------------------------------------------------------------------------
# GTK and libadwaita, from gvsbuild
# ---------------------------------------------------------------------------

# gvsbuild is a Python program that builds the GTK stack with MSVC.
# bootstrap.ps1 installs it, pinned, with uv; this runs it with uv, which is what
# gvsbuild's documentation does for both of the install routes it offers.
#
# What gvsbuild is asked for. Their dependencies come automatically, and that is
# most of the stack: glib, cairo, pango, gdk-pixbuf, graphene, harfbuzz, and so
# on down.
#
# adwaita-icon-theme is here even though it is not a library. A libadwaita
# application with no icon theme shows no icons, and it does not arrive as a
# dependency -- gvsbuild's own CI lists it separately for the same reason.
#
# librsvg is not listed and does not need to be. gvsbuild makes it a dependency
# of gtk4 itself, and adwaita-icon-theme depends on it as well, so it is built
# either way -- which settles the "will symbolic icons render" question before it
# was asked.
#
# It is also why a run downloads rustup. librsvg is written in Rust, and gvsbuild
# installs its own pinned cargo as one of its tools rather than using the rustup
# that bootstrap.ps1 installed.
#
# gtksourceview5, gtkmm, protobuf-c and the PyGObject wheels are in gvsbuild's CI
# build and deliberately not here. We use none of them.
$GtkProjects = @(
    'gtk4'
    'libadwaita'
    'adwaita-icon-theme'
)

$Uv = Get-Command uv -ErrorAction SilentlyContinue
if (-not $Uv) {
    Write-Fail "uv is not in PATH, so gvsbuild cannot be run."
    Write-Note "bootstrap.ps1 installs uv and gvsbuild. If it has already run, open"
    Write-Note "a new terminal -- PATH is only picked up by processes started after."
    exit 1
}

# --configuration release rather than gvsbuild's default of debug-optimized. The
# install prefix is <build-dir>\gtk\<platform>\<configuration>, so passing both
# explicitly is what makes $GtkPrefix above correct rather than a guess.
#
# --fast-build skips projects already built, which is what makes an interrupted
# run cheap to resume.
#
# --msys-dir is not passed. gvsbuild searches the usual locations, and
# bootstrap.ps1 installs MSYS2 into the first of them, C:\msys64. Pass it here if
# that ever stops being true.
#
# --enable-gi and --py-wheel are on gvsbuild's CI line and left off ours. They
# build GObject introspection data and Python wheels; gtk4-rs links the libraries
# directly and needs neither, and gobject-introspection is a heavy dependency to
# carry for nothing.
#
# Called bare, no pipeline and no redirection, for the reason spelled out above
# the vcpkg call.
$UvArgs = @(
    'run', 'gvsbuild', 'build'
    '--build-dir', $GtkBuildRoot
    '--platform', 'x64'
    '--configuration', 'release'
    '--vs-ver', 'vs2026'
    '--fast-build'
) + $GtkProjects

Write-Step "building GTK and libadwaita with gvsbuild (hours, from source)"
Write-Note "projects: $($GtkProjects -join ' ')"
Write-Note "into:     $GtkPrefix"
Write-Host

& uv @UvArgs

if ($LASTEXITCODE -ne 0) {
    Write-Host
    Write-Fail "gvsbuild failed (exit code $LASTEXITCODE)."
    Write-Note "it names the project it was on and the log it was writing; read that."
    Write-Note "re-running resumes -- --fast-build skips what is already built."
    Write-Note "if a project complains about a missing shell command, MSYS2 needs the"
    Write-Note "package that provides it: pacman -S <package> in C:\msys64."
    exit 1
}

Write-Host

# ---------------------------------------------------------------------------
# What actually landed
# ---------------------------------------------------------------------------
#
# The build is long enough that "it exited 0" is not a satisfying answer. This
# names the files the next steps depend on, so a failure is seen here rather
# than an hour into the cargo build.

Write-Step "the two prefixes"
Write-Note "vcpkg:    $Prefix"
Write-Note "gvsbuild: $GtkPrefix"
Write-Host

# Reporting only. A tool that writes a warning to stderr while printing its
# version must not abort the script the way 'Stop' would make it.
$ErrorActionPreference = 'Continue'

# gtk4.pc and libadwaita-1.pc are what the gtk4 and libadwaita crates probe for.
# HiGHS is compiled statically by highs-sys from bundled sources (no .pc file).
#
# python3 is not looked for: pyo3 finds Python through an interpreter rather than
# pkg-config, so whether the port ships a .pc file says nothing either way.
foreach ($group in @(
    @{ Dir = (Join-Path $GtkPrefix 'lib\pkgconfig'); Files = @('gtk4.pc', 'libadwaita-1.pc') }
)) {
    foreach ($pc in $group.Files) {
        $path = Join-Path $group.Dir $pc
        if (Test-Path $path) {
            Write-Note "$($pc): $path"
        } else {
            Write-Note "$($pc): NOT FOUND in $($group.Dir)"
        }
    }
}

# Runs $Path and prints its first line of output, or says where it looked.
function Show-Tool {
    param([string]$Label, [string]$Path, [string[]]$Arguments)

    if (-not (Test-Path $Path)) {
        Write-Note "$($Label): NOT FOUND at $Path"
        return
    }

    $output = (& $Path @Arguments 2>$null | Select-Object -First 1)
    if ($output) {
        Write-Note "$($Label): $output"
    } else {
        Write-Note "$($Label): $Path (printed nothing)"
    }
}

# colloscopes/gtk4/build.rs runs this one at compile time. It comes with glib, so it is in
# the gvsbuild prefix and not the vcpkg one.
Show-Tool -Label 'glib-compile-resources' `
    -Path (Join-Path $GtkPrefix 'bin\glib-compile-resources.exe') `
    -Arguments @('--version')

# The pkg-config implementation the cargo build will be pointed at.
Show-Tool -Label 'pkgconf' `
    -Path (Join-Path $Prefix 'tools\pkgconf\pkgconf.exe') `
    -Arguments @('--version')

# The interpreter the application links against, and the one it will ship -- not
# the gvsbuild one above. A Python that exists to be linked against is not
# necessarily one a teacher can install packages into, which is why pip is
# reported rather than assumed. The port ships pip as a bundled wheel rather than
# installed, so the pip line reads "printed nothing" until
# `python -m ensurepip --upgrade` has been run once. Whether the shipped bundle
# does that, and when, is still undecided.
$VcpkgPython = Join-Path $Prefix 'tools\python3\python.exe'
Show-Tool -Label 'python' -Path $VcpkgPython -Arguments @('--version')
Show-Tool -Label 'python pip' -Path $VcpkgPython -Arguments @('-m', 'pip', '--version')

$pythonLib = Join-Path $Prefix 'tools\python3\Lib'
if (Test-Path $pythonLib) {
    $moduleCount = @(Get-ChildItem -Path $pythonLib -Filter '*.py' -ErrorAction SilentlyContinue).Count
    Write-Note "python stdlib: $pythonLib ($moduleCount top-level .py files)"
} else {
    Write-Note "python stdlib: NOT FOUND at $pythonLib"
}

Write-Host

# ---------------------------------------------------------------------------
# Collomatique itself
# ---------------------------------------------------------------------------

# $ErrorActionPreference stays 'Continue' from the report above rather than going
# back to 'Stop'. cargo writes its whole progress display to stderr, and the
# combination of 'Stop' and a chatty native command is a well-known way to have a
# script die on a line that was only ever a status message. Success is decided by
# $LASTEXITCODE below, which is what cargo actually promises.

# One binary: collomatique-gtk4 is a multiplexed exe. The GUI re-executes itself
# with --rpc-engine for hosted Python workers (while the HiGHS solver runs
# in-process), so this single build already contains everything -- there is no
# second binary to produce.
$CargoPackage = 'collomatique-gtk4'

# Four environment variables are what connect the workspace to the two prefixes
# above. They are set here rather than expected from the machine, so that a build
# depends on this script and not on how a terminal happens to be configured, and
# they are set on this process only -- nothing is written back to the machine.

# The -sys crates find their C libraries through pkg-config. Rust's pkg_config
# crate runs whatever $PKG_CONFIG names, so this points it at the pkgconf vcpkg
# built rather than requiring one on PATH.
$env:PKG_CONFIG = Join-Path $Prefix 'tools\pkgconf\pkgconf.exe'

# Two directories, one per prefix. The separator is a semicolon -- this is a
# native Windows pkgconf, and it splits the variable the way Windows splits PATH,
# not the way Unix does.
#
# vcpkg's is still listed even though nothing in the workspace asks pkg-config for
# Python: pkgconf resolves Requires: chains through this same path, so a future
# port that others depend on is found without editing this line.
$env:PKG_CONFIG_PATH = @(
    (Join-Path $GtkPrefix 'lib\pkgconfig')
    (Join-Path $Prefix    'lib\pkgconfig')
) -join ';'

# colloscopes/gtk4/build.rs compiles the .gresource bundle through glib-build-tools, which
# spawns glib-compile-resources by name and therefore needs it on PATH. It comes
# with glib, so it is in the gvsbuild prefix.
$env:PATH = (Join-Path $GtkPrefix 'bin') + ';' + $env:PATH

# pyo3 has no interpreter to guess between here, and must not be allowed to guess
# anyway: the interpreter the application links against has to be the one it will
# ship, or the DLL in the bundle will not match the one it was built for.
$env:PYO3_PYTHON = $VcpkgPython

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Fail "cargo is not in PATH."
    Write-Note "bootstrap.ps1 installs rustup. If it has already run, open a new"
    Write-Note "terminal -- PATH is only picked up by processes started afterwards."
    exit 1
}

# highs-sys compiles the bundled HiGHS C++ solver via CMake during cargo build.
# CMake >= 4.2 is required for the "Visual Studio 18 2026" generator that
# cmake-rs picks when VS 2026 is installed. Check Kitware's standard install
# under Program Files first so an older cmake bundled by another tool on PATH
# cannot shadow it, and export CMAKE so cmake-rs invokes this exact binary.
$CmakeMinVersion  = [version]'4.2'
$CmakeDefaultPath = Join-Path $env:ProgramFiles 'CMake\bin\cmake.exe'
$CmakeCandidates  = @()
if (Test-Path $CmakeDefaultPath -PathType Leaf) {
    $CmakeCandidates += $CmakeDefaultPath
}
foreach ($cmd in @(Get-Command cmake -All -CommandType Application -ErrorAction SilentlyContinue)) {
    if ($cmd.Source -and ($CmakeCandidates -notcontains $cmd.Source)) {
        $CmakeCandidates += $cmd.Source
    }
}
$CmakePath    = $null
$CmakeVersion = $null
$CmakeSeen    = @()
foreach ($exe in $CmakeCandidates) {
    $line = (& $exe --version 2>$null | Select-Object -First 1)
    $CmakeSeen += "$exe ($line)"
    if ("$line" -match 'cmake version (\d+\.\d+(?:\.\d+)?)') {
        $ver = [version]$Matches[1]
        if ($ver -ge $CmakeMinVersion) {
            $CmakePath    = $exe
            $CmakeVersion = $ver
            break
        }
    }
}
if (-not $CmakePath) {
    Write-Fail "cmake >= $CmakeMinVersion is required (for the Visual Studio 18 2026 generator)."
    if ($CmakeSeen.Count -gt 0) {
        Write-Note "found only older cmake installation(s):"
        foreach ($item in $CmakeSeen) { Write-Note "  $item" }
    } else {
        Write-Note "no cmake.exe found in $CmakeDefaultPath or PATH."
    }
    Write-Note "run pkgs\windows\bootstrap.ps1 to install/upgrade Kitware.CMake,"
    Write-Note "or open a new terminal if it has already run."
    exit 1
}
$CmakeDir = Split-Path -Parent $CmakePath
$env:PATH  = $CmakeDir + ';' + $env:PATH
$env:CMAKE = $CmakePath

# highs-sys also runs bindgen, which loads libclang.dll. Honor LIBCLANG_PATH if
# already set; otherwise fall back to the default LLVM install or beside clang.
$LibClangDir = $null
$LibClangEnv = [Environment]::GetEnvironmentVariable('LIBCLANG_PATH')
if ($LibClangEnv) {
    if (Test-Path $LibClangEnv -PathType Leaf) {
        $LibClangDir = Split-Path -Parent $LibClangEnv
    } elseif (Test-Path (Join-Path $LibClangEnv 'libclang.dll')) {
        $LibClangDir = $LibClangEnv
    }
}
if (-not $LibClangDir) {
    $LlvmDefaultDir = Join-Path $env:ProgramFiles 'LLVM\bin'
    if (Test-Path (Join-Path $LlvmDefaultDir 'libclang.dll')) {
        $LibClangDir = $LlvmDefaultDir
    } else {
        $ClangCmd = Get-Command clang -CommandType Application -ErrorAction SilentlyContinue |
            Select-Object -First 1
        if ($ClangCmd) {
            $ClangDir = Split-Path -Parent $ClangCmd.Source
            if (Test-Path (Join-Path $ClangDir 'libclang.dll')) {
                $LibClangDir = $ClangDir
            }
        }
    }
}
if (-not $LibClangDir) {
    Write-Fail "libclang.dll was not found (checked LIBCLANG_PATH, $(Join-Path $env:ProgramFiles 'LLVM\bin'), and PATH)."
    Write-Note "highs-sys runs bindgen, which needs LLVM's libclang. Run pkgs\windows\bootstrap.ps1,"
    Write-Note "or set LIBCLANG_PATH to the directory containing libclang.dll."
    exit 1
}
$env:LIBCLANG_PATH = $LibClangDir

# bindgen parses highs_c_api.h with libclang; if INCLUDE is unset outside
# vcvars64.bat, older LLVM builds may not auto-detect VS 2026's MSVC/SDK header
# paths. Populate INCLUDE only from VS 18's vcvars64.bat when unset.
if (-not [Environment]::GetEnvironmentVariable('INCLUDE')) {
    $VsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path $VsWhere -PathType Leaf) {
        $VsPath = & $VsWhere -products '*' -version '[18.0,19.0)' `
            -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
            -property installationPath -latest 2>$null | Select-Object -First 1
        if ($VsPath) {
            $VcVars = Join-Path $VsPath 'VC\Auxiliary\Build\vcvars64.bat'
            if (Test-Path $VcVars -PathType Leaf) {
                $env:_COLLO_VCVARS = $VcVars
                try {
                    $incLine = & cmd.exe /d /c 'call "%_COLLO_VCVARS%" >nul 2>&1 && set INCLUDE' 2>$null |
                        Where-Object { $_ -like 'INCLUDE=*' } |
                        Select-Object -First 1
                    if ($incLine) {
                        $env:INCLUDE = $incLine.Substring('INCLUDE='.Length)
                    }
                } finally {
                    Remove-Item Env:_COLLO_VCVARS -ErrorAction SilentlyContinue
                }
            }
        }
    }
}

Write-Step "building $CargoPackage (release)"
Write-Note "PKG_CONFIG_PATH: $env:PKG_CONFIG_PATH"
Write-Note "PYO3_PYTHON:     $env:PYO3_PYTHON"
Write-Note "cmake:           $CmakePath ($CmakeVersion)"
Write-Note "LIBCLANG_PATH:   $env:LIBCLANG_PATH"
Write-Note "target dir:      $CargoTarget"
Write-Host

# Bare, no pipeline and no redirection, for the reason given above the vcpkg call.
Push-Location $RepoRoot
try {
    & cargo build --release --package $CargoPackage --target-dir $CargoTarget
} finally {
    Pop-Location
}

if ($LASTEXITCODE -ne 0) {
    Write-Host
    Write-Fail "cargo build failed (exit code $LASTEXITCODE)."
    Write-Note "if a -sys crate could not find its library, the error names the .pc"
    Write-Note "file it wanted; check it is in one of the two directories above."
    exit 1
}

Write-Host

$Exe = Join-Path $CargoTarget "release\$CargoPackage.exe"
if (Test-Path $Exe) {
    Write-Step "built: $Exe"
} else {
    Write-Fail "cargo reported success but $Exe is not there."
    exit 1
}

# ---------------------------------------------------------------------------
# The staged application
# ---------------------------------------------------------------------------

# Everything a machine with no build tools needs, arranged the way it will be
# installed. The installer step below points Inno Setup at this directory and
# copies it verbatim, so anything wrong here is wrong in the installer too.
#
# No configuration file, no environment variable and no code in the application
# makes this work. Both halves relocate themselves:
#
#   - glib takes the directory of its own loaded DLL as the installation prefix,
#     so lib\ and share\ beside the exe are found wherever the folder ends up.
#   - CPython searches for Lib\os.py starting beside the executable, so the same
#     directory is also a Python prefix.
#
# The consequence, and it surprises everyone who opens the folder: Windows
# filenames are case-insensitive, so Python's Lib\ and glib's lib\ are one
# directory. It holds the standard library and gdk-pixbuf-2.0\ side by side.
# That is deliberate. The tidy alternative was a python312._pth file naming a
# python\ subdirectory, and it was turned down because such a file makes the
# interpreter ignore every environment variable -- which would settle, badly and
# in advance, the question of where a teacher's own packages go.

$StageRoot = Join-Path $OutRoot 'stage'

# Copies the contents of $From into $To, creating $To. $From is a wildcard or a
# single file; a bare directory name would copy the directory itself instead of
# its contents, so call sites always end in \*.
function Copy-Staged {
    param([string]$Label, [string]$From, [string]$To)

    $found = @(Get-Item -Path $From -ErrorAction SilentlyContinue)
    if ($found.Count -eq 0) {
        Write-Fail "nothing to stage for $($Label): $From"
        exit 1
    }
    $null = New-Item -ItemType Directory -Path $To -Force
    Copy-Item -Path $From -Destination $To -Recurse -Force
    Write-Note "$($Label): $($found.Count)"
}

Write-Step "staging the application"
Write-Note "into: $StageRoot"

# Rebuilt from nothing every time. The copying is trivial next to the rest of
# this script, and a stale DLL left behind by a rename upstream is exactly the
# kind of bug that only appears on someone else's machine.
if (Test-Path $StageRoot) {
    Remove-Item -Path $StageRoot -Recurse -Force
}
$null = New-Item -ItemType Directory -Path $StageRoot

Copy-Item -Path $Exe -Destination $StageRoot -Force
Write-Note "the application: $CargoPackage.exe"

# Everything gvsbuild built, rather than a list of what the exe imports. A list
# would be shorter and would go stale silently the first time a GTK version
# changes what it pulls in; this cannot.
Copy-Staged 'GTK, libadwaita and their stack' (Join-Path $GtkPrefix 'bin\*.dll') $StageRoot

# python312.dll, and the libraries the standard library loads at run time --
# sqlite3, the SSL pair, bz2, lzma, ffi. Missing one of these does not fail at
# startup, it fails the first time a teacher's script imports something.
Copy-Staged 'the Python runtime DLLs' (Join-Path $Prefix 'bin\*.dll') $StageRoot

# python.exe comes along on purpose: it is how a teacher installs a package into
# this interpreter later, and it is what collomatique-pip.cmd runs.
Copy-Staged 'the Python interpreter and standard library' `
    (Join-Path $Prefix 'tools\python3\*') $StageRoot

# pip and XlsxWriter, unpacked rather than installed. A wheel is a zip, and a
# pure-Python one holds the finished package plus its .dist-info -- exactly what
# pip would have written. So there is nothing to run here, nothing to run on the
# teacher's machine that could fail, and every file is one Inno Setup records and
# can remove again.
#
# pip comes from the interpreter's own bundled copy, which is what ensurepip
# would have installed, so it needs no pin and no download: it follows whatever
# Python vcpkg gives us. What is skipped by not calling ensurepip is
# Scripts\pip.exe, and nothing here wants it -- every call goes through
# "python.exe -m pip".
#
# Expand-Archive refuses anything not named .zip, so this goes through .NET
# directly. Add-Type is for Windows PowerShell 5.1, where that assembly is not
# loaded by default; on 7 it is already there and the call is harmless.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$SitePackages = Join-Path $StageRoot 'Lib\site-packages'

$PipWheel = @(Get-Item -Path (Join-Path $StageRoot 'Lib\ensurepip\_bundled\pip-*.whl') `
    -ErrorAction SilentlyContinue)
if ($PipWheel.Count -eq 0) {
    Write-Fail "the staged interpreter has no bundled pip wheel."
    Write-Note "expected: $StageRoot\Lib\ensurepip\_bundled\pip-*.whl"
    Write-Note "it is where pip comes from, and there is no other source here."
    exit 1
}
[System.IO.Compression.ZipFile]::ExtractToDirectory($PipWheel[0].FullName, $SitePackages)
Write-Note "pip, unpacked from $($PipWheel[0].Name)"

[System.IO.Compression.ZipFile]::ExtractToDirectory($XlsxwriterPath, $SitePackages)
Write-Note "XlsxWriter $XlsxwriterVersion, unpacked"

# What makes %APPDATA%\collomatique\python searched by this interpreter,
# whoever started it -- the application, python.exe or pip. The module's own
# docstring says what that directory is and why it carries the Python version.
Copy-Staged 'the private site directory hook' `
    (Join-Path $ManifestDir 'site\*') $SitePackages

# The one command that installs into it, so that nobody has to type it out. It
# goes at the top of the installation folder, beside the python.exe it runs.
Copy-Item -Path (Join-Path $ManifestDir 'collomatique-pip.cmd') -Destination $StageRoot -Force
Write-Note "collomatique-pip.cmd"

# The image loaders. GTK4 has its own PNG and JPEG loading, but icon themes are
# SVG and that goes through librsvg's gdk-pixbuf loader -- and the whole UI is
# built out of Adwaita's *-symbolic icons, so without this there are no icons.
Copy-Staged 'the gdk-pixbuf loaders' `
    (Join-Path $GtkPrefix 'lib\gdk-pixbuf-2.0\*') (Join-Path $StageRoot 'lib\gdk-pixbuf-2.0')

# GTK reads its own settings from GSettings and will not start without the
# compiled schemas.
Copy-Staged 'the GSettings schemas' `
    (Join-Path $GtkPrefix 'share\glib-2.0\schemas\gschemas.compiled') `
    (Join-Path $StageRoot 'share\glib-2.0\schemas')

# Adwaita is the theme the UI names icons from. hicolor is the fallback theme
# every GTK application is required to have present.
Copy-Staged 'the Adwaita icon theme' `
    (Join-Path $GtkPrefix 'share\icons\Adwaita\*') (Join-Path $StageRoot 'share\icons\Adwaita')
Copy-Staged 'the hicolor fallback theme' `
    (Join-Path $GtkPrefix 'share\icons\hicolor\*') (Join-Path $StageRoot 'share\icons\hicolor')

# GTK's and libadwaita's own translations -- the text in file dialogs and
# standard buttons. Every language, not just French: picking is a size
# optimisation and belongs with the installer, not here.
Copy-Staged 'the GTK translations' `
    (Join-Path $GtkPrefix 'share\locale\*') (Join-Path $StageRoot 'share\locale')

# The loader cache has to be rebuilt, because the one in gvsbuild's prefix names
# absolute paths inside C:\collo-build. Written with paths relative to the cache
# file itself, which is what lets the folder be installed anywhere.
#
# The version directory is read rather than written down: it is gdk-pixbuf's
# module ABI version, currently 2.10.0, and it is not ours to predict.
$PixbufRoot    = Join-Path $StageRoot 'lib\gdk-pixbuf-2.0'
$PixbufAbiDir  = @(Get-ChildItem -Path $PixbufRoot -Directory)[0].FullName
$QueryLoaders  = Join-Path $GtkPrefix 'bin\gdk-pixbuf-query-loaders.exe'

Write-Step "rebuilding the gdk-pixbuf loader cache"
Push-Location $PixbufAbiDir
try {
    # Relative names in, relative names out. Capturing output from a native
    # command is what the rest of this script avoids, but the rule is about
    # long-running builds holding a pipeline open; this one prints and exits.
    $LoaderNames = @(Get-ChildItem -Path 'loaders' -Filter '*.dll' |
        ForEach-Object { Join-Path 'loaders' $_.Name })
    $LoaderCache = & $QueryLoaders @LoaderNames
} finally {
    Pop-Location
}

if ($LASTEXITCODE -ne 0 -or -not $LoaderCache) {
    Write-Fail "gdk-pixbuf-query-loaders produced no cache (exit code $LASTEXITCODE)."
    Write-Note "without it the application starts but shows no icons at all."
    exit 1
}
Set-Content -Path (Join-Path $PixbufAbiDir 'loaders.cache') -Value $LoaderCache -Encoding ASCII
Write-Note "$($LoaderNames.Count) loaders"

Write-Host

$StageSize = (Get-ChildItem -Path $StageRoot -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Step "staged: $StageRoot"
Write-Note ("{0:N0} MB" -f ($StageSize / 1MB))
Write-Note "run it from there. It should not need anything from this build"
Write-Note "environment -- if it does, that is the bug this directory exists to find."

Write-Host

# ---------------------------------------------------------------------------
# The installer
# ---------------------------------------------------------------------------

# Inno Setup compiles the staged directory above into a single setup.exe. The
# script is collomatique.iss, next to this one: it copies the directory, adds a
# Start-menu entry, registers an uninstaller, and associates .collomatique files
# with the application.
#
# Every path and version the .iss needs is passed in with /D rather than written
# down there, so this script stays the one place that knows where things are.

$IssScript = Join-Path $ManifestDir 'collomatique.iss'

# ISCC.exe is Inno Setup's command line compiler. Its installer does not put it
# on PATH, so it is looked for where bootstrap.ps1 reported it -- the same two
# machine-wide locations, in the same order.
$IsccCandidates = @(
    (Join-Path $env:ProgramFiles        'Inno Setup 7\ISCC.exe')
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 7\ISCC.exe')
)
$Iscc = $IsccCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (-not $Iscc) {
    Write-Fail "Inno Setup's compiler was not found."
    foreach ($candidate in $IsccCandidates) { Write-Note "looked at: $candidate" }
    Write-Note "run pkgs\windows\bootstrap.ps1, which installs it machine-wide."
    Write-Note "the staged directory above is finished and usable without this step."
    exit 1
}

# The version comes from the workspace Cargo.toml, the same single source
# pkgs/flatpak/build.sh reads. Read rather than passed as a parameter, so that a
# release is one edit in one file.
$WorkspaceToml = Join-Path $RepoRoot 'Cargo.toml'
$Version       = $null
$InPackage     = $false
foreach ($line in Get-Content -Path $WorkspaceToml) {
    if ($line -match '^\s*\[workspace\.package\]') { $InPackage = $true; continue }
    # Any other section header ends it. Without this, a "version =" belonging to
    # some later table would be picked up as if it were ours.
    if ($InPackage -and $line -match '^\s*\[')     { break }
    if ($InPackage -and $line -match '^\s*version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
        break
    }
}

if (-not $Version) {
    Write-Fail "no version found under [workspace.package] in $WorkspaceToml."
    exit 1
}

# setup.exe's own file properties want a plain numeric version, and ours is
# "0.1.0-alpha.1.99". Take the leading numbers for that field only; what the
# installer shows the user is the full string.
if ($Version -match '^(\d+(?:\.\d+){0,3})') {
    $VersionInfo = $Matches[1]
} else {
    Write-Fail "the version '$Version' does not start with a number."
    Write-Note "Inno Setup needs a numeric version for the setup.exe file properties."
    exit 1
}

Write-Step "compiling the installer with Inno Setup"
Write-Note "version: $Version (file properties: $VersionInfo)"
Write-Note "script:  $IssScript"
Write-Host

# Bare, no pipeline and no redirection, for the reason given above the vcpkg
# call. Compressing a few hundred megabytes solid takes minutes, and ISCC prints
# its progress while it does.
& $Iscc `
    "/DAppVersion=$Version" `
    "/DVersionInfo=$VersionInfo" `
    "/DStageDir=$StageRoot" `
    "/DOutputDir=$OutRoot" `
    "/DIconFile=$IconFile" `
    $IssScript

if ($LASTEXITCODE -ne 0) {
    Write-Host
    Write-Fail "Inno Setup failed (exit code $LASTEXITCODE)."
    Write-Note "it names the line of the .iss it stopped on; read that first."
    exit 1
}

Write-Host

$Setup = Join-Path $OutRoot "Collomatique-Setup-$Version.exe"
if (-not (Test-Path $Setup)) {
    Write-Fail "Inno Setup reported success but $Setup is not there."
    exit 1
}

$SetupSize = (Get-Item -Path $Setup).Length
Write-Step "installer: $Setup"
Write-Note ("{0:N0} MB" -f ($SetupSize / 1MB))
Write-Note "it opens by asking whether to install for all users or for this user"
Write-Note "only, and installs into Program Files or under AppData accordingly."
Write-Note "Test it on a machine that has never seen this build."
