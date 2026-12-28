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
  assets = self.packages.${system}.graphite-ui-egui-assets;
  libs = [
    pkgs.wayland
    pkgs.vulkan-loader
    pkgs.libGL
    pkgs.openssl
    pkgs.libraw
    pkgs.libxkbcommon
    pkgs.fontconfig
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
      buildPhase =
        let
          profile = if dev then "dev" else "release";
        in
        ''
          cargo check --profile ${profile} --locked -p graphite-desktop-platform-linux --no-default-features --features ui_egui
          cargo build --profile ${profile} --locked -p graphite-desktop-platform-linux --no-default-features --features ui_egui

          cargo check --locked -p third-party-licenses --no-default-features --features desktop-egui
          cargo build --locked -p third-party-licenses --no-default-features --features desktop-egui

          cargo check --profile ${profile} --locked -p graphite-desktop-bundle
          cargo build --profile ${profile} --locked -p graphite-desktop-bundle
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
      deps.cargoAbout
      pkgs.removeReferencesTo
    ];

    env = {
      GRAPHITE_GIT_COMMIT_HASH = self.rev or "unknown";
      GRAPHITE_GIT_COMMIT_DATE = self.lastModified or "unknown";
    };

    postPatch = ''
      mkdir branding
      cp -r ${branding}/* branding
      cp ${info.src}/.branding branding/.branding
      mkdir desktop/ui-egui/assets
      cp -r ${assets}/* desktop/ui-egui/assets
      cp ${info.src}/desktop/ui-egui/.assets desktop/ui-egui/assets/.assets
    '';

    preBuild = ''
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

    buildPhaseCargoCommand = "cargo run build desktop-egui${if dev then " debug" else ""}";

    doNotPostBuildInstallCargoBinaries = true;

    installPhase = ''
      mkdir -p $out/bin
      cp target/${if dev then "debug" else "release"}/graphite $out/bin/graphite

      mkdir -p $out/share/applications
      cp $src/desktop/assets/*.desktop $out/share/applications/

      mkdir -p $out/share/icons/hicolor/scalable/apps
      cp ${branding}/app-icons/graphite.svg $out/share/icons/hicolor/scalable/apps/art.graphite.Graphite.svg
      mkdir -p $out/share/icons/hicolor/512x512/apps
      cp ${branding}/app-icons/graphite-512.png $out/share/icons/hicolor/512x512/apps/art.graphite.Graphite.png
      mkdir -p $out/share/icons/hicolor/256x256/apps
      cp ${branding}/app-icons/graphite-256.png $out/share/icons/hicolor/256x256/apps/art.graphite.Graphite.png
      mkdir -p $out/share/icons/hicolor/128x128/apps
      cp ${branding}/app-icons/graphite-128.png $out/share/icons/hicolor/128x128/apps/art.graphite.Graphite.png
    '';

    postFixup = ''
      remove-references-to -t "${common.cargoVendorDir}" $out/bin/graphite

      patchelf \
        --set-rpath "${pkgs.lib.makeLibraryPath libs}" \
        $out/bin/graphite
    '';

    passthru.deps = cargoArtifacts;
  }
)
