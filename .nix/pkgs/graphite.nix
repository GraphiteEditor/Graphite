{
  info,
  pkgs,
  self,
  deps,
  system,
  lib,
  ...
}:

{
  dev ? false,
  x11 ? true,
}:

let
  branding = self.packages.${system}.graphite-branding;
  libs = [
    pkgs.wayland
    pkgs.vulkan-loader
    pkgs.libGL
    pkgs.openssl
    pkgs.libraw
    self.packages.${system}.graphite-cef
    pkgs.libxkbcommon
  ]
  ++ lib.optionals x11 [
    pkgs.libXcursor
    pkgs.libxcb
    pkgs.libX11
  ];

  common = {
    inherit (info) pname version src;
    cargoVendorDir = deps.crane.lib.vendorCargoDepsFlatten (
      deps.crane.lib.vendorMultipleCargoDeps {
        inherit (deps.crane.lib.findCargoFiles (deps.crane.lib.cleanCargoSource info.src)) cargoConfigs;
        cargoLockList = [
          "${info.src}/Cargo.lock"
        ];

        # TODO(Timon): Remove once fastnoise-lite is no longer pulled in via git
        overrideVendorGitCheckout =
          packages: checkout:
          if lib.any (package: package.name == "fastnoise-lite") packages then
            checkout.overrideAttrs { preInstall = "cp WGSL/FastNoiseLite.wgsl Rust/"; }
          else
            checkout;
      }
    );
    buildInputs = libs;
    strictDeps = true;
    doCheck = false;
  };

  cargoArtifacts = deps.crane.lib.buildDepsOnly (
    common
    // {
      nativeBuildInputs = [
        pkgs.pkg-config
        pkgs.lld
      ];
      env.CEF_PATH = "${self.packages.${system}.graphite-cef}/lib";
      buildPhase =
        let
          profile = if dev then "dev" else "release";
        in
        ''
          cargo check --profile ${profile} --locked -p graphite-desktop-platform-linux
          cargo build --profile ${profile} --locked -p graphite-desktop-platform-linux

          cargo check --profile ${profile} --target wasm32-unknown-unknown --locked -p graphite-wasm-wrapper --no-default-features --features native
          cargo build --profile ${profile} --target wasm32-unknown-unknown --locked -p graphite-wasm-wrapper --no-default-features --features native

          cargo check --locked -p third-party-licenses --features desktop
          cargo build --locked -p third-party-licenses --features desktop

          cargo check --profile ${profile} --locked -p graphite-desktop-bundle --features cef
          cargo build --profile ${profile} --locked -p graphite-desktop-bundle --features cef
        '';
    }
  );
in

deps.crane.lib.buildPackage (
  common
  // {
    inherit cargoArtifacts;

    buildInputs = libs;
    nativeBuildInputs = [
      pkgs.pkg-config
      pkgs.lld
      pkgs.nodejs
      pkgs.binaryen
      pkgs.wasm-bindgen-cli_0_2_129
      deps.cargoAbout
      pkgs.removeReferencesTo
      pkgs.importNpmLock.npmConfigHook
    ];

    npmDeps = pkgs.importNpmLock {
      npmRoot = "${info.src}/frontend";
    };
    npmRoot = "frontend";
    makeCacheWritable = true;

    env = {
      GRAPHITE_GIT_COMMIT_HASH = self.rev or "unknown";
      GRAPHITE_GIT_COMMIT_DATE = self.lastModified or "unknown";
      CEF_PATH = "${self.packages.${system}.graphite-cef}/lib";
    };

    postPatch = ''
      mkdir branding
      cp -r ${branding}/* branding
      cp ${info.src}/.branding branding/.branding
    '';

    preBuild = ''
      # Prevent `cargo-run`'s frontend setup from trying to update npm dependencies
      touch -r frontend/package-lock.json -d '+1 year' frontend/node_modules/.install-timestamp

      export HOME="$TMPDIR"
    ''
    + (
      if self ? rev then
        ''
          export GRAPHITE_GIT_COMMIT_DATE="$(date -u -d "@$GRAPHITE_GIT_COMMIT_DATE" +"%Y-%m-%dT%H:%M:%SZ")"
        ''
      else
        ""
    );

    buildPhaseCargoCommand = "cargo run build desktop-cef${if dev then " debug" else ""}";

    doNotPostBuildInstallCargoBinaries = true;

    installPhase = ''
      mkdir -p $out/bin
      cp target/${if dev then "debug" else "release"}/graphite $out/bin/graphite

      app_id=art.graphite.Graphite
      icons="$out/share/icons/hicolor"
      install -Dm644 "$src/desktop/assets/$app_id.desktop" "$out/share/applications/$app_id.desktop"
      install -Dm644 "$src/desktop/assets/$app_id.xml" "$out/share/mime/packages/$app_id.xml"
      install -Dm644 "${branding}/app-icons/graphite-linux.svg" "$icons/scalable/apps/$app_id.svg"
      install -Dm644 "${branding}/file-icons/graphite-document.svg" "$icons/scalable/mimetypes/$app_id.document.svg"

      for size in 16 22 24 32 48 64 96 128 256 512; do
        install -Dm644 "${branding}/app-icons/graphite-$size.png" "$icons/''${size}x$size/apps/$app_id.png"
      done
      for size in 16 24 32 48 64 96 128 192 256 512; do
        install -Dm644 "${branding}/file-icons/graphite-document-$size.png" "$icons/''${size}x$size/mimetypes/$app_id.document.png"
      done
    '';

    postFixup = ''
      remove-references-to -t "${common.cargoVendorDir}" $out/bin/graphite

      patchelf \
        --set-rpath "${pkgs.lib.makeLibraryPath libs}" \
        --add-needed libGL.so \
        --add-needed libEGL.so \
        $out/bin/graphite
    '';

    passthru.deps = cargoArtifacts;
  }
)
