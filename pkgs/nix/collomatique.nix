{
    rustPlatform,
    lib,
    cmake,
    pkg-config,
    gettext,
    wrapGAppsHook4,
    gdk-pixbuf,
    glib,
    gtk4,
    wayland,
    libadwaita,
    adwaita-icon-theme,
    python3,
    python3Packages,
    clippy,
    rustfmt,
}:
rustPlatform.buildRustPackage rec {
    pname = "collomatique";
    # Read from Cargo.toml rather than repeated by hand, matching
    # collomatique-python.nix.
    version = (builtins.fromTOML
        (builtins.readFile ../../Cargo.toml)).workspace.package.version;

    src = lib.cleanSourceWith {
        # The whole repository: this file lives two levels down from its root.
        src = ../../.;
        filter = path: type:
            let
                baseName = baseNameOf path;
            in
            # Exclude .git directory and target directory
            !(baseName == ".git" && type == "directory") &&
            !(baseName == "target" && type == "directory");
    };

    cargoLock = {
        lockFile = ../../Cargo.lock;
    };

    # The test suite is run from the dev shell, not from the package build.
    doCheck = false;

    # `cmake` is only needed by Cargo build scripts (e.g. `highs-sys`), not as a
    # top-level CMake configure phase for the Rust workspace.
    dontUseCmakeConfigure = true;

    nativeBuildInputs = [
        rustPlatform.bindgenHook
        cmake
        gettext
        pkg-config
        wrapGAppsHook4
        clippy
        rustfmt
        python3
    ];

    buildInputs = [
        gdk-pixbuf
        glib
        gtk4
        libadwaita
        wayland
        adwaita-icon-theme
        python3
        python3Packages.xlsxwriter # For the xlsx export scripts
    ];

    preFixup = ''
        gappsWrapperArgs+=(
            --prefix XDG_DATA_DIRS : "${gtk4}/share/gsettings-schemas/${gtk4.name}"
        )
    '';

    shellHook = ''
        export XDG_DATA_DIRS="${gtk4}/share/gsettings-schemas/${gtk4.name}:$XDG_DATA_DIRS"
    '';

    meta = {
        description = "Automatic colloscope building program";
        license = lib.licenses.agpl3Plus;
    };
}
