{
  pkgs,
  lib,
  ...
}:

{
  desktop ? false,
  x11 ? false,
  playwright ? false,
}:

let
  graphite = (lib.call ./pkgs/graphite.nix) { inherit x11; };

  features = [
    {
      packages = graphite.nativeBuildInputs ++ [
        pkgs.git

        # Web frontend
        # NOTICE: keep wasm-bindgen-cli in sync with the `wasm-bindgen` crate in `Cargo.toml`
        pkgs.nodejs
        pkgs.binaryen
        pkgs.wasm-bindgen-cli_0_2_129

        pkgs.cargo-nextest
        pkgs.cargo-expand

        # Linker
        pkgs.mold

        # Profiling tools
        pkgs.gnuplot
        pkgs.samply
        pkgs.cargo-flamegraph

        # Plotting tools
        pkgs.graphviz
      ];
      libs = [
        pkgs.vulkan-loader
      ];
      env = {
        VK_ADD_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";
      };
    }
    (lib.optionalAttrs desktop (
      {
        packages = graphite.buildInputs;
        libs = map (p: p.lib or p.out) graphite.buildInputs;
        env = {
          XDG_DATA_DIRS = "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}:$XDG_DATA_DIRS";
        };
      }
    ))
    (lib.optionalAttrs playwright (
      assert pkgs.playwright-driver.version == (lib.importJSON ../tools/web-editor-driver/playwright/package-lock.json).packages."node_modules/playwright-core".version;
      {
        env = {
          PLAYWRIGHT_BROWSERS_PATH = pkgs.playwright-driver.browsers-chromium;
          PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
        };
      }
    ))
  ];

  libs = lib.concatMap (feature: feature.libs or [ ]) features;
in
pkgs.mkShell {
  packages = libs ++ lib.concatMap (feature: feature.packages or [ ]) features;
  env = lib.mergeAttrsList (map (feature: feature.env or { }) features) // {
    LD_LIBRARY_PATH = lib.makeLibraryPath libs;
  };
}
