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
          cargo check --profile ${profile} --locked -p graphite-desktop-platform-linux
          cargo build --profile ${profile} --locked -p graphite-desktop-platform-linux

          cargo check --locked -p third-party-licenses --no-default-features --features desktop
          cargo build --locked -p third-party-licenses --no-default-features --features desktop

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
      # Setting a release's version leaves the tree dirty
      GRAPHITE_GIT_COMMIT_HASH = self.rev or (lib.removeSuffix "-dirty" (self.dirtyRev or "unknown"));
      GRAPHITE_GIT_COMMIT_DATE = self.lastModified or "unknown";
      # A build of an exact commit says when there's a newer release, unlike one with a developer's own changes
      GRAPHITE_DISTRIBUTION = lib.optionalString (self ? rev) "dev";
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
      if self ? lastModified then
        ''
          export GRAPHITE_GIT_COMMIT_DATE="$(date -u -d "@$GRAPHITE_GIT_COMMIT_DATE" +"%Y-%m-%dT%H:%M:%SZ")"
        ''
      else
        ""
    );

    buildPhaseCargoCommand = "cargo run build desktop${if dev then " debug" else ""}";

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
        $out/bin/graphite
    '';

    passthru.deps = cargoArtifacts;
  }
)
